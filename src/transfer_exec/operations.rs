use super::*;
use std::collections::{HashSet, VecDeque};

/// One file or folder item submitted to `/api/batch-download-task`.
#[derive(Clone, Debug)]
pub struct BatchItem {
    pub file_id: String,
    pub file_name: String,
    pub res_type: i64,
    pub file_size: i64,
}

const MAX_BATCH_ITEMS: usize = 10_000;
const MAX_BATCH_FOLDERS: usize = 1024;
const MAX_BATCH_PATH: usize = 4096;

type PendingFile = (String, String, i64);
type PendingFolder = (String, String);

#[derive(Default)]
struct BatchOutcome {
    ids: Vec<String>,
    skipped: usize,
}

struct CloudChild {
    id: String,
    name: String,
    res_type: i64,
    size: i64,
}

#[derive(Clone, PartialEq)]
pub(crate) struct Receipt {
    len: u64,
    modified: SystemTime,
    #[cfg(unix)]
    identity: (u64, u64),
    #[cfg(windows)]
    identity: [u64; 3],
}

impl Receipt {
    /// Durable receipt encoding; never stores the path, only identity fields.
    pub(crate) fn to_json(&self) -> Option<Value> {
        let stamp = self.modified.duration_since(UNIX_EPOCH).ok()?;
        let mut identity = Map::new();
        #[cfg(unix)]
        identity.insert("unix".into(), json!([self.identity.0, self.identity.1]));
        #[cfg(windows)]
        identity.insert("windows".into(), json!(self.identity));
        Some(json!({
            "len": self.len,
            "secs": stamp.as_secs(),
            "nanos": stamp.subsec_nanos(),
            "identity": Value::Object(identity),
        }))
    }

    pub(crate) fn from_json(value: &Value) -> Option<Self> {
        let object = value.as_object()?;
        let len = object.get("len")?.as_u64()?;
        let secs = object.get("secs")?.as_u64()?;
        let nanos = u32::try_from(object.get("nanos")?.as_u64()?).ok()?;
        let modified = UNIX_EPOCH.checked_add(std::time::Duration::new(secs, nanos))?;
        let identity = object.get("identity")?;
        #[cfg(unix)]
        let identity = {
            let pair = identity.get("unix")?.as_array()?;
            if pair.len() != 2 {
                return None;
            }
            (pair.first()?.as_u64()?, pair.get(1)?.as_u64()?)
        };
        #[cfg(windows)]
        let identity = {
            let items = identity.get("windows")?.as_array()?;
            if items.len() != 3 {
                return None;
            }
            let mut out = [0u64; 3];
            for (slot, item) in out.iter_mut().zip(items) {
                *slot = item.as_u64()?;
            }
            out
        };
        Some(Self {
            len,
            modified,
            identity,
        })
    }

    pub(crate) fn capture(path: &Path) -> Option<Self> {
        let meta = fs::symlink_metadata(path).ok()?;
        if !meta.file_type().is_file() {
            return None;
        }
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        Some(Self {
            len: meta.len(),
            modified: meta.modified().ok()?,
            #[cfg(unix)]
            identity: (meta.dev(), meta.ino()),
            #[cfg(windows)]
            identity: file_id(path)?,
        })
    }

    /// Only interrupted writes may advance a receipt. Never accept replacement or truncation.
    #[cfg(any(unix, windows))]
    pub(crate) fn advanced(&self, current: &Self, segmented: bool) -> bool {
        self.identity == current.identity
            && current.modified >= self.modified
            && (current.len > self.len || (segmented && current.len == self.len))
    }

    /// Size recorded at publish time; used to restore completed snapshots.
    pub(crate) fn len(&self) -> u64 {
        self.len
    }

    /// True only when the current file at `path` is still the exact delivered file.
    pub(crate) fn matches(&self, path: &Path) -> bool {
        Self::capture(path).as_ref() == Some(self)
    }
}

