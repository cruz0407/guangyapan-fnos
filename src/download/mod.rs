//! Queue owns attempts and destination reservations. Busy GETs may be
//! re-admitted before accepting a body, within the same attempt deadline.
mod device;
mod limiter;
mod pressure;
pub use device::StorageKind;
use gosh_dl::{
    EngineConfig, EngineError, NetworkErrorKind,
    http::{ConnectionPool, HttpDownloader},
};
pub use limiter::RateLimiter;

/// Destination storage class for a `.part` path (read-only, cached by caller).
pub fn storage_kind(part: &Path) -> StorageKind {
    device::classify_target(part)
}
use std::{path::Path, sync::Arc, time::Duration};
use tokio::io::AsyncWriteExt;
use tokio_util::sync::CancellationToken;
#[cfg(test)]
mod d76_tests;
pub mod segments;
#[cfg(test)]
mod tests;

#[derive(Debug, thiserror::Error)]
pub enum DownloadError {
    #[error("cancelled")]
    Cancelled,
    #[error("deadline exceeded")]
    Timeout,
    #[error("network progress timed out")]
    IdleTimeout,
    #[error("destination exists")]
    Exists,
    #[error("length mismatch: expected {expected}, got {actual}")]
    Length { expected: u64, actual: u64 },
    #[error("HTTP {0}")]
    Status(u16),
    #[error("transfer failed")]
    Transfer,
    #[error("range mismatch")]
    Range,
    #[error("part file conflict")]
    PartConflict,
    #[error("local I/O: {0}")]
    Io(#[from] std::io::Error),
}
impl DownloadError {
    pub fn is_busy_response(&self) -> bool {
        matches!(self, Self::Status(status) if pressure::transient(*status))
    }
}

impl From<EngineError> for DownloadError {
    fn from(e: EngineError) -> Self {
        match e {
            EngineError::Network {
                kind: NetworkErrorKind::HttpStatus(s),
                ..
            } => Self::Status(s),
            _ => Self::Transfer,
        }
    }
}
/// Reads the current configured download limit in bytes/second
/// (`None` or `Some(0)` = unlimited).
pub type LimitProvider = Arc<dyn Fn() -> Option<u64> + Send + Sync>;
/// D53: reads the current `download_connections` setting (0 = auto, 1 = single,
/// 2..=16 manual parallel Range connections).
pub type ConnectionProvider = Arc<dyn Fn() -> u64 + Send + Sync>;

#[derive(Default, Clone)]
pub struct PartOptions {
    /// Cloud-listed length, or None to learn it from a complete 200/206 response.
    pub expected: Option<u64>,
    /// Per-call limit used when no shared `limiter` is supplied.
    pub rate_bps: Option<u64>,
    /// Shared aggregate limiter: every concurrent task using the same `Arc`
    /// draws from one bucket, so the configured limit caps their total rate.
    pub limiter: Option<Arc<RateLimiter>>,
    /// Live configuration reader; sampled on chunks and writes, plus a
    /// best-effort 250 ms interval during limiter waits.
    pub limit_provider: Option<LimitProvider>,
    /// D50: optional live reader for the adaptive batch cap in bytes (default
    /// 512 KiB, valid 64 KiB..=8 MiB). Read at each batch boundary so a saved
    /// settings change applies to running tasks; it only caps the throttled
    /// batch size and never raises a low-rate `rate / 4` batch.
    pub buffer_cap_provider: Option<LimitProvider>,
    /// D53: configured parallel Range connection count (0 = auto, 1 = single,
    /// 2..=16 manual). `None` behaves like `Some(0)`.
    pub connections: Option<u64>,
    /// D53: live reader for `download_connections`; preferred over `connections`.
    pub connections_provider: Option<ConnectionProvider>,
    /// Only set if the caller checks a trusted whole-file digest before
    /// publication. Allows retaining legacy (metadata-only synced) prefixes.
    pub verify_legacy_resume: bool,
    /// Attempt-local counters, only installed by the diagnostics sampler.
    pub segment_observer: Option<segments::SegmentObserver>,
    /// A short-lived hint for fresh automatic plans only: 2 for a cautious
    /// start, 4 for a compact layout after expensive request setup.
    pub auto_hint: Option<u64>,
    /// Called once after the deterministic `.part` is created or opened, so
    /// the queue can record that this task owned an on-disk temp artifact.
    pub part_created: Option<Arc<dyn Fn() + Send + Sync>>,
    /// Destination storage class. `None` probes the part's directory once;
    /// tests inject a value to exercise rotational/SSD routing deterministically.
    pub storage_kind: Option<StorageKind>,
    /// Explicit opt-in for the bounded rotational Range experiment.
    pub ordered_reads: bool,
    /// Keep the v1.3.40 single stream even when a low-RTT pilot could help.
    pub disable_adaptive_reads: bool,
}

pub fn ordered_override() -> Option<bool> {
    match std::env::var("GUANGYAPAN_HDD_ORDERED").as_deref() {
        Ok("1") => Some(true),
        Ok("0") => Some(false),
        _ => None,
    }
}

/// Book a writable prefix once across refresh ticks. Unbooked bytes stay in
/// the caller's read buffer; only the returned prefix advances file offsets.
async fn acquire_with_limit(
    limiter: &RateLimiter,
    bytes: usize,
    streams: usize,
    token: &CancellationToken,
    refresh: &mut tokio::time::Interval,
    provider: Option<&LimitProvider>,
) -> Result<usize, DownloadError> {
    let acquire = limiter.acquire_prefix(bytes as u64, streams as u64);
    tokio::pin!(acquire);
    loop {
        tokio::select! {
            biased;
            _ = token.cancelled() => return Err(DownloadError::Cancelled),
            _ = refresh.tick(), if provider.is_some() => {
                if let Some(provider) = provider {
                    limiter.refresh_limit(provider.as_ref());
                }
            }
            granted = &mut acquire => return Ok(granted as usize),
        }
    }
}

/// Legacy `downloader.py` adapts the throttled read size to the configured
/// limit: 0.25 s worth of data, floored at 16 KiB and capped by the user's
/// buffer setting (D50, default 512 KiB, 64 KiB..=8 MiB). Booking credit in
/// these batches keeps per-acquire timer and mutex cost negligible at 50 MB/s
/// (8-64 KiB HTTP chunks would otherwise need thousands of acquires per
/// second and sleep below the timer resolution). Unlimited transfers keep
/// flushing every chunk as it arrives and ignore the cap.
const MIN_BATCH: usize = 16 * 1024;
/// D50 defaults; must stay in sync with `web::DOWNLOAD_BUFFER_*_KB`.
pub(crate) const DEFAULT_BUFFER_CAP: u64 = 512 * 1024;
pub(crate) const MIN_BUFFER_CAP: u64 = 64 * 1024;
pub(crate) const MAX_BUFFER_CAP: u64 = 8192 * 1024;

/// Effective throttled batch size: `min(user_cap, max(16 KiB, rate / 4))`.
/// The cap is only an upper bound — a low rate keeps its `rate / 4` batch, and
/// `None` (unlimited) flushes every chunk as it arrives.
pub(crate) fn batch_budget(limit: Option<u64>, cap_bytes: u64) -> usize {
    match limit {
        Some(rate) => {
            let cap = cap_bytes.clamp(MIN_BUFFER_CAP, MAX_BUFFER_CAP);
            (rate / 4).max(MIN_BATCH as u64).min(cap) as usize
        }
        None => 1,
    }
}

fn current_buffer_cap(provider: Option<&LimitProvider>) -> u64 {
    provider
        .and_then(|provider| provider())
        .unwrap_or(DEFAULT_BUFFER_CAP)
        .clamp(MIN_BUFFER_CAP, MAX_BUFFER_CAP)
}

fn parse_content_range(value: &str) -> Option<(u64, u64, u64)> {
    let rest = value.trim().strip_prefix("bytes ")?;
    let (range, total) = rest.split_once('/')?;
    let (start, end) = range.split_once('-')?;
    Some((start.parse().ok()?, end.parse().ok()?, total.parse().ok()?))
}

/// Remove a part file owned by the caller; directory/symlink conflicts never
/// get deleted (the single-stream path reports `PartConflict` for them too).
fn discard_part(part: &Path) -> Result<(), DownloadError> {
    match std::fs::symlink_metadata(part) {
        Ok(meta) if meta.file_type().is_file() => {
            std::fs::remove_file(part).map_err(DownloadError::Io)?;
        }
        Ok(_) => return Err(DownloadError::PartConflict),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(DownloadError::Io(error)),
    }
    Ok(())
}

/// Fetch into a caller-owned deterministic `.part` file.
///
/// `resume_from > 0` requests `Range: bytes=N-` and only accepts a 206 whose
/// Content-Range starts at `N` and matches the known total; a full 200 answer
/// resets the owned part to zero before writing. No publication happens here.
/// Interrupted bodies keep the part for a later verified resume; callers clear
/// it on explicit cancellation or hash failure, not on budget expiry.
pub async fn fetch_to_part(
    url: &str,
    part: &Path,
    resume_from: u64,
    opt: PartOptions,
    token: CancellationToken,
    limit: Duration,
    mut notify: impl FnMut(Progress),
) -> Result<u64, DownloadError> {
    if token.is_cancelled() {
        return Err(DownloadError::Cancelled);
    }
    let expected = opt.expected;
    let configured = opt
        .connections_provider
        .as_ref()
        .map(|provider| provider())
        .or(opt.connections)
        .unwrap_or(0);
    // One rotational disk writes one sequential stream far faster than
    // several distant ranges interleaved into the same file. Automatic mode
    // therefore plans the sequential single-stream path for a fresh HDD
    // target, matching manual 1. A slow-origin hint (2) stays on the cautious
    // two-lane plan: that case is latency bound, not disk bound. SSD, unknown
    // and non-Linux targets keep the existing automatic Range plan.
    let storage = match opt.storage_kind {
        Some(kind) => kind,
        None => {
            // Direct library callers/tests that do not inject a value: keep
            // the probe off the async worker thread as well.
            let probe = part.to_path_buf();
            tokio::task::spawn_blocking(move || device::classify_target(&probe))
                .await
                .unwrap_or(StorageKind::Unknown)
        }
    };
    let hdd_auto = configured == 0 && storage == StorageKind::Rotational;
    let auto_sequential = hdd_auto && opt.auto_hint != Some(2);
    let window = if opt.ordered_reads
        && auto_sequential
        && expected.is_some_and(|n| n >= segments::AUTO_DISPATCH_MIN)
    {
        segments::ordered::reserve(&opt)
    } else {
        None
    };
    let wants_segmented = |total: u64| {
        window.is_some()
            || (!auto_sequential && segments::plan_segments(total, configured).is_some())
    };
    // D53: a `.segmeta` sidecar owns the deterministic part whenever present.
    // Valid incomplete plans resume missing ranges; corrupt or mismatched
    // metadata is discarded together with the part so data is never spliced
    // at the wrong offset.
    let mut effective_resume = resume_from;
    let mut segmented_resume: Option<segments::SegmentMeta> = None;
    let mut segmented_fresh = false;
    match segments::load_for_resume(part, opt.verify_legacy_resume) {
        segments::MetaLoad::Absent => {
            if resume_from == 0 && expected.is_some_and(wants_segmented) {
                segmented_fresh = true;
            }
        }
        segments::MetaLoad::Valid(meta) => {
            if expected == Some(meta.total) {
                if meta.is_complete() {
                    if let Some(created) = &opt.part_created {
                        created();
                    }
                    notify(Progress {
                        downloaded: meta.total,
                        percent: Some(100),
                    });
                    return Ok(meta.total);
                }
                segmented_resume = Some(meta);
            } else {
                segments::remove_segment_metadata(part);
                discard_part(part)?;
                effective_resume = 0;
                if expected.is_some_and(wants_segmented) {
                    segmented_fresh = true;
                }
            }
        }
        segments::MetaLoad::Invalid => {
            segments::remove_segment_metadata(part);
            discard_part(part)?;
            effective_resume = 0;
            if expected.is_some_and(wants_segmented) {
                segmented_fresh = true;
            }
        }
    }
    if segmented_fresh || segmented_resume.is_some() {
        let sequential = hdd_auto && opt.auto_hint != Some(2);
        return segments::fetch_admitted(
            segments::SegmentedRequest {
                url: url.to_owned(),
                part: part.to_path_buf(),
                resume: segmented_resume,
                configured,
                sequential,
                opt,
                token,
                limit,
            },
            &mut notify,
            window,
        )
        .await;
    }
    drop(window);
    if effective_resume > 0 && expected.is_some_and(|expected| effective_resume >= expected) {
        return Err(DownloadError::Range);
    }
    let resume_from = effective_resume;
    let (tx, mut rx) = tokio::sync::watch::channel((resume_from, expected));
    let attempt = token.child_token();
    let adaptive = auto_sequential
        && !opt.ordered_reads
        && !opt.disable_adaptive_reads
        && opt.auto_hint.is_none()
        && resume_from == 0;
    let transfer = fetch_body(url, part, resume_from, opt, attempt.clone(), tx, adaptive);
    tokio::pin!(transfer);
    let deadline = tokio::time::sleep(limit);
    tokio::pin!(deadline);
    let result = loop {
        tokio::select! {biased;
        _=token.cancelled()=>break transfer.await,
        _=&mut deadline=>{
            attempt.cancel();
            break budget_result(transfer.await);
        },
        Ok(())=rx.changed()=> {
            let (n,size) = *rx.borrow_and_update();
            notify(Progress{downloaded:n,percent:size.filter(|s|*s>0).map(|s|((n as u128*100/s as u128).min(99)) as u8)});
        },
        r=&mut transfer=>break r,
        }
    };
    let total = result.as_ref().ok().copied().or(expected);
    match result {
        Ok(n) => {
            notify(Progress {
                downloaded: n,
                percent: total.filter(|s| *s > 0).map(|_| 100),
            });
            Ok(n)
        }
        Err(error) => Err(error),
    }
}

// Drain pending writes before the scheduler captures a receipt. A genuine
// integrity or I/O error always wins over the deadline.
fn budget_result(result: Result<u64, DownloadError>) -> Result<u64, DownloadError> {
    match result {
        Err(DownloadError::Cancelled) => Err(DownloadError::Timeout),
        other => other,
    }
}

async fn network<T>(
    token: &CancellationToken,
    operation: impl std::future::Future<Output = Result<T, reqwest::Error>>,
) -> Result<T, DownloadError> {
    // The pool's per-read timeout excludes throttling, disk and queue waits.
    tokio::select! {
        biased;
        _ = token.cancelled() => Err(DownloadError::Cancelled),
        result = operation => result.map_err(|e| if e.is_timeout() { DownloadError::IdleTimeout } else { DownloadError::Transfer }),
    }
}

// Bound live HTTP bodies process-wide, independently of configured file
// slots. Keep capacity for single-stream files and Range fallback even when
// many segmented files start together. Pool idle sockets are not counted.
static SINGLE_HTTP: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(16);
static RANGE_HTTP: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(48);

async fn http_slot(
    pool: &'static tokio::sync::Semaphore,
    token: &CancellationToken,
) -> Result<tokio::sync::SemaphorePermit<'static>, DownloadError> {
    tokio::select! {
        biased;
        _ = token.cancelled() => Err(DownloadError::Cancelled),
        permit = pool.acquire() => permit.map_err(|_|DownloadError::Transfer),
    }
}

