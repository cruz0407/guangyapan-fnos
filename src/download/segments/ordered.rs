//! Experimental HDD read-ahead. Only the drain owns `Shared`; readers can
//! neither advance a checkpoint nor hold HTTP leases while waiting for disk.
use super::*;
pub(crate) mod adaptive;
#[cfg(test)]
mod tests;
use std::{
    collections::BTreeMap,
    sync::atomic::{AtomicBool, Ordering},
};

const READERS: usize = AUTO_CONNECTIONS as usize;
const BLOCK: u64 = 2 << 20;
// Four outstanding blocks + one being committed, per admitted attempt.
// Never queue for RAM behind an unrelated, potentially paused transfer.
static WINDOWS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

const MIN_RATE: u64 = 8 << 20;

pub(crate) fn reserve(opt: &PartOptions) -> Option<tokio::sync::SemaphorePermit<'static>> {
    let limit = opt
        .limiter
        .as_ref()
        .map_or(opt.rate_bps, |limiter| limiter.limit());
    // Avoid multi-second head latency when a narrow rate is already known.
    if limit.is_some_and(|r| r != 0 && r < MIN_RATE) {
        return None;
    }
    WINDOWS.try_acquire().ok()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Block {
    index: usize,
    start: u64,
    end: u64,
}

fn blocks(segments: &[Segment]) -> impl Iterator<Item = Block> + '_ {
    segments.iter().enumerate().flat_map(|(index, s)| {
        let mut offset = s.start + s.written;
        std::iter::from_fn(move || {
            if offset > s.end {
                return None;
            }
            let start = offset;
            let end = s.end.min(start.saturating_add(BLOCK - 1));
            offset = end + 1;
            Some(Block { index, start, end })
        })
    })
}

struct Source {
    url: String,
    client: reqwest::Client,
    total: u64,
    identity: Arc<Representation>,
    token: CancellationToken,
    refused: AtomicBool,
    adaptive: bool,
    active: std::sync::atomic::AtomicUsize,
    observer: Option<SegmentObserver>,
    limiter: Arc<RateLimiter>,
    current: LimitProvider,
}

impl Source {
    async fn read(&self, b: Block) -> Result<Vec<u8>, WorkerFailure> {
        let get = self
            .client
            .get(&self.url)
            .header("User-Agent", "GuangShanYun/1.0.0")
            .header("Accept-Encoding", "identity")
            .header("Range", format!("bytes={}-{}", b.start, b.end));
        let refused = || self.refused.store(true, Ordering::Relaxed);
        let (response, lease) =
            pressure::send_controlled(&self.url, get, &RANGE_HTTP, &self.token, Some(&refused))
                .await?;
        if self.adaptive && (lease.setup > adaptive::MAX_SETUP || lease.recovering()) {
            refused();
        }
        validate_response(&response, &self.identity, b.start, b.end, self.total)?;
        let count = self.active.fetch_add(1, Ordering::Relaxed) + 1;
        if let Some(observer) = &self.observer {
            observer.2.fetch_max(count, Ordering::Relaxed);
        }
        let result = self.receive(response, (b.end - b.start + 1) as usize).await;
        self.active.fetch_sub(1, Ordering::Relaxed);
        result
    }
    async fn receive(
        &self,
        mut response: reqwest::Response,
        len: usize,
    ) -> Result<Vec<u8>, WorkerFailure> {
        let mut data = Vec::with_capacity(len);
        // Shaping writes alone could pull a full window before the first
        // grant. Pace admission to the reorder buffer too, sharing one
        // receive calendar across all ordered files using this limiter.
        let mut tick = tokio::time::interval(Duration::from_millis(250));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut credit = 0;
        let mut carry = None;
        while data.len() < len {
            if self.token.is_cancelled() {
                return Err(DownloadError::Cancelled.into());
            }
            if credit == 0 {
                let gate = self.limiter.read_ahead();
                credit = acquire_with_limit(
                    gate,
                    (len - data.len()).min(256 << 10),
                    READERS,
                    &self.token,
                    &mut tick,
                    Some(&self.current),
                )
                .await?;
            }
            let chunk = match carry.take() {
                Some(rest) => rest,
                None => network(&self.token, response.chunk())
                    .await?
                    .ok_or(DownloadError::Transfer)?,
            };
            if chunk.len() > len - data.len() {
                return Err(WorkerFailure::Fallback);
            }
            let n = credit.min(chunk.len());
            data.extend_from_slice(&chunk[..n]);
            credit -= n;
            if n < chunk.len() {
                carry = Some(chunk.slice(n..));
            }
        }
        Ok(data)
    }
}

