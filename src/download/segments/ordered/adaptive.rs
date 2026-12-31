//! One promotion attempt per fresh contiguous download. Never preallocate or
//! change recovery formats: only the existing append loop advances the prefix.
use super::*;
use std::time::Instant;

pub(super) const MAX_SETUP: Duration = Duration::from_millis(35);
const MIB: u64 = 1 << 20;
const SAMPLE: Duration = Duration::from_secs(1);
const MAX_SYNC: Duration = Duration::from_millis(80);

#[derive(Default)]
struct Sample {
    bytes: u64,
    service: Duration,
    previous: u64,
    grant_wait: Duration,
}
impl Sample {
    fn verdict(&mut self, elapsed: Duration, rate: u64) -> Option<bool> {
        if elapsed < SAMPLE {
            return None;
        }
        let speed = (self.bytes as f64 / elapsed.as_secs_f64()) as u64;
        let stable = self.previous == 0 || self.previous.abs_diff(speed) <= self.previous / 5;
        let spare = self.service.as_secs_f64() * rate as f64 <= self.bytes as f64 * 0.8;
        let ok = speed >= 5 * MIB
            && speed <= rate * 7 / 10
            && stable
            && spare
            && self.grant_wait <= elapsed / 8;
        let first = self.previous == 0;
        *self = Self {
            previous: speed,
            ..Default::default()
        };
        if first && ok { None } else { Some(ok) }
    }
}

pub(crate) struct Trial {
    rate: u64,
    start: Instant,
    sample: Sample,
    total: u64,
    identity: Arc<Representation>,
}
impl Trial {
    // Do not interpret another task consuming the shared rate as a slow origin.
    pub(crate) fn waited(&mut self, elapsed: Duration) {
        self.sample.grant_wait += elapsed;
    }
    pub(crate) fn new(
        opt: &PartOptions,
        limit: Option<u64>,
        response: &reqwest::Response,
        lease: &pressure::Lease,
    ) -> Option<Self> {
        let total = opt.expected?;
        let rate = limit?;
        if !(MIN_RATE..=128 * MIB).contains(&rate)
            || total < AUTO_DISPATCH_MIN
            || lease.setup > MAX_SETUP
            || lease.recovering()
            || response.content_length() != Some(total)
        {
            return None;
        }
        let identity = Arc::new(Representation::default());
        if !identity.accepts(response.headers())
            || (!opt.verify_legacy_resume && !matches!(identity.0.get(), Some(Some(_))))
        {
            return None;
        }
        Some(Self {
            rate,
            total,
            identity,
            start: Instant::now(),
            sample: Sample::default(),
        })
    }
    pub(crate) fn observe(
        &mut self,
        bytes: usize,
        service: Duration,
        limit: Option<u64>,
    ) -> Option<bool> {
        let elapsed = self.start.elapsed();
        if limit != Some(self.rate)
            || service > MAX_SYNC
            || (self.sample.bytes == 0 && elapsed > Duration::from_millis(300))
        {
            return Some(false);
        }
        self.sample.bytes += bytes as u64;
        self.sample.service += service;
        let result = self.sample.verdict(elapsed, self.rate);
        if elapsed >= SAMPLE {
            self.start = Instant::now();
        }
        result
    }
}

