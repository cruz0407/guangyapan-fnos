//! D53: optional multi-connection HTTP Range download using one shared
//! limiter, a deterministic `.part` with a durable `.segmeta` sidecar, and a
//! safe single-stream fallback whenever the server ignores or violates Range.

use super::*;
use serde_json::{Map, Value, json};
use std::{
    fs::OpenOptions,
    io::Write,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{sync::watch::Sender, task::JoinSet};
mod dispatch;
pub(super) mod ordered;
pub use dispatch::DispatchStats;
pub const AUTO_DISPATCH_MIN: u64 = dispatch::MIN_TOTAL;
mod storage;
use storage::{Commit, PersistGuard, Shared};

/// Hard ceiling for parallel Range connections (matches the setting clamp).
pub const MAX_CONNECTIONS: u64 = 16;
/// `download_connections = 0` (automatic) uses this many connections for a
/// large file.
pub const AUTO_CONNECTIONS: u64 = 4;
/// Smallest segment produced by the planner (1 MiB).
pub const MIN_SEGMENT: u64 = 1024 * 1024;
/// Files smaller than this always use the single-stream path.
pub const MIN_MULTI_TOTAL: u64 = 8 * 1024 * 1024;
/// Internal unlimited write window, independent of the throttled D50 setting.
const WRITE_WINDOW: usize = 1 << 20;

fn write_window(limit: Option<u64>, cap: u64, connections: usize) -> usize {
    match limit {
        Some(_) => segment_batch_budget(limit, cap, connections),
        None => WRITE_WINDOW.min((4 << 20) / connections.max(1)),
    }
}

// After the first unaligned prefix, avoid modifying the last filesystem
// block of one checkpoint again in the next. Never enlarge a rate grant.
fn aligned_take(offset: u64, quantum: usize, remaining: usize) -> usize {
    if quantum < 64 << 10 || remaining < quantum {
        return remaining.min(quantum);
    }
    quantum - ((offset as usize).wrapping_add(quantum) & 4095)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Segment {
    /// Inclusive first byte.
    pub start: u64,
    /// Inclusive last byte.
    pub end: u64,
    /// Bytes already written for this segment starting at `start`.
    pub written: u64,
}

/// Optional in-memory counters for the active diagnostics sampler. These
/// prefixes are never passed to recovery or used as evidence of durability.
#[derive(Clone, Default)]
pub struct SegmentObserver(
    Arc<Mutex<Vec<Segment>>>,
    Arc<Mutex<Option<DispatchStats>>>,
    Arc<std::sync::atomic::AtomicUsize>,
);

impl SegmentObserver {
    /// Maximum simultaneously validated responses during ordered read-ahead.
    pub fn ordered_peak(&self) -> usize {
        self.2.load(std::sync::atomic::Ordering::Relaxed)
    }
    pub fn dispatch_stats(&self) -> Option<DispatchStats> {
        *self.1.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn snapshot(&self) -> Vec<Segment> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

impl Segment {
    pub fn length(&self) -> u64 {
        self.end - self.start + 1
    }
}

/// Split `0..total` into non-overlapping contiguous inclusive ranges.
///
/// Returns `None` when the single-stream path must be used: `configured == 1`,
/// the file is smaller than [`MIN_MULTI_TOTAL`], or the file cannot provide at
/// least two [`MIN_SEGMENT`] pieces. `configured == 0` means automatic
/// ([`AUTO_CONNECTIONS`]); values above [`MAX_CONNECTIONS`] are clamped.
pub fn plan_segments(total: u64, configured: u64) -> Option<Vec<Segment>> {
    if total < MIN_MULTI_TOTAL {
        return None;
    }
    let requested = match configured {
        0 => AUTO_CONNECTIONS,
        1 => return None,
        n => n.min(MAX_CONNECTIONS),
    };
    if requested < 2 {
        return None;
    }
    let max_by_size = total / MIN_SEGMENT;
    let count = requested.min(max_by_size).min(MAX_CONNECTIONS) as usize;
    if count < 2 {
        return None;
    }
    let base = total / count as u64;
    let remainder = total % count as u64;
    let mut segments = Vec::with_capacity(count);
    let mut start = 0u64;
    for index in 0..count {
        let length = base + u64::from((index as u64) < remainder);
        let end = start + length - 1;
        segments.push(Segment {
            start,
            end,
            written: 0,
        });
        start = end + 1;
    }
    if start != total {
        return None;
    }
    Some(segments)
}

/// Effective parallel connection count for a known file size.
pub fn effective_connections(total: u64, configured: u64) -> usize {
    plan_segments(total, configured).map_or(1, |segments| segments.len())
}

/// Starting active connection width for one attempt (diagnostics and routing
/// summary). Mirrors the plan chosen by `fetch_to_part`/`fetch_segmented`:
/// automatic mode on one rotational disk plans one sequential lane except for
/// the slow-origin cautious hint (2), which starts at two and may still grow
/// through the dispatcher's measured-gain probes.
pub fn planned_connections(
    total: u64,
    configured: u64,
    auto_hint: Option<u64>,
    storage: StorageKind,
) -> usize {
    let hdd_single = configured == 0 && storage == StorageKind::Rotational && auto_hint != Some(2);
    if hdd_single {
        1
    } else if configured == 0 && total >= MIN_MULTI_TOTAL {
        match auto_hint {
            Some(2) => 2,
            Some(AUTO_CONNECTIONS) => AUTO_CONNECTIONS as usize,
            _ => AUTO_CONNECTIONS as usize,
        }
    } else {
        effective_connections(total, configured)
    }
}

/// Public state of the `.segmeta` sidecar relative to the current `.part`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SegmentState {
    /// No sidecar exists (plain single-stream part or absent part).
    Absent,
    /// Sidecar is valid for this part and at least one segment is unfinished.
    Incomplete,
    /// Sidecar is valid for this part and every segment is finished.
    Complete,
    /// Sidecar exists but is corrupt or does not match this part.
    Invalid,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PartIdentity {
    len: u64,
    #[cfg(unix)]
    unix: (u64, u64),
    #[cfg(windows)]
    windows: [u64; 3],
}

impl PartIdentity {
    fn to_json(&self) -> Value {
        let mut map = Map::new();
        map.insert("len".into(), json!(self.len));
        #[cfg(unix)]
        map.insert("unix".into(), json!([self.unix.0, self.unix.1]));
        #[cfg(windows)]
        map.insert("windows".into(), json!(self.windows));
        Value::Object(map)
    }

    fn from_json(value: &Value) -> Option<Self> {
        let object = value.as_object()?;
        let len = object.get("len")?.as_u64()?;
        #[cfg(unix)]
        {
            let pair = object.get("unix")?.as_array()?;
            if pair.len() != 2 {
                return None;
            }
            Some(Self {
                len,
                unix: (pair.first()?.as_u64()?, pair.get(1)?.as_u64()?),
            })
        }
        #[cfg(windows)]
        {
            let items = object.get("windows")?.as_array()?;
            if items.len() != 3 {
                return None;
            }
            let mut out = [0u64; 3];
            for (slot, item) in out.iter_mut().zip(items) {
                *slot = item.as_u64()?;
            }
            Some(Self { len, windows: out })
        }
    }
}

#[cfg(windows)]
fn windows_file_id(path: &Path) -> Option<[u64; 3]> {
    use std::os::windows::io::AsRawHandle;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetFileInformationByHandleEx(
            handle: *mut std::ffi::c_void,
            class: i32,
            info: *mut std::ffi::c_void,
            size: u32,
        ) -> i32;
    }
    let file = std::fs::File::open(path).ok()?;
    let mut info = [0u64; 3];
    // SAFETY: FileIdInfo (18) writes a FILE_ID_INFO (24 bytes) into the aligned buffer.
    let ok = unsafe {
        GetFileInformationByHandleEx(file.as_raw_handle(), 18, info.as_mut_ptr().cast(), 24)
    };
    (ok != 0).then_some(info)
}

fn part_identity(path: &Path) -> Option<PartIdentity> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.file_type().is_file() {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Some(PartIdentity {
            len: meta.len(),
            unix: (meta.dev(), meta.ino()),
        })
    }
    #[cfg(windows)]
    {
        Some(PartIdentity {
            len: meta.len(),
            windows: windows_file_id(path)?,
        })
    }
}

#[derive(Clone, Debug)]
pub struct SegmentMeta {
    pub total: u64,
    pub part: PartIdentity,
    pub segments: Vec<Segment>,
    // v1 only synced metadata. Never promote inherited prefixes to v2.
    legacy: bool,
}

impl SegmentMeta {
    fn to_json(&self) -> Value {
        json!({
            "version": if self.legacy { 1 } else { 2 },
            "total": self.total,
            "part": self.part.to_json(),
            "segments": self.segments.iter().map(|segment| json!({
                "start": segment.start,
                "end": segment.end,
                "written": segment.written,
            })).collect::<Vec<_>>(),
        })
    }

    fn from_json(value: &Value) -> Option<Self> {
        let object = value.as_object()?;
        let legacy = match object.get("version")?.as_u64()? {
            1 => true,
            2 => false,
            _ => return None,
        };
        let total = object.get("total")?.as_u64()?;
        if total == 0 {
            return None;
        }
        let part = PartIdentity::from_json(object.get("part")?)?;
        if part.len != total {
            return None;
        }
        let items = object.get("segments")?.as_array()?;
        if items.is_empty() || items.len() > MAX_CONNECTIONS as usize {
            return None;
        }
        let mut segments = Vec::with_capacity(items.len());
        let mut expected_start = 0u64;
        for item in items {
            let item = item.as_object()?;
            let start = item.get("start")?.as_u64()?;
            let end = item.get("end")?.as_u64()?;
            let written = item.get("written")?.as_u64()?;
            if start != expected_start || end < start || end >= total {
                return None;
            }
            if written > end - start + 1 {
                return None;
            }
            segments.push(Segment {
                start,
                end,
                written,
            });
            expected_start = end + 1;
        }
        if expected_start != total {
            return None;
        }
        Some(Self {
            total,
            part,
            segments,
            legacy,
        })
    }

    pub(super) fn is_complete(&self) -> bool {
        self.segments
            .iter()
            .all(|segment| segment.written == segment.length())
    }
}

#[derive(Debug)]
pub enum MetaLoad {
    Absent,
    Valid(SegmentMeta),
    Invalid,
}

pub fn meta_path(part: &Path) -> PathBuf {
    let mut name = part.as_os_str().to_owned();
    name.push(".segmeta");
    PathBuf::from(name)
}

/// Read and validate the sidecar against the current part identity.
pub fn load_meta(part: &Path) -> MetaLoad {
    load_for_resume(part, false)
}

pub(super) fn load_for_resume(part: &Path, will_verify: bool) -> MetaLoad {
    let path = meta_path(part);
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return MetaLoad::Absent,
        Err(_) => return MetaLoad::Invalid,
    };
    let Some(identity) = part_identity(part) else {
        return MetaLoad::Invalid;
    };
    let Ok(value) = serde_json::from_slice::<Value>(&bytes) else {
        return MetaLoad::Invalid;
    };
    match SegmentMeta::from_json(&value) {
        Some(mut meta) if meta.part == identity => {
            if meta.legacy && !will_verify {
                // Retain the old plan, but without a mandatory whole-file hash
                // no v1 prefix is proof against holes left by power loss.
                for segment in &mut meta.segments {
                    segment.written = 0;
                }
                meta.legacy = false;
            }
            MetaLoad::Valid(meta)
        }
        _ => MetaLoad::Invalid,
    }
}

pub fn segment_state(part: &Path) -> SegmentState {
    resume_state(part, false).0
}

/// Use inherited v1 offsets only with a mandatory digest check at publication.
pub fn resume_state(part: &Path, will_verify: bool) -> (SegmentState, Option<u64>) {
    match load_for_resume(part, will_verify) {
        MetaLoad::Absent => (SegmentState::Absent, None),
        MetaLoad::Invalid => (SegmentState::Invalid, None),
        MetaLoad::Valid(meta) => {
            let done = meta.segments.iter().map(|s| s.written).sum();
            let state = if meta.is_complete() {
                SegmentState::Complete
            } else {
                SegmentState::Incomplete
            };
            (state, Some(done))
        }
    }
}

/// Bytes already written across all segments of a valid sidecar.
pub fn segment_progress(part: &Path) -> Option<u64> {
    resume_state(part, false).1
}

/// Remove the sidecar (best effort); used wherever the host discards or
/// publishes the deterministic `.part`.
pub fn remove_segment_metadata(part: &Path) {
    let _ = std::fs::remove_file(meta_path(part));
}

/// A synced temporary file has no authority. Only publish() can advance
/// resume coverage; error paths discard the temporary file.
struct PendingMeta {
    tmp: PathBuf,
    path: PathBuf,
    published: bool,
    identity: PartIdentity,
}

impl Drop for PendingMeta {
    fn drop(&mut self) {
        if !self.published {
            let _ = std::fs::remove_file(&self.tmp);
        }
    }
}

impl PendingMeta {
    fn prepare(part: &Path, meta: &SegmentMeta, staged: impl FnOnce()) -> std::io::Result<Self> {
        let path = meta_path(part);
        let mut tmp_name = path.as_os_str().to_owned();
        tmp_name.push(".tmp");
        let tmp = PathBuf::from(tmp_name);
        let data = serde_json::to_vec(&meta.to_json())
            .map_err(|error| std::io::Error::other(error.to_string()))?;
        let write_result = (|| {
            let mut options = OpenOptions::new();
            // Stale staging files can survive a crash. Never truncate a link.
            match std::fs::remove_file(&tmp) {
                Ok(()) => (),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                Err(e) => return Err(e),
            }
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let mut file = options.open(&tmp)?;
            file.write_all(&data)?;
            staged();
            #[cfg(test)]
            super::d76_tests::probe_save(part, data.len());
            file.sync_all()
        })();
        if let Err(error) = write_result {
            let _ = std::fs::remove_file(&tmp);
            return Err(error);
        }
        let identity = part_identity(&tmp)
            .ok_or_else(|| std::io::Error::other("temporary checkpoint missing"))?;
        Ok(Self {
            tmp,
            path,
            identity,
            published: false,
        })
    }

    fn validate(&self, meta: &SegmentMeta) -> std::io::Result<()> {
        use std::io::Read;
        let expected = serde_json::to_vec(&meta.to_json()).map_err(std::io::Error::other)?;
        let info = std::fs::symlink_metadata(&self.tmp)?;
        if !info.is_file()
            || info.len() != expected.len() as u64
            || part_identity(&self.tmp).as_ref() != Some(&self.identity)
        {
            return Err(std::io::Error::other("checkpoint template replaced"));
        }
        let mut actual = vec![0; expected.len()];
        std::fs::File::open(&self.tmp)?.read_exact(&mut actual)?;
        if actual != expected {
            return Err(std::io::Error::other("checkpoint template mismatch"));
        }
        Ok(())
    }

    fn publish(mut self) -> std::io::Result<()> {
        std::fs::rename(&self.tmp, &self.path)?;
        self.published = true;
        #[cfg(unix)]
        {
            let parent = self
                .path
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new("."));
            std::fs::File::open(parent)?.sync_all()?;
        }
        Ok(())
    }
}

