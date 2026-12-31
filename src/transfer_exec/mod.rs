//! Single-file FIFO executor; construct one scheduler per queue inside a Tokio runtime.
use super::*;
use guangyapan_hash::download;
use guangyapan_hash::local_admin::LogStore;
use std::{
    future::Future,
    pin::Pin,
    sync::{
        Arc, MutexGuard,
        atomic::{AtomicUsize, Ordering},
    },
    time::Instant,
};
use tokio_util::sync::CancellationToken;
mod adaptive;
mod diagnostics;
mod operations;
mod ready;
pub use operations::BatchItem;
pub(super) use operations::Receipt;
pub(super) use ready::Ready;
#[cfg(test)]
mod persistence_tests;
#[cfg(test)]
mod tests;

type Resolution = Pin<Box<dyn Future<Output = Option<DownloadSource>> + Send>>;
type Resolver = Arc<dyn Fn(String, Option<String>) -> Resolution + Send + Sync>;
type FolderListing = Pin<Box<dyn Future<Output = Result<Vec<Value>, String>> + Send>>;
type FolderLister = Arc<dyn Fn(String) -> FolderListing + Send + Sync>;

/// D49/D52: displayed speeds use the shared bounded 5 s sliding window
/// (`crate::speed`) instead of the single latest 0.8 s delta. The cadence
/// stays 0.8 s so a limiter change still converges within one window, while
/// short spikes and zero ticks are averaged out. Byte accounting, limiters,
/// scheduling and concurrency are untouched: only `speedBytes`/`speed` change.
use crate::speed::{SPEED_SAMPLE_SECS, SPEED_WINDOW_SECS, SpeedSampler};

/// Short-window download speed meter (bytes/second).
struct SpeedMeter {
    sampler: SpeedSampler,
    origin: Instant,
}

impl SpeedMeter {
    /// Seed with the already-present prefix so a resumed task never reports
    /// the resumed bytes as fresh throughput, and the first packet is only
    /// counted from `downloaded` at start time.
    fn new(downloaded: u64) -> Self {
        Self {
            sampler: SpeedSampler::seeded(0.0, downloaded as f64, SPEED_WINDOW_SECS),
            origin: Instant::now(),
        }
    }

    /// `Some(bytes_per_second)` when a new smoothed sample is due; `None` keeps
    /// the previously displayed value until the 0.8 s cadence is due again.
    fn sample(&mut self, downloaded: u64) -> Option<f64> {
        self.sample_at(downloaded, Instant::now())
    }

    fn sample_at(&mut self, downloaded: u64, now: Instant) -> Option<f64> {
        let at = now.saturating_duration_since(self.origin).as_secs_f64();
        self.sampler
            .observe(at, downloaded as f64, SPEED_SAMPLE_SECS)
    }
}

/// Resolved download source: signed URL plus the cloud-provided transfer identity.
#[derive(Clone, Debug)]
pub struct DownloadSource {
    pub url: String,
    pub request_id: Option<String>,
}

struct Failure {
    message: String,
    code: &'static str,
}

impl Failure {
    fn new(message: impl Into<String>, code: &'static str) -> Self {
        Self {
            message: message.into(),
            code,
        }
    }
}

/// D52: web settings clamp `max_concurrent_downloads` to 1..=16; the scheduler
/// keeps the same bounds for every runtime update.
pub const MIN_CONCURRENT_DOWNLOADS: usize = 1;
pub const MAX_CONCURRENT_DOWNLOADS: usize = 16;

fn clamp_concurrent(slots: usize) -> usize {
    slots.clamp(MIN_CONCURRENT_DOWNLOADS, MAX_CONCURRENT_DOWNLOADS)
}

struct QueueGuard<'a> {
    inner: MutexGuard<'a, QueueState>,
    acquired: Instant,
    waited: Duration,
}
impl std::ops::Deref for QueueGuard<'_> {
    type Target = QueueState;
    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}
impl std::ops::DerefMut for QueueGuard<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.inner
    }
}
impl Drop for QueueGuard<'_> {
    fn drop(&mut self) {
        let held = self.acquired.elapsed();
        if self.waited.max(held) >= Duration::from_millis(100) {
            eprintln!(
                "QUEUE_LOCK wait_us={} held_us={} tasks={}",
                self.waited.as_micros(),
                held.as_micros(),
                self.inner.tasks.len()
            );
        }
    }
}

/// Attempt-local facts reported by D90 diagnostics. Probed once per attempt
/// (never re-read per sample) and kept until the next attempt overwrites it.
#[derive(Clone, Copy)]
pub(super) struct AttemptMeta {
    pub configured: u64,
    pub storage: download::StorageKind,
    pub auto_hint: Option<u64>,
}

#[derive(Clone)]
pub struct Scheduler {
    queue: Arc<TransferQueue>,
    /// D52: shared across every clone so a settings change also applies to
    /// workers that call `schedule()` when a download finishes.
    slots: Arc<AtomicUsize>,
    resolve: Option<Resolver>,
    folder_lister: Option<FolderLister>,
    pub(crate) integration_cloud: Option<guangyapan_hash::cloud::CloudClient>,
    summary_ema: Arc<Mutex<EtaState>>,
    /// D44 P2: shared structured logger (download/transfer events).
    logs: Option<LogStore>,
    /// D48: one aggregate limiter shared by every concurrent download task.
    download_limiter: Arc<download::RateLimiter>,
    /// D48: live `download_limit_kbps` reader (bytes/second, None = unlimited).
    download_limit_provider: Option<download::LimitProvider>,
    /// D50: live `download_buffer_kb` reader (adaptive batch cap in bytes).
    download_buffer_cap_provider: Option<download::LimitProvider>,
    /// D53: live `download_connections` reader (0 auto, 1 single, 2..=16 manual).
    download_connections_provider: Option<download::ConnectionProvider>,
    /// D91: live reader for the opt-in detailed download diagnostics switch.
    /// `None` or `false` keeps detailed diagnostics off (base events stay).
    download_diagnostics_provider: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
    fetch_budget: Duration,
    sources: Arc<Mutex<adaptive::Sources>>,
    /// D90: bytes written by each running attempt, maintained by the sampler.
    diag_written: Arc<Mutex<HashMap<String, u64>>>,
    /// Test/embedding override for the destination storage class (`None` probes
    /// the host once per automatic or diagnostics-enabled attempt).
    download_storage_kind: Option<download::StorageKind>,
    ordered_reads: Option<bool>,
    /// D90: last attempt metadata per task id (storage, hint, configured).
    attempt_meta: Arc<Mutex<HashMap<String, AttemptMeta>>>,
}
impl Scheduler {
    /// Resolver receives fileId and returns signedURL, never exposed in snapshots.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn new<F, Fut>(queue: Arc<TransferQueue>, slots: usize, resolve: F) -> Self
    where
        F: Fn(String) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Option<String>> + Send + 'static,
    {
        Self::new_with_source(queue, slots, move |id, _| {
            let future = resolve(id);
            async move {
                future.await.map(|url| DownloadSource {
                    url,
                    request_id: None,
                })
            }
        })
    }