// std::os::windows::fs::MetadataExt::file_index is not stable yet.
#[cfg(windows)]
fn file_id(path: &Path) -> Option<[u64; 3]> {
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
    let file = fs::File::open(path).ok()?;
    let mut info = [0u64; 3];
    // SAFETY: FileIdInfo (18) writes a FILE_ID_INFO (64-bit volume + 128-bit ID)
    // into an aligned 24-byte buffer while the borrowed handle remains live.
    let ok = unsafe {
        GetFileInformationByHandleEx(file.as_raw_handle(), 18, info.as_mut_ptr().cast(), 24)
    };
    (ok != 0).then_some(info)
}

fn live(task: &Value) -> bool {
    !TERMINAL_STATUSES.contains(&task["status"].as_str().unwrap_or_default())
}

impl Scheduler {
    pub fn snapshot(&self) -> Value {
        self.queue.snapshot()
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn batch(
        &self,
        items: &[(String, String, i64)],
        dir: &str,
        policy: &str,
    ) -> Result<Value, &'static str> {
        // D46/G-03R: legacy `_resolve_conflict_filename` treats every unknown
        // policy as `overwrite` instead of rejecting the batch.
        let policy = normalize_conflict_policy(policy);
        let dir = normalize_target_dir(dir);
        let mut outcome = BatchOutcome::default();
        self.enqueue_files(&[(dir, items.to_vec())], policy, &mut outcome)?;
        self.schedule();
        Ok(json!({
            "success":true,
            "queuedCount":outcome.ids.len(),
            "skippedCount":outcome.skipped,
            "taskIds":outcome.ids,
            "expandingFolders":false
        }))
    }

