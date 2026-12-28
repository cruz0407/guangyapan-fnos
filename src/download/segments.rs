//! D53: optional multi-connection HTTP Range download using one shared
//! limiter, a deterministic `.part` with a durable `.segmeta` sidecar, and a
//! safe single-stream fallback whenever the server ignores or violates Range.

use super::*;
use serde_json::{Map, Value, json};
use std::{
    fs::OpenOptions,
    io::Write,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncSeekExt, AsyncWriteExt},
    sync::watch::Sender,
    task::JoinSet,
};

/// Hard ceiling for parallel Range connections (matches the setting clamp).
pub const MAX_CONNECTIONS: u64 = 16;
/// `download_connections = 0` (automatic) uses this many connections for a
/// large file.
pub const AUTO_CONNECTIONS: u64 = 4;
/// Smallest segment produced by the planner (1 MiB).
pub const MIN_SEGMENT: u64 = 1024 * 1024;
/// Files smaller than this always use the single-stream path.
pub const MIN_MULTI_TOTAL: u64 = 8 * 1024 * 1024;
/// How often already-written segment offsets are persisted while running.
const PERSIST_INTERVAL: Duration = Duration::from_millis(250);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Segment {
    /// Inclusive first byte.
    pub start: u64,
    /// Inclusive last byte.
    pub end: u64,
    /// Bytes already written for this segment starting at `start`.
    pub written: u64,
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
}

impl SegmentMeta {
    fn to_json(&self) -> Value {
        json!({
            "version": 1,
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
        if object.get("version")?.as_u64()? != 1 {
            return None;
        }
        let total = object.get("total")?.as_u64()?;
        if total == 0 {
            return None;
        }
        let part = PartIdentity::from_json(object.get("part")?)?;
        if part.len != total {
            return None;
        }
        let items = object.get("segments")?.as_array()?;
        if items.is_empty() {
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
        })
    }

    fn is_complete(&self) -> bool {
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
        Some(meta) if meta.part == identity => MetaLoad::Valid(meta),
        _ => MetaLoad::Invalid,
    }
}

pub fn segment_state(part: &Path) -> SegmentState {
    match load_meta(part) {
        MetaLoad::Absent => SegmentState::Absent,
        MetaLoad::Invalid => SegmentState::Invalid,
        MetaLoad::Valid(meta) if meta.is_complete() => SegmentState::Complete,
        MetaLoad::Valid(_) => SegmentState::Incomplete,
    }
}

/// Bytes already written across all segments of a valid sidecar.
pub fn segment_progress(part: &Path) -> Option<u64> {
    match load_meta(part) {
        MetaLoad::Valid(meta) => Some(meta.segments.iter().map(|segment| segment.written).sum()),
        _ => None,
    }
}

/// Remove the sidecar (best effort); used wherever the host discards or
/// publishes the deterministic `.part`.
pub fn remove_segment_metadata(part: &Path) {
    let _ = std::fs::remove_file(meta_path(part));
}

fn save_meta(part: &Path, meta: &SegmentMeta) -> std::io::Result<()> {
    let path = meta_path(part);
    let mut tmp_name = path.as_os_str().to_owned();
    tmp_name.push(".tmp");
    let tmp = PathBuf::from(tmp_name);
    let data = serde_json::to_vec(&meta.to_json())
        .map_err(|error| std::io::Error::other(error.to_string()))?;
    let write_result = (|| {
        let mut options = OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&tmp)?;
        file.write_all(&data)?;
        file.sync_all()
    })();
    if let Err(error) = write_result {
        let _ = std::fs::remove_file(&tmp);
        return Err(error);
    }
    if let Err(error) = std::fs::rename(&tmp, &path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(error);
    }
    Ok(())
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
/// Each connection can overshoot its target by one whole HTTP chunk. This
/// limits logical batching, not allocation capacity or network buffers.
pub fn segment_batch_budget(limit: Option<u64>, cap_bytes: u64, connections: usize) -> usize {
    let connections = connections.max(1) as u64;
    let cap = cap_bytes.clamp(MIN_BUFFER_CAP, MAX_BUFFER_CAP);
    let per_connection_cap = (cap / connections).max(1);
    match limit {
        Some(rate) => ((rate / 4 / connections).max(1)).min(per_connection_cap) as usize,
        None => 1,
    }
}

struct Shared {
    total: u64,
    bounds: Vec<(u64, u64)>,
    identity: PartIdentity,
    written: Mutex<Vec<u64>>,
    downloaded: AtomicU64,
    save_gate: tokio::sync::Mutex<()>,
    last_save: Mutex<Instant>,
}

impl Shared {
    fn snapshot_segments(&self) -> Vec<Segment> {
        let written = self.written.lock().unwrap_or_else(|e| e.into_inner());
        self.bounds
            .iter()
            .zip(written.iter())
            .map(|(&(start, end), &written)| Segment {
                start,
                end,
                written,
            })
            .collect()
    }