    /// Skill download protocol resolver: receives `(fileId, downloadRequestId)`
    /// and returns the signed URL plus any server-issued request identity.
    pub fn new_with_source<F, Fut>(queue: Arc<TransferQueue>, slots: usize, resolve: F) -> Self
    where
        F: Fn(String, Option<String>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Option<DownloadSource>> + Send + 'static,
    {
        Self {
            queue,
            slots: Arc::new(AtomicUsize::new(clamp_concurrent(slots))),
            ordered_reads: download::ordered_override(),
            resolve: Some(Arc::new(move |id, request_id| {
                Box::pin(resolve(id, request_id))
            })),
            folder_lister: None,
            integration_cloud: None,
            summary_ema: Arc::new(Mutex::new(EtaState::default())),
            logs: None,
            download_limiter: Arc::new(download::RateLimiter::new(None)),
            download_limit_provider: None,
            download_buffer_cap_provider: None,
            download_connections_provider: None,
            download_diagnostics_provider: None,
            fetch_budget: Duration::from_secs(86400),
            sources: Default::default(),
            diag_written: Arc::new(Mutex::new(HashMap::new())),
            #[cfg(test)]
            download_storage_kind: Some(download::StorageKind::Unknown),
            #[cfg(not(test))]
            download_storage_kind: None,
            attempt_meta: Default::default(),
        }
    }
    /// Install the shared `LogStore` so download/transfer actions appear in
    /// `/api/logs` with the legacy wording. Never logs URLs or credentials.
    pub fn with_logs(mut self, logs: LogStore) -> Self {
        self.logs = Some(logs);
        self
    }
    fn log(&self, level: &str, category: &str, message: &str, details: &str) {
        if let Some(logs) = &self.logs {
            logs.log(level, category, message, details);
        }
    }
    /// Install the one authenticated cloud folder listing adapter used by
    /// `/api/batch-download-task` to expand `resType == 2` selections.
    pub fn with_folder_lister<F, Fut>(mut self, list: F) -> Self
    where
        F: Fn(String) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Vec<Value>, String>> + Send + 'static,
    {
        self.folder_lister = Some(Arc::new(move |id| Box::pin(list(id))));
        self
    }
    /// Host without a cloud adapter: fail explicitly, never interpret a fileId as a URL.
    pub fn unavailable(queue: Arc<TransferQueue>, slots: usize) -> Self {
        Self {
            queue,
            slots: Arc::new(AtomicUsize::new(clamp_concurrent(slots))),
            resolve: None,
            ordered_reads: Some(false),
            folder_lister: None,
            integration_cloud: None,
            summary_ema: Arc::new(Mutex::new(EtaState::default())),
            logs: None,
            download_limiter: Arc::new(download::RateLimiter::new(None)),
            download_limit_provider: None,
            download_buffer_cap_provider: None,
            download_connections_provider: None,
            download_diagnostics_provider: None,
            fetch_budget: Duration::from_secs(86400),
            sources: Default::default(),
            diag_written: Arc::new(Mutex::new(HashMap::new())),
            #[cfg(test)]
            download_storage_kind: Some(download::StorageKind::Unknown),
            #[cfg(not(test))]
            download_storage_kind: None,
            attempt_meta: Default::default(),
        }
    }
    /// D48: read the current configured download limit (bytes/second) so the
    /// Web settings page's "all tasks combined" limit applies to every task,
    /// including changes saved while a download is already running.
    pub fn with_download_limit_provider<F>(mut self, provider: F) -> Self
    where
        F: Fn() -> Option<u64> + Send + Sync + 'static,
    {
        let provider: download::LimitProvider = Arc::new(provider);
        self.download_limiter.refresh_limit(provider.as_ref());
        self.download_limit_provider = Some(provider);
        self
    }
    /// D50: read the current adaptive download batch cap (bytes). Read at every
    /// batch boundary, so saving the setting applies to running tasks without
    /// adding a hot-path config payload read.
    pub fn with_download_buffer_cap_provider<F>(mut self, provider: F) -> Self
    where
        F: Fn() -> Option<u64> + Send + Sync + 'static,
    {
        self.download_buffer_cap_provider = Some(Arc::new(provider));
        self
    }
    /// D53: read the current `download_connections` setting at task start.
    /// 0 = automatic (4 connections for large files), 1 = single stream,
    /// 2..=16 = manual parallel Range connections.
    pub fn with_download_connections_provider<F>(mut self, provider: F) -> Self
    where
        F: Fn() -> u64 + Send + Sync + 'static,
    {
        self.download_connections_provider = Some(Arc::new(provider));
        self
    }
    /// Pin the destination storage class instead of probing the host
    /// filesystem (deterministic tests).
    #[cfg(test)]
    pub fn with_download_storage_kind(mut self, kind: download::StorageKind) -> Self {
        self.download_storage_kind = Some(kind);
        self
    }
    /// Resolve the destination storage class once per attempt, off the async
    /// worker thread. Manual tasks without diagnostics never touch mountinfo or
    /// sysfs.
    async fn resolve_attempt_storage(&self, part: &Path, configured: u64) -> download::StorageKind {
        if let Some(kind) = self.download_storage_kind {
            return kind;
        }
        if configured != 0 && !self.diagnostics_enabled() {
            return download::StorageKind::Unknown;
        }
        let probe = part.to_path_buf();
        tokio::task::spawn_blocking(move || download::storage_kind(&probe))
            .await
            .unwrap_or(download::StorageKind::Unknown)
    }
    fn remember_attempt(&self, id: &str, meta: AttemptMeta) {
        let mut map = self
            .attempt_meta
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if map.len() >= 512 && !map.contains_key(id) {
            let tasks = self.lock();
            map.retain(|key, _| tasks.tasks.contains_key(key));
        }
        map.insert(id.to_owned(), meta);
    }
    pub(super) fn attempt_meta_for(&self, id: &str) -> Option<AttemptMeta> {
        self.attempt_meta
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .get(id)
            .copied()
    }
    /// Emit the existing start log line; diagnostics adds the D90 fields.
    fn log_attempt_start(&self, task: &Value, id: &str, base_details: &str) {
        let details = if self.diagnostics_enabled() {
            diagnostics::diag_start_details(self, task, id, base_details)
        } else {
            base_details.to_owned()
        };
        self.log(
            "INFO",
            "download",
            &format!(
                "⬇️ 开始下载任务: {}",
                task["fileName"].as_str().unwrap_or_default()
            ),
            &details,
        );
    }
    /// D91: opt-in detailed download diagnostics (`download_diagnostics_enabled`,
    /// default off). Read on each diagnostic opportunity so toggling applies to
    /// running tasks without blocking the transfer hot path.
    pub fn with_download_diagnostics_provider<F>(mut self, provider: F) -> Self
    where
        F: Fn() -> bool + Send + Sync + 'static,
    {
        self.download_diagnostics_provider = Some(Arc::new(provider));
        self
    }
    pub(super) fn diagnostics_enabled(&self) -> bool {
        self.logs.is_some()
            && self
                .download_diagnostics_provider
                .as_ref()
                .is_some_and(|provider| provider())
    }
    /// Legacy `/api/transfers/summary`: download queue + upload/folder snapshots
    /// aggregated with the shared 4 s EMA. Pure reads, never invents progress.
    pub fn transfer_summary(
        &self,
        upload_tasks: &Map<String, Value>,
        folder_tasks: &Map<String, Value>,
        now: f64,
    ) -> Value {
        let downloads = self.lock().tasks.clone();
        let mut ema = self
            .summary_ema
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        compute_transfer_summary(&downloads, upload_tasks, folder_tasks, &mut ema, now)
    }
    /// Compact header endpoint only. Unlike the legacy snapshots, no task
    /// records (including terminal history) leave the queue lock.
    pub(crate) fn badge_summary(
        &self,
        uploads: &Map<String, Value>,
        folders: &Map<String, Value>,
        now: f64,
    ) -> Value {
        let state = self.lock();
        let active = state
            .tasks
            .values()
            .filter(|t| task_status(t, &["downloading", "pending", "getting_url"]))
            .count();
        let mut ema = self
            .summary_ema
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        let mut summary = compute_transfer_summary(&state.tasks, uploads, folders, &mut ema, now);
        summary["activeCount"] = json!(active + uploads.len() + folders.len());
        summary
    }

    pub(crate) fn download_snapshot(
        &self,
        upload_tasks: &Map<String, Value>,
        folder_tasks: &Map<String, Value>,
        now: f64,
    ) -> Value {
        let downloads = self.lock().tasks.clone();
        let mut ema = self
            .summary_ema
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        compute_download_snapshot(downloads, upload_tasks, folder_tasks, &mut ema, now)
    }
    fn mark_part_seen(&self, id: &str) {
        let mut state = self.lock();
        if state.tasks.contains_key(id) {
            state.part_seen.insert(id.to_owned());
        }
    }
    fn lock(&self) -> QueueGuard<'_> {
        let start = Instant::now();
        let inner = self.queue.state.lock().unwrap_or_else(|e| e.into_inner());
        let acquired = Instant::now();
        QueueGuard {
            inner,
            acquired,
            waited: acquired.duration_since(start),
        }
    }
    /// D52: current download slot limit (shared by every Scheduler clone).
    pub fn max_concurrent(&self) -> usize {
        self.slots.load(Ordering::SeqCst)
    }

