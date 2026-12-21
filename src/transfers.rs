use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value, json};

pub const UPLOAD_TMP_PREFIX: &str = ".upload_tmp_";
pub const STALE_TMP_SECS: u64 = 60;
const TERMINAL_STATUSES: [&str; 3] = ["completed", "failed", "cancelled"];

#[path = "transfer_exec/mod.rs"]
pub mod exec;

pub struct TransferQueue {
    state: Mutex<QueueState>,
}

struct QueueState {
    seq: u64,
    protected: std::collections::HashSet<String>,
    managed: std::collections::HashSet<String>,
    delivered: std::collections::HashMap<String, exec::Receipt>,
    tasks: Map<String, Value>,
    active: std::collections::HashMap<String, tokio_util::sync::CancellationToken>,
}

impl Default for TransferQueue {
    fn default() -> Self {
        Self::new()
    }
}

impl TransferQueue {
    pub fn new() -> Self {
        Self {
            state: Mutex::new(QueueState {
                seq: 0,
                protected: Default::default(),
                managed: Default::default(),
                delivered: Default::default(),
                tasks: Map::new(),
                active: Default::default(),
            }),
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
        Self::insert(&mut state, file_id, file_name, target_dir, file_size)
    }

    fn insert(
        state: &mut QueueState,
        file_id: &str,
        file_name: &str,
        target_dir: &str,
        file_size: i64,
    ) -> String {
        let safe_name = sanitize_fs_name(file_name);
        let target_dir_root = target_dir.starts_with(['/', '\\']);
        let target_dir = target_dir
            .replace('\\', "/")
            .trim_end_matches('/')
            .to_string();
        let target_dir = if target_dir.is_empty() && target_dir_root {
            "/".to_owned()
        } else {
            target_dir
        };
        let out_path = join_path(&target_dir, &safe_name);
        if let Some(existing) = state.tasks.values().find(|task| {
            task.get("fileId").and_then(Value::as_str) == Some(file_id)
                && task.get("fileName").and_then(Value::as_str) == Some(&safe_name)
                && task.get("targetDir").and_then(Value::as_str) == Some(&target_dir)
                && !task
                    .get("status")
                    .and_then(Value::as_str)
                    .is_some_and(|status| TERMINAL_STATUSES.contains(&status))
        }) {
            return existing
                .get("taskId")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
        }
        state.seq += 1;
        let seq = state.seq;
        let millis = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_millis() as u64)
            .unwrap_or(0);
        let task_id = format!("{millis}_{seq}");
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
            "error": null
        });
        state.tasks.insert(task_id.clone(), task);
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
}
