//! HTTP admission for queue downloads. A busy origin must not occupy the
//! process-wide body slots during backoff or fan out a wave of retries.
use super::{DownloadError, http_slot, network};
use reqwest::{RequestBuilder, Response, header::RETRY_AFTER};
use std::{
    collections::HashMap,
    sync::{Arc, LazyLock, Mutex},
    time::{Duration, Instant, SystemTime},
};
use tokio::sync::{Notify, Semaphore, SemaphorePermit};
use tokio_util::sync::CancellationToken;

#[cfg(test)]
mod tests;

const RECOVERY: Duration = Duration::from_secs(60);
const MAX_WAIT: Duration = Duration::from_secs(30);
const RETRIES: u32 = 2;
const HISTORY: usize = 32;

pub(super) fn transient(status: u16) -> bool {
    matches!(status, 408 | 429 | 503)
}

fn retry_after(value: &str, now: SystemTime) -> Option<Duration> {
    let value = value.trim();
    if !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()) {
        return Some(Duration::from_secs(value.parse().unwrap_or(u64::MAX)));
    }
    let date = httpdate::parse_http_date(value).ok()?;
    Some(date.duration_since(now).unwrap_or_default())
}

#[derive(Default)]
struct State {
    active: usize,
    // No URL, headers, path or account data survives a request.
    pressure: Option<(Instant, u16)>,
}

#[derive(Default)]
struct Origin {
    turn: tokio::sync::Mutex<()>,
    changed: Notify,
    state: Mutex<State>,
}

impl Origin {
    fn lookup(url: &str) -> Result<Arc<Self>, DownloadError> {
        static ORIGINS: LazyLock<Mutex<HashMap<String, Arc<Origin>>>> =
            LazyLock::new(Default::default);
        let key = reqwest::Url::parse(url)
            .map_err(|_| DownloadError::Transfer)?
            .origin()
            .ascii_serialization();
        let mut origins = ORIGINS.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(origin) = origins.get(&key) {
            return Ok(origin.clone());
        }
        // Never evict active or waiting origins: otherwise two independent
        // controllers could admit retries for one host. Bound idle history.
        if origins.len() >= HISTORY {
            let mut idle: Vec<_> = origins
                .iter()
                .filter(|(_, o)| Arc::strong_count(o) == 1)
                .map(|(key, o)| {
                    (
                        o.state.lock().unwrap_or_else(|e| e.into_inner()).pressure,
                        key.clone(),
                    )
                })
                .collect();
            idle.sort_unstable();
            let count = origins.len() + 1 - HISTORY;
            for (_, key) in idle.into_iter().take(count) {
                origins.remove(&key);
            }
        }
        Ok(origins.entry(key).or_default().clone())
    }

    fn reject(&self, status: u16, delay: Duration) {
        // Excessive hints fail this attempt rather than retrying early or
        // monopolizing the file slot for hours. Limit remembered suppression.
        let until = Instant::now() + delay.min(Duration::from_secs(3600));
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.pressure.is_none_or(|(prior, _)| prior < until) {
            state.pressure = Some((until, status));
        }
        self.changed.notify_one();
    }

    fn wait_for(state: &State, now: Instant) -> Result<Option<Duration>, DownloadError> {
        let Some((until, status)) = state.pressure else {
            return Ok(None);
        };
        let wait = until.saturating_duration_since(now);
        if wait > MAX_WAIT {
            return Err(DownloadError::Status(status));
        }
        if !wait.is_zero() {
            return Ok(Some(wait));
        }
        // Do not interrupt healthy responses. Let them drain before a single
        // probe. Recover the ordinary lane plan automatically after quiet time.
        let remaining = (until + RECOVERY).saturating_duration_since(now);
        Ok((state.active != 0 && !remaining.is_zero()).then_some(remaining))
    }

    async fn admit(
        self: &Arc<Self>,
        pool: &'static Semaphore,
        token: &CancellationToken,
    ) -> Result<Lease, DownloadError> {
        // One FIFO head per origin sleeps; followers never reserve a global slot.
        loop {
            {
                let _turn = self.turn.lock().await;
                loop {
                    let wait = Self::wait_for(
                        &self.state.lock().unwrap_or_else(|e| e.into_inner()),
                        Instant::now(),
                    )?;
                    let Some(delay) = wait else { break };
                    tokio::select! { _ = self.changed.notified() => (), _ = tokio::time::sleep(delay) => () }
                }
            }
            // A saturated Range pool must not block admission to the reserved
            // single-stream pool, even when both requests share an origin.
            let slot = http_slot(pool, token).await?;
            // A refusal may have arrived while queued at the global limit.
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if Self::wait_for(&state, Instant::now())?.is_none() {
                state.active += 1;
                return Ok(Lease {
                    origin: self.clone(),
                    _slot: slot,
                });
            }
        }
    }
}

pub(super) struct Lease {
    origin: Arc<Origin>,
    _slot: SemaphorePermit<'static>,
}

impl Drop for Lease {
    fn drop(&mut self) {
        let mut state = self.origin.state.lock().unwrap_or_else(|e| e.into_inner());
        state.active -= 1;
        if state.pressure.is_some() {
            self.origin.changed.notify_one();
        }
    }
}

/// Retry only a refused GET, before accepting any bytes. No reslicing,
/// redirects of our own, retry of body errors, or downgrade of validators.
pub(super) async fn send(
    url: &str,
    request: RequestBuilder,
    pool: &'static Semaphore,
    token: &CancellationToken,
) -> Result<(Response, Lease), DownloadError> {
    let origin = Origin::lookup(url)?;
    for attempt in 0..=RETRIES {
        let lease = tokio::select! {
            biased;
            _ = token.cancelled() => return Err(DownloadError::Cancelled),
            result = origin.admit(pool,token) => result?,
        };
        let get = request.try_clone().ok_or(DownloadError::Transfer)?;
        let response = network(token, get.send()).await?;
        let status = response.status().as_u16();
        if !transient(status) {
            return Ok((response, lease));
        }
        let hint = response
            .headers()
            .get(RETRY_AFTER)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| retry_after(s, SystemTime::now()))
            .unwrap_or_default();
        let jitter = u64::from(getrandom::u32().unwrap_or_default() % 101);
        let delay = hint.max(Duration::from_millis((500 << attempt) + jitter));
        origin.reject(status, delay);
        if attempt == RETRIES || delay > MAX_WAIT {
            return Err(DownloadError::Status(status));
        }
        // Both the response and its lease drop here, before admission sleeps.
    }
    unreachable!()
}