#[cfg(test)]
fn save_meta(part: &Path, meta: &SegmentMeta, staged: impl FnOnce()) -> std::io::Result<()> {
    PendingMeta::prepare(part, meta, staged)?.publish()
}

fn validate_segment_url(url: &str) -> Result<(), DownloadError> {
    let parsed = reqwest::Url::parse(url).map_err(|_| DownloadError::Transfer)?;
    if !matches!(parsed.scheme(), "http" | "https")
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return Err(DownloadError::Transfer);
    }
    Ok(())
}

/// Per-connection throttled batch budget: `min(cap / N, rate / (4 N))`.
/// `None` returns the legacy no-throttle sentinel; `write_window` chooses
/// the independent unlimited disk window. Each lane retains at most one
/// extra HTTP chunk by reference, not a second copy in its write buffer.
pub fn segment_batch_budget(limit: Option<u64>, cap_bytes: u64, connections: usize) -> usize {
    let connections = connections.max(1) as u64;
    let cap = cap_bytes.clamp(MIN_BUFFER_CAP, MAX_BUFFER_CAP);
    let per_connection_cap = (cap / connections).max(1);
    match limit {
        Some(rate) => ((rate / 4 / connections).max(1)).min(per_connection_cap) as usize,
        None => 1,
    }
}