fn identity_encoding(headers: &reqwest::header::HeaderMap) -> bool {
    headers
        .get_all(reqwest::header::CONTENT_ENCODING)
        .iter()
        .all(|v| v.as_bytes().eq_ignore_ascii_case(b"identity"))
}

async fn fetch_body(
    url: &str,
    part: &Path,
    resume_from: u64,
    opt: PartOptions,
    token: CancellationToken,
    tx: tokio::sync::watch::Sender<(u64, Option<u64>)>,
    adaptive: bool,
) -> Result<u64, DownloadError> {
    let mut config = EngineConfig::default();
    config.http.max_retries = 0;
    config.http.accept_invalid_certs = false;
    config.global_download_limit = opt.rate_bps.filter(|n| *n > 0);
    let limiter = match opt.limiter.clone() {
        Some(limiter) => limiter,
        None => Arc::new(RateLimiter::new(config.global_download_limit)),
    };
    if let Some(provider) = &opt.limit_provider {
        limiter.refresh_limit(provider.as_ref());
    }
    // D58: the fair limiter (shared or local) owns throttling; the pool's
    // private one-second-burst budget must never stack on top of it.
    let pool = ConnectionPool::with_limits(&config.http, None, None)?;
    let mut refresh = tokio::time::interval(Duration::from_millis(250));
    refresh.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    refresh.tick().await;
    let get = || {
        pool.client()
            .get(url)
            .header("User-Agent", "GuangShanYun/1.0.0")
            .header("Accept-Encoding", "identity")
    };
    let mut request = get();
    if resume_from > 0 {
        request = request.header("Range", format!("bytes={resume_from}-"));
    }
    let (mut response, mut _http) = pressure::send(url, request, &SINGLE_HTTP, &token).await?;
    let mut expected = opt.expected;
    // Pause may win after the last write but before EOF. Even a matching 416
    // only proves length, not coverage: obtain a full representation instead.
    if response.status().as_u16() == 416 && resume_from > 0 && expected.is_none() {
        let total = response
            .headers()
            .get("content-range")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("bytes */"))
            .and_then(|v| v.parse::<u64>().ok());
        if total != Some(resume_from) {
            return Err(DownloadError::Range);
        }
        drop(response);
        drop(_http);
        (response, _http) = pressure::send(url, get(), &SINGLE_HTTP, &token).await?;
        if response.status().as_u16() != 200 {
            return Err(DownloadError::Range);
        }
        expected = total;
    }
    let status = response.status().as_u16();
    if matches!(status, 200 | 206) && !identity_encoding(response.headers()) {
        return Err(DownloadError::Range);
    }
    let mut offset = resume_from;
    let mut append = false;
    match status {
        200 => {
            if response.headers().contains_key("content-range") {
                return Err(DownloadError::Transfer);
            }
            expected = expected.or_else(|| response.content_length());
            if resume_from > 0 {
                // Server ignored Range: reset the owned prefix and rewrite from zero.
                offset = 0;
            }
        }
        206 if resume_from > 0 => {
            if response.headers().get_all("content-range").iter().count() != 1 {
                return Err(DownloadError::Range);
            }
            let (start, end, total) = response
                .headers()
                .get("content-range")
                .and_then(|v| v.to_str().ok())
                .and_then(parse_content_range)
                .ok_or(DownloadError::Range)?;
            if start != resume_from
                || end < start
                || end.checked_add(1) != Some(total)
                || expected.is_some_and(|value| total != value)
            {
                return Err(DownloadError::Range);
            }
            if response
                .content_length()
                .is_some_and(|len| len != end - start + 1)
            {
                return Err(DownloadError::Range);
            }
            expected = Some(total);
            append = true;
        }
        other => return Err(DownloadError::Status(other)),
    }
    if token.is_cancelled() {
        return Err(DownloadError::Cancelled);
    }
    let mut file = if append {
        let meta = std::fs::symlink_metadata(part).map_err(|_| DownloadError::PartConflict)?;
        if !meta.file_type().is_file() || meta.len() != offset {
            return Err(DownloadError::PartConflict);
        }
        let std_file = std::fs::OpenOptions::new()
            .append(true)
            .open(part)
            .map_err(|_| DownloadError::PartConflict)?;
        let opened = std_file
            .metadata()
            .map_err(|_| DownloadError::PartConflict)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if opened.dev() != meta.dev() || opened.ino() != meta.ino() {
                return Err(DownloadError::PartConflict);
            }
        }
        if !opened.is_file() || opened.len() != offset {
            return Err(DownloadError::PartConflict);
        }
        tokio::fs::File::from_std(std_file)
    } else {
        let mut options = std::fs::OpenOptions::new();
        options.write(true);
        if resume_from > 0 {
            // Reset an owned, verified part in place (200 answer to a Range request).
            let meta = std::fs::symlink_metadata(part).map_err(|_| DownloadError::PartConflict)?;
            if !meta.file_type().is_file() {
                return Err(DownloadError::PartConflict);
            }
            options.truncate(true);
        } else {
            options.create_new(true);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let created_new = !append && resume_from == 0;
        let std_file = options.open(part).map_err(|error| {
            if error.kind() == std::io::ErrorKind::AlreadyExists {
                DownloadError::PartConflict
            } else {
                DownloadError::Io(error)
            }
        })?;
        if token.is_cancelled() {
            drop(std_file);
            // Only unlink a part this attempt just created; an existing
            // resume file is owned by the caller's cancellation cleanup.
            if created_new {
                let _ = std::fs::remove_file(part);
            }
            return Err(DownloadError::Cancelled);
        }
        tokio::fs::File::from_std(std_file)
    };
    if let Some(created) = &opt.part_created {
        created();
    }
    use segments::ordered::adaptive::{Active, Next, Pilot, Trial};
    let mut trial = if adaptive {
        Trial::new(&opt, limiter.limit(), &response, &_http)
    } else {
        None
    };
    let mut body = Some((response, _http));
    let mut active: Option<Box<Active>> = None;
    let mut received = 0u64;
    let mut pending: Vec<u8> = Vec::new();
    let mut eof = false;
    let result = async {
        loop {
            // Whole HTTP chunks can overshoot the read target. It is independent
            // of the (possibly much smaller) credit and write quantum.
            let cap = current_buffer_cap(opt.buffer_cap_provider.as_ref());
            let mut read_budget = batch_budget(limiter.limit(), cap);
            if pending.is_empty()
                && let Some(window) = &mut active
            {
                match window.next(received).await? {
                    Next::Data(data) => pending = data,
                    Next::End => break,
                    Next::Tail(tail) => {
                        body = Some(tail);
                        active = None;
                    }
                }
            }
            while active.is_none() && !eof && pending.len() < read_budget {
                let response = &mut body.as_mut().ok_or(DownloadError::Transfer)?.0;
                let Some(chunk) = network(&token, response.chunk()).await? else {
                    eof = true;
                    break;
                };
                if token.is_cancelled() {
                    return Err(DownloadError::Cancelled);
                }
                let next = offset + received + pending.len() as u64 + chunk.len() as u64;
                if let Some(expected) = expected
                    && next > expected
                {
                    return Err(DownloadError::Length {
                        expected,
                        actual: next,
                    });
                }
                pending.extend_from_slice(&chunk);
                if let Some(provider) = &opt.limit_provider {
                    limiter.refresh_limit(provider.as_ref());
                    read_budget = read_budget.min(batch_budget(limiter.limit(), cap));
                }
            }
            if pending.is_empty() {
                if eof {
                    break;
                }
                continue;
            }
            if token.is_cancelled() {
                return Err(DownloadError::Cancelled);
            }
            let mut consumed = 0usize;
            while consumed < pending.len() {
                if token.is_cancelled() {
                    return Err(DownloadError::Cancelled);
                }
                if let Some(provider) = &opt.limit_provider {
                    limiter.refresh_limit(provider.as_ref());
                }
                let limit_now = limiter.limit();
                let remaining = pending.len() - consumed;
                let take = match limit_now {
                    Some(_) => {
                        let budget = batch_budget(
                            limit_now,
                            current_buffer_cap(opt.buffer_cap_provider.as_ref()),
                        )
                        .max(1);
                        if active.is_some()
                            || eof
                            || limit_now.is_some_and(|rate| rate / 4 < MIN_BATCH as u64)
                        {
                            remaining.min(budget)
                        } else if remaining >= budget {
                            budget
                        } else {
                            // Keep the tail for the next read so slices stay uniform.
                            break;
                        }
                    }
                    None => remaining,
                };
                let before_grant = trial.as_ref().map(|_| std::time::Instant::now());
                let take = acquire_with_limit(
                    &limiter,
                    take,
                    1,
                    &token,
                    &mut refresh,
                    opt.limit_provider.as_ref(),
                )
                .await?;
                if let (Some(t), Some(start)) = (&mut trial, before_grant) {
                    t.waited(start.elapsed());
                }
                let timed = (trial.is_some() || active.is_some()).then(std::time::Instant::now);
                file.write_all(&pending[consumed..consumed + take]).await?;
                if timed.is_some() {
                    file.flush().await?;
                }
                #[cfg(test)]
                d76_tests::probe_write(part, offset + received, take);
                consumed += take;
                received += take as u64;
                let _ = tx.send((offset + received, expected));
                if let Some(start) = timed {
                    let service = start.elapsed();
                    if let Some(window) = &mut active {
                        window.observe(take, service, limiter.limit());
                    }
                    if let Some(verdict) = trial
                        .as_mut()
                        .and_then(|t| t.observe(take, service, limiter.limit()))
                    {
                        let candidate = trial.take().ok_or(DownloadError::Transfer)?;
                        if verdict
                            && !eof
                            && let Some((response, lease)) = &mut body
                            && !lease.recovering()
                        {
                            pending.drain(..consumed);
                            consumed = 0;
                            let pilot = Pilot {
                                url,
                                client: pool.client().clone(),
                                token: token.clone(),
                                limiter: limiter.clone(),
                                opt: &opt,
                                #[cfg(test)]
                                part,
                                file: &mut file,
                            };
                            if let Some(window) = pilot
                                .try_pair(candidate, response, &mut pending, received)
                                .await?
                            {
                                body = None;
                                active = Some(Box::new(window));
                            }
                            break;
                        }
                    }
                }
            }
            if consumed > 0 {
                pending.drain(..consumed);
            }
            if eof && pending.is_empty() {
                break;
            }
        }
        Ok::<(), DownloadError>(())
    }
    .await;
    file.flush().await?;
    file.sync_data().await?;
    result?;
    let actual = offset + received;
    if let Some(expected) = expected
        && actual != expected
    {
        return Err(DownloadError::Length { expected, actual });
    }
    Ok(actual)
}

