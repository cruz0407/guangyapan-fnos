use std::collections::{HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value, json};

pub const UPLOAD_TMP_PREFIX: &str = ".upload_tmp_";
pub const STALE_TMP_SECS: u64 = 60;
const TERMINAL_STATUSES: [&str; 3] = ["completed", "failed", "cancelled"];
/// D15 durable queue store; bumped only with an explicit migration.
pub const QUEUE_STORE_VERSION: u64 = 1;
/// Snapshots never carry raw downloader errors or signed URLs across restarts.
const RECOVERED_INTERRUPTED_ERROR: &str = "上次运行中断，需手动重试";
const RECOVERED_VERIFY_ERROR: &str = "上次下载的文件已变更或丢失，需重试";
const RECOVERED_FAILED_ERROR: &str = "上次下载失败，需重试";
const KNOWN_STATUSES: [&str; 7] = [
    "pending",
    "getting_url",
    "downloading",
    "paused",
    "completed",
    "failed",
    "cancelled",
];

#[path = "transfer_exec/mod.rs"]
pub mod exec;

pub struct TransferQueue {
    state: Mutex<QueueState>,
}

struct QueueState {
    seq: u64,
    ready: exec::Ready,
    rows: SnapshotRows,
    // Completed managed transfers removed from history. True means explicitly unlinked.
    detached: HashMap<String, bool>,
    protected: HashSet<String>,
    managed: HashSet<String>,
    delivered: HashMap<String, exec::Receipt>,
    publishing: HashMap<String, exec::Receipt>,
    tasks: Map<String, Value>,
    active: HashMap<String, tokio_util::sync::CancellationToken>,
    /// D58: active tasks whose cancellation token was fired by `pause`, not by
    /// `cancel`. The worker checks this set when it unwinds so a pause keeps
    /// the verified `.part`/`.segmeta` while a cancel still deletes them.
    pausing: HashSet<String>,
    /// Non-persisted proof that this process created/opened the task's
    /// deterministic `.part`. Lets removal report "cleaned" instead of
    /// "no file" when the cancelled worker wins the cleanup race first.
    part_seen: HashSet<String>,
    store: Option<QueueStore>,
}

/// Sibling JSON store for the queue. `read_only` means the file on disk was
/// damaged, replaced out of band or is not a regular file: it is never written
/// or truncated by this process again.
struct QueueStore {
    path: PathBuf,
    last: Option<Vec<u8>>,
    read_only: bool,
}

// Only allowlisted data produced here is cached, never raw on-disk JSON.
// Cold/bulk writes regenerate the cache. Single-job transitions also refresh
// every active row (progress may have changed without its own commit).
#[derive(Default, serde::Serialize)]
struct SnapshotRows {
    tasks: std::collections::BTreeMap<String, Box<serde_json::value::RawValue>>,
    delivered: std::collections::BTreeMap<String, Value>,
}

impl SnapshotRows {
    fn update(
        &mut self,
        id: &str,
        task: &Value,
        delivery: Option<&exec::Receipt>,
    ) -> io::Result<()> {
        self.tasks.insert(
            id.to_owned(),
            serde_json::value::to_raw_value(&persist_task(task))?,
        );
        if let Some(receipt) = delivery.and_then(exec::Receipt::to_json) {
            self.delivered.insert(id.to_owned(), receipt);
        } else {
            self.delivered.remove(id);
        }
        Ok(())
    }
}

struct Restored {
    seq: u64,
    detached: HashMap<String, bool>,
    protected: HashSet<String>,
    managed: HashSet<String>,
    delivered: HashMap<String, exec::Receipt>,
    tasks: Map<String, Value>,
}

impl Default for TransferQueue {
    fn default() -> Self {
        Self::new()
    }
}

impl TransferQueue {
    /// In-memory queue (unit tests, short-lived CLI download). Never touches disk.
    pub fn new() -> Self {
        Self {
            state: Mutex::new(QueueState::empty(None)),
        }
    }

    /// Durable queue: reopens `path`, verifies completed deliveries and turns
    /// every unfinished attempt into an explicit, retryable failure. Nothing is
    /// replayed automatically and a damaged store is isolated read-only.
    pub fn open(path: PathBuf) -> Self {
        let meta = fs::symlink_metadata(&path);
        let state = match meta {
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                QueueState::empty(Some(QueueStore {
                    path,
                    last: None,
                    read_only: false,
                }))
            }
            Ok(meta) if meta.file_type().is_file() => match fs::read(&path) {
                Ok(bytes) => match parse_store(&bytes) {
                    Some(restored) => {
                        let mut state = QueueState::empty(Some(QueueStore {
                            path,
                            last: Some(bytes),
                            read_only: false,
                        }));
                        state.seq = restored.seq;
                        state.detached = restored.detached;
                        state.protected = restored.protected;
                        state.managed = restored.managed;
                        state.delivered = restored.delivered;
                        state.tasks = restored.tasks;
                        state
                    }
                    None => QueueState::empty(Some(QueueStore {
                        path,
                        last: None,
                        read_only: true,
                    })),
                },
                Err(_) => QueueState::empty(Some(QueueStore {
                    path,
                    last: None,
                    read_only: true,
                })),
            },
            // Symlinks, directories and unreadable metadata are never written through.
            _ => QueueState::empty(Some(QueueStore {
                path,
                last: None,
                read_only: true,
            })),
        };
        Self {
            state: Mutex::new(state),
        }
    }

    pub fn enqueue(
        &self,
        file_id: &str,
        file_name: &str,
        target_dir: &str,
        file_size: i64,
    ) -> String {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let id = Self::insert(&mut state, file_id, file_name, target_dir, file_size);
        state.commit();
        id
    }

    fn insert(
        state: &mut QueueState,
        file_id: &str,
        file_name: &str,
        target_dir: &str,
        file_size: i64,
    ) -> String {
        let safe_name = sanitize_fs_name(file_name);
        let target_dir = normalize_target_dir(target_dir);
        // Terminal reuse is limited to a verified completed delivery: the same
        // key never downloads twice while the receipt still matches the file.
        let existing = {
            let QueueState {
                tasks, delivered, ..
            } = &*state;
            tasks
                .iter()
                .find(|(id, task)| {
                    task.get("fileId").and_then(Value::as_str) == Some(file_id)
                        && task.get("fileName").and_then(Value::as_str) == Some(&safe_name)
                        && task.get("targetDir").and_then(Value::as_str) == Some(&target_dir)
                        && (!task
                            .get("status")
                            .and_then(Value::as_str)
                            .is_some_and(|status| TERMINAL_STATUSES.contains(&status))
                            || delivered_verified(id, task, delivered))
                })
                .map(|(id, _)| id.clone())
        };
        if let Some(existing) = existing {
            return existing;
        }
        Self::insert_new(state, file_id, &safe_name, &target_dir, file_size)
    }

    // Caller has checked both live reservations and matching delivery receipts.
    fn insert_new(
        state: &mut QueueState,
        file_id: &str,
        safe_name: &str,
        target_dir: &str,
        file_size: i64,
    ) -> String {
        let out_path = join_path(target_dir, safe_name);
        let millis = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_millis() as u64)
            .unwrap_or(0);
        // Sequence numbers survive restarts, so ids stay unique even when the
        // wall clock repeats or moves backwards.
        let mut task_id;
        loop {
            state.seq += 1;
            task_id = format!("{millis}_{}", state.seq);
            if !state.tasks.contains_key(&task_id) {
                break;
            }
        }
        let seq = state.seq;
        let start_time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_secs_f64())
            .unwrap_or(0.0);
        let task = json!({
            "taskId": task_id,
            "seq": seq,
            "fileId": file_id,
            "fileName": safe_name,
            "status": "pending",
            "percent": 0,
            "fileSize": file_size,
            "speed": "排队等待中",
            "downloaded": "--",
            "total": format_size(file_size),
            "eta": "--",
            "path": out_path,
            "targetDir": target_dir,
            "startTime": start_time,
            "finishTime": null,
            "error": null,
            "errorCode": null,
            "downloadRequestId": null,
            "md5": null,
            "partIdentity": null
        });
        state.tasks.insert(task_id.clone(), task);
        state.mark_ready(&task_id);
        task_id
    }

    pub fn snapshot(&self) -> Value {
        let state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Value::Object(state.tasks.clone())
    }
}