enum WorkerFailure {
    /// Range unsupported or non-compliant: abort every segment and restart as
    /// a single stream from byte zero.
    Fallback,
    Error(DownloadError),
}

impl WorkerFailure {
    fn fallback() -> Self {
        Self::Fallback
    }

    fn error(error: DownloadError) -> Self {
        Self::Error(error)
    }
}

impl From<DownloadError> for WorkerFailure {
    fn from(error: DownloadError) -> Self {
        Self::Error(error)
    }
}

// An origin may replace a resource between two successful 206 responses.
// Never splice conflicting strong validators within an attempt. Keep no
// URL, header bytes or token in diagnostics or in the persisted v2 map.
#[derive(Default)]
struct Representation(std::sync::OnceLock<Option<reqwest::header::HeaderValue>>);

impl Representation {
    fn accepts(&self, headers: &reqwest::header::HeaderMap) -> bool {
        let mut tags = headers.get_all(reqwest::header::ETAG).iter();
        let tag = tags.next();
        if tags.next().is_some() || !identity_encoding(headers) {
            return false;
        }
        let strong = tag.filter(|v| {
            let b = v.as_bytes();
            b.len() >= 2
                && b[0] == b'"'
                && b[b.len() - 1] == b'"'
                && b[1..b.len() - 1]
                    .iter()
                    .all(|b| matches!(b,0x21|0x23..=0x7e|0x80..=0xff))
        });
        self.0.get_or_init(|| strong.cloned()).as_ref() == strong
    }
}