    fn enqueue_files(
        &self,
        groups: &[(String, Vec<PendingFile>)],
        policy: &str,
        outcome: &mut BatchOutcome,
    ) -> Result<(), &'static str> {
        let mut state = self.lock();
        let before = state.seq;
        // No worker can observe reservations until the entire batch is durable.
        let result = (|| {
            let mut index = Reservations::new(&state);
            for (dir, files) in groups {
                for file in files {
                    index.enqueue_one(&mut state, dir, file, policy, outcome)?;
                }
            }
            if !state.commit() {
                return Err("下载队列保存失败");
            }
            Ok(())
        })();
        if result.is_err() {
            state
                .tasks
                .retain(|_, t| t["seq"].as_u64().is_none_or(|seq| seq <= before));
            let QueueState {
                protected, tasks, ..
            } = &mut *state;
            protected.retain(|id| tasks.contains_key(id));
            state.rollback_ready(before);
            state.seq = before;
        }
        result
    }

    async fn list_folder(&self, folder_id: &str) -> Result<Vec<Value>, String> {
        let Some(lister) = self.folder_lister.clone() else {
            return Err("云端客户端不可用".to_owned());
        };
        lister(folder_id.to_owned()).await
    }

    /// `/api/batch-download-task`: top-level files plus `resType == 2` folders.
    /// Enumerate a bounded tree before reserving any tasks. No detached producers.
    pub async fn batch_download(
        &self,
        items: &[BatchItem],
        dir: &str,
        policy: &str,
    ) -> Result<Value, &'static str> {
        // D46/G-03R: unknown policy falls back to `overwrite` (legacy).
        let policy = normalize_conflict_policy(policy);
        let base_dir = normalize_target_dir(dir);
        let mut count = items.len();
        if count > MAX_BATCH_ITEMS {
            return Err("批量下载条目过多");
        }
        let mut files = Vec::new();
        let mut folders = VecDeque::new();
        let mut visited = HashSet::new();
        for item in items {
            let fid = item.file_id.trim();
            let fname = item.file_name.trim();
            if fid.is_empty() || fname.is_empty() {
                return Err("下载条目缺少标识或名称");
            }
            match item.res_type {
                2 => {
                    if fname == "保险箱" {
                        continue;
                    }
                    let segment = safe_segment(fname).ok_or("下载目录名称无效")?;
                    if visited.insert(fid.to_owned()) {
                        folders.push_back((fid.to_owned(), join_child_dir(&base_dir, &segment)));
                    }
                }
                1 => files.push((fid.to_owned(), fname.to_owned(), item.file_size)),
                _ => return Err("仅支持带 fileId 和 fileName 的文件或文件夹"),
            }
        }
        if !folders.is_empty() && self.folder_lister.is_none() {
            return Err("云端客户端不可用");
        }
        let mut outcome = BatchOutcome::default();
        let mut groups = vec![(base_dir.clone(), files)];
        let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
        while let Some((folder_id, local_dir)) = folders.pop_front() {
            if visited.len() > MAX_BATCH_FOLDERS || local_dir.len() > MAX_BATCH_PATH {
                return Err("批量下载目录过多或路径过长");
            }
            let children = tokio::time::timeout_at(deadline, self.list_folder(&folder_id))
                .await
                .map_err(|_| "列举下载目录超时")?
                .map_err(|e| {
                    if e == "云端客户端不可用" {
                        "云端客户端不可用"
                    } else {
                        "列举下载目录失败，整批未提交"
                    }
                })?;
            count = count.saturating_add(children.len());
            if count > MAX_BATCH_ITEMS {
                return Err("批量下载条目过多");
            }
            let (child_files, child_folders) =
                collect_children(&children, &local_dir, &mut visited);
            groups.push((local_dir, child_files));
            folders.extend(child_folders);
        }
        self.enqueue_files(&groups, policy, &mut outcome)?;
        self.schedule();
        self.log(
            "INFO",
            "download",
            &format!(
                "📦 批量提交下载任务: 已加入排队 {} 个文件",
                outcome.ids.len()
            ),
            &format!("跳过已存在: {} | 目标目录: {base_dir}", outcome.skipped),
        );
        Ok(json!({
            "success":true,
            "queuedCount":outcome.ids.len(),
            "skippedCount":outcome.skipped,
            "taskIds":outcome.ids,
            "expandingFolders":false
        }))
    }

    /// D46/G-04/G-07: `None` clears every terminal status (completed, failed,
    /// cancelled), matching legacy `clear_completed_tasks`. Active tasks stay
    /// protected from clear-completed. Explicit `Some(id)` can delete any
    /// existing task: queued, getting_url, downloading, paused, completed,
    /// failed or cancelled. D58: paused tasks always remove their resumable
    /// half-product. D91: deleting an active task cancels its worker token and
    /// removes the row under the same queue lock so a late worker exit cannot
    /// resurrect it or touch another task; `deleteFile` cleans only this task's
    /// unpublished temporary artifacts, never an unrelated target file.
    ///
    /// `deleteFile` result contract: `fileDeleted`/`filesDeleted` count tasks
    /// whose owned temporary artifact or receipt-verified delivered target was
    /// actually removed (or provably existed and was already cleaned by the
    /// cancelled worker). `fileDeleteStatus` distinguishes `deleted`, `cleaned`,
    /// `partial`, `none`, `skipped`, `failed` and `not_requested`, and
    /// `fileDeleteReason`/`reason` carries a concrete Chinese reason whenever
    /// the requested deletion did not fully happen. Unsafe targets (pre-existing
    /// active/failed targets, receipt mismatch/missing, another live task on the
    /// same path, permission/type errors) are never blindly removed.
    pub fn remove(&self, id: Option<&str>, delete_file: bool) -> Value {
        let mut s = self.lock();
        let keys: Vec<_> = s
            .tasks
            .iter()
            .filter(|(k, t)| match id {
                Some(id) => *k == id,
                None => {
                    !s.active.contains_key(*k)
                        && TERMINAL_STATUSES.contains(&t["status"].as_str().unwrap_or_default())
                }
            })
            .map(|(k, _)| k.clone())
            .collect();
        let multi = keys.len() > 1;
        let mut files = 0usize;
        let mut artifacts_deleted = 0usize;
        let mut targets_deleted = 0usize;
        let mut cleaned_tasks = 0usize;
        let mut missing_tasks = 0usize;
        let mut failed_tasks = 0usize;
        let mut skipped_tasks = 0usize;
        let mut partial_tasks = 0usize;
        let mut any_physical_deleted = false;
        let mut cleanup_occurred = false;
        let mut reasons: Vec<String> = Vec::new();
        let mut errors: Vec<String> = Vec::new();
        let mut removed_names: Vec<String> = Vec::new();
        for key in &keys {
            let active_token = s.active.get(key).cloned();
            let status = s
                .tasks
                .get(key)
                .and_then(|t| t["status"].as_str())
                .unwrap_or_default()
                .to_owned();
            // Forget the ready entry before dropping the row (it reads the
            // task's persisted sequence). A queued task must never be started
            // after the user deleted it.
            s.forget_ready(key);
            let task = s.tasks.remove(key).expect("selected under queue lock");
            let task_name = task["fileName"].as_str().unwrap_or(key).to_string();
            removed_names.push(task_name.clone());
            s.pausing.remove(key);
            if let Some(token) = active_token {
                token.cancel();
            }
            s.protected.remove(key);
            let managed = s.managed.remove(key);
            s.publishing.remove(key);
            let receipt = s.delivered.remove(key);
            if managed && status == "completed" {
                s.detached.insert(key.clone(), false);
            }
            let Some(path) = task["path"].as_str().map(Path::new) else {
                continue;
            };
            let other_live_same_path = s
                .tasks
                .values()
                .any(|t| live(t) && t["path"] == task["path"]);
            let file_id = task["fileId"].as_str().unwrap_or_default();
            let part = part_path(path, key, file_id);
            let base = path.to_string_lossy().to_string();
            let part_seen = s.part_seen.remove(key);
            let had_part_evidence = task_had_part_evidence(&task, &status, part_seen);

            let mut cleanup = CleanupOutcome::default();
            let include_legacy = !other_live_same_path;
            // Only the task's deterministic `.part` + sidecar are always safe
            // to remove. Shared legacy `.aria2`/`.tmp` siblings are withheld
            // while another live task owns the same target path. D58: paused
            // tasks always clean their half-product regardless of `deleteFile`
            // (the task row is gone and cannot resume).
            let needs_cleanup = status == "paused" || delete_file;
            if needs_cleanup {
                cleanup_occurred = true;
                cleanup_task_artifacts(&part, &base, include_legacy, &mut cleanup);
            }

            let mut owned_deleted = cleanup.artifacts_removed > 0;
            let mut cleaned_before = false;
            let mut target_deleted_here = false;
            let mut target_preserved = false;
            let mut skipped_unsafe = false;
            let mut had_missing_target = false;
            let mut shared_legacy_preserved = false;
            let mut task_reasons: Vec<String> = Vec::new();
            let mut task_errors = cleanup.errors.clone();

            if needs_cleanup
                && cleanup.artifacts_existed == 0
                && cleanup.failed == 0
                && had_part_evidence
            {
                // The cancelled worker (or a previous cleanup) unlinked the
                // task-owned part first: it provably existed and is now clean.
                cleaned_before = true;
            }
            artifacts_deleted += cleanup.artifacts_removed;
            any_physical_deleted |= cleanup.artifacts_removed > 0;
            if cleanup.legacy_skipped && other_live_same_path && delete_file {
                shared_legacy_preserved = true;
                task_reasons
                    .push("存在其它使用相同目标路径的任务，已保留共享的旧版控制文件".into());
            }

            if status == "completed" && delete_file {
                if other_live_same_path {
                    skipped_unsafe = true;
                    task_reasons.push("存在其它使用相同目标路径的任务，未删除目标文件".into());
                } else {
                    match receipt {
                        None => {
                            skipped_unsafe = true;
                            task_reasons.push(
                                "缺少已交付文件校验凭据，无法确认目标文件归属，未删除".into(),
                            );
                        }
                        Some(receipt) => match fs::symlink_metadata(path) {
                            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                                had_missing_target = true;
                                task_reasons.push("目标文件已不存在，无可删除的已交付文件".into());
                            }
                            Err(error) => {
                                task_errors.push(format!(
                                    "读取目标文件信息失败: {}",
                                    describe_io_error(&error)
                                ));
                            }
                            Ok(meta) if !meta.file_type().is_file() => {
                                skipped_unsafe = true;
                                task_reasons
                                    .push("目标路径不是普通文件，无法确认归属，未删除".into());
                            }
                            Ok(_) => match Receipt::capture(path) {
                                Some(current) if current == receipt => {
                                    match fs::remove_file(path) {
                                        Ok(()) => {
                                            target_deleted_here = true;
                                            targets_deleted += 1;
                                            any_physical_deleted = true;
                                            if managed {
                                                s.detached.insert(key.clone(), true);
                                            }
                                        }
                                        Err(error) => task_errors.push(format!(
                                            "删除目标文件失败: {}",
                                            describe_io_error(&error)
                                        )),
                                    }
                                }
                                Some(_) => {
                                    skipped_unsafe = true;
                                    task_reasons.push(
                                        "目标文件已被修改或替换，无法确认归属，未删除".into(),
                                    );
                                }
                                None => task_errors
                                    .push("读取目标文件信息失败，无法确认归属，未删除".into()),
                            },
                        },
                    }
                }
            } else if delete_file && status != "completed" {
                // An unpublished active/paused/failed/cancelled task never owns
                // the visible target path: it may be a pre-existing file or an
                // overwrite destination that was never published. Never delete
                // it blindly; report why when the user asked for it.
                match fs::symlink_metadata(path) {
                    Ok(meta) if meta.file_type().is_file() => {
                        target_preserved = true;
                        task_reasons
                            .push("目标路径存在未交付的既有文件，无法确认归属，未删除".into());
                    }
                    Ok(_) => {
                        target_preserved = true;
                        task_reasons.push("目标路径已存在且不是普通文件，未删除".into());
                    }
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => task_errors.push(format!(
                        "读取目标文件信息失败: {}",
                        describe_io_error(&error)
                    )),
                }
            }

            owned_deleted |= target_deleted_here;
            let task_has_owned = owned_deleted || cleaned_before;
            let task_partial_note = target_preserved
                || skipped_unsafe
                || shared_legacy_preserved
                || (had_missing_target && task_has_owned);
            let task_failed = !task_errors.is_empty();
            let task_status = if !needs_cleanup && !target_deleted_here {
                DeleteFileState::NotRequested
            } else if task_failed {
                if task_has_owned {
                    DeleteFileState::Partial
                } else {
                    DeleteFileState::Failed
                }
            } else if task_has_owned && task_partial_note {
                DeleteFileState::Partial
            } else if task_has_owned {
                if cleaned_before && !owned_deleted {
                    DeleteFileState::Cleaned
                } else {
                    DeleteFileState::Deleted
                }
            } else if skipped_unsafe || target_preserved || shared_legacy_preserved {
                DeleteFileState::Skipped
            } else {
                DeleteFileState::None
            };
            if task_status == DeleteFileState::None
                && needs_cleanup
                && task_reasons.is_empty()
                && task_errors.is_empty()
            {
                task_reasons.push("未发现可删除的本地文件".into());
            }
            if task_has_owned {
                files += 1;
            }
            match task_status {
                DeleteFileState::Cleaned => cleaned_tasks += 1,
                DeleteFileState::None => missing_tasks += 1,
                DeleteFileState::Failed => failed_tasks += 1,
                DeleteFileState::Skipped => skipped_tasks += 1,
                DeleteFileState::Partial => partial_tasks += 1,
                _ => {}
            }
            if multi {
                for text in &mut task_reasons {
                    *text = format!("{task_name}: {text}");
                }
                for text in &mut task_errors {
                    *text = format!("{task_name}: {text}");
                }
            }
            for text in task_reasons {
                push_unique(&mut reasons, text);
            }
            for text in task_errors {
                push_unique(&mut errors, text);
            }
        }
        let aggregate = if keys.is_empty() {
            DeleteFileState::None
        } else if !delete_file && !cleanup_occurred {
            DeleteFileState::NotRequested
        } else if files > 0 {
            if failed_tasks > 0 || partial_tasks > 0 || files < keys.len() {
                DeleteFileState::Partial
            } else if any_physical_deleted {
                DeleteFileState::Deleted
            } else {
                DeleteFileState::Cleaned
            }
        } else if failed_tasks > 0 {
            DeleteFileState::Failed
        } else if skipped_tasks > 0 {
            DeleteFileState::Skipped
        } else {
            DeleteFileState::None
        };
        let combined_reason = if !errors.is_empty() && !reasons.is_empty() {
            Some(format!("{}；{}", errors.join("；"), reasons.join("；")))
        } else if !errors.is_empty() {
            Some(errors.join("；"))
        } else if !reasons.is_empty() {
            Some(reasons.join("；"))
        } else {
            None
        };
        if !keys.is_empty() && !s.commit() {
            return json!({"success":false,"error":"下载队列保存失败","cleared":keys.len(),"filesDeleted":files});
        }
        if !keys.is_empty() {
            let log_details = if files > 0 {
                "已同步删除本地文件".to_owned()
            } else if let Some(reason) = &combined_reason {
                format!("未删除本地文件: {reason}")
            } else {
                String::new()
            };
            match id {
                Some(_) => self.log(
                    "INFO",
                    "download",
                    &format!(
                        "🗑️ 移除下载任务: {}",
                        removed_names.first().cloned().unwrap_or_default()
                    ),
                    &log_details,
                ),
                None => self.log(
                    "INFO",
                    "download",
                    &format!("🧹 清理已结束下载任务: 共 {} 项", keys.len()),
                    &if files > 0 {
                        format!("删除本地文件 {files} 个")
                    } else {
                        log_details
                    },
                ),
            }
        }
        let status_text = aggregate.as_str();
        let mut out = json!({
            "success": true,
            "deleted": !keys.is_empty(),
            "fileDeleted": files > 0,
            "cleared": keys.len(),
            "filesDeleted": files,
            "fileDeleteStatus": status_text,
        });
        let object = out.as_object_mut().expect("json object");
        object.insert(
            "fileDelete".into(),
            json!({
                "requested": delete_file,
                "status": status_text,
                "deletedTasks": files,
                "artifactsDeleted": artifacts_deleted,
                "targetsDeleted": targets_deleted,
                "cleanedTasks": cleaned_tasks,
                "missingTasks": missing_tasks,
                "failedTasks": failed_tasks,
                "skippedTasks": skipped_tasks,
                "partialTasks": partial_tasks,
                "reason": combined_reason,
                "reasons": reasons,
                "errors": errors,
            }),
        );
        if let Some(reason) = &combined_reason {
            object.insert("fileDeleteReason".into(), json!(reason));
            object.insert("reason".into(), json!(reason));
            if matches!(
                aggregate,
                DeleteFileState::Failed | DeleteFileState::Partial | DeleteFileState::Skipped
            ) {
                object.insert("error".into(), json!(reason));
            }
        }
        out
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DeleteFileState {
    Deleted,
    Cleaned,
    Partial,
    None,
    Skipped,
    Failed,
    NotRequested,
}