impl QueueState {
    fn empty(store: Option<QueueStore>) -> Self {
        Self {
            seq: 0,
            ready: Default::default(),
            rows: Default::default(),
            detached: HashMap::new(),
            protected: HashSet::new(),
            managed: HashSet::new(),
            delivered: HashMap::new(),
            publishing: HashMap::new(),
            tasks: Map::new(),
            active: HashMap::new(),
            pausing: HashSet::new(),
            part_seen: HashSet::new(),
            store,
        }
    }

    /// Durably commit the whole queue as one atomic replace. Never rewrites a
    /// damaged store and stops writing if another process edited it in between.
    fn commit(&mut self) -> bool {
        self.commit_change(None)
    }

    fn commit_change(&mut self, changed: Option<&str>) -> bool {
        if self.store.is_none() || self.save(changed).is_ok() {
            return true;
        }
        // Callers can roll back in memory after failure. Never reuse a
        // speculative buffer from before that rollback.
        self.rows = SnapshotRows::default();
        eprintln!("WARN QUEUE_PERSIST_FAILED: 下载队列保存失败，检查磁盘空间、权限及队列文件");
        false
    }

    fn save(&mut self, changed: Option<&str>) -> io::Result<()> {
        let started = std::time::Instant::now();
        let bytes = self.encode_snapshot(changed)?;
        let store = self.store.as_mut().expect("durable queue");
        if store.read_only || read_store_bytes(&store.path)? != store.last {
            store.read_only = true;
            return Err(io::Error::other("queue store read only"));
        }
        atomic_save(&store.path, &bytes)?;
        if started.elapsed() >= Duration::from_millis(100) {
            eprintln!(
                "QUEUE_COMMIT tasks={} bytes={} elapsed_ms={}",
                self.tasks.len(),
                bytes.len(),
                started.elapsed().as_millis()
            );
        }
        store.last = Some(bytes);
        Ok(())
    }

    fn encode_snapshot(&mut self, changed: Option<&str>) -> io::Result<Vec<u8>> {
        if let Some(id) = changed
            .filter(|id| self.rows.tasks.len() == self.tasks.len() && self.tasks.contains_key(*id))
        {
            for key in std::iter::once(id).chain(
                self.active
                    .keys()
                    .map(String::as_str)
                    .filter(|key| *key != id),
            ) {
                if let Some(task) = self.tasks.get(key) {
                    self.rows.update(key, task, self.delivered.get(key))?;
                }
            }
        } else {
            self.rows = SnapshotRows::default();
            for (id, task) in &self.tasks {
                self.rows.update(id, task, self.delivered.get(id))?;
            }
        }
        #[derive(serde::Serialize)]
        struct Snapshot<'a> {
            version: u64,
            seq: u64,
            detached: &'a HashMap<String, bool>,
            protected: Vec<&'a String>,
            managed: Vec<&'a String>,
            publishing: Map<String, Value>,
            #[serde(flatten)]
            rows: &'a SnapshotRows,
        }
        fn names<'a>(set: &'a HashSet<String>, tasks: &Map<String, Value>) -> Vec<&'a String> {
            let mut items: Vec<_> = set.iter().filter(|id| tasks.contains_key(*id)).collect();
            items.sort_unstable();
            items
        }
        let snapshot = Snapshot {
            version: QUEUE_STORE_VERSION,
            seq: self.seq,
            detached: &self.detached,
            protected: names(&self.protected, &self.tasks),
            managed: names(&self.managed, &self.tasks),
            publishing: self
                .publishing
                .iter()
                .filter(|(id, _)| self.tasks.contains_key(*id))
                .filter_map(|(id, receipt)| Some((id.clone(), receipt.to_json()?)))
                .collect(),
            rows: &self.rows,
        };
        Ok(serde_json::to_vec(&snapshot)?)
    }
}

fn delivered_verified(id: &str, task: &Value, delivered: &HashMap<String, exec::Receipt>) -> bool {
    if task["status"] != "completed" {
        return false;
    }
    let Some(receipt) = delivered.get(id) else {
        return false;
    };
    task["path"]
        .as_str()
        .is_some_and(|path| receipt.matches(Path::new(path)))
}