fn validate_response(
    response: &reqwest::Response,
    representation: &Representation,
    start: u64,
    end: u64,
    total: u64,
) -> Result<(), WorkerFailure> {
    match response.status().as_u16() {
        200 => return Err(WorkerFailure::fallback()),
        206 => (),
        other => return Err(DownloadError::Status(other).into()),
    }
    let mut headers = response.headers().get_all("content-range").iter();
    let range = headers
        .next()
        .and_then(|v| v.to_str().ok())
        .and_then(parse_content_range);
    if range != Some((start, end, total))
        || headers.next().is_some()
        || response.content_length() != Some(end - start + 1)
        || !representation.accepts(response.headers())
    {
        return Err(WorkerFailure::fallback());
    }
    Ok(())
}

struct SegmentJob {
    representation: Arc<Representation>,
    automatic: bool,
    dispatch: Option<Arc<dispatch::Dispatch>>,
    url: String,
    total: u64,
    index: usize,
    start: u64,
    end: u64,
    written: u64,
    connections: usize,
    opt: PartOptions,
    limiter: Arc<RateLimiter>,
    client: reqwest::Client,
    shared: Arc<Shared>,
    semaphore: Arc<tokio::sync::Semaphore>,
    token: CancellationToken,
    tx: Sender<(u64, Option<u64>)>,
}