#[derive(Debug, Clone, Copy)]
pub struct Progress {
    pub downloaded: u64,
    pub percent: Option<u8>,
}
#[derive(Default)]
pub struct Options {
    pub expected: Option<u64>,
    pub rate_bps: Option<u64>,
    /// Caller guarantees exclusive destination ownership.
    pub replace: bool,
    /// Only enable for a verified prefix of this exact representation.
    pub resume_verified_prefix: bool,
}
pub async fn download(
    url: &str,
    path: &Path,
    expected: Option<u64>,
    token: CancellationToken,
    limit: Duration,
    notify: impl FnMut(Progress),
) -> Result<u64, DownloadError> {
    run(
        url,
        path,
        Options {
            expected,
            ..Default::default()
        },
        token,
        limit,
        notify,
    )
    .await
}
// HttpDownloader probes with a second GET when HEAD is rejected. Without a
// prefix, the response to the actual GET is all the metadata we need.
async fn fresh_get(
    config: &EngineConfig,
    url: &str,
    stage: &Path,
    tx: tokio::sync::mpsc::UnboundedSender<(u64, Option<u64>)>,
) -> Result<std::path::PathBuf, DownloadError> {
    let limiter = RateLimiter::new(config.global_download_limit);
    let pool = ConnectionPool::with_limits(&config.http, None, None)?;
    let mut response = pool
        .client()
        .get(url)
        .header("User-Agent", "GuangShanYun/1.0.0")
        .header("Accept-Encoding", "identity")
        .send()
        .await
        .map_err(|_| DownloadError::Transfer)?;
    if response.status().as_u16() != 200 {
        return Err(DownloadError::Status(response.status().as_u16()));
    }
    if response.headers().contains_key("content-range") {
        return Err(DownloadError::Transfer);
    }
    let total = response.content_length();
    let path = stage.join("payload");
    let mut file = tokio::fs::File::create(&path).await?;
    let mut received = 0;
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| DownloadError::Transfer)?
    {
        let n = chunk.len() as u64;
        limiter.acquire(n).await;
        file.write_all(&chunk).await?;
        received += n;
        let _ = tx.send((received, total));
    }
    file.flush().await?;
    if let Some(expected) = total
        && received != expected
    {
        return Err(DownloadError::Length {
            expected,
            actual: received,
        });
    }
    Ok(path)
}

