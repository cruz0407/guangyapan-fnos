use super::*;

#[derive(PartialEq)]
pub(crate) struct Receipt {
    len: u64,
    modified: SystemTime,
    #[cfg(unix)]
    identity: (u64, u64),
    #[cfg(windows)]
    identity: [u64; 3],
}

impl Receipt {
    pub(super) fn capture(path: &Path) -> Option<Self> {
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

    pub fn batch(
        &self,
        items: &[(String, String, i64)],
        dir: &str,
        policy: &str,
    ) -> Result<Value, &'static str> {
        if !matches!(policy, "skip" | "rename" | "overwrite") {
            return Err("无效冲突策略");
        }
        let mut ids = Vec::new();
        let mut skipped = 0;
        let mut state = self.lock();
        let dir = dir.replace('\\', "/");
        for (fid, name, size) in items {
            let original = sanitize_fs_name(name);
            let path = Path::new(&original);
            let stem = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or(&original);
            let suffix = &original[stem.len()..];
            let mut candidate = original.clone();
            let mut index = 0;
            loop {
                let target = Path::new(&dir).join(&candidate);
                let reserved = state.tasks.values().find(|t| {
                    live(t) && Path::new(t["path"].as_str().unwrap_or_default()) == target
                });
                if let Some(task) = reserved.filter(|t| t["fileId"] == *fid) {
                    ids.push(task["taskId"].as_str().unwrap_or_default().to_owned());
                    break;
                }
                let free = reserved.is_none()
                    && match fs::symlink_metadata(&target) {
                        Ok(_) => false,
                        Err(e) if e.kind() == io::ErrorKind::NotFound => true,
                        Err(_) if policy == "overwrite" => false,
                        Err(_) => {
                            skipped += 1;
                            break;
                        }
                    };
                if policy == "overwrite" || free {
                    let id = TransferQueue::insert(&mut state, fid, &candidate, &dir, *size);
                    if policy != "overwrite" {
                        state.protected.insert(id.clone());
                    }
                    ids.push(id);
                    break;
                }
                if policy == "skip" || index >= 10000 {
                    skipped += 1;
                    break;
                }
                index += 1;
                candidate = format!("{stem} ({index}){suffix}");
            }
        }
        drop(state);
        self.schedule();
        Ok(json!({"success":true,"queuedCount":ids.len(),"skippedCount":skipped,"taskIds":ids}))
    }

    /// None means clear completed. Never take a path from a deletion request.
    pub fn remove(&self, id: Option<&str>, delete_file: bool) -> Value {
        let mut s = self.lock();
        let keys: Vec<_> = s
            .tasks
            .iter()
            .filter(|(k, t)| {
                !s.active.contains_key(*k)
                    && match id {
                        Some(id) => *k == id && !live(t),
                        None => t["status"] == "completed",
                    }
            })
            .map(|(k, _)| k.clone())
            .collect();
        let mut files = 0;
        for key in &keys {
            let task = s.tasks.remove(key).expect("selected under queue lock");
            s.protected.remove(key);
            s.managed.remove(key);
            let receipt = s.delivered.remove(key);
            if delete_file
                && task["status"] == "completed"
                && receipt.is_some()
                && !s
                    .tasks
                    .values()
                    .any(|t| live(t) && t["path"] == task["path"])
                && let Some(path) = task["path"].as_str().map(Path::new)
                && Receipt::capture(path) == receipt
                && fs::remove_file(path).is_ok()
            {
                files += 1;
            }
        }
        json!({"success":true,"deleted":!keys.is_empty(),"fileDeleted":files>0,"cleared":keys.len(),"filesDeleted":files})
    }
}