#[cfg(test)]
thread_local! { static ENCODED_ROWS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

/// Only an allowlist reaches disk: no signed URLs, access tokens or raw
/// downloader errors, and no transient speed strings.
fn persist_task(task: &Value) -> Value {
    #[cfg(test)]
    ENCODED_ROWS.with(|n| n.set(n.get() + 1));
    let mut out = Map::new();
    for key in [
        "taskId",
        "seq",
        "fileId",
        "fileName",
        "status",
        "percent",
        "fileSize",
        "downloaded",
        "total",
        "path",
        "targetDir",
        "startTime",
        "finishTime",
        "downloadRequestId",
        "md5",
        "partIdentity",
        "errorCode",
    ] {
        out.insert(
            key.to_owned(),
            task.get(key).cloned().unwrap_or(Value::Null),
        );
    }
    out.insert("hasError".into(), json!(!task["error"].is_null()));
    Value::Object(out)
}

fn parse_store(bytes: &[u8]) -> Option<Restored> {
    let value: Value = serde_json::from_slice(bytes).ok()?;
    let object = value.as_object()?;
    if object.get("version")?.as_u64()? != QUEUE_STORE_VERSION {
        return None;
    }
    let seq = object.get("seq")?.as_u64()?;
    let tasks_raw = object.get("tasks")?.as_object()?;
    let receipts = |key: &str| -> Option<HashMap<String, exec::Receipt>> {
        let mut out = HashMap::new();
        match object.get(key) {
            None | Some(Value::Null) => {}
            Some(Value::Object(map)) => {
                for (id, raw) in map {
                    if id.is_empty() {
                        return None;
                    }
                    out.insert(id.clone(), exec::Receipt::from_json(raw)?);
                }
            }
            _ => return None,
        }
        Some(out)
    };
    let names = |key: &str| -> Option<HashSet<String>> {
        match object.get(key) {
            None | Some(Value::Null) => Some(HashSet::new()),
            Some(Value::Array(items)) => {
                let mut out = HashSet::new();
                for item in items {
                    out.insert(item.as_str()?.to_owned());
                }
                Some(out)
            }
            _ => None,
        }
    };
    let delivered = receipts("delivered")?;
    let publishing = receipts("publishing")?;
    let protected = names("protected")?;
    let managed = names("managed")?;
    if tasks_raw.is_empty() && !delivered.is_empty() {
        return None;
    }
    let mut tasks = Map::new();
    let mut restored_delivered = HashMap::new();
    let mut max_seq = 0;
    for (id, raw) in tasks_raw {
        if id.is_empty() {
            return None;
        }
        let (task, receipt) = recover_task(id, raw, delivered.get(id), publishing.get(id))?;
        max_seq = max_seq.max(task["seq"].as_u64()?);
        if let Some(receipt) = receipt {
            restored_delivered.insert(id.clone(), receipt);
        }
        tasks.insert(id.clone(), task);
    }
    if seq < max_seq {
        return None;
    }
    let keep = |set: HashSet<String>| -> HashSet<String> {
        set.into_iter()
            .filter(|id| tasks.contains_key(id))
            .collect()
    };
    restored_delivered.retain(|id, _| tasks.contains_key(id));
    Some(Restored {
        seq,
        detached: object
            .get("detached")
            .map(|v| serde_json::from_value(v.clone()))
            .transpose()
            .ok()?
            .unwrap_or_default(),
        protected: keep(protected),
        managed: keep(managed),
        delivered: restored_delivered,
        tasks,
    })
}

/// Validates one persisted task and resolves its post-crash state. Rejects any
/// structurally inconsistent entry so a tampered store is isolated rather than
/// half-trusted.
fn recover_task(
    id: &str,
    raw: &Value,
    delivered: Option<&exec::Receipt>,
    publishing: Option<&exec::Receipt>,
) -> Option<(Value, Option<exec::Receipt>)> {
    let object = raw.as_object()?;
    if object.get("taskId")?.as_str()? != id {
        return None;
    }
    let seq = object.get("seq")?.as_u64()?;
    let status = object.get("status")?.as_str()?;
    if !KNOWN_STATUSES.contains(&status) {
        return None;
    }
    let file_id = object.get("fileId")?.as_str()?;
    let file_name = object.get("fileName")?.as_str()?;
    let target_dir = object.get("targetDir")?.as_str()?;
    let path_text = object.get("path")?.as_str()?;
    // A task may only ever publish to its own sanitized target path.
    if path_text != join_path(target_dir, file_name) {
        return None;
    }
    let file_size = object.get("fileSize")?.as_i64()?;
    let start_time = object.get("startTime")?.as_f64()?;
    let percent = object.get("percent").and_then(Value::as_u64).unwrap_or(0);
    let has_error = object
        .get("hasError")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let into_text = |key: &str| {
        object
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or("--")
            .to_owned()
    };
    let path = Path::new(path_text);
    let mut receipt = delivered.cloned();
    let mut final_status = status.to_owned();
    let mut error: Option<String> = None;
    let mut error_code: Value = object.get("errorCode").cloned().unwrap_or(Value::Null);
    let download_request_id = object
        .get("downloadRequestId")
        .filter(|value| value.is_string())
        .cloned()
        .unwrap_or(Value::Null);
    let md5 = object
        .get("md5")
        .filter(|value| value.is_string())
        .cloned()
        .unwrap_or(Value::Null);
    let mut part_identity = object
        .get("partIdentity")
        .filter(|value| exec::Receipt::from_json(value).is_some())
        .cloned()
        .unwrap_or(Value::Null);
    let mut percent_out = percent.min(99);
    let mut downloaded = into_text("downloaded");
    let mut total = into_text("total");
    let mut finish = Value::Null;
    match status {
        "completed" => {
            if receipt
                .as_ref()
                .is_some_and(|receipt| receipt.matches(path))
            {
                let len = receipt.as_ref().map(exec::Receipt::len).unwrap_or(0);
                percent_out = 100;
                downloaded = format_size(len as i64);
                total = downloaded.clone();
                finish = match object.get("finishTime").and_then(Value::as_f64) {
                    Some(stamp) => json!(stamp),
                    None => json!(now_secs()),
                };
            } else {
                // Never claim a delivery that is no longer provable on disk.
                receipt = None;
                final_status = "failed".to_owned();
                error = Some(RECOVERED_VERIFY_ERROR.to_owned());
                error_code = json!("LOCAL_TARGET_CONFLICT");
                downloaded = "--".to_owned();
                total = format_size(file_size);
            }
        }
        "paused" => {
            // D58: a user-paused task stays paused across restarts (never
            // downgraded to failed); `.part`/`partIdentity`/`.segmeta` remain
            // intact so an explicit resume continues from the breakpoint.
            receipt = None;
            final_status = "paused".to_owned();
            error = None;
            error_code = Value::Null;
        }
        "pending" | "getting_url" | "downloading" => {
            if let Some(intent) = publishing.filter(|receipt| receipt.matches(path)) {
                // A durable publish intent plus the exact delivered identity at
                // the target path proves the rename/link landed before the crash.
                let len = intent.len();
                percent_out = 100;
                downloaded = format_size(len as i64);
                total = downloaded.clone();
                finish = json!(now_secs());
                final_status = "completed".to_owned();
                receipt = Some(intent.clone());
                part_identity = Value::Null;
            } else {
                receipt = None;
                final_status = "failed".to_owned();
                error = Some(RECOVERED_INTERRUPTED_ERROR.to_owned());
                error_code = json!("WORKER_EXITED");
                // Only a worker interrupted while writing can advance an old receipt.
                #[cfg(any(unix, windows))]
                if status == "downloading"
                    && let Some(old) = exec::Receipt::from_json(&part_identity)
                {
                    let part = exec::part_path(path, id, file_id);
                    if let Some(current) = exec::Receipt::capture(&part)
                        && (file_size <= 0 || current.len() <= file_size as u64)
                        && old.advanced(
                            &current,
                            guangyapan_hash::download::segments::segment_progress(&part).is_some(),
                        )
                        && let Some(updated) = current.to_json()
                    {
                        part_identity = updated;
                    }
                }
                downloaded = "--".to_owned();
                total = format_size(file_size);
            }
        }
        "failed" => {
            receipt = None;
            if has_error {
                error = Some(RECOVERED_FAILED_ERROR.to_owned());
            }
            if error_code.is_null() {
                error_code = json!("DOWNLOAD_FAILED");
            }
            downloaded = "--".to_owned();
        }
        "cancelled" => {
            receipt = None;
            percent_out = percent.min(99);
            error_code = json!("USER_STOPPED");
        }
        _ => return None,
    }
    let speed = match final_status.as_str() {
        "completed" => "完成",
        "failed" => "下载失败",
        "cancelled" => "已取消",
        "pending" => "排队等待中",
        "getting_url" => "获取直链中...",
        "paused" => "已暂停",
        _ => "连接中...",
    };
    let eta = if final_status == "completed" {
        "0s"
    } else {
        "--"
    };
    Some((
        json!({
            "taskId": id,
            "seq": seq,
            "fileId": file_id,
            "fileName": file_name,
            "status": final_status,
            "percent": percent_out,
            "fileSize": file_size,
            "speed": speed,
            "speedBytes": 0.0,
            "downloaded": downloaded,
            "total": total,
            "eta": eta,
            "path": path_text,
            "targetDir": target_dir,
            "startTime": start_time,
            "finishTime": finish,
            "error": error,
            "errorCode": error_code,
            "downloadRequestId": download_request_id,
            "md5": md5,
            "partIdentity": part_identity,
        }),
        receipt,
    ))
}

fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs_f64())
        .unwrap_or(0.0)
}

fn read_store_bytes(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_file() => fs::read(path).map(Some),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "queue store is not a regular file",
        )),
    }
}