pub(crate) struct Pilot<'a> {
    pub url: &'a str,
    pub client: reqwest::Client,
    pub token: CancellationToken,
    pub limiter: Arc<RateLimiter>,
    pub opt: &'a PartOptions,
    #[cfg(test)]
    pub part: &'a Path,
    pub file: &'a mut tokio::fs::File,
}
impl Pilot<'_> {
    pub(crate) async fn try_pair(
        self,
        trial: Trial,
        original: &mut reqwest::Response,
        pending: &mut Vec<u8>,
        written: u64,
    ) -> Result<Option<Active>, DownloadError> {
        if trial.total - written < 64 * MIB
            || pending.len() >= BLOCK as usize
            || current_buffer_cap(self.opt.buffer_cap_provider.as_ref()) > BLOCK
        {
            return Ok(None);
        }
        let Some(permit) = reserve(self.opt) else {
            return Ok(None);
        };
        let began = Instant::now();
        self.file.flush().await?;
        self.file.sync_data().await?;
        #[cfg(test)]
        if self.part.ends_with("checkpoint-probe.part") {
            tokio::time::sleep(Duration::from_millis(d76_tests::adaptive_sync_delay())).await;
        }
        if began.elapsed() > MAX_SYNC {
            return Ok(None);
        }
        let provider = self.opt.limit_provider.clone();
        let limiter = self.limiter.clone();
        let current: LimitProvider = Arc::new(move || {
            if let Some(p) = &provider {
                limiter.refresh_limit(p.as_ref());
            }
            limiter.limit()
        });
        if current() != Some(trial.rate) {
            return Ok(None);
        }
        let src = Arc::new(Source {
            url: self.url.to_owned(),
            client: self.client,
            total: trial.total,
            identity: trial.identity,
            token: self.token,
            refused: AtomicBool::new(false),
            adaptive: true,
            active: Default::default(),
            observer: self.opt.segment_observer.clone(),
            limiter: self.limiter,
            current,
        });
        // The existing GET remains usable until the speculative adjacent GET
        // proves useful. Keep any overrun if the trial is rejected.
        let start = written + BLOCK;
        let b = block(start, trial.total);
        let baseline = trial.sample.previous;
        let budget = Duration::from_secs_f64(
            (2 * BLOCK - pending.len() as u64) as f64 / (baseline as f64 * 1.30),
        );
        let began = Instant::now();
        let original_read = async {
            while pending.len() < BLOCK as usize {
                let chunk = network(&src.token, original.chunk())
                    .await?
                    .ok_or(DownloadError::Transfer)?;
                if chunk.len() as u64 > trial.total - written - pending.len() as u64 {
                    return Err(DownloadError::Transfer);
                }
                pending.extend_from_slice(&chunk);
            }
            Ok::<_, DownloadError>(())
        };
        let (head, probe) = tokio::join!(original_read, tokio::time::timeout(budget, src.read(b)));
        head?;
        let Ok(Ok(bytes)) = probe else {
            return Ok(None);
        };
        if began.elapsed() > budget
            || src.refused.load(Ordering::Relaxed)
            || (src.current)() != Some(trial.rate)
        {
            return Ok(None);
        }
        pending.truncate(BLOCK as usize);
        let total = trial.total;
        let todo = (b.end + 1..total)
            .step_by(BLOCK as usize)
            .map(move |n| block(n, total));
        let window = Window {
            source: src,
            todo: Box::new(todo),
            reads: JoinSet::new(),
            ready: BTreeMap::from([(start, (b, Ok(bytes)))]),
            failed: false,
        };
        // Drain both pilot blocks under the real write budget first. A
        // source-paced stream alone can hide a slow device behind idle time.
        Ok(Some(Active {
            probing: true,
            window,
            _permit: permit,
            rate: trial.rate,
            baseline,
            started: Instant::now(),
            sample: Sample::default(),
            stop: false,
        }))
    }
}
fn block(start: u64, total: u64) -> Block {
    Block {
        index: 0,
        start,
        end: start.saturating_add(BLOCK - 1).min(total - 1),
    }
}