    fn downloaded(&self) -> u64 {
        self.downloaded.load(Ordering::Relaxed)
    }

    fn record(&self, index: usize, new_written: u64, delta: u64) {
        {
            let mut written = self.written.lock().unwrap_or_else(|e| e.into_inner());
            written[index] = new_written;
        }
        self.downloaded.fetch_add(delta, Ordering::Relaxed);
    }

    async fn persist(&self, part: &Path) -> std::io::Result<()> {
        let _gate = self.save_gate.lock().await;
        let meta = SegmentMeta {
            total: self.total,
            part: self.identity.clone(),
            segments: self.snapshot_segments(),
        };
        let part = part.to_path_buf();
        let result = tokio::task::spawn_blocking(move || save_meta(&part, &meta))
            .await
            .map_err(|error| std::io::Error::other(error.to_string()))?;
        *self.last_save.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
        if result.is_err() {
            eprintln!("WARN SEGMENT_SAVE_FAILED: 下载分段记录保存失败");
        }
        result
    }

    async fn persist_if_due(&self, part: &Path) {
        let due = self
            .last_save
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .elapsed()
            >= PERSIST_INTERVAL;
        if due {
            let _ = self.persist(part).await;
        }
    }
}

/// D58: keeps the durable `.segmeta` in sync even when the segmented run is
/// dropped abruptly by an outer `CancellationToken` select (pause/cancel).
/// Normal exit paths persist explicitly and disarm it first.
struct PersistGuard {
    shared: Arc<Shared>,
    part: PathBuf,
    armed: bool,
}

impl PersistGuard {
    fn new(shared: Arc<Shared>, part: PathBuf) -> Self {
        Self {
            shared,
            part,
            armed: true,
        }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for PersistGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let meta = SegmentMeta {
            total: self.shared.total,
            part: self.shared.identity.clone(),
            segments: self.shared.snapshot_segments(),
        };
        if save_meta(&self.part, &meta).is_err() {
            eprintln!("WARN SEGMENT_SAVE_FAILED: 下载分段记录保存失败");
        }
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

struct SegmentJob {
    url: String,
    part: PathBuf,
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
    file: Arc<tokio::sync::Mutex<tokio::fs::File>>,
    semaphore: Arc<tokio::sync::Semaphore>,
    token: CancellationToken,
    tx: Sender<(u64, Option<u64>)>,
}

async fn run_segment(job: SegmentJob) -> Result<(), WorkerFailure> {
    let SegmentJob {
        url,
        part,
        total,
        index,
        start,
        end,
        mut written,
        connections,
        opt,
        limiter,
        client,
        shared,
        file,
        semaphore,
        token,
        tx,
    } = job;
    let segment_len = end - start + 1;
    if written >= segment_len {
        return Ok(());
    }

    let _permit = tokio::select! {
        biased;
        _ = token.cancelled() => return Err(WorkerFailure::error(DownloadError::Cancelled)),
        permit = semaphore.acquire_owned() => match permit {
            Ok(permit) => permit,
            Err(_) => return Err(WorkerFailure::error(DownloadError::Cancelled)),
        },
    };

    let mut refresh = tokio::time::interval(Duration::from_millis(250));
    refresh.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    refresh.tick().await;

    let _http = http_slot(&RANGE_HTTP, &token)
        .await
        .map_err(WorkerFailure::error)?;
    let request_start = start + written;
    let remaining = segment_len - written;
    let request = client
        .get(&url)
        .header("User-Agent", "GuangShanYun/1.0.0")
        .header("Accept-Encoding", "identity")
        .header("Range", format!("bytes={request_start}-{end}"));
    let mut response = network(&token, request.send())
        .await
        .map_err(WorkerFailure::error)?;
    let status = response.status().as_u16();
    if status == 200 {
        // The server ignored Range: never splice a full body into one segment.
        return Err(WorkerFailure::fallback());
    }
    if status != 206 {
        return Err(WorkerFailure::error(DownloadError::Status(status)));
    }
    let Some((range_start, range_end, range_total)) = response
        .headers()
        .get("content-range")
        .and_then(|value| value.to_str().ok())
        .and_then(parse_content_range)
    else {
        return Err(WorkerFailure::fallback());
    };
    if range_start != request_start || range_end != end || range_total != total {
        return Err(WorkerFailure::fallback());
    }
    if response.content_length() != Some(remaining) {
        return Err(WorkerFailure::fallback());
    }

    let mut pending: Vec<u8> = Vec::new();
    let mut read_error = false;
    let mut eof = false;
    loop {
        let cap = current_buffer_cap(opt.buffer_cap_provider.as_ref());
        let mut budget = segment_batch_budget(limiter.limit(), cap, connections);
        while !eof && pending.len() < budget {
            match network(&token, response.chunk()).await {
                Ok(Some(chunk)) => {
                    if token.is_cancelled() {
                        let _ = shared.persist(&part).await;
                        return Err(WorkerFailure::error(DownloadError::Cancelled));
                    }
                    let next = written + pending.len() as u64 + chunk.len() as u64;
                    if next > segment_len {
                        // More bytes than Content-Range/Content-Length allowed.
                        return Err(WorkerFailure::fallback());
                    }
                    pending.extend_from_slice(&chunk);
                    if let Some(provider) = &opt.limit_provider {
                        limiter.refresh_limit(provider.as_ref());
                        budget =
                            budget.min(segment_batch_budget(limiter.limit(), cap, connections));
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
                let _ = shared.persist(&part).await;
                return Err(WorkerFailure::error(DownloadError::Transfer));
            }
            if eof {
                break;
            }
            continue;
        }
        if token.is_cancelled() {
            let _ = shared.persist(&part).await;
            return Err(WorkerFailure::error(DownloadError::Cancelled));
        }
        // D58: slice oversized coalesced chunks by the per-connection budget so
        // one connection cannot hold a slow limiter for a whole huge chunk.
        let mut consumed = 0usize;
        while consumed < pending.len() {
            if token.is_cancelled() {
                let _ = shared.persist(&part).await;
                return Err(WorkerFailure::error(DownloadError::Cancelled));
            }
            if let Some(provider) = &opt.limit_provider {
                limiter.refresh_limit(provider.as_ref());
            }
            let take = match limiter.limit() {
                Some(_) => (pending.len() - consumed).min(
                    segment_batch_budget(
                        limiter.limit(),
                        current_buffer_cap(opt.buffer_cap_provider.as_ref()),
                        connections,
                    )
                    .max(1),
                ),
                None => pending.len() - consumed,
            };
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
            let offset = start + written;
            {
                let mut handle = file.lock().await;
                handle
                    .seek(std::io::SeekFrom::Start(offset))
                    .await
                    .map_err(|error| WorkerFailure::error(DownloadError::Io(error)))?;
                handle
                    .write_all(&pending[consumed..consumed + take])
                    .await
                    .map_err(|error| WorkerFailure::error(DownloadError::Io(error)))?;
            }
            written += take as u64;
            consumed += take;
            shared.record(index, written, take as u64);
            let _ = tx.send((shared.downloaded(), Some(total)));
        }
        pending.clear();
        if read_error {
            let _ = shared.persist(&part).await;
            return Err(WorkerFailure::error(DownloadError::Transfer));
        }
        if written >= segment_len {
            break;
        }
        shared.persist_if_due(&part).await;
    }
    if written < segment_len {
        // Short/truncated body: keep the durable segment offsets for resume.
        let _ = shared.persist(&part).await;
        return Err(WorkerFailure::error(DownloadError::Transfer));
    }
    let _ = shared.persist(&part).await;
    Ok(())
}

struct Coordinator {
    url: String,
    part: PathBuf,
    segments: Vec<Segment>,
    workers: usize,
    opt: PartOptions,
    limiter: Arc<RateLimiter>,
    client: reqwest::Client,
    shared: Arc<Shared>,
    file: Arc<tokio::sync::Mutex<tokio::fs::File>>,
    token: CancellationToken,
    tx: Sender<(u64, Option<u64>)>,
}

impl Coordinator {
    async fn run(self) -> Result<u64, DownloadError> {
        let Coordinator {
            url,
            part,
            segments,
            workers,
            opt,
            limiter,
            client,
            shared,
            file,
            token,
            tx,
        } = self;
        let total = shared.total;
        let mut persist_guard = PersistGuard::new(shared.clone(), part.clone());
        let semaphore = Arc::new(tokio::sync::Semaphore::new(workers.max(1)));
        let mut tasks = JoinSet::new();
        for (index, segment) in segments.iter().enumerate() {
            if segment.written >= segment.length() {
                continue;
            }
            let job = SegmentJob {
                url: url.clone(),
                part: part.clone(),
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
                file: file.clone(),
                semaphore: semaphore.clone(),
                token: token.clone(),
                tx: tx.clone(),
            };
            tasks.spawn(async move { run_segment(job).await });
        }

        let mut failure: Option<WorkerFailure> = None;
        while let Some(joined) = tasks.join_next().await {
            match joined {
                Ok(Ok(())) => {}
                Ok(Err(error)) => {
                    if failure.is_none() {
                        failure = Some(error);
                    }
                    tasks.abort_all();
                }
                Err(error) => {
                    if !error.is_cancelled() && failure.is_none() {
                        failure = Some(WorkerFailure::error(DownloadError::Transfer));
                    }
                    tasks.abort_all();
                }
            }
        }

        match failure {
            None => {
                let segments = shared.snapshot_segments();
                if segments
                    .iter()
                    .any(|segment| segment.written < segment.length())
                {
                    let downloaded = shared.downloaded();
                    return Err(DownloadError::Length {
                        expected: total,
                        actual: downloaded,
                    });
                }
                {
                    let mut handle = file.lock().await;
                    handle.flush().await.map_err(DownloadError::Io)?;
                    handle.sync_data().await.map_err(DownloadError::Io)?;
                }
                shared.persist(&part).await.map_err(DownloadError::Io)?;
                persist_guard.disarm();
                let _ = tx.send((total, Some(total)));
                Ok(total)
            }
            Some(WorkerFailure::Fallback) => {
                // Every segment has been aborted and joined: discard the partial
                // multi-connection part and restart the existing single stream.
                persist_guard.disarm();
                drop(tasks);
                drop(file);
                let _ = std::fs::remove_file(&part);
                remove_segment_metadata(&part);
                if part.try_exists().unwrap_or(false) {
                    return Err(DownloadError::PartConflict);
                }
                fetch_body(&url, &part, 0, opt, token, tx).await
            }
            Some(WorkerFailure::Error(error)) => {
                // D58: flush verified bytes and persist the exact segment offsets
                // even on cancellation (pause keeps `.part` + `.segmeta`). For a
                // real cancel the host deletes both afterwards, so the extra
                // fsync is harmless.
                {
                    let mut handle = file.lock().await;
                    handle.flush().await?;
                    handle.sync_data().await?;
                }
                shared.persist(&part).await?;
                persist_guard.disarm();
                Err(error)
            }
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
    pub opt: PartOptions,
    pub token: CancellationToken,
    pub limit: Duration,
}

pub async fn fetch_segmented<F: FnMut(Progress)>(
    request: SegmentedRequest,
    notify: &mut F,
) -> Result<u64, DownloadError> {
    let SegmentedRequest {
        url,
        part,
        resume,
        configured,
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
            (meta, tokio::fs::File::from_std(std_file))
        }
        None => {
            let segments = plan_segments(total, configured).ok_or(DownloadError::Range)?;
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
            };
            if let Err(error) = save_meta(part, &meta) {
                drop(std_file);
                let _ = std::fs::remove_file(part);
                remove_segment_metadata(part);
                return Err(DownloadError::Io(error));
            }
            (meta, tokio::fs::File::from_std(std_file))
        }
    };

    let workers = if resumed {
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
    let shared = Arc::new(Shared {
        total,
        bounds: meta
            .segments
            .iter()
            .map(|segment| (segment.start, segment.end))
            .collect(),
        identity: meta.part.clone(),
        written: Mutex::new(
            meta.segments
                .iter()
                .map(|segment| segment.written)
                .collect(),
        ),
        downloaded: AtomicU64::new(initially_done),
        save_gate: tokio::sync::Mutex::new(()),
        last_save: Mutex::new(Instant::now()),
    });
    let file = Arc::new(tokio::sync::Mutex::new(file));
    let (tx, mut rx) = tokio::sync::watch::channel((initially_done, expected_total));
    let attempt = token.child_token();
    let transfer = Coordinator {
        url: url.to_owned(),
        part: part.to_path_buf(),
        segments: meta.segments.clone(),
        workers,
        opt,
        limiter,
        client,
        shared,
        file,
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