impl DeleteFileState {
    fn as_str(self) -> &'static str {
        match self {
            Self::Deleted => "deleted",
            Self::Cleaned => "cleaned",
            Self::Partial => "partial",
            Self::None => "none",
            Self::Skipped => "skipped",
            Self::Failed => "failed",
            Self::NotRequested => "not_requested",
        }
    }
}

#[derive(Default)]
struct CleanupOutcome {
    artifacts_removed: usize,
    artifacts_existed: usize,
    failed: usize,
    errors: Vec<String>,
    legacy_skipped: bool,
}

fn describe_io_error(error: &io::Error) -> String {
    match error.kind() {
        io::ErrorKind::PermissionDenied => format!("权限不足 ({error})"),
        io::ErrorKind::NotFound => "文件不存在".to_owned(),
        _ => error.to_string(),
    }
}

fn push_unique(list: &mut Vec<String>, text: String) {
    if !list.contains(&text) {
        list.push(text);
    }
}

fn task_had_part_evidence(task: &Value, status: &str, part_seen: bool) -> bool {
    if status == "completed" {
        return false;
    }
    part_seen
        || task["partIdentity"].is_object()
        || task["downloadedBytes"].as_u64().unwrap_or(0) > 0
        || task["percent"].as_u64().unwrap_or(0) > 0
}

