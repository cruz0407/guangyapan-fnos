//! Per-attempt body pacing. Network timeout excludes explicit quota waits,
//! not connect, blocked socket writes or waiting for the OSS response.
use super::{Attempt, Error, RateLimiter};
use crate::hash::CancelToken;
use axum::body::Bytes;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::watch;

#[derive(Clone, Copy, Default)]
struct Wait {
    elapsed: Duration,
    since: Option<Instant>,
}

// An early server response can drop the request body during a grant.
// Resume the network deadline even if the stream never gets another poll.
struct Pause<'a>(&'a watch::Sender<Wait>);
impl Drop for Pause<'_> {
    fn drop(&mut self) {
        self.0.send_modify(|w| {
            if let Some(start) = w.since.take() {
                w.elapsed += start.elapsed();
            }
        });
    }
}

pub(super) struct Clock {
    tx: watch::Sender<Wait>,
}

impl Clock {
    pub(super) fn new() -> Self {
        Self {
            tx: watch::channel(Wait::default()).0,
        }
    }

    pub(super) fn body(
        &self,
        bytes: Bytes,
        limiter: Arc<dyn RateLimiter>,
        cancel: CancelToken,
    ) -> reqwest::Body {
        let state = (bytes, limiter, cancel, self.tx.clone());
        reqwest::Body::wrap_stream(futures_util::stream::try_unfold(
            state,
            |(mut bytes, limiter, cancel, tx)| async move {
                if bytes.is_empty() {
                    return Ok::<_, std::io::Error>(None);
                }
                tx.send_modify(|w| w.since = Some(Instant::now()));
                let pause = Pause(&tx);
                let n = limiter.grant(bytes.len(), &cancel).await;
                drop(pause);
                if n == 0 || n > bytes.len() {
                    return Err(std::io::ErrorKind::Interrupted.into());
                }
                Ok(Some((bytes.split_to(n), (bytes, limiter, cancel, tx))))
            },
        ))
    }

    pub(super) async fn run(
        &self,
        timeout: Duration,
        cancel: &CancelToken,
        operation: impl std::future::Future<Output = Attempt>,
    ) -> Attempt {
        let start = Instant::now();
        let mut rx = self.tx.subscribe();
        tokio::pin!(operation);
        loop {
            let wait = *rx.borrow_and_update();
            let remaining = timeout.saturating_sub(start.elapsed().saturating_sub(wait.elapsed));
            if remaining.is_zero() && wait.since.is_none() {
                return Attempt::Retry;
            }
            tokio::select! {
                biased;
                _ = cancel.cancelled() => return Attempt::Fail(Error::Cancelled),
                result = &mut operation => return result,
                _ = rx.changed() => {},
                _ = tokio::time::sleep(remaining), if wait.since.is_none() => return Attempt::Retry,
            }
        }
    }
}