async fn run_segment(job: SegmentJob) -> Result<(), WorkerFailure> {
    let SegmentJob {
        representation,
        automatic,
        dispatch,
        url,
        total,
        index,
        start,
        end,
        written,
        connections,
        opt,
        limiter,
        client,
        shared,
        semaphore,
        token,
        tx,
    } = job;
    let _permit = tokio::select! {
        biased;
        _ = token.cancelled() => return Err(WorkerFailure::error(DownloadError::Cancelled)),
        permit = semaphore.acquire_owned() => match permit {
            Ok(permit) => permit,
            Err(_) => return Err(WorkerFailure::error(DownloadError::Cancelled)),
        },
    };

    let mut claim = match &dispatch {
        Some(d) => match d.claim(&token).await? {
            Some(claim) => Some(claim),
            None => return Ok(()), // a prior GET grouped the remaining descriptors
        },
        None => None,
    };
    let (mut index, start, mut piece_end, mut written) = match &claim {
        Some(c) => (c.index, c.segment.start, c.segment.end, c.segment.written),
        None => (index, start, end, written),
    };
    let end = claim
        .as_ref()
        .and_then(|c| c.adjacent.back())
        .map_or(piece_end, |s| s.end);
    let segment_len = end - start + 1;
    let lane_width = dispatch
        .as_ref()
        .map_or(AUTO_CONNECTIONS as usize, |d| d.lane_width());
    let mut connections = if claim.is_some() {
        lane_width
    } else {
        connections
    };
    let mut refresh = tokio::time::interval(Duration::from_millis(250));
    refresh.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    refresh.tick().await;

    // Admit a small first wave per file before wide manual plans fill the
    // global HTTP queue. A lone 1–4 lane plan has no startup delay.
    if connections > 4 && index >= 2 {
        tokio::select! {
            _ = token.cancelled() => return Err(DownloadError::Cancelled.into()),
            _ = tokio::time::sleep(Duration::from_millis((index / 2 * 3) as u64)) => (),
        }
    }
    let request_start = start + written;
    let request = client
        .get(&url)
        .header("User-Agent", "GuangShanYun/1.0.0")
        .header("Accept-Encoding", "identity")
        .header("Range", format!("bytes={request_start}-{end}"));
    let (mut response, http_lease) = if automatic {
        let refused = || {
            if let Some(d) = &dispatch {
                d.refused();
            }
        };
        pressure::send_controlled(&url, request, &RANGE_HTTP, &token, Some(&refused)).await?
    } else {
        pressure::send(&url, request, &RANGE_HTTP, &token).await?
    };
    validate_response(&response, &representation, request_start, end, total)?;

    if let Some(c) = &mut claim {
        c.ready(http_lease.setup);
    }
    // Adaptive lanes may briefly drain at six after a hot rate change.
    // Bound each of those reusable buffers independently, even with an
    // 8 MiB user cap. No additional staging queue per descriptor.
    let window_ceiling = if claim.is_some() {
        WRITE_WINDOW
    } else {
        usize::MAX
    };
    let mut pending: Vec<u8> = Vec::new();
    let mut carry = None;
    let mut read_error = false;
    let mut eof = false;
    loop {
        let cap = current_buffer_cap(opt.buffer_cap_provider.as_ref());
        let target = |limit| write_window(limit, cap, connections).min(window_ceiling);
        let mut budget = target(limiter.limit());
        if pending.capacity() < budget {
            pending.reserve_exact(budget - pending.len());
        }
        let mut flush_tail = false;
        let deadline = tokio::time::Instant::now() + Duration::from_millis(100);
        while !eof && pending.len() < budget {
            let read = network(&token, response.chunk());
            let result = if let Some(rest) = carry.take() {
                Ok(Some(rest))
            } else if pending.is_empty() || limiter.limit().is_some() {
                read.await
            } else {
                match tokio::time::timeout_at(deadline, read).await {
                    Ok(result) => result,
                    Err(_) => {
                        flush_tail = true;
                        break;
                    }
                }
            };
            match result {
                Ok(Some(chunk)) => {
                    if token.is_cancelled() {
                        return Err(WorkerFailure::error(DownloadError::Cancelled));
                    }
                    if chunk.len() as u64 > segment_len - written - pending.len() as u64 {
                        // More bytes than Content-Range/Content-Length allowed.
                        return Err(WorkerFailure::fallback());
                    }
                    // Retain a slice of the original HTTP chunk instead of
                    // doubling a Vec to accommodate a small overshoot.
                    let n = (budget - pending.len()).min(chunk.len());
                    pending.extend_from_slice(&chunk[..n]);
                    if n < chunk.len() {
                        carry = Some(chunk.slice(n..));
                    }
                    if let Some(provider) = &opt.limit_provider {
                        limiter.refresh_limit(provider.as_ref());
                        budget = budget.min(target(limiter.limit()));
                    }
                }
                Ok(None) => {
                    eof = true;
                    break;
                }
                Err(e @ (DownloadError::Cancelled | DownloadError::IdleTimeout)) => {
                    return Err(WorkerFailure::error(e));
                }
                Err(_) => {
                    read_error = true;
                    break;
                }
            }
        }
        if pending.is_empty() {
            if read_error {
                return Err(WorkerFailure::error(DownloadError::Transfer));
            }
            if eof {
                break;
            }
            continue;
        }
        if token.is_cancelled() {
            return Err(WorkerFailure::error(DownloadError::Cancelled));
        }
        // D58: slice oversized coalesced chunks by the per-connection budget so
        // one connection cannot hold a slow limiter for a whole huge chunk.
        let mut consumed = 0usize;
        while consumed < pending.len() {
            if token.is_cancelled() {
                return Err(WorkerFailure::error(DownloadError::Cancelled));
            }
            if let Some(provider) = &opt.limit_provider {
                limiter.refresh_limit(provider.as_ref());
            }
            let quantum = write_window(
                limiter.limit(),
                current_buffer_cap(opt.buffer_cap_provider.as_ref()),
                connections,
            )
            .min(window_ceiling);
            let remaining = pending.len() - consumed;
            // Keep HTTP chunk overshoot for the next batch rather than issuing
            // a second tiny seek. Always drain the last/truncated/timed batch.
            if consumed != 0
                && remaining < quantum
                && !eof
                && !read_error
                && !flush_tail
                && written + (remaining as u64) < segment_len
            {
                break;
            }
            let take = if written + remaining as u64 == segment_len && remaining <= quantum {
                remaining
            } else {
                aligned_take(start + written, quantum, remaining)
            };
            // A grouped GET still commits each original segment separately.
            if start + written > piece_end {
                let next = claim
                    .as_mut()
                    .and_then(|c| c.adjacent.pop_front())
                    .ok_or(DownloadError::Range)?;
                if next.start != start + written || next.written != 0 {
                    return Err(DownloadError::Range.into());
                }
                index += 1;
                piece_end = next.end;
            }
            let take =
                take.min((piece_end - (start + written) + 1).min(usize::MAX as u64) as usize);
            let take = acquire_with_limit(
                &limiter,
                take,
                connections,
                &token,
                &mut refresh,
                opt.limit_provider.as_ref(),
            )
            .await
            .map_err(WorkerFailure::from)?;
            let (done, service);
            (pending, done, service) = shared
                .write(index, pending, consumed..consumed + take, &token)
                .await?;
            if let Some(c) = &mut claim {
                let limit = limiter.limit();
                let width = c.record(take, service, limit);
                connections = if limit.is_some() { width } else { lane_width };
            }
            written += take as u64;
            if let Some(observer) = &opt.segment_observer {
                let mut counters = observer.0.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(segment) = counters.get_mut(index) {
                    segment.written = start + written - segment.start;
                }
            }
            consumed += take;
            let _ = tx.send((done, Some(total)));
        }
        pending.drain(..consumed);
        if read_error {
            return Err(WorkerFailure::error(DownloadError::Transfer));
        }
        if written >= segment_len {
            break;
        }
    }
    if written < segment_len {
        return Err(WorkerFailure::error(DownloadError::Transfer));
    }
    if let Some(c) = claim {
        c.finished();
    }
    Ok(())
}