/// Remove one task-owned artifact. Symlinks are unlinked themselves (never
/// followed); directories/other types are refused with an explicit failure so
/// an unrelated file can never be deleted by a mismatched path.
fn remove_owned_artifact(path: &Path, label: &str, outcome: &mut CleanupOutcome) -> bool {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_file() || meta.file_type().is_symlink() => {
            outcome.artifacts_existed += 1;
            match fs::remove_file(path) {
                Ok(()) => {
                    outcome.artifacts_removed += 1;
                    true
                }
                Err(error) => {
                    outcome.failed += 1;
                    outcome
                        .errors
                        .push(format!("删除{label}失败: {}", describe_io_error(&error)));
                    false
                }
            }
        }
        Ok(_) => {
            outcome.artifacts_existed += 1;
            outcome.failed += 1;
            outcome
                .errors
                .push(format!("{label}路径不是普通文件，未删除"));
            false
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(error) => {
            outcome.failed += 1;
            outcome.errors.push(format!(
                "读取{label}信息失败: {}",
                describe_io_error(&error)
            ));
            false
        }
    }
}

fn cleanup_task_artifacts(
    part: &Path,
    base: &str,
    include_legacy: bool,
    outcome: &mut CleanupOutcome,
) {
    // Unlink `.part` first: once its identity disappears, an active segmented
    // worker's `owns_path()` checkpoint fence cannot publish a fresh `.segmeta`.
    remove_owned_artifact(part, "临时分片", outcome);
    let meta = download::segments::meta_path(part);
    remove_owned_artifact(&meta, "分片索引", outcome);
    let mut meta_tmp = meta.as_os_str().to_os_string();
    meta_tmp.push(".tmp");
    remove_owned_artifact(&PathBuf::from(meta_tmp), "分片索引临时文件", outcome);
    if include_legacy {
        remove_owned_artifact(
            &PathBuf::from(format!("{base}.aria2")),
            "旧版控制文件",
            outcome,
        );
        remove_owned_artifact(
            &PathBuf::from(format!("{base}.tmp")),
            "旧版临时文件",
            outcome,
        );
    } else {
        outcome.legacy_skipped = [format!("{base}.aria2"), format!("{base}.tmp")]
            .iter()
            .any(|candidate| fs::symlink_metadata(candidate).is_ok());
    }
}