pub async fn run(
    url: &str,
    path: &Path,
    opt: Options,
    token: CancellationToken,
    limit: Duration,
    mut notify: impl FnMut(Progress),
) -> Result<u64, DownloadError> {
    if token.is_cancelled() {
        return Err(DownloadError::Cancelled);
    }
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    std::fs::create_dir_all(parent)?;
    let stage = tempfile::tempdir_in(parent)?;
    let mut config = EngineConfig::default();
    config.http.max_retries = 0;
    config.http.accept_invalid_certs = false;
    config.global_download_limit = opt.rate_bps.filter(|n| *n > 0);
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let transfer = async {
        if !(opt.replace
            && opt.resume_verified_prefix
            && path.try_exists()?
            && path.metadata()?.len() > 0)
        {
            return fresh_get(&config, url, stage.path(), tx).await;
        }
        let engine = HttpDownloader::new(&config)?;
        tokio::fs::copy(path, stage.path().join("payload.part")).await?;
        engine
            .download(
                url,
                stage.path(),
                Some("payload"),
                Some("GuangShanYun/1.0.0"),
                None,
                &[],
                None,
                None,
                token.child_token(),
                move |p| {
                    let _ = tx.send((p.completed_size, p.total_size));
                },
            )
            .await
            .map_err(DownloadError::from)
    };
    tokio::pin!(transfer);
    let mut total = None;
    let deadline = tokio::time::sleep(limit);
    tokio::pin!(deadline);
    let file = loop {
        tokio::select! {biased;
        _=token.cancelled()=>return Err(DownloadError::Cancelled),
        _=&mut deadline=>return Err(DownloadError::Timeout),
        Some((n,size))=rx.recv()=>{total=size;notify(Progress{downloaded:n,percent:size.filter(|s|*s>0).map(|s|((n as u128*100/s as u128).min(99)) as u8)});},
        r=&mut transfer=>break r?,
        }
    };
    while let Ok((_, size)) = rx.try_recv() {
        total = size;
    }
    let actual = file.metadata()?.len();
    for expected in [opt.expected, total].into_iter().flatten() {
        if actual != expected {
            return Err(DownloadError::Length { expected, actual });
        }
    }
    if token.is_cancelled() {
        return Err(DownloadError::Cancelled);
    }
    let staged = tempfile::TempPath::try_from_path(file)?;
    if opt.replace {
        staged.persist(path)
    } else {
        staged.persist_noclobber(path)
    }
    .map_err(|e| {
        if e.error.kind() == std::io::ErrorKind::AlreadyExists {
            DownloadError::Exists
        } else {
            e.error.into()
        }
    })?;
    notify(Progress {
        downloaded: actual,
        percent: total.filter(|s| *s > 0).map(|_| 100),
    });
    Ok(actual)
}