struct Coordinator {
    url: String,
    part: PathBuf,
    segments: Vec<Segment>,
    resumed: bool,
    workers: usize,
    automatic: bool,
    dispatch: Option<Arc<dispatch::Dispatch>>,
    opt: PartOptions,
    limiter: Arc<RateLimiter>,
    client: reqwest::Client,
    shared: Arc<Shared>,
    token: CancellationToken,
    tx: Sender<(u64, Option<u64>)>,
}

impl Coordinator {
    async fn run(self) -> Result<u64, DownloadError> {
        let Coordinator {
            url,
            part,
            segments,
            resumed,
            workers,
            automatic,
            dispatch,
            opt,
            limiter,
            client,
            shared,
            token,
            tx,
        } = self;
        let total = opt.expected.ok_or(DownloadError::Range)?;
        let mut persist_guard = PersistGuard(Some(shared.clone()));
        // Fresh workers wait until the initial zero-coverage snapshot and
        // part length barrier. The metadata sync then overlaps the first GETs.
        let semaphore = Arc::new(tokio::sync::Semaphore::new(if resumed {
            workers
        } else {
            0
        }));
        let mut tasks = JoinSet::new();
        let representation = Arc::new(Representation::default());
        let workers_token = token.child_token();
        if let Some(observer) = &opt.segment_observer {
            observer
                .0
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone_from(&segments);
        }
        for (index, segment) in segments.iter().enumerate() {
            if segment.written >= segment.length() {
                continue;
            }
            let job = SegmentJob {
                representation: representation.clone(),
                automatic,
                dispatch: dispatch.clone(),
                url: url.clone(),
                total,
                index,
                start: segment.start,
                end: segment.end,
                written: segment.written,
                connections: workers.max(1),
                opt: opt.clone(),
                limiter: limiter.clone(),
                client: client.clone(),
                shared: shared.clone(),
                semaphore: semaphore.clone(),
                token: workers_token.clone(),
                tx: tx.clone(),
            };
            if opt.ordered_reads {
                tasks.spawn(ordered::run(job, segments.clone()));
                break;
            }
            tasks.spawn(async move { run_segment(job).await });
        }

        if !resumed && let Err(error) = shared.initialize(semaphore, workers).await {
            workers_token.cancel();
            while tasks.join_next().await.is_some() {}
            // All writes have exited, including any submitted while the first
            // sidecar was in flight. The failed checkpoint must not be retried.
            persist_guard.0 = None;
            let owned = shared.owns_path();
            drop(shared);
            if owned {
                let _ = std::fs::remove_file(&part);
                remove_segment_metadata(&part);
            }
            return Err(DownloadError::Io(error));
        }
        let mut failure: Option<WorkerFailure> = None;
        // Only this owner schedules saves. Workers continue receiving and
        // writing during sync, with no pending queue of checkpoint jobs.
        let timer = tokio::time::sleep(storage::INTERVAL);
        tokio::pin!(timer);
        while !tasks.is_empty() {
            let joined = tokio::select! {
                biased;
                joined = tasks.join_next() => joined,
                mode = async {
                    tokio::select! {
                        _ = &mut timer => Commit::Periodic,
                        _ = shared.due.notified() => Commit::Bytes,
                        _ = shared.tail.notified() => Commit::Prepare,
                    }
                }, if failure.is_none() => {
                    // Only pre-stage a final map when the shaped tail can
                    // plausibly overlap its sync. Keep the normal timer live.
                    if mode == Commit::Prepare && limiter.limit().is_none_or(|rate| rate < 8 << 20) {
                        continue;
                    }
                    if let Err(error) = shared.persist(mode).await {
                        failure = Some(WorkerFailure::error(DownloadError::Io(error)));
                        workers_token.cancel();
                    }
                    if mode != Commit::Prepare {
                        timer.as_mut().reset(tokio::time::Instant::now() + storage::INTERVAL);
                    }
                    continue;
                }
            };
            let Some(joined) = joined else { break };
            match joined {
                Ok(Ok(())) => {}
                Ok(Err(error)) => {
                    if failure.is_none() {
                        failure = Some(error);
                    }
                    workers_token.cancel();
                }
                Err(error) => {
                    if !error.is_cancelled() && failure.is_none() {
                        failure = Some(WorkerFailure::error(DownloadError::Transfer));
                    }
                    workers_token.cancel();
                }
            }
        }

        let mode = if matches!(failure, Some(WorkerFailure::Fallback)) {
            Commit::Discard
        } else {
            Commit::Finish
        };
        let result = shared.persist(mode).await;
        persist_guard.0 = None;
        drop(shared);
        if let Some(WorkerFailure::Error(DownloadError::Io(error))) = failure {
            return Err(DownloadError::Io(error));
        }
        let downloaded = result?;
        match failure {
            None => {
                if downloaded != total {
                    return Err(DownloadError::Length {
                        expected: total,
                        actual: downloaded,
                    });
                }
                let _ = tx.send((total, Some(total)));
                Ok(total)
            }
            Some(WorkerFailure::Fallback) => {
                // Every worker, including its last blocking write, has exited.
                if let Some(observer) = &opt.segment_observer {
                    observer.0.lock().unwrap_or_else(|e| e.into_inner()).clear();
                    *observer.1.lock().unwrap_or_else(|e| e.into_inner()) = None;
                    observer.2.store(0, std::sync::atomic::Ordering::Relaxed);
                }
                discard_part(&part)?;
                remove_segment_metadata(&part);
                fetch_body(&url, &part, 0, opt, token, tx, false).await
            }
            Some(WorkerFailure::Error(error)) => Err(error),
        }
    }
}