/// D46/G-03R: only `skip` and `rename` are distinct policies; everything else
/// (including unknown strings) behaves like legacy `overwrite`.
fn normalize_conflict_policy(policy: &str) -> &str {
    match policy {
        "skip" => "skip",
        "rename" => "rename",
        _ => "overwrite",
    }
}

/// Python `os.path.splitext` used by the legacy rename rule: the extension
/// starts at the last dot unless the name is a leading-dot/all-dot name.
fn python_splitext(file_name: &str) -> (&str, &str) {
    if let Some(index) = file_name.rfind('.')
        && file_name[..index].chars().any(|ch| ch != '.')
    {
        return (&file_name[..index], &file_name[index..]);
    }
    (file_name, "")
}

// Scoped to one locked batch: rollback drops all derived data. Completed
// entries are candidates only; the on-disk receipt is still checked on use.
#[derive(Default)]
struct Reservations {
    live: HashMap<PathBuf, String>,
    delivered: HashMap<(PathBuf, String), Vec<String>>,
    rename: HashMap<PathBuf, RenameCursor>,
}

#[derive(Default)]
struct RenameCursor {
    next: usize,
    seen: HashMap<String, String>,
}

impl Reservations {
    fn new(state: &QueueState) -> Self {
        let mut out = Self::default();
        for (id, task) in &state.tasks {
            let path = PathBuf::from(task["path"].as_str().unwrap_or_default());
            if live(task) {
                out.live.entry(path).or_insert_with(|| id.clone());
            } else if state.delivered.contains_key(id) {
                out.delivered
                    .entry((path, task["fileId"].as_str().unwrap_or_default().to_owned()))
                    .or_default()
                    .push(id.clone());
            }
        }
        out
    }