#[cfg(windows)]
fn replace_file(temp: &Path, dest: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn MoveFileExW(existing: *const u16, new: *const u16, flags: u32) -> i32;
    }
    const MOVEFILE_REPLACE_EXISTING: u32 = 0x1;
    const MOVEFILE_WRITE_THROUGH: u32 = 0x8;
    let existing: Vec<u16> = temp
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let new: Vec<u16> = dest
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    // SAFETY: both pointers reference NUL-terminated UTF-16 buffers for the call.
    let ok = unsafe {
        MoveFileExW(
            existing.as_ptr(),
            new.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(not(windows))]
fn replace_file(temp: &Path, dest: &Path) -> io::Result<()> {
    fs::rename(temp, dest)
}

#[cfg(test)]
thread_local! {
    static SYNC_DELAY: std::cell::Cell<Duration> = const { std::cell::Cell::new(Duration::ZERO) };
}

/// Atomic replace: unique sibling temp file, mode 0600, fsync, rename, fsync dir.
fn atomic_save(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let nonce = getrandom::u64().map_err(|_| io::Error::other("temporary name unavailable"))?;
    let temp = parent.join(format!(".transfer_queue.{nonce:016x}.tmp"));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&temp)?;
    let result = (|| -> io::Result<()> {
        file.write_all(bytes)?;
        #[cfg(test)]
        SYNC_DELAY.with(|delay| {
            if !delay.get().is_zero() {
                std::thread::sleep(delay.get());
            }
        });
        file.sync_all()?;
        drop(file);
        replace_file(&temp, path)?;
        #[cfg(unix)]
        if let Ok(dir) = fs::File::open(parent) {
            let _ = dir.sync_all();
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

pub fn sanitize_fs_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|ch| match ch {
            '/' | '\\' | ':' | '\0' => '_',
            other => other,
        })
        .collect();
    let trimmed = cleaned.trim();
    if matches!(trimmed, "" | "." | "..") {
        "unnamed".to_string()
    } else {
        trimmed.to_string()
    }
}

fn join_path(target_dir: &str, name: &str) -> String {
    if target_dir.is_empty() {
        name.to_string()
    } else if target_dir == "/" {
        format!("/{name}")
    } else {
        format!("{target_dir}/{name}")
    }
}

/// Canonical slash-separated target directory used by queue paths and batch
/// folder expansion; a root-only target keeps its leading slash.
pub(super) fn normalize_target_dir(target_dir: &str) -> String {
    let target_dir_root = target_dir.starts_with(['/', '\\']);
    let normalized = target_dir
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_string();
    if normalized.is_empty() && target_dir_root {
        "/".to_owned()
    } else {
        normalized
    }
}

/// Append one already-sanitized folder segment without ever normalizing `..`.
pub(super) fn join_child_dir(parent: &str, segment: &str) -> String {
    let parent = normalize_target_dir(parent);
    if parent.is_empty() {
        segment.to_owned()
    } else if parent == "/" {
        format!("/{segment}")
    } else {
        format!("{parent}/{segment}")
    }
}

pub fn format_size(bytes: i64) -> String {
    if bytes <= 0 {
        return "--".to_string();
    }
    let value = bytes as f64;
    if value >= 1024.0 * 1024.0 * 1024.0 {
        format!("{:.2} GB", value / (1024.0 * 1024.0 * 1024.0))
    } else if value >= 1024.0 * 1024.0 {
        format!("{:.1} MB", value / (1024.0 * 1024.0))
    } else if value >= 1024.0 {
        format!("{:.1} KB", value / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

/// Legacy `format_speed` (`guangyapan/downloader.py` in a422a06).
pub fn format_speed(speed_bytes_sec: f64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    if speed_bytes_sec.is_nan() || speed_bytes_sec <= 0.0 {
        return "0 KB/s".to_owned();
    }
    if speed_bytes_sec >= GB {
        format!("{:.2} GB/s", speed_bytes_sec / GB)
    } else if speed_bytes_sec >= MB {
        format!("{:.1} MB/s", speed_bytes_sec / MB)
    } else if speed_bytes_sec >= KB {
        format!("{:.1} KB/s", speed_bytes_sec / KB)
    } else {
        format!("{} B/s", speed_bytes_sec as i64)
    }
}

/// Legacy `GuangyapanApp._format_eta` (a422a06 `web_server.py`).
pub fn format_eta(seconds: f64) -> String {
    let total = seconds.max(0.0) as i64;
    if total < 60 {
        return format!("{} 秒", total.max(1));
    }
    let minutes = total / 60;
    let secs = total % 60;
    if minutes < 60 {
        return if secs > 0 {
            format!("{minutes} 分 {secs} 秒")
        } else {
            format!("{minutes} 分钟")
        };
    }
    let hours = minutes / 60;
    let minutes = minutes % 60;
    if minutes > 0 {
        format!("{hours} 小时 {minutes} 分")
    } else {
        format!("{hours} 小时")
    }
}

/// Python `f"{value}"` for the ranges reachable from byte sizes (< 1024).
fn py_float_display(value: f64) -> String {
    if value == 0.0 {
        return if value.is_sign_negative() {
            "-0.0".to_owned()
        } else {
            "0.0".to_owned()
        };
    }
    let abs = value.abs();
    if (1e-4..1e16).contains(&abs) {
        if value.fract() == 0.0 {
            return format!("{value:.1}");
        }
        return format!("{value}");
    }
    // Python switches to scientific notation with a signed, two-digit exponent.
    let raw = format!("{value:e}");
    let (mantissa, exponent) = raw.split_once('e').unwrap_or((raw.as_str(), "0"));
    let exponent: i32 = exponent.parse().unwrap_or(0);
    let sign = if exponent < 0 { '-' } else { '+' };
    let digits = exponent.unsigned_abs();
    if digits < 10 {
        format!("{mantissa}e{sign}0{digits}")
    } else {
        format!("{mantissa}e{sign}{digits}")
    }
}

fn format_size_f64(bytes: f64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    if bytes.is_nan() || bytes <= 0.0 {
        return "--".to_owned();
    }
    if bytes >= GB {
        format!("{:.2} GB", bytes / GB)
    } else if bytes >= MB {
        format!("{:.1} MB", bytes / MB)
    } else if bytes >= KB {
        format!("{:.1} KB", bytes / KB)
    } else {
        format!("{} B", py_float_display(bytes))
    }
}

/// Aggregate-speed EMA shared by every `/api/transfers/summary` poll.
#[derive(Debug, Clone)]
pub struct EtaState {
    total: f64,
    ts: f64,
    primed: bool,
}

impl Default for EtaState {
    fn default() -> Self {
        Self {
            total: 0.0,
            ts: -10.0,
            primed: false,
        }
    }
}

/// Python truthiness-aware numeric field read used by the legacy aggregation.
fn task_float(task: &Value, key: &str) -> Option<f64> {
    match task.get(key)? {
        Value::Null | Value::Bool(false) => None,
        Value::Bool(true) => Some(1.0),
        Value::Number(number) => number
            .as_f64()
            .filter(|value| value.is_finite() && *value != 0.0),
        Value::String(text) => {
            if text.is_empty() {
                None
            } else {
                text.trim()
                    .parse::<f64>()
                    .ok()
                    .filter(|value| value.is_finite())
            }
        }
        _ => None,
    }
}

fn task_status(task: &Value, expected: &[&str]) -> bool {
    task.get("status")
        .and_then(Value::as_str)
        .is_some_and(|status| expected.contains(&status))
}

/// Prefer actual bytes (including resumed ranges), never the rounded display string.
fn download_remaining(task: &Value) -> Option<f64> {
    let size = task_float(task, "fileSize").filter(|size| *size > 0.0)?;
    let done = task_float(task, "downloadedBytes")
        .unwrap_or_else(|| size * task_float(task, "percent").unwrap_or(0.0) / 100.0);
    Some((size - done).clamp(0.0, size))
}

fn live_eta(remaining: f64, speed: f64) -> Option<f64> {
    (remaining > 0.0 && speed > 0.0).then(|| (remaining / speed).max(1.0))
}

fn eta_label(seconds: f64) -> String {
    if seconds > 86400.0 * 7.0 {
        "时间过长".to_owned()
    } else {
        format_eta(seconds)
    }
}

/// Opt-in response: cards and header are derived from one queue clone. Task
/// `speedBytes` are already smoothed by the shared speed window, so `speed`
/// and both card/total ETAs use the same smoothed value. The legacy 4 s EMA
/// remains as `smoothedSpeedBytes` telemetry for API compatibility only.
fn compute_download_snapshot(
    mut downloads: Map<String, Value>,
    upload_tasks: &Map<String, Value>,
    folder_tasks: &Map<String, Value>,
    ema: &mut EtaState,
    now: f64,
) -> Value {
    for task in downloads.values_mut() {
        let mut eta = None;
        if task_status(task, &["downloading"]) {
            let speed = task_float(task, "speedBytes").unwrap_or_default();
            task["speed"] = json!(format_speed(speed));
            eta = download_remaining(task).and_then(|left| live_eta(left, speed));
        }
        task["eta"] = json!(eta.map(eta_label).unwrap_or_else(|| "--".to_owned()));
    }
    let mut summary = transfer_totals(&downloads, upload_tasks, folder_tasks, ema, now, true);
    summary["downloads"] = Value::Object(downloads);
    summary
}

/// Legacy nine-field summary, including the shared four-second ETA smoother.
pub fn compute_transfer_summary(
    downloads: &Map<String, Value>,
    upload_tasks: &Map<String, Value>,
    folder_tasks: &Map<String, Value>,
    ema: &mut EtaState,
    now: f64,
) -> Value {
    transfer_totals(downloads, upload_tasks, folder_tasks, ema, now, false)
}

fn transfer_totals(
    downloads: &Map<String, Value>,
    upload_tasks: &Map<String, Value>,
    folder_tasks: &Map<String, Value>,
    ema: &mut EtaState,
    now: f64,
    live: bool,
) -> Value {
    let mut down = 0.0_f64;
    for task in downloads.values() {
        if task_status(task, &["downloading"])
            && let Some(speed) = task_float(task, "speedBytes")
        {
            down += speed;
        }
    }
    let mut up = 0.0_f64;
    for task in upload_tasks.values() {
        if task_status(task, &["running", "pending"])
            && let Some(speed) = task_float(task, "speedBytes")
        {
            up += speed;
        }
    }
    for task in folder_tasks.values() {
        if task_status(task, &["running"])
            && let Some(speed) = task_float(task, "speedBytes")
        {
            up += speed;
        }
    }
    let down_bps = down.max(0.0);
    let up_bps = up.max(0.0);

    let mut remaining = 0.0_f64;
    let mut unknown_size = false;
    for task in downloads.values() {
        let status = task.get("status").and_then(Value::as_str);
        if !matches!(status, Some("downloading" | "pending" | "getting_url")) {
            continue;
        }
        if let Some(left) = download_remaining(task) {
            remaining += left;
        } else {
            unknown_size = true;
        }
    }
    for task in upload_tasks.values() {
        if !task_status(task, &["running", "pending"]) {
            continue;
        }
        let total = task_float(task, "totalBytes")
            .or_else(|| task_float(task, "fileSize"))
            .unwrap_or(0.0);
        if total <= 0.0 {
            continue;
        }
        let uploaded = task_float(task, "uploadedBytes").unwrap_or(0.0);
        remaining += (total - uploaded).max(0.0);
    }
    for task in folder_tasks.values() {
        if !task_status(task, &["running"]) {
            continue;
        }
        let total = task_float(task, "totalBytes").unwrap_or(0.0);
        if total <= 0.0 {
            continue;
        }
        let done = task_float(task, "finishedBytes").unwrap_or(0.0)
            + task_float(task, "currentFileUploaded").unwrap_or(0.0);
        remaining += (total - done).max(0.0);
    }

    let instantaneous = down_bps + up_bps;
    let dt = (now - ema.ts).max(0.0);
    if dt >= 0.5 {
        let alpha = 1.0 - (-dt / 4.0).exp();
        if !ema.primed {
            ema.total = instantaneous;
            ema.primed = true;
        } else {
            ema.total += alpha * (instantaneous - ema.total);
        }
        ema.ts = now;
    }
    let mut smoothed = ema.total;
    if smoothed < 1.0 {
        smoothed = 0.0;
    }

    // `downloadBytes`/`uploadBytes` sum the per-task smoothed `speedBytes`, so
    // the displayed totals, card speeds and ETA divisor share one definition.
    let eta_seconds = if live {
        if unknown_size {
            None
        } else {
            live_eta(remaining, instantaneous)
        }
    } else if remaining > 0.0 && instantaneous > 0.0 {
        live_eta(remaining, instantaneous)
    } else {
        None
    };
    let remaining_text = if remaining > 0.0 {
        format_size_f64(remaining)
    } else {
        String::new()
    };
    let eta_text = if live && unknown_size {
        "剩余大小未知 · 预计计算中…".to_owned()
    } else if remaining <= 0.0 {
        "当前无进行中的任务".to_owned()
    } else if let Some(eta) = eta_seconds {
        let separator = if eta > 86400.0 * 7.0 { "" } else { " " };
        format!("剩余 {remaining_text} · 预计{separator}{}", eta_label(eta))
    } else {
        format!("剩余 {remaining_text} · 预计计算中…")
    };

    json!({
        "downloadBytes": down_bps as i64,
        "uploadBytes": up_bps as i64,
        "downloadSpeed": format_speed(down_bps),
        "uploadSpeed": format_speed(up_bps),
        "remainingBytes": remaining as i64,
        "remainingText": remaining_text,
        "etaSeconds": eta_seconds.map(|eta| eta as i64),
        "etaText": eta_text,
        "smoothedSpeedBytes": smoothed as i64,
    })
}

/// Remove only stale, direct child `.upload_tmp_*` regular files from a real
/// directory. Symlinked directories, symlinks, directories and unrelated files
/// are never followed or deleted.
pub fn cleanup_stale_upload_temps(dir: &Path, now: SystemTime) -> io::Result<usize> {
    let dir_meta = match fs::symlink_metadata(dir) {
        Ok(meta) => meta,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(err) => return Err(err),
    };
    if !dir_meta.file_type().is_dir() || dir_meta.file_type().is_symlink() {
        return Ok(0);
    }
    let mut removed = 0;
    for entry in fs::read_dir(dir)? {
        let entry = match entry {
            Ok(entry) => entry,
            Err(_) => continue,
        };
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if !name.starts_with(UPLOAD_TMP_PREFIX) {
            continue;
        }
        let path = entry.path();
        let meta = match fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(_) => continue,
        };
        if !meta.file_type().is_file() || meta.file_type().is_symlink() {
            continue;
        }
        let modified = match meta.modified() {
            Ok(modified) => modified,
            Err(_) => continue,
        };
        let age = now.duration_since(modified).unwrap_or_default();
        if age > Duration::from_secs(STALE_TMP_SECS) && fs::remove_file(&path).is_ok() {
            removed += 1;
        }
    }
    Ok(removed)
}

pub fn cleanup_dirs(download_dir: &str) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let primary = PathBuf::from(download_dir.replace('\\', "/"));
    if !primary.as_os_str().is_empty() {
        dirs.push(primary);
    }
    let tmp = PathBuf::from("/tmp");
    if !dirs.iter().any(|dir| dir == &tmp) {
        dirs.push(tmp);
    }
    dirs
}

#[cfg(test)]
mod tests {
    use super::exec::Scheduler;
    use super::*;
    use std::fs::File;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::thread;

    static SEQ: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "gyp-c5-{}-{}-{}",
            name,
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn age_file(path: &Path, seconds: u64) {
        let file = File::options().write(true).open(path).unwrap();
        file.set_modified(SystemTime::now() - Duration::from_secs(seconds))
            .unwrap();
    }

    #[test]
    fn enqueue_snapshot_fields_and_dedupe_are_thread_safe() {
        let queue = Arc::new(TransferQueue::new());
        let target = temp_dir("queue").to_string_lossy().replace('\\', "/");
        let mut handles = Vec::new();
        for _ in 0..8 {
            let queue = queue.clone();
            let target = target.clone();
            handles.push(thread::spawn(move || {
                queue.enqueue("f-parity", "parity.mp4", &target, 42)
            }));
        }
        let ids: Vec<String> = handles
            .into_iter()
            .map(|handle| handle.join().unwrap())
            .collect();
        let first = &ids[0];
        assert!(ids.iter().all(|id| id == first));
        let snapshot = queue.snapshot();
        let entries = snapshot.as_object().unwrap();
        assert_eq!(entries.len(), 1);
        let task = entries.get(first.as_str()).unwrap();
        assert_eq!(task["taskId"], json!(first));
        assert_eq!(task["fileId"], json!("f-parity"));
        assert_eq!(task["fileName"], json!("parity.mp4"));
        assert_eq!(task["targetDir"], json!(target));
        assert_eq!(task["fileSize"], json!(42));
        assert_eq!(task["status"], json!("pending"));
        assert_eq!(task["total"], json!("42 B"));
        assert!(task["path"].as_str().unwrap().ends_with("/parity.mp4"));

        let other = queue.enqueue("f-other", "a/b:c.mp4", &target, 0);
        assert_ne!(&other, first);
        let snapshot = queue.snapshot();
        assert_eq!(snapshot.as_object().unwrap().len(), 2);
        assert_eq!(snapshot[other.as_str()]["fileName"], json!("a_b_c.mp4"));
        assert_eq!(snapshot[other.as_str()]["total"], json!("--"));
        fs::remove_dir_all(&target).unwrap();
    }

    #[test]
    fn cleanup_removes_only_stale_regular_upload_tmp_files() {
        let dir = temp_dir("cleanup");
        let stale = dir.join(".upload_tmp_stale");
        let fresh = dir.join(".upload_tmp_fresh");
        let normal = dir.join("movie.mp4.part");
        let tmp_dir = dir.join(".upload_tmp_directory");
        for path in [&stale, &fresh, &normal] {
            fs::write(path, b"partial").unwrap();
        }
        fs::create_dir(&tmp_dir).unwrap();
        age_file(&stale, 7200);
        age_file(&normal, 7200);
        let outside = temp_dir("outside").join("secret.txt");
        fs::write(&outside, b"keep").unwrap();
        let now = SystemTime::now();
        let removed = cleanup_stale_upload_temps(&dir, now).unwrap();
        assert_eq!(removed, 1);
        assert!(!stale.exists());
        assert!(fresh.exists());
        assert!(normal.exists());
        assert!(tmp_dir.is_dir());
        fs::remove_dir_all(&dir).unwrap();
        fs::remove_dir_all(outside.parent().unwrap()).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn cleanup_rejects_symlinks_and_symlinked_directories() {
        use std::os::unix::fs::symlink;
        let dir = temp_dir("links");
        let outside_dir = temp_dir("outside-links");
        let outside_file = outside_dir.join("outside.dat");
        fs::write(&outside_file, b"keep-outside").unwrap();
        age_file(&outside_file, 7200);
        let file_link = dir.join(".upload_tmp_link");
        symlink(&outside_file, &file_link).unwrap();
        let dir_link = dir.join(".upload_tmp_dirlink");
        symlink(&outside_dir, &dir_link).unwrap();
        assert_eq!(
            cleanup_stale_upload_temps(&dir, SystemTime::now()).unwrap(),
            0
        );
        assert!(fs::symlink_metadata(&file_link).is_ok());
        assert!(fs::symlink_metadata(&outside_file).is_ok());

        let linked_root = temp_dir("linked-root-parent").join("linked-root");
        symlink(&dir, &linked_root).unwrap();
        assert_eq!(
            cleanup_stale_upload_temps(&linked_root, SystemTime::now()).unwrap(),
            0
        );
        fs::remove_dir_all(&dir).unwrap();
        fs::remove_dir_all(&outside_dir).unwrap();
        fs::remove_dir_all(linked_root.parent().unwrap()).unwrap();
    }

    fn object_map(value: Value) -> Map<String, Value> {
        value.as_object().cloned().unwrap_or_default()
    }

    #[test]
    fn legacy_speed_eta_and_size_formatting_boundaries() {
        // Values captured from a422a06 downloader.py / web_server.py.
        for (speed, text) in [
            (0.0, "0 KB/s"),
            (-5.0, "0 KB/s"),
            (1.0, "1 B/s"),
            (999.9, "999 B/s"),
            (1023.9, "1023 B/s"),
            (1024.0, "1.0 KB/s"),
            (1536.0, "1.5 KB/s"),
            (1024.0 * 1024.0, "1.0 MB/s"),
            (1.5 * 1024.0 * 1024.0, "1.5 MB/s"),
            (1024.0 * 1024.0 * 1024.0, "1.00 GB/s"),
            (1.25 * 1024.0 * 1024.0 * 1024.0, "1.25 GB/s"),
        ] {
            assert_eq!(format_speed(speed), text, "speed {speed}");
        }
        for (seconds, text) in [
            (0.0, "1 秒"),
            (0.4, "1 秒"),
            (1.0, "1 秒"),
            (45.0, "45 秒"),
            (59.9, "59 秒"),
            (60.0, "1 分钟"),
            (90.0, "1 分 30 秒"),
            (3599.0, "59 分 59 秒"),
            (3600.0, "1 小时"),
            (3661.0, "1 小时 1 分"),
            (86400.0, "24 小时"),
            (604800.0, "168 小时"),
        ] {
            assert_eq!(format_eta(seconds), text, "eta {seconds}");
        }
        for (bytes, text) in [
            (0.0, "--"),
            (0.4, "0.4 B"),
            (3.5, "3.5 B"),
            (500.0, "500.0 B"),
            (1023.999, "1023.999 B"),
            (1024.0, "1.0 KB"),
            (1024.0 * 1024.0, "1.0 MB"),
            (1024.0 * 1024.0 * 1024.0, "1.00 GB"),
            (1000.0 / 3.0, "333.3333333333333 B"),
            (0.0001, "0.0001 B"),
            (0.00001, "1e-05 B"),
            (0.000015, "1.5e-05 B"),
        ] {
            assert_eq!(format_size_f64(bytes), text, "size {bytes}");
        }
    }

    #[test]
    fn download_snapshot_uses_exact_bytes_and_one_speed_even_after_rate_change() {
        let mut ema = EtaState::default();
        let mut tasks = json!({"a":{"status":"downloading", "fileSize":7634304369_u64, "downloadedBytes":6453188362_u64, "percent":84, "speedBytes":51200000.0}});
        let mut sample = |tasks: &Value, now| {
            compute_download_snapshot(
                tasks.as_object().unwrap().clone(),
                &Map::new(),
                &Map::new(),
                &mut ema,
                now,
            )
        };
        let first = sample(&tasks, 1000.0);
        assert_eq!(first["downloadSpeed"], "48.8 MB/s");
        tasks["a"]["speedBytes"] = json!(18.8 * 1048576.0);
        let second = sample(&tasks, 1001.5);
        assert_eq!(second["remainingBytes"], 1181116007);
        assert_eq!(second["remainingText"], "1.10 GB");
        assert_eq!(second["downloadSpeed"], "18.8 MB/s");
        assert_eq!(second["downloads"]["a"]["speed"], second["downloadSpeed"]);
        assert_ne!(second["smoothedSpeedBytes"], second["downloadBytes"]);
        assert_eq!(second["etaSeconds"], 59);
        assert_eq!(second["downloads"]["a"]["eta"], "59 秒");
        tasks["a"]["downloadedBytes"] = json!(7634304368_u64);
        let last = sample(&tasks, 1003.0);
        assert_eq!(last["remainingBytes"], 1);
        assert_eq!(last["downloads"]["a"]["eta"], "1 秒");
        tasks["a"]["fileSize"] = json!(0);
        let unknown = sample(&tasks, 1004.0);
        assert!(unknown["etaSeconds"].is_null());
        assert_eq!(unknown["downloads"]["a"]["eta"], "--");
        assert_ne!(unknown["etaText"], "当前无进行中的任务");
        for status in ["paused", "failed", "completed", "cancelled"] {
            tasks["a"]["status"] = json!(status);
            let inactive = sample(&tasks, 1005.0);
            assert_eq!(inactive["downloadBytes"], 0);
            assert_eq!(inactive["downloads"]["a"]["eta"], "--");
            assert_eq!(inactive["remainingBytes"], 0);
        }
    }

    #[test]
    fn download_snapshot_sums_active_tasks_and_resumed_queue_without_stale_eta() {
        let tasks = json!({
            "a": {"status":"downloading", "fileSize":10000, "downloadedBytes":9000, "speedBytes":200.0},
            "b": {"status":"downloading", "fileSize":8000, "downloadedBytes":4000, "speedBytes":800.0},
            "c": {"status":"pending", "fileSize":10000, "downloadedBytes":5000, "speedBytes":300.0},
            "d": {"status":"paused", "fileSize":10000, "speedBytes":200.0}
        });
        let snapshot = compute_download_snapshot(
            tasks.as_object().unwrap().clone(),
            &Map::new(),
            &Map::new(),
            &mut EtaState::default(),
            1000.0,
        );
        assert_eq!(snapshot["downloadBytes"], 1000);
        assert_eq!(snapshot["remainingBytes"], 10000);
        assert_eq!(snapshot["etaSeconds"], 10);
        assert_eq!(snapshot["downloads"]["a"]["eta"], "5 秒");
        assert_eq!(snapshot["downloads"]["b"]["eta"], "5 秒");
        assert_eq!(snapshot["downloads"]["c"]["eta"], "--");
    }

    #[test]
    fn summary_empty_and_idle_never_fabricates_speed_or_eta() {
        let mut ema = EtaState::default();
        let summary =
            compute_transfer_summary(&Map::new(), &Map::new(), &Map::new(), &mut ema, 1000.0);
        assert_eq!(
            summary,
            json!({
                "downloadBytes": 0,
                "uploadBytes": 0,
                "downloadSpeed": "0 KB/s",
                "uploadSpeed": "0 KB/s",
                "remainingBytes": 0,
                "remainingText": "",
                "etaSeconds": null,
                "etaText": "当前无进行中的任务",
                "smoothedSpeedBytes": 0,
            })
        );
        // Unknown size/speed cannot produce an ETA.
        let downloads = object_map(json!({
            "a": {"status": "downloading", "fileSize": 1000, "percent": 50, "speedBytes": 0.0}
        }));
        let summary = compute_transfer_summary(
            &downloads,
            &Map::new(),
            &Map::new(),
            &mut EtaState::default(),
            1000.0,
        );
        assert_eq!(summary["remainingBytes"], json!(500));
        assert_eq!(summary["remainingText"], json!("500.0 B"));
        assert_eq!(summary["etaSeconds"], Value::Null);
        assert_eq!(summary["etaText"], json!("剩余 500.0 B · 预计计算中…"));
        assert_eq!(summary["smoothedSpeedBytes"], json!(0));
    }

    #[test]
    fn summary_matches_legacy_mixed_downloads_uploads_and_folder_partial() {
        let downloads = object_map(json!({
            "a": {"status": "downloading", "fileSize": 1000, "percent": 50, "speedBytes": 100.0},
            "b": {"status": "pending", "fileSize": 2000, "percent": 0},
            "c": {"status": "completed", "fileSize": 999, "percent": 100, "speedBytes": 999.0},
            "d": {"status": "cancelled", "fileSize": 888, "speedBytes": 888.0},
            "e": {"status": "failed", "fileSize": 777, "speedBytes": 777.0},
            "f": {"status": "getting_url", "fileSize": 500, "speedBytes": 12.0}
        }));
        let uploads = object_map(json!({
            "u": {"status": "running", "totalBytes": 1000, "uploadedBytes": 400, "speedBytes": 50.0},
            "up": {"status": "pending", "totalBytes": 300, "uploadedBytes": 0},
            "uc": {"status": "completed", "totalBytes": 999, "uploadedBytes": 0, "speedBytes": 500.0},
            "uf": {"status": "failed", "totalBytes": 999, "uploadedBytes": 0, "speedBytes": 500.0}
        }));
        let folders = object_map(json!({
            "f": {"status": "running", "totalBytes": 1000, "finishedBytes": 200, "currentFileUploaded": 300, "speedBytes": 100.0},
            "g": {"status": "completed", "totalBytes": 500, "finishedBytes": 0, "speedBytes": 700.0},
            "h": {"status": "scanning", "totalBytes": 500, "finishedBytes": 0, "speedBytes": 700.0}
        }));
        let summary = compute_transfer_summary(
            &downloads,
            &uploads,
            &folders,
            &mut EtaState::default(),
            1000.0,
        );
        assert_eq!(
            summary,
            json!({
                "downloadBytes": 100,
                "uploadBytes": 150,
                "downloadSpeed": "100 B/s",
                "uploadSpeed": "150 B/s",
                "remainingBytes": 4400,
                "remainingText": "4.3 KB",
                "etaSeconds": 17,
                "etaText": "剩余 4.3 KB · 预计 17 秒",
                "smoothedSpeedBytes": 250,
            })
        );
    }

    #[test]
    fn summary_ema_follows_legacy_four_second_constant_and_eta_text_branches() {
        let mut ema = EtaState::default();
        let mut downloads = object_map(json!({
            "a": {"status": "downloading", "fileSize": 100000, "percent": 0, "speedBytes": 100.0}
        }));
        let snap = |downloads: &Map<String, Value>, ema: &mut EtaState, now: f64| {
            compute_transfer_summary(downloads, &Map::new(), &Map::new(), ema, now)
        };
        let first = snap(&downloads, &mut ema, 1000.0);
        assert_eq!(first["smoothedSpeedBytes"], json!(100));
        assert_eq!(first["etaSeconds"], json!(1000));
        assert_eq!(first["etaText"], json!("剩余 97.7 KB · 预计 16 分 40 秒"));

        downloads["a"]["speedBytes"] = json!(300.0);
        let second = snap(&downloads, &mut ema, 1001.0);
        assert_eq!(second["downloadBytes"], json!(300));
        // The legacy 4 s EMA stays available as telemetry...
        assert_eq!(second["smoothedSpeedBytes"], json!(144));
        // ...while the displayed ETA uses the same smoothed speed as the
        // displayed total/cards (`speedBytes` is already window smoothed).
        assert_eq!(second["etaSeconds"], json!(333));
        assert_eq!(second["etaText"], json!("剩余 97.7 KB · 预计 5 分 33 秒"));

        // Polls faster than 0.5 s reuse the legacy EMA value, but the visible
        // speed (and therefore the ETA) never invents progress from stale data.
        downloads["a"]["speedBytes"] = json!(0.0);
        let rapid = snap(&downloads, &mut ema, 1001.2);
        assert_eq!(rapid["downloadBytes"], json!(0));
        assert_eq!(rapid["smoothedSpeedBytes"], json!(144));
        assert_eq!(rapid["etaSeconds"], Value::Null);
        assert_eq!(rapid["etaText"], json!("剩余 97.7 KB · 预计计算中…"));

        let decayed = snap(&downloads, &mut ema, 1002.2);
        assert_eq!(decayed["smoothedSpeedBytes"], json!(106));
        assert_eq!(decayed["etaSeconds"], Value::Null);

        let mut zero = None;
        for step in 0..20 {
            let now = 1002.2 + 4.0 * (step + 1) as f64;
            let result = snap(&downloads, &mut ema, now);
            if result["smoothedSpeedBytes"] == json!(0) {
                assert_eq!(result["etaSeconds"], Value::Null);
                assert_eq!(result["etaText"], json!("剩余 97.7 KB · 预计计算中…"));
                zero = Some(now);
                break;
            }
        }
        assert!(zero.is_some(), "EMA must decay to zero below 1 B/s");
    }

    #[test]
    fn summary_reports_overlong_eta_boundary_like_legacy() {
        let downloads = object_map(json!({
            "a": {"status": "downloading", "fileSize": 60480000, "percent": 0, "speedBytes": 100.0}
        }));
        let exact = compute_transfer_summary(
            &downloads,
            &Map::new(),
            &Map::new(),
            &mut EtaState::default(),
            1000.0,
        );
        assert_eq!(exact["etaSeconds"], json!(604800));
        assert_eq!(exact["etaText"], json!("剩余 57.7 MB · 预计 168 小时"));

        let downloads = object_map(json!({
            "a": {"status": "downloading", "fileSize": 1000000000000_i64, "percent": 0, "speedBytes": 100.0}
        }));
        let over = compute_transfer_summary(
            &downloads,
            &Map::new(),
            &Map::new(),
            &mut EtaState::default(),
            1000.0,
        );
        assert_eq!(over["remainingText"], json!("931.32 GB"));
        assert_eq!(over["etaText"], json!("剩余 931.32 GB · 预计时间过长"));
    }

    #[test]
    fn summary_totals_share_smoothed_task_speeds_across_membership_changes() {
        let mut ema = EtaState::default();
        let mut downloads = object_map(json!({
            "a": {"status": "downloading", "fileSize": 10240, "downloadedBytes": 0, "speedBytes": 2048.0},
            "b": {"status": "downloading", "fileSize": 10240, "downloadedBytes": 0, "speedBytes": 3072.0}
        }));
        let snapshot = |downloads: &Map<String, Value>, ema: &mut EtaState, now: f64| {
            compute_download_snapshot(downloads.clone(), &Map::new(), &Map::new(), ema, now)
        };
        let first = snapshot(&downloads, &mut ema, 1000.0);
        // Top total = sum of the already-smoothed card speeds (same口径).
        assert_eq!(first["downloadBytes"], json!(5120));
        assert_eq!(first["downloadSpeed"], json!("5.0 KB/s"));
        assert_eq!(first["downloads"]["a"]["speed"], json!("2.0 KB/s"));
        assert_eq!(first["downloads"]["b"]["speed"], json!("3.0 KB/s"));
        assert_eq!(first["downloads"]["a"]["eta"], json!("5 秒"));
        assert_eq!(first["downloads"]["b"]["eta"], json!("3 秒"));
        assert_eq!(first["etaSeconds"], json!(4));
        assert_eq!(first["etaText"], json!("剩余 20.0 KB · 预计 4 秒"));

        // Joining task c raises both the card sum and ETA divisor.
        downloads.insert(
            "c".to_owned(),
            json!({"status": "downloading", "fileSize": 10240, "downloadedBytes": 0, "speedBytes": 1024.0}),
        );
        let joined = snapshot(&downloads, &mut ema, 1001.5);
        assert_eq!(joined["downloadBytes"], json!(6144));
        assert_eq!(joined["downloadSpeed"], json!("6.0 KB/s"));
        assert_eq!(joined["etaSeconds"], json!(5));

        // Pausing b immediately removes its contribution (no stale speed).
        downloads["b"]["status"] = json!("paused");
        downloads["b"]["speed"] = json!("已暂停");
        downloads["b"]["speedBytes"] = json!(0.0);
        let paused = snapshot(&downloads, &mut ema, 1003.0);
        assert_eq!(paused["downloadBytes"], json!(3072));
        assert_eq!(paused["downloadSpeed"], json!("3.0 KB/s"));
        assert_eq!(paused["downloads"]["b"]["eta"], json!("--"));
        assert_eq!(paused["etaSeconds"], json!(6));

        // Completing c leaves a only, then all inactive drops to zero.
        downloads["c"]["status"] = json!("completed");
        downloads["c"]["speedBytes"] = json!(0.0);
        let completed = snapshot(&downloads, &mut ema, 1004.5);
        assert_eq!(completed["downloadBytes"], json!(2048));
        assert_eq!(completed["downloadSpeed"], json!("2.0 KB/s"));
        assert_eq!(completed["etaSeconds"], json!(5));
        downloads["a"]["status"] = json!("cancelled");
        downloads["a"]["speedBytes"] = json!(0.0);
        let idle = snapshot(&downloads, &mut ema, 1006.0);
        assert_eq!(idle["downloadBytes"], json!(0));
        assert_eq!(idle["downloadSpeed"], json!("0 KB/s"));
        assert_eq!(idle["etaSeconds"], Value::Null);
        assert_eq!(idle["etaText"], json!("当前无进行中的任务"));
    }

    #[test]
    fn summary_ignores_terminal_tasks_after_restart_recovery() {
        let dir = temp_dir("summary-restart");
        let store = dir.join("transfer_queue.json");
        let out = dir.join("out");
        fs::create_dir_all(&out).unwrap();
        let out_dir = out.to_str().unwrap().replace('\\', "/");
        let persisted = json!({
            "version": QUEUE_STORE_VERSION,
            "seq": 1,
            "protected": [],
            "managed": [],
            "delivered": {},
            "publishing": {},
            "tasks": {
                "t_down": {
                    "taskId": "t_down",
                    "seq": 1,
                    "fileId": "f-down",
                    "fileName": "down.bin",
                    "status": "downloading",
                    "percent": 40,
                    "fileSize": 1024,
                    "downloaded": "--",
                    "total": "1.0 KB",
                    "path": format!("{out_dir}/down.bin"),
                    "targetDir": out_dir,
                    "startTime": 1700000000.0,
                    "finishTime": null,
                    "hasError": false
                }
            }
        });
        fs::write(&store, serde_json::to_vec_pretty(&persisted).unwrap()).unwrap();
        let queue = Arc::new(TransferQueue::open(store));
        assert_eq!(queue.snapshot()["t_down"]["status"], json!("failed"));
        let exec = Scheduler::unavailable(queue, 1);
        let summary = exec.transfer_summary(&Map::new(), &Map::new(), 1000.0);
        assert_eq!(summary["remainingBytes"], json!(0));
        assert_eq!(summary["etaSeconds"], Value::Null);
        assert_eq!(summary["etaText"], json!("当前无进行中的任务"));
        assert_eq!(summary["downloadBytes"], json!(0));
        assert_eq!(summary["smoothedSpeedBytes"], json!(0));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn summary_counts_queued_download_and_cancel_clears_it() {
        let dir = temp_dir("summary-queue");
        let target = dir.to_string_lossy().replace('\\', "/");
        let queue = Arc::new(TransferQueue::new());
        let id = queue.enqueue("f-q", "queued.bin", &target, 4096);
        let exec = Scheduler::unavailable(queue, 1);
        let pending = exec.transfer_summary(&Map::new(), &Map::new(), 1000.0);
        assert_eq!(pending["remainingBytes"], json!(4096));
        assert_eq!(pending["remainingText"], json!("4.0 KB"));
        assert_eq!(pending["etaSeconds"], Value::Null);
        assert_eq!(pending["etaText"], json!("剩余 4.0 KB · 预计计算中…"));
        assert!(exec.cancel(&id));
        let cancelled = exec.transfer_summary(&Map::new(), &Map::new(), 1000.0);
        assert_eq!(cancelled["remainingBytes"], json!(0));
        assert_eq!(cancelled["etaText"], json!("当前无进行中的任务"));
        fs::remove_dir_all(&dir).unwrap();
    }
}