type ReadResult = (Block, Result<Vec<u8>, WorkerFailure>);
struct Window<'a> {
    source: Arc<Source>,
    todo: Box<dyn Iterator<Item = Block> + Send + 'a>,
    reads: JoinSet<ReadResult>,
    ready: BTreeMap<u64, ReadResult>,
    failed: bool,
}
impl Window<'_> {
    fn fill(&mut self) {
        // A refusal reduces subsequent admission, never reassigns a body.
        let width = if self.source.refused.load(Ordering::Relaxed)
            || self.source.limiter.limit().is_some_and(|r| r < MIN_RATE)
        {
            1
        } else {
            READERS
        };
        while !self.failed && self.reads.len() + self.ready.len() < width {
            let Some(b) = self.todo.next() else { break };
            let source = self.source.clone();
            self.reads.spawn(async move { (b, source.read(b).await) });
        }
    }
    async fn next(&mut self, expected: Block) -> Result<Vec<u8>, WorkerFailure> {
        loop {
            if let Some((block, result)) = self.ready.remove(&expected.start) {
                if block != expected {
                    return Err(DownloadError::Range.into());
                }
                return result;
            }
            let joined = tokio::select! {biased;
                _=self.source.token.cancelled()=>return Err(DownloadError::Cancelled.into()),
                item=self.reads.join_next()=>item,
            };
            let Some(Ok((b, result))) = joined else {
                return Err(DownloadError::Transfer.into());
            };
            self.failed |= result.is_err();
            self.ready.insert(b.start, (b, result));
        }
    }
}

pub(super) async fn run(job: SegmentJob, segments: Vec<Segment>) -> Result<(), WorkerFailure> {
    let _turn = tokio::select! {biased;
        _=job.token.cancelled()=>return Err(DownloadError::Cancelled.into()),
        p=job.semaphore.acquire()=>p.map_err(|_|DownloadError::Cancelled)?,
    };
    let limiter = job.limiter.clone();
    let provider = job.opt.limit_provider.clone();
    let current: LimitProvider = Arc::new(move || {
        if let Some(p) = &provider {
            limiter.refresh_limit(p.as_ref());
        }
        limiter.limit()
    });
    let mut window = Window {
        source: Arc::new(Source {
            url: job.url,
            client: job.client,
            total: job.total,
            identity: job.representation,
            token: job.token.clone(),
            refused: AtomicBool::new(false),
            adaptive: false,
            active: Default::default(),
            observer: job.opt.segment_observer.clone(),
            limiter: job.limiter.clone(),
            current,
        }),
        todo: Box::new(blocks(&segments)),
        reads: JoinSet::new(),
        ready: BTreeMap::new(),
        failed: false,
    };
    let mut refresh = tokio::time::interval(Duration::from_millis(250));
    refresh.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    window.fill();
    for b in blocks(&segments) {
        let mut data = window.next(b).await?;
        window.fill();
        let mut at = 0;
        while at < data.len() {
            if let Some(provider) = &job.opt.limit_provider {
                job.limiter.refresh_limit(provider.as_ref());
            }
            let cap = current_buffer_cap(job.opt.buffer_cap_provider.as_ref());
            let size = write_window(job.limiter.limit(), cap, 1).min(data.len() - at);
            let n = acquire_with_limit(
                &job.limiter,
                size,
                1,
                &job.token,
                &mut refresh,
                job.opt.limit_provider.as_ref(),
            )
            .await?;
            let done;
            (data, done, _) = job
                .shared
                .write(b.index, data, at..at + n, &job.token)
                .await?;
            at += n;
            if let Some(observer) = &job.opt.segment_observer {
                let mut live = observer.0.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(s) = live.get_mut(b.index) {
                    s.written = b.start - s.start + at as u64;
                }
            }
            let _ = job.tx.send((done, Some(job.total)));
        }
    }
    Ok(())
}