    fn enqueue_one(
        &mut self,
        state: &mut QueueState,
        dir: &str,
        file: &PendingFile,
        policy: &str,
        outcome: &mut BatchOutcome,
    ) -> Result<(), &'static str> {
        let (fid, name, size) = file;
        let original = sanitize_fs_name(name);
        let (stem, suffix) = python_splitext(&original);
        let cursor = self
            .rename
            .entry(Path::new(dir).join(&original))
            .or_default();
        if let Some(id) = cursor.seen.get(fid) {
            outcome.ids.push(id.clone());
            return Ok(());
        }
        let mut index = cursor.next;
        loop {
            let candidate = if index == 0 {
                original.clone()
            } else {
                format!("{stem} ({index}){suffix}")
            };
            let target = Path::new(dir).join(&candidate);
            let reserved = self.live.get(&target);
            if let Some(id) = reserved {
                let owner = state.tasks[id]["fileId"].as_str().unwrap_or_default();
                cursor
                    .seen
                    .entry(owner.to_owned())
                    .or_insert_with(|| id.clone());
                if owner == fid {
                    outcome.ids.push(id.clone());
                    break;
                }
            }
            // A control filename alone cannot prove ownership of an existing file.
            let blocking = fs::symlink_metadata(&target).is_ok();
            if blocking
                && policy != "overwrite"
                && fs::symlink_metadata(format!("{}.aria2", target.display())).is_ok()
            {
                return Err("无法确认 .aria2 文件归属，请先检查本地文件");
            }
            if reserved.is_none() {
                if policy == "overwrite" || !blocking {
                    let existing =
                        self.delivered
                            .get(&(target.clone(), fid.clone()))
                            .and_then(|ids| {
                                ids.iter().find(|id| {
                                    let task = &state.tasks[*id];
                                    task["fileName"] == candidate
                                        && task["targetDir"] == dir
                                        && delivered_verified(id, task, &state.delivered)
                                })
                            });
                    let id = if let Some(id) = existing {
                        id.clone()
                    } else {
                        let id = TransferQueue::insert_new(state, fid, &candidate, dir, *size);
                        self.live.insert(target, id.clone());
                        cursor.seen.insert(fid.clone(), id.clone());
                        if policy == "rename" {
                            cursor.next = (index + 1).min(10000);
                        }
                        id
                    };
                    if policy != "overwrite" {
                        state.protected.insert(id.clone());
                    }
                    outcome.ids.push(id);
                    break;
                }
                if policy == "skip" || index >= 10000 {
                    outcome.skipped += 1;
                    break;
                }
            } else if policy == "overwrite" || policy == "skip" || index >= 10000 {
                // Another live task already owns this path: never overwrite it.
                outcome.skipped += 1;
                break;
            }
            index += 1;
        }
        Ok(())
    }
}