/// Run the multi-connection path for a fresh or resumed segment plan. The
/// caller has already validated any `.segmeta` and selected a plan.
pub struct SegmentedRequest {
    pub url: String,
    pub part: PathBuf,
    pub resume: Option<SegmentMeta>,
    pub configured: u64,
    /// Automatic mode on one rotational disk: one sequential lane, no probing.
    pub sequential: bool,
    pub opt: PartOptions,
    pub token: CancellationToken,
    pub limit: Duration,
}

pub async fn fetch_segmented<F: FnMut(Progress)>(
    request: SegmentedRequest,
    notify: &mut F,
) -> Result<u64, DownloadError> {
    // Direct callers have no storage classification or window admission.
    fetch_admitted(request, notify, None).await
}

pub(super) async fn fetch_admitted<F: FnMut(Progress)>(
    mut request: SegmentedRequest,
    notify: &mut F,
    window: Option<tokio::sync::SemaphorePermit<'static>>,
) -> Result<u64, DownloadError> {
    request.opt.ordered_reads = window.is_some();
    let SegmentedRequest {
        url,
        part,
        resume,
        configured,
        sequential,
        opt,
        token,
        limit,
    } = request;
    let url = url.as_str();
    let part = part.as_path();
    validate_segment_url(url)?;
    let total = opt.expected.ok_or(DownloadError::Range)?;
    let expected_total = Some(total);
    let resumed = resume.is_some();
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
    // D58: our fair limiter owns throttling for every connection; the pool's
    // private one-second burst budget must not stack on top of it.
    let pool = ConnectionPool::with_limits(&config.http, None, None)?;
    let client = pool.client().clone();

    if token.is_cancelled() {
        return Err(DownloadError::Cancelled);
    }
    let (meta, file) = match resume {
        Some(meta) => {
            if meta.total != total || part_identity(part).as_ref() != Some(&meta.part) {
                return Err(DownloadError::PartConflict);
            }
            let std_file = OpenOptions::new()
                .write(true)
                .open(part)
                .map_err(|_| DownloadError::PartConflict)?;
            if part_identity(part).as_ref() != Some(&meta.part) {
                return Err(DownloadError::PartConflict);
            }
            (meta, std_file)
        }
        None => {
            let plan = match (configured, opt.auto_hint) {
                (0, Some(2)) if total < dispatch::MIN_TOTAL => 2,
                (0, Some(AUTO_CONNECTIONS)) => AUTO_CONNECTIONS,
                _ => configured,
            };
            let segments = dispatch::layout(total, plan).ok_or(DownloadError::Range)?;
            let mut options = OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let std_file = options.open(part).map_err(|error| {
                if error.kind() == std::io::ErrorKind::AlreadyExists {
                    DownloadError::PartConflict
                } else {
                    DownloadError::Io(error)
                }
            })?;
            if token.is_cancelled() {
                drop(std_file);
                let _ = std::fs::remove_file(part);
                return Err(DownloadError::Cancelled);
            }
            #[cfg(windows)]
            storage::set_sparse(&std_file, true); // Unsupported volumes retain normal allocation.
            if let Err(error) = std_file.set_len(total) {
                drop(std_file);
                let _ = std::fs::remove_file(part);
                return Err(DownloadError::Io(error));
            }
            let Some(identity) = part_identity(part) else {
                drop(std_file);
                let _ = std::fs::remove_file(part);
                return Err(DownloadError::PartConflict);
            };
            let meta = SegmentMeta {
                total,
                part: identity,
                segments,
                legacy: false,
            };
            (meta, std_file)
        }
    };
    if let Some(created) = &opt.part_created {
        created();
    }

    // A sequential plan always uses the ordered dispatcher (even for small or
    // at most four-piece plans), so resume walks remaining ranges in file
    // offset order instead of descending gap size.
    let dispatch = (!opt.ordered_reads
        && (sequential
            || (configured == 0
                && total >= dispatch::MIN_TOTAL
                && meta.segments.len() > AUTO_CONNECTIONS as usize)))
        .then(|| {
            dispatch::Dispatch::new(
                &meta.segments,
                limiter.limit(),
                !resumed && opt.auto_hint == Some(2),
                sequential,
                opt.segment_observer.clone(),
            )
        });
    let workers = if sequential {
        1
    } else if dispatch.is_some() {
        dispatch::CEILING
    } else if resumed {
        let allowed = if configured == 1 {
            1
        } else {
            effective_connections(total, configured).max(1)
        };
        allowed.min(meta.segments.len()).max(1)
    } else {
        meta.segments.len()
    };
    let initially_done: u64 = meta.segments.iter().map(|segment| segment.written).sum();
    let shared = Arc::new(Shared::new(part.to_path_buf(), file, &meta, resumed));
    let (tx, mut rx) = tokio::sync::watch::channel((initially_done, expected_total));
    let attempt = token.child_token();
    let transfer = Coordinator {
        url: url.to_owned(),
        part: part.to_path_buf(),
        segments: meta.segments.clone(),
        resumed,
        workers,
        automatic: configured == 0,
        dispatch,
        opt,
        limiter,
        client,
        shared,
        token: attempt.clone(),
        tx,
    }
    .run();
    tokio::pin!(transfer);
    let deadline = tokio::time::sleep(limit);
    tokio::pin!(deadline);
    let mut last_reported = 0u64;
    let result = loop {
        tokio::select! {biased;
        _=token.cancelled()=>break transfer.await,
        _=&mut deadline=>{
            attempt.cancel();
            break budget_result(transfer.await);
        },
        Ok(())=rx.changed()=>{
            let (n,size) = *rx.borrow_and_update();
            let shown = n.max(last_reported);
            last_reported = shown;
            notify(Progress{
                downloaded: shown,
                percent: size.filter(|s|*s>0).map(|s|((shown as u128*100/s as u128).min(99)) as u8),
            });
        }
        r=&mut transfer=>break r,
        }
    };
    match result {
        Ok(n) => {
            notify(Progress {
                downloaded: n,
                percent: expected_total.filter(|s| *s > 0).map(|_| 100),
            });
            Ok(n)
        }
        Err(error) => Err(error),
    }
}