pub(crate) type Body = (reqwest::Response, pressure::Lease);
pub(crate) enum Next {
    Data(Vec<u8>),
    Tail(Body),
    End,
}
pub(crate) struct Active {
    window: Window<'static>,
    probing: bool,
    _permit: tokio::sync::SemaphorePermit<'static>,
    rate: u64,
    baseline: u64,
    started: Instant,
    sample: Sample,
    stop: bool,
}
impl Active {
    pub(crate) fn observe(&mut self, bytes: usize, service: Duration, limit: Option<u64>) {
        self.sample.bytes += bytes as u64;
        self.sample.service += service;
        self.stop |= limit != Some(self.rate) || service > MAX_SYNC;
        let elapsed = self.started.elapsed().as_secs_f64();
        if self.probing && self.sample.bytes >= 2 * BLOCK {
            self.probing = false;
            self.stop |= self.sample.service.as_secs_f64() * self.rate as f64
                > self.sample.bytes as f64 * 0.8;
            self.sample = Sample::default();
            self.started = Instant::now();
        } else if elapsed >= 1.5 && !self.probing {
            self.stop |= self.sample.bytes as f64 / elapsed < (self.baseline as f64 * 1.12)
                || self.sample.service.as_secs_f64() > elapsed * 0.85;
            self.sample = Sample::default();
            self.started = Instant::now();
        }
    }
    pub(crate) async fn next(&mut self, start: u64) -> Result<Next, DownloadError> {
        let src = &self.window.source;
        if start == src.total {
            return Ok(Next::End);
        }
        self.stop |= src.refused.load(Ordering::Relaxed) || (src.current)() != Some(self.rate);
        if self.stop && self.window.reads.is_empty() && self.window.ready.is_empty() {
            let end = src.total - 1;
            let request = src
                .client
                .get(&src.url)
                .header("User-Agent", "GuangShanYun/1.0.0")
                .header("Accept-Encoding", "identity")
                .header("Range", format!("bytes={start}-{end}"));
            let body = pressure::send(&src.url, request, &SINGLE_HTTP, &src.token).await?;
            validate_response(&body.0, &src.identity, start, end, src.total).map_err(error)?;
            return Ok(Next::Tail(body));
        }
        let b = block(start, src.total);
        if !self.stop && !self.probing {
            self.window.fill();
        }
        let bytes = self.window.next(b).await.map_err(error)?;
        if !self.stop && !self.probing && !self.window.source.refused.load(Ordering::Relaxed) {
            self.window.fill();
        }
        Ok(Next::Data(bytes))
    }
}
fn error(e: WorkerFailure) -> DownloadError {
    match e {
        WorkerFailure::Fallback => DownloadError::Range,
        WorkerFailure::Error(e) => e,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn two_stable_underfilled_windows_with_disk_headroom_are_required() {
        for (first, second, busy, decision) in [
            (10, 10, 100, true),
            (25, 25, 300, true),
            (10, 18, 10, false),
            (10, 10, 190, false),
            (25, 36, 1, false),
            (25, 4, 2, false),
        ] {
            let mut s = Sample {
                bytes: first * MIB,
                ..Default::default()
            };
            assert_eq!(s.verdict(SAMPLE, 45 * MIB), None);
            s.bytes = second * MIB;
            s.service = Duration::from_millis(busy);
            assert_eq!(s.verdict(SAMPLE, 45 * MIB), Some(decision));
        }
    }
    #[test]
    fn reject_fast_stalled_or_changed_limit_before_pilot() {
        let mut trial = Trial {
            rate: 45 * MIB,
            total: AUTO_DISPATCH_MIN,
            start: Instant::now() - Duration::from_millis(400),
            identity: Default::default(),
            sample: Sample::default(),
        };
        assert_eq!(
            trial.observe(MIB as usize, Duration::ZERO, Some(trial.rate)),
            Some(false)
        );
        trial.start = Instant::now();
        assert_eq!(
            trial.observe(MIB as usize, Duration::ZERO, None),
            Some(false)
        );
        assert_eq!(
            trial.observe(MIB as usize, Duration::from_millis(100), Some(trial.rate)),
            Some(false)
        );
        trial.waited(Duration::from_millis(250));
        trial.sample.bytes = 20 * MIB;
        assert_eq!(trial.sample.verdict(SAMPLE, trial.rate), Some(false));
        trial.sample.bytes = 42 * MIB;
        assert_eq!(trial.sample.verdict(SAMPLE, trial.rate), Some(false));
    }
}