fn item_text(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::Null => None,
        Value::String(text) => {
            let trimmed = text.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_owned())
        }
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(flag) => Some(flag.to_string()),
        _ => None,
    }
}

fn item_int(value: Option<&Value>) -> Option<i64> {
    match value? {
        Value::Number(number) => number
            .as_i64()
            .or_else(|| number.as_f64().filter(|v| v.is_finite()).map(|v| v as i64)),
        Value::String(text) => text.trim().parse::<i64>().ok().or_else(|| {
            text.trim()
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite())
                .map(|v| v as i64)
        }),
        Value::Bool(flag) => Some(i64::from(*flag)),
        _ => None,
    }
}

fn parse_cloud_child(item: &Value) -> Option<CloudChild> {
    let id = item_text(item.get("fileId"))?;
    let name = item_text(item.get("fileName"))?;
    Some(CloudChild {
        id,
        name,
        res_type: item_int(item.get("resType")).unwrap_or(1),
        size: item_int(item.get("fileSize")).unwrap_or(0),
    })
}

/// Reject names that could escape their parent directory (separators, NUL or
/// dot segments); other filesystem-reserved characters are neutralized.
fn safe_segment(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed == "."
        || trimmed == ".."
        || trimmed.chars().any(|ch| matches!(ch, '/' | '\\' | '\0'))
    {
        return None;
    }
    Some(sanitize_fs_name(trimmed))
}

fn collect_children(
    children: &[Value],
    local_dir: &str,
    visited: &mut HashSet<String>,
) -> (Vec<PendingFile>, Vec<PendingFolder>) {
    let mut files = Vec::new();
    let mut folders = Vec::new();
    for item in children {
        let Some(child) = parse_cloud_child(item) else {
            continue;
        };
        if child.res_type == 2 {
            if child.name == "保险箱" {
                continue;
            }
            let Some(segment) = safe_segment(&child.name) else {
                continue;
            };
            if visited.insert(child.id.clone()) {
                folders.push((child.id, join_child_dir(local_dir, &segment)));
            }
        } else {
            let Some(segment) = safe_segment(&child.name) else {
                continue;
            };
            files.push((child.id, segment, child.size));
        }
    }
    (files, folders)
}