    /// D52: apply a live `max_concurrent_downloads` change. Raising the limit
    /// immediately fills the new slots from the FIFO pending queue; lowering it
    /// never kills active tasks and only limits subsequent starts.
    pub fn set_max_concurrent(&self, slots: usize) -> usize {
        let slots = clamp_concurrent(slots);
        self.slots.store(slots, Ordering::SeqCst);
        self.reschedule();
        slots
    }

    /// D52: re-run the scheduler with the current slot limit (for settings
    /// mutations that may have left pending tasks behind).
    pub fn reschedule(&self) {
        self.schedule();
    }

    pub fn enqueue(&self, file_id: &str, name: &str, dir: &str, size: i64) -> String {
        let id = self.queue.enqueue(file_id, name, dir, size);
        self.schedule();
        id
    }

    /// Enqueue with the cloud-listed MD5 (verified before publication when 32 hex).
    pub fn enqueue_with_md5(
        &self,
        file_id: &str,
        name: &str,
        dir: &str,
        size: i64,
        md5: Option<&str>,
    ) -> String {
        let mut state = self.lock();
        let seq = state.seq;
        let id = TransferQueue::insert(&mut state, file_id, name, dir, size);
        // Deduplication returns the original immutable verification contract.
        if state.seq != seq {
            state.tasks[&id]["md5"] = json!(md5.and_then(normalize_md5));
            state.commit();
        }
        drop(state);
        self.schedule();
        id
    }
    pub(crate) fn submission_result(
        &self,
        id: &str,
        md5: Option<&str>,
    ) -> Result<(), &'static str> {
        let state = self.lock();
        let task = state.tasks.get(id).ok_or("下载任务已移除")?;
        if task["errorCode"] == "QUEUE_PERSIST_FAILED" {
            return Err("下载队列保存失败，请检查磁盘后重试");
        }
        if let Some(requested) = md5.and_then(normalize_md5)
            && task["md5"] != requested
        {
            return Err("已有任务的 MD5 校验条件不同，保留原任务");
        }
        Ok(())
    }
    pub(crate) fn enqueue_managed(
        &self,
        file_id: &str,
        name: &str,
        dir: &str,
        size: i64,
    ) -> Option<String> {
        let mut s = self.lock();
        let path = Path::new(dir).join(name);
        if s.tasks.values().any(|t| {
            Path::new(t["path"].as_str().unwrap_or_default()) == path
                && !TERMINAL_STATUSES.contains(&t["status"].as_str().unwrap_or_default())
        }) {
            return None;
        }
        let id = TransferQueue::insert(&mut s, file_id, name, dir, size);
        s.managed.insert(id.clone());
        s.protected.insert(id.clone());
        s.commit();
        drop(s);
        self.schedule();
        Some(id)
    }
    pub(crate) fn managed_status(&self, id: &str) -> Option<String> {
        let s = self.lock();
        if let Some(deleted) = s.detached.get(id) {
            return Some(if *deleted { "deleted" } else { "completed" }.into());
        }
        if !s.managed.contains(id) {
            return None;
        }
        Some(s.tasks.get(id)?["status"].as_str()?.to_owned())
    }
    pub fn cancel(&self, id: &str) -> bool {
        self.cancel_matching(Some(id)) != 0
    }
    pub fn cancel_all(&self) -> usize {
        self.cancel_matching(None)
    }
    fn cancel_matching(&self, id: Option<&str>) -> usize {
        let mut state = self.lock();
        let mut count = 0;
        let mut cancelled_names: Vec<String> = Vec::new();
        {
            let QueueState {
                tasks,
                active,
                pausing,
                ..
            } = &mut *state;
            for (key, t) in tasks.iter_mut() {
                if id.is_some_and(|id| key != id)
                    || !matches!(
                        t["status"].as_str(),
                        Some("pending" | "getting_url" | "downloading" | "paused")
                    )
                {
                    continue;
                }
                let active_token = active.get(key).cloned();
                let path = t["path"].as_str().unwrap_or_default().to_owned();
                let file_id = t["fileId"].as_str().unwrap_or_default().to_owned();
                t["status"] = json!("cancelled");
                t["speed"] = json!("已取消");
                t["speedBytes"] = json!(0.0);
                t["eta"] = json!("--");
                t["errorCode"] = json!("USER_STOPPED");
                t["partIdentity"] = Value::Null;
                // D58: a real cancel always wins over a pending pause.
                pausing.remove(key);
                count += 1;
                cancelled_names.push(format!(
                    "{} (ID: {key})",
                    t["fileName"].as_str().unwrap_or_default()
                ));
                if let Some(token) = active_token {
                    token.cancel();
                } else if !path.is_empty() {
                    // Queued or paused tasks have no worker to clean up their
                    // resumable `.part`/`.segmeta`: do it here.
                    let part = part_path(Path::new(&path), key, &file_id);
                    let _ = fs::remove_file(&part);
                    download::segments::remove_segment_metadata(&part);
                }
            }
        }
        if count > 0 {
            if let Some(id) = id {
                state.forget_ready(id);
            } else {
                state.ready = Ready::default();
            }
            state.commit_change(id);
        }
        match id {
            Some(_) => {
                if let Some(name) = cancelled_names.first() {
                    self.log("WARN", "download", &format!("⏹️ 取消下载任务: {name}"), "");
                }
            }
            None => self.log(
                "WARN",
                "download",
                &format!("⏹️ 取消全部下载任务: 共终止 {count} 个任务"),
                "",
            ),
        }
        count
    }
    /// D46/G-08: retry is allowed for any terminal task (failed, cancelled and
    /// even a previously completed task, like legacy `retry_download_task`);
    /// an active task or a managed integration task stays non-retryable.
    pub fn retry(&self, id: &str) -> bool {
        let retried_name = {
            let mut s = self.lock();
            if s.managed.contains(id) {
                return false;
            }
            let Some(task) = s.tasks.get(id) else {
                return false;
            };
            let status = task["status"].as_str().unwrap_or_default();
            if !TERMINAL_STATUSES.contains(&status) {
                return false;
            }
            let file_name = task["fileName"].as_str().unwrap_or_default().to_string();
            if s.tasks.values().any(|other| {
                other["path"] == s.tasks[id]["path"]
                    && other["fileId"] == s.tasks[id]["fileId"]
                    && !TERMINAL_STATUSES.contains(&other["status"].as_str().unwrap_or_default())
            }) {
                return false;
            }
            let previous = task.clone();
            s.seq += 1;
            let seq = s.seq;
            {
                let t = &mut s.tasks[id];
                t["seq"] = json!(seq);
                t["status"] = json!("pending");
                t["speed"] = json!("排队等待中");
                t["speedBytes"] = json!(0.0);
                t["eta"] = json!("--");
                t["error"] = Value::Null;
                t["finishTime"] = Value::Null;
                t["percent"] = json!(0);
                t["downloaded"] = json!("--");
                t["downloadedBytes"] = json!(0);
                t["errorCode"] = Value::Null;
            }
            if !s.commit() {
                s.tasks[id] = previous;
                s.seq -= 1;
                return false;
            }
            s.mark_ready(id);
            file_name
        };
        self.log(
            "INFO",
            "download",
            &format!("🔄 重试下载任务: {retried_name} (ID: {id})"),
            "",
        );
        self.schedule();
        true
    }
    /// D58: pause one unfinished task.
    ///
    /// - `pending`: flips to `paused` immediately (never starts).
    /// - `getting_url` / `downloading`: flips to `paused`, speed 0, cancels the
    ///   worker token; the worker unwinds gracefully (keeping the verified
    ///   `.part`/`.segmeta`), releases its concurrency slot and the scheduler
    ///   starts the next queued task.
    /// - `paused`: idempotent success. Terminal/unknown ids answer false.
    pub fn pause(&self, id: &str) -> bool {
        let (changed, name) = {
            let mut state = self.lock();
            let Some(task) = state.tasks.get(id) else {
                return false;
            };
            let name = task["fileName"].as_str().unwrap_or_default().to_owned();
            match task["status"].as_str().unwrap_or_default() {
                "paused" => return true,
                "pending" | "getting_url" | "downloading" => {
                    let previous = task.clone();
                    let token = state.active.get(id).cloned();
                    {
                        let t = &mut state.tasks[id];
                        t["status"] = json!("paused");
                        t["speed"] = json!("已暂停");
                        t["speedBytes"] = json!(0.0);
                        t["eta"] = json!("--");
                        t["error"] = Value::Null;
                        t["errorCode"] = Value::Null;
                    }
                    if !state.commit_change(Some(id)) {
                        state.tasks[id] = previous;
                        return false;
                    }
                    state.forget_ready(id);
                    if let Some(token) = token {
                        state.pausing.insert(id.to_owned());
                        token.cancel();
                    }
                    (true, name)
                }
                _ => return false,
            }
        };
        if changed {
            let details = if self.diagnostics_enabled() {
                let part = self.diag_part_for(id).unwrap_or_default();
                diagnostics::diag_event_details(self, "pause", id, &name, "paused", &part)
            } else {
                String::new()
            };
            self.log(
                "INFO",
                "download",
                &format!("⏸️ 暂停下载任务: {name} (ID: {id})"),
                &details,
            );
        }
        changed
    }

    /// D58: resume one paused task from its verified breakpoint. Sets `pending`
    /// and reschedules; `pending`/active tasks are an idempotent success,
    /// terminal/unknown ids answer false.
    pub fn resume(&self, id: &str) -> bool {
        let (changed, name) = {
            let mut state = self.lock();
            let Some(task) = state.tasks.get(id) else {
                return false;
            };
            let name = task["fileName"].as_str().unwrap_or_default().to_owned();
            match task["status"].as_str().unwrap_or_default() {
                "pending" | "getting_url" | "downloading" => return true,
                "paused" => {
                    let previous = task.clone();
                    let t = &mut state.tasks[id];
                    t["status"] = json!("pending");
                    t["speed"] = json!("排队等待中");
                    t["speedBytes"] = json!(0.0);
                    t["eta"] = json!("--");
                    t["error"] = Value::Null;
                    t["errorCode"] = Value::Null;
                    if !state.commit_change(Some(id)) {
                        state.tasks[id] = previous;
                        return false;
                    }
                    state.mark_ready(id);
                    (true, name)
                }
                _ => return false,
            }
        };
        if changed {
            let details = if self.diagnostics_enabled() {
                let part = self.diag_part_for(id).unwrap_or_default();
                diagnostics::diag_event_details(self, "resume", id, &name, "pending", &part)
            } else {
                String::new()
            };
            self.log(
                "INFO",
                "download",
                &format!("▶️ 继续下载任务: {name} (ID: {id})"),
                &details,
            );
            self.schedule();
        }
        changed
    }

    /// D58: pause every pausable task; returns how many transitioned.
    pub fn pause_all(&self) -> usize {
        let ids: Vec<String> = {
            let state = self.lock();
            state
                .tasks
                .iter()
                .filter(|(_, task)| {
                    matches!(
                        task["status"].as_str(),
                        Some("pending" | "getting_url" | "downloading")
                    )
                })
                .map(|(id, _)| id.clone())
                .collect()
        };
        ids.into_iter().filter(|id| self.pause(id)).count()
    }

    /// D58: resume every paused task; returns how many transitioned.
    pub fn resume_all(&self) -> usize {
        let ids: Vec<String> = {
            let state = self.lock();
            state
                .tasks
                .iter()
                .filter(|(_, task)| task["status"] == "paused")
                .map(|(id, _)| id.clone())
                .collect()
        };
        ids.into_iter().filter(|id| self.resume(id)).count()
    }

    /// Also drains pending tasks inserted by TransferQueue::enqueue before startup.
    pub fn schedule(&self) {
        loop {
            let (task, token) = {
                let mut s = self.lock();
                let limit = self.max_concurrent();
                if s.active.len() >= limit {
                    return;
                }
                // Keep the old slot reserved until a cancelled attempt has dropped its
                // staging file. D80 L-3: skip a colliding head so unrelated pending
                // tasks can still use free slots (no head-of-line blocking).
                let Some(id) = s.next_ready(limit) else {
                    return;
                };
                let token = CancellationToken::new();
                s.active.insert(id.clone(), token.clone());
                let task = {
                    let t = &mut s.tasks[&id];
                    t["status"] = json!("getting_url");
                    t["speed"] = json!("获取直链中...");
                    t.clone()
                };
                if !s.commit_change(Some(&id)) {
                    s.active.remove(&id);
                    let t = &mut s.tasks[&id];
                    t["status"] = json!("failed");
                    t["errorCode"] = json!("QUEUE_PERSIST_FAILED");
                    t["error"] = json!("下载队列保存失败，请检查磁盘后重试");
                    continue;
                }
                (task, token)
            };
            let id = task["taskId"].as_str().unwrap_or_default().to_owned();
            let start_details = format!(
                "任务ID: {} | 路径: {}",
                id,
                task["path"].as_str().unwrap_or_default()
            );
            // Without diagnostics the base start line stays synchronous (as
            // before). With diagnostics it is deferred until the attempt's
            // storage class and auto hint are known, so the reported
            // effective plan cannot contradict the real one.
            if !self.diagnostics_enabled() {
                self.log_attempt_start(&task, &id, &start_details);
            }
            let worker = self.clone();
            tokio::spawn(async move {
                let configured = worker
                    .download_connections_provider
                    .as_ref()
                    .map_or(0, |read| read());
                let part = part_path(
                    Path::new(task["path"].as_str().unwrap_or_default()),
                    &id,
                    task["fileId"].as_str().unwrap_or_default(),
                );
                let storage = worker.resolve_attempt_storage(&part, configured).await;
                worker.remember_attempt(
                    &id,
                    AttemptMeta {
                        configured,
                        storage,
                        auto_hint: None,
                    },
                );
                worker.execute(task, token).await;
            });
        }
    }
    async fn execute(&self, task: Value, token: CancellationToken) {
        let id = task["taskId"].as_str().unwrap();
        let path = Path::new(task["path"].as_str().unwrap());
        let part = part_path(path, id, task["fileId"].as_str().unwrap_or_default());
        let diag_started = Instant::now();
        let diag_start_bytes = task["downloadedBytes"].as_u64().unwrap_or(0);
        let diag_name = task["fileName"].as_str().unwrap_or_default().to_owned();
        let result = self.stage(&task, id, path, &part, &token).await;
        // Capture the segment sidecar before publish/cleanup removes the part.
        let diag_segments = if self.diagnostics_enabled() {
            Some(diagnostics::diag_segment_fields(
                &part,
                task["downloadedBytes"].as_u64().unwrap_or(0),
                task["fileSize"].as_u64(),
            ))
        } else {
            None
        };
        let mut completion_log: Option<(&'static str, String, String)> = None;
        {
            let mut state = self.lock();
            state.active.remove(id);
            // Cancellation and the final publish share one linearization point. A retry
            // queued while this attempt unwinds must not inherit its terminal state.
            // A row removed under the same lock without a cancellation token (or an
            // inconsistent active map) must never be published or resurrected.
            let still_listed = state.tasks.contains_key(id);
            if !token.is_cancelled() && still_listed {
                let published = match result {
                    Ok((part, n)) => self.publish(&mut state, id, path, &part, n),
                    Err(failure) => Err(failure),
                };
                {
                    let t = &mut state.tasks[id];
                    t["speedBytes"] = json!(0.0);
                    match published {
                        Ok(n) => {
                            t["status"] = json!("completed");
                            t["percent"] = json!(100);
                            t["fileSize"] = json!(n);
                            t["speed"] = json!("完成");
                            t["eta"] = json!("0s");
                            t["downloadedBytes"] = json!(n);
                            t["downloaded"] = json!(format_size(n as i64));
                            t["total"] = t["downloaded"].clone();
                            t["finishTime"] = json!(
                                SystemTime::now()
                                    .duration_since(UNIX_EPOCH)
                                    .unwrap_or_default()
                                    .as_secs_f64()
                            );
                            t["error"] = Value::Null;
                            t["errorCode"] = Value::Null;
                            t["partIdentity"] = Value::Null;
                            completion_log = Some((
                                "SUCCESS",
                                format!(
                                    "✅ 下载完成: {}",
                                    t["fileName"].as_str().unwrap_or_default()
                                ),
                                format!("保存路径: {}", t["path"].as_str().unwrap_or_default()),
                            ));
                        }
                        Err(failure) => {
                            t["status"] = json!("failed");
                            t["error"] = json!(failure.message);
                            t["errorCode"] = json!(failure.code);
                            completion_log = Some((
                                "ERROR",
                                format!(
                                    "❌ 下载未完成: {}",
                                    t["fileName"].as_str().unwrap_or_default()
                                ),
                                format!("任务ID: {id}"),
                            ));
                        }
                    }
                }
                if !state.commit_change(Some(id))
                    && state
                        .tasks
                        .get(id)
                        .is_some_and(|t| t["status"] == "completed")
                {
                    // The durable publish intent is sufficient to recover the file.
                    completion_log = Some((
                        "WARN",
                        "文件已交付，队列完成状态保存失败".into(),
                        "QUEUE_PERSIST_FAILED".into(),
                    ));
                }
            } else {
                state.publishing.remove(id);
                drop(result);
                let pause_requested = state.pausing.remove(id);
                let status = state
                    .tasks
                    .get(id)
                    .and_then(|task| task["status"].as_str())
                    .unwrap_or_default()
                    .to_owned();
                if pause_requested && matches!(status.as_str(), "paused" | "pending") {
                    // D58: pause (or a resume requested before the worker
                    // unwound) keeps the verified `.part` and `.segmeta`.
                    sync_part_file(&part);
                    let identity = receipt_json(&part);
                    if let Some(t) = state.tasks.get_mut(id) {
                        t["partIdentity"] = identity;
                        t["error"] = Value::Null;
                        t["errorCode"] = Value::Null;
                        t["speedBytes"] = json!(0.0);
                        t["eta"] = json!("--");
                        if status == "paused" {
                            t["status"] = json!("paused");
                            t["speed"] = json!("已暂停");
                        } else {
                            t["status"] = json!("pending");
                            t["speed"] = json!("排队等待中");
                        }
                    }
                } else {
                    if let Some(t) = state.tasks.get_mut(id) {
                        t["errorCode"] = json!("USER_STOPPED");
                        t["partIdentity"] = Value::Null;
                    }
                    let _ = fs::remove_file(&part);
                    download::segments::remove_segment_metadata(&part);
                }
                state.commit_change(Some(id));
            }
        }
        let diag_written_bytes = self
            .diag_written
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(id);
        let final_status = self
            .diag_queue_snapshot(id)
            .map(|snapshot| snapshot.status)
            .unwrap_or_default();
        let diag_event = diagnostics::diag_event_for_status(&final_status);
        let had_completion_log = completion_log.is_some();
        if let Some((level, message, details)) = completion_log {
            let details = if self.diagnostics_enabled() {
                let elapsed_ms =
                    diag_started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
                let diag = diagnostics::diag_summary_details(
                    self,
                    diagnostics::DiagSummary {
                        event: diag_event,
                        id,
                        name: &diag_name,
                        part: &part,
                        elapsed_ms,
                        start_bytes: diag_start_bytes,
                        written_bytes: diag_written_bytes,
                        segment_hint: diag_segments.as_deref(),
                    },
                );
                if details.is_empty() {
                    diag
                } else {
                    format!("{details} | [DL_DIAG] {diag}")
                }
            } else {
                details
            };
            self.log(level, "download", &message, &details);
        }
        if !had_completion_log
            && self.diagnostics_enabled()
            && matches!(final_status.as_str(), "paused" | "pending" | "cancelled")
        {
            let elapsed_ms = diag_started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
            let details = diagnostics::diag_summary_details(
                self,
                diagnostics::DiagSummary {
                    event: diag_event,
                    id,
                    name: &diag_name,
                    part: &part,
                    elapsed_ms,
                    start_bytes: diag_start_bytes,
                    written_bytes: diag_written_bytes,
                    segment_hint: diag_segments.as_deref(),
                },
            );
            self.log(
                "INFO",
                "download",
                &format!(
                    "📊 下载诊断汇总: {} (ID: {})",
                    diagnostics::diag_token(&diag_name),
                    diagnostics::diag_token(id)
                ),
                &details,
            );
        }
        self.schedule();
    }

    /// Publish the verified `.part` at the target path. Non-managed/protected
    /// targets use an exclusive hard link (with no-clobber move fallback on
    /// volumes without link support); overwrite-policy targets rename atomically.
    /// A target conflict is reported as LOCAL_TARGET_CONFLICT and never replaces
    /// the existing file.
    fn publish(
        &self,
        state: &mut QueueState,
        id: &str,
        path: &Path,
        part: &Path,
        n: u64,
    ) -> Result<u64, Failure> {
        let Some(receipt) = Receipt::capture(part) else {
            return Err(Failure::new("发布文件失败", "DOWNLOAD_PUBLISH_FAILED"));
        };
        if receipt.len() != n {
            return Err(Failure::new(
                "下载文件大小校验失败",
                "DOWNLOAD_SIZE_MISMATCH",
            ));
        }
        // Durable publish intent before the rename/link: a crash between
        // publish and completion can then tell a landed payload from a
        // half-finished attempt.
        state.publishing.insert(id.to_owned(), receipt);
        if !state.commit_change(Some(id)) {
            state.publishing.remove(id);
            return Err(Failure::new(
                "下载队列保存失败，请检查磁盘后重试",
                "QUEUE_PERSIST_FAILED",
            ));
        }
        let protected = state.protected.contains(id);
        let outcome = if protected {
            match fs::hard_link(part, path) {
                Ok(()) => Ok(()),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Err(Failure::new(
                    "目标文件已存在，未覆盖现有文件",
                    "LOCAL_TARGET_CONFLICT",
                )),
                Err(error) if hard_link_unavailable(&error) => {
                    move_exclusive(part, path).map_err(|error| {
                        if error.kind() == io::ErrorKind::AlreadyExists {
                            Failure::new("目标文件已存在，未覆盖现有文件", "LOCAL_TARGET_CONFLICT")
                        } else {
                            Failure::new("发布文件失败", "DOWNLOAD_PUBLISH_FAILED")
                        }
                    })
                }
                Err(_) => Err(Failure::new("发布文件失败", "DOWNLOAD_PUBLISH_FAILED")),
            }
        } else {
            fs::rename(part, path)
                .map_err(|_| Failure::new("发布文件失败", "DOWNLOAD_PUBLISH_FAILED"))
        };
        state.publishing.remove(id);
        match outcome {
            Ok(()) => {
                let Some(delivered) = Receipt::capture(path) else {
                    return Err(Failure::new("发布文件失败", "DOWNLOAD_PUBLISH_FAILED"));
                };
                if delivered.len() != n {
                    let _ = fs::remove_file(path);
                    return Err(Failure::new("发布文件失败", "DOWNLOAD_PUBLISH_FAILED"));
                }
                // Temp removal failure after a verified publish never fails the delivery.
                let _ = fs::remove_file(part);
                download::segments::remove_segment_metadata(part);
                state.delivered.insert(id.to_owned(), delivered);
                Ok(n)
            }
            Err(failure) => {
                // Keep the verified part so an explicit retry can resume/publish it.
                if let Some(task) = state.tasks.get_mut(id) {
                    task["partIdentity"] = receipt_json(part);
                }
                Err(failure)
            }
        }
    }

    async fn stage(
        &self,
        task: &Value,
        id: &str,
        path: &Path,
        part: &Path,
        token: &CancellationToken,
    ) -> Result<(PathBuf, u64), Failure> {
        let managed = self.lock().managed.contains(id);
        if !managed && self.resolve.is_none() {
            return Err(Failure::new("未配置云端下载客户端", "DOWNLOAD_URL_MISSING"));
        }
        let fid = task["fileId"].as_str().unwrap_or_default().to_owned();
        let expected = task["fileSize"].as_u64().filter(|s| *s > 0);
        let md5 = normalize_md5(task["md5"].as_str().unwrap_or_default());
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        if !managed {
            fs::create_dir_all(parent)
                .map_err(|_| Failure::new("创建下载目录失败", "DOWNLOAD_FAILED"))?;
        }
        // A stored part identity proves the deterministic `.part` is still ours.
        let mut resume_from = 0u64;
        let mut owned = false;
        if let Some(receipt) = task["partIdentity"]
            .as_object()
            .and_then(|_| Receipt::from_json(&task["partIdentity"]))
        {
            match Receipt::capture(part) {
                Some(current)
                    if current == receipt
                        && expected.is_none_or(|total| current.len() <= total) =>
                {
                    resume_from = current.len();
                    owned = true;
                }
                Some(_) => {
                    return Err(Failure::new(
                        "下载临时文件已被替换或不是独立的普通文件，未继续写入",
                        "LOCAL_TEMP_CONFLICT",
                    ));
                }
                None => {
                    return Err(Failure::new(
                        "下载临时文件身份缺失或已被替换，未继续写入或清理",
                        "LOCAL_TEMP_CONFLICT",
                    ));
                }
            }
        } else {
            // An unowned file at the deterministic part path is never ours to reuse.
            download::segments::remove_segment_metadata(part);
            if fs::remove_file(part).is_err()
                && part.try_exists().unwrap_or(false)
                && fs::symlink_metadata(part).is_ok_and(|meta| meta.is_dir())
            {
                return Err(Failure::new(
                    "下载临时文件身份缺失或已被替换，未继续写入或清理",
                    "LOCAL_TEMP_CONFLICT",
                ));
            }
        }
        use download::segments::SegmentState;
        let (coverage, segment_bytes) = download::segments::resume_state(part, md5.is_some());
        // A full-length part may be sparse. Only a complete identity-bound map
        // proves coverage; without one restart even a just-finished single stream.
        if owned
            && (resume_from == 0
                || (expected == Some(resume_from) && coverage == SegmentState::Absent))
        {
            fs::remove_file(part)
                .map_err(|_| Failure::new("无法重置下载临时文件", "LOCAL_TEMP_CONFLICT"))?;
            download::segments::remove_segment_metadata(part);
            self.clear_part_identity(id);
            owned = false;
            resume_from = 0;
        }
        let total = expected;
        let need_fetch = total != Some(resume_from) || coverage != SegmentState::Complete;
        let start_base = format!(
            "任务ID: {} | 路径: {}",
            id,
            task["path"].as_str().unwrap_or_default()
        );
        // Storage was classified once before the worker started (automatic or
        // diagnostics-enabled attempts only). Never re-probe on the hot path.
        let attempt = self.attempt_meta_for(id);
        let storage = attempt.map_or(download::StorageKind::Unknown, |meta| meta.storage);
        if self.diagnostics_enabled() && !need_fetch {
            self.log_attempt_start(task, id, &start_base);
        }
        let request_id = if owned {
            task["downloadRequestId"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        } else {
            None
        };
        let mut resolved: Option<DownloadSource> = None;
        if need_fetch {
            let resolve = async {
                if managed {
                    crate::transfer_host::resolve_download(
                        self.integration_cloud.as_ref()?,
                        &fid,
                        request_id.as_deref(),
                    )
                    .await
                } else {
                    (self.resolve.as_ref()?)(fid.clone(), request_id.clone()).await
                }
            };
            let source = tokio::select! {
                biased;
                _ = token.cancelled() => return Err(Failure::new("已取消", "USER_STOPPED")),
                r = tokio::time::timeout(Duration::from_secs(60), resolve) => r.ok().flatten(),
            };
            let Some(source) = source.filter(|source| !source.url.is_empty()) else {
                return Err(Failure::new(
                    "未能获取到下载直链 (请检查网盘账号或文件是否存在)",
                    "DOWNLOAD_URL_MISSING",
                ));
            };
            resolved = Some(source);
        }
        {
            let mut state = self.lock();
            if token.is_cancelled() {
                return Err(Failure::new("已取消", "USER_STOPPED"));
            }
            if let Some(t) = state.tasks.get_mut(id) {
                t["status"] = json!("downloading");
                t["speed"] = json!("连接中...");
                let request = resolved
                    .as_ref()
                    .and_then(|s| s.request_id.as_deref())
                    .filter(|rid| !rid.is_empty());
                if let Some(rid) = request {
                    t["downloadRequestId"] = json!(rid);
                }
                // Recovery can advance a previous receipt only from downloading.
                // A fresh attempt without a request ID has no such receipt.
                if owned || request.is_some() {
                    state.commit_change(Some(id));
                }
            }
        }
        // D53: resume the speed meter from bytes actually written across
        // segments instead of the preallocated part length.
        let mut downloaded = segment_bytes.unwrap_or(resume_from);
        if need_fetch {
            let url = resolved
                .as_ref()
                .map(|s| s.url.as_str())
                .unwrap_or_default();
            let limiter = Arc::clone(&self.download_limiter);
            if let Some(provider) = &self.download_limit_provider {
                limiter.refresh_limit(provider.as_ref());
            }
            let mut speed = SpeedMeter::new(downloaded);
            let mut checkpoint = owned.then(|| Receipt::capture(part)).flatten();
            let configured = self
                .download_connections_provider
                .as_ref()
                .map_or(0, |read| read());
            let mut shaped = limiter.limit().is_some();
            let origin = if configured == 0
                && !owned
                && !shaped
                && total.is_some_and(|n| n >= download::segments::MIN_MULTI_TOTAL)
            {
                reqwest::Url::parse(url)
                    .ok()
                    .map(|u| u.origin().ascii_serialization())
            } else {
                None
            };
            let started = Instant::now();
            let mut first = None;
            let lanes = origin.as_ref().map_or(configured, |o| {
                self.sources
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .plan(o, started)
            });
            let auto_hint = (configured == 0 && lanes != 0).then_some(lanes);
            self.remember_attempt(
                id,
                AttemptMeta {
                    configured,
                    storage,
                    auto_hint,
                },
            );
            if self.diagnostics_enabled() {
                self.log_attempt_start(task, id, &start_base);
            }
            let buffer_cap_provider = self
                .lock()
                .ready
                .batch_cap(total, self.download_buffer_cap_provider.clone());
            let diag_sampler = self.spawn_diag_sampler(
                id,
                task["fileName"].as_str().unwrap_or_default(),
                part,
                token,
                downloaded,
                total,
            );
            let mut diag_last_downloaded = downloaded;
            let part_seen_scheduler = self.clone();
            let part_seen_id = id.to_owned();
            let result = download::fetch_to_part(
                url,
                part,
                resume_from,
                download::PartOptions {
                    expected,
                    rate_bps: None,
                    limiter: Some(limiter),
                    limit_provider: self.download_limit_provider.clone(),
                    buffer_cap_provider,
                    connections: Some(configured),
                    auto_hint,
                    connections_provider: None,
                    // Classified once per attempt before the worker started.
                    storage_kind: Some(storage),
                    ordered_reads: self.ordered_reads == Some(true),
                    disable_adaptive_reads: self.ordered_reads.is_some(),
                    verify_legacy_resume: md5.is_some(),
                    segment_observer: diag_sampler.as_ref().map(|s| s.segments.clone()),
                    part_created: Some(Arc::new(move || {
                        part_seen_scheduler.mark_part_seen(&part_seen_id);
                    })),
                },
                token.clone(),
                self.fetch_budget,
                |p| {
                    if origin.is_some() {
                        first.get_or_insert_with(|| started.elapsed());
                        shaped |= self.download_limiter.limit().is_some();
                    }
                    if checkpoint.is_none() && p.downloaded > 0 {
                        checkpoint = Receipt::capture(part);
                    }
                    // D90: accumulate bytes actually written in this attempt,
                    // even if a 200 answer to a Range resume restarts at zero.
                    let advanced = if p.downloaded >= diag_last_downloaded {
                        p.downloaded - diag_last_downloaded
                    } else {
                        p.downloaded
                    };
                    diag_last_downloaded = p.downloaded;
                    if advanced > 0 && self.diagnostics_enabled() {
                        let mut written = self
                            .diag_written
                            .lock()
                            .unwrap_or_else(|error| error.into_inner());
                        *written.entry(id.to_owned()).or_insert(0) += advanced;
                    }
                    let mut state = self.lock();
                    if token.is_cancelled() {
                        return;
                    }
                    // A task can be removed while its worker unwinds; never
                    // recreate or index a deleted task row from progress.
                    let Some(t) = state.tasks.get_mut(id) else {
                        return;
                    };
                    if let Some(percent) = p.percent {
                        t["percent"] = json!(percent.min(99));
                    }
                    if let Some(speed) = speed.sample(p.downloaded) {
                        t["speedBytes"] = json!(speed);
                        t["speed"] = json!(crate::transfers::format_speed(speed));
                    }
                    t["downloadedBytes"] = json!(p.downloaded);
                    t["downloaded"] = json!(format_size(p.downloaded as i64));
                },
            )
            .await;
            if let Some(sampler) = &diag_sampler {
                sampler.abort();
            }
            match result {
                Ok(n) => {
                    if !shaped && let (Some(origin), Some(first)) = (origin, first) {
                        self.sources
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .observe(origin, lanes, n, first, started.elapsed());
                    }
                    downloaded = n;
                }
                Err(error) => {
                    let failure = download_failure(&error);
                    let pausing = token.is_cancelled() && self.lock().pausing.contains(id);
                    if pausing {
                        // D58: pause keeps the verified prefix/sidecar and makes
                        // the bytes written so far durable; execute() records the
                        // exact part identity and `paused` state.
                        sync_part_file(part);
                    } else if token.is_cancelled()
                        || matches!(error, download::DownloadError::Cancelled)
                    {
                        let _ = fs::remove_file(part);
                        download::segments::remove_segment_metadata(part);
                        self.clear_part_identity(id);
                    } else if (error.is_busy_response()
                        || matches!(error, download::DownloadError::Range))
                        && configured == 0
                        && storage == download::StorageKind::Rotational
                        && resume_from == 0
                        && self.ordered_reads.is_none()
                        && let Some(current) =
                            synced_prefix(part, total, checkpoint.as_ref(), diag_last_downloaded)
                    {
                        // The append loop flushed and synced before returning this
                        // later GET failure. Do not adopt a replaced or longer file.
                        let mut state = self.lock();
                        if let Some(t) = state.tasks.get_mut(id) {
                            t["partIdentity"] = current.to_json().unwrap_or(Value::Null);
                        }
                        state.commit_change(Some(id));
                    } else if matches!(error, download::DownloadError::Range) {
                        // Retryable range mismatch: keep the verified prefix untouched.
                    } else if matches!(
                        error,
                        download::DownloadError::Timeout | download::DownloadError::IdleTimeout
                    ) {
                        // A deadline is not a user cancellation. Never adopt an
                        // unrelated path if the timer fired before the first write.
                        let coverage = download::segments::segment_state(part);
                        if let Some(current) = Receipt::capture(part) {
                            let verified = match coverage {
                                SegmentState::Incomplete | SegmentState::Complete => {
                                    total == Some(current.len())
                                }
                                SegmentState::Absent => {
                                    current.len() > 0
                                        && total.is_none_or(|n| current.len() < n)
                                        && checkpoint.as_ref().is_some_and(|old| {
                                            old == &current || old.advanced(&current, false)
                                        })
                                }
                                SegmentState::Invalid => false,
                            };
                            if verified {
                                let mut state = self.lock();
                                if let Some(t) = state.tasks.get_mut(id) {
                                    t["partIdentity"] = current.to_json().unwrap_or(Value::Null);
                                }
                                state.commit_change(Some(id));
                            }
                        }
                    } else if resumable_failure(&error, part, total, checkpoint.as_ref()) {
                        let mut state = self.lock();
                        if let Some(t) = state.tasks.get_mut(id) {
                            t["partIdentity"] = receipt_json(part);
                        }
                        state.commit_change(Some(id));
                    } else {
                        let _ = fs::remove_file(part);
                        download::segments::remove_segment_metadata(part);
                        self.clear_part_identity(id);
                    }
                    return Err(failure);
                }
            }
        }
        let actual = fs::symlink_metadata(part).map(|m| m.len()).unwrap_or(0);
        if actual != downloaded || total.is_some_and(|total| downloaded != total) {
            if total.is_some_and(|total| actual > total) {
                let _ = fs::remove_file(part);
                download::segments::remove_segment_metadata(part);
                self.clear_part_identity(id);
            }
            return Err(Failure::new(
                "下载文件大小校验失败",
                "DOWNLOAD_SIZE_MISMATCH",
            ));
        }
        if let Some(expected_md5) = md5 {
            // The active slot is retained until the blocking reader exits (at
            // most MAX_CONCURRENT_DOWNLOADS readers, including cancelled ones).
            let input = part.to_path_buf();
            let stop = token.clone();
            let digest = tokio::task::spawn_blocking(move || md5_file(&input, &stop))
                .await
                .map_err(|_| Failure::new("读取下载文件失败", "DOWNLOAD_FAILED"))?;
            if token.is_cancelled() {
                return Err(Failure::new("已取消", "USER_STOPPED"));
            }
            match digest {
                Ok(actual_md5) if actual_md5 == expected_md5 => (),
                _ => {
                    let _ = fs::remove_file(part);
                    download::segments::remove_segment_metadata(part);
                    self.clear_part_identity(id);
                    return Err(Failure::new(
                        "下载文件内容校验失败",
                        "DOWNLOAD_HASH_MISMATCH",
                    ));
                }
            }
        }
        {
            let mut state = self.lock();
            if let Some(t) = state.tasks.get_mut(id) {
                t["partIdentity"] = receipt_json(part);
            }
            state.commit_change(Some(id));
        }
        Ok((part.to_path_buf(), downloaded))
    }
}

fn normalize_md5(value: &str) -> Option<String> {
    (value.len() == 32 && value.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| value.to_ascii_lowercase())
}

fn md5_hex(bytes: &[u8]) -> String {
    let mut md5 = guangyapan_hash::Md5::new();
    md5.update(bytes);
    md5.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// Deterministic, non-guessable sibling `.part` name for one queue task.
pub(super) fn part_path(target: &Path, task_id: &str, file_id: &str) -> PathBuf {
    let hex = md5_hex(format!("{task_id}\0{file_id}").as_bytes());
    let parent = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    parent.join(format!(".guangyapan-{hex}.part"))
}

fn receipt_json(path: &Path) -> Value {
    Receipt::capture(path)
        .and_then(|receipt| receipt.to_json())
        .unwrap_or(Value::Null)
}

fn md5_file(path: &Path, token: &CancellationToken) -> std::io::Result<String> {
    use std::io::Read;
    let mut file = fs::File::open(path)?;
    let mut md5 = guangyapan_hash::Md5::new();
    let mut buf = vec![0u8; 1024 * 1024];
    loop {
        if token.is_cancelled() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        md5.update(&buf[..n]);
    }
    Ok(md5.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

fn hard_link_unavailable(error: &io::Error) -> bool {
    #[cfg(unix)]
    if matches!(error.raw_os_error(), Some(1 | 18 | 22 | 45 | 95)) {
        return true;
    }
    matches!(
        error.kind(),
        io::ErrorKind::PermissionDenied
            | io::ErrorKind::Unsupported
            | io::ErrorKind::InvalidInput
            | io::ErrorKind::CrossesDevices
    )
}

/// Both names are siblings. On Linux tempfile uses RENAME_NOREPLACE;
/// if the volume supports neither primitive, keep the verified source and
/// fail closed. Copying would break the durable intent's inode identity.
fn move_exclusive(source: &Path, target: &Path) -> io::Result<()> {
    let mut temp = tempfile::TempPath::try_from_path(source)?;
    temp.disable_cleanup(true);
    temp.persist_noclobber(target).map_err(|e| e.error)
}

fn download_failure(error: &download::DownloadError) -> Failure {
    use download::DownloadError as E;
    let (message, code) = match error {
        E::Cancelled => ("已取消".to_owned(), "USER_STOPPED"),
        E::Timeout => ("本次下载已达时限，可重试续传".to_owned(), "DOWNLOAD_FAILED"),
        E::IdleTimeout => (
            "下载连接长时间无响应，可重试续传".to_owned(),
            "DOWNLOAD_FAILED",
        ),
        E::Exists => (
            "目标文件已存在，未覆盖现有文件".to_owned(),
            "LOCAL_TARGET_CONFLICT",
        ),
        E::Length { .. } => (error.to_string(), "DOWNLOAD_SIZE_MISMATCH"),
        E::Range => (
            "下载断点响应范围不匹配".to_owned(),
            "DOWNLOAD_RANGE_MISMATCH",
        ),
        E::PartConflict => (
            "下载临时文件身份缺失或已被替换，未继续写入或清理".to_owned(),
            "LOCAL_TEMP_CONFLICT",
        ),
        E::Status(_) | E::Transfer | E::Io(_) => (error.to_string(), "DOWNLOAD_FAILED"),
    };
    Failure { message, code }
}

/// D58: best-effort fsync of the deterministic `.part` before pausing so the
/// verified prefix/segmented file is durable for a later resume.
fn sync_part_file(part: &Path) {
    if let Ok(file) = fs::OpenOptions::new().write(true).open(part) {
        let _ = file.sync_all();
    }
}

impl Scheduler {
    fn clear_part_identity(&self, id: &str) {
        let mut state = self.lock();
        if let Some(task) = state.tasks.get_mut(id) {
            task["partIdentity"] = Value::Null;
        }
        state.commit_change(Some(id));
    }
}

/// Interrupted/incomplete bodies keep their verified `.part` prefix for resume.
/// D53: a preallocated multi-connection part already has its full length, so
/// the durable `.segmeta` (valid identity, missing ranges) also makes the
/// failure resumable.
fn synced_prefix(
    part: &Path,
    total: Option<u64>,
    checkpoint: Option<&Receipt>,
    written: u64,
) -> Option<Receipt> {
    let current = Receipt::capture(part)?;
    let old = checkpoint?;
    (written > 0
        && written < total?
        && written == current.len()
        && (old == &current || old.advanced(&current, false))
        && download::segments::segment_state(part) == download::segments::SegmentState::Absent)
        .then_some(current)
}

fn resumable_failure(
    error: &download::DownloadError,
    part: &Path,
    total: Option<u64>,
    checkpoint: Option<&Receipt>,
) -> bool {
    if error.is_busy_response() {
        use download::segments::SegmentState;
        // A refused GET did not write a body. Retain only the original
        // verified prefix or durable coverage from other successful lanes.
        let Some((old, current)) = checkpoint.zip(Receipt::capture(part)) else {
            return false;
        };
        return match download::segments::resume_state(part, true) {
            (SegmentState::Incomplete, Some(1..)) => {
                total == Some(current.len()) && old.advanced(&current, true)
            }
            (SegmentState::Absent, _) => {
                old == &current && current.len() > 0 && total.is_none_or(|n| current.len() < n)
            }
            _ => false,
        };
    }
    if let download::DownloadError::Io(io) = error {
        // A failed write/sync is not proof of any new bytes. On ENOSPC only
        // retain an owned part with a previous nonempty durable v2 checkpoint.
        return matches!(
            io.kind(),
            std::io::ErrorKind::StorageFull | std::io::ErrorKind::QuotaExceeded
        ) && checkpoint.is_some_and(|old| {
            Receipt::capture(part)
                .is_some_and(|current| total == Some(current.len()) && old.advanced(&current, true))
        }) && matches!(
            download::segments::resume_state(part, false),
            (download::segments::SegmentState::Incomplete, Some(1..))
        );
    }
    matches!(
        error,
        download::DownloadError::Length { .. } | download::DownloadError::Transfer
    ) && (fs::symlink_metadata(part)
        .is_ok_and(|meta| meta.len() > 0 && total.is_none_or(|t| meta.len() < t))
        || download::segments::segment_state(part) == download::segments::SegmentState::Incomplete)
}
