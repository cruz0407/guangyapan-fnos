//! Local filesystem administration helpers mirroring the legacy
//! `/api/fs/browse`, `/api/fs/check-file` and `/api/fs/mkdir` routes.
//!
//! No cloud calls are made. `freeBytes`/`totalBytes` mirror legacy
//! `shutil.disk_usage()` (D46/G-15): real `statvfs` values on 64-bit Linux
//! (fnOS), `0` on other targets or when the call fails, exactly like the
//! legacy server's `except Exception: pass` fallback.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

/// Same sanitisation rule as the legacy `sanitize_fs_name` / transfers module.
pub fn sanitize_fs_name(name: &str) -> String {
    if name.is_empty() {
        return "unnamed".to_string();
    }
    let cleaned: String = name
        .chars()
        .map(|ch| match ch {
            '/' | '\\' | ':' | '\0' => '_',
            other => other,
        })
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        "unnamed".to_string()
    } else {
        trimmed.to_string()
    }
}

fn normalize(path: &str) -> String {
    path.replace('\\', "/")
}

/// Root folders returned by an unfiltered `GET /api/fs/browse`.
#[derive(Debug, Clone, Default)]
pub struct FsRoots {
    pub shares: Vec<Value>,
    pub volumes: Vec<Value>,
    pub fallback_home: Option<String>,
    pub fallback_root: bool,
    /// Injected roots never hit the real filesystem discovery.
    pub(crate) synthetic: bool,
}

impl FsRoots {
    /// Synthetic roots for tests or hosts that already know their mounts.
    pub fn synthetic(shares: Vec<Value>, volumes: Vec<Value>) -> Self {
        Self {
            shares,
            volumes,
            fallback_home: None,
            fallback_root: false,
            synthetic: true,
        }
    }

    pub fn is_synthetic(&self) -> bool {
        self.synthetic
    }

    /// Discover fnOS volumes and user shares the same way the legacy server did.
    pub fn discover() -> Self {
        let volumes_paths = discover_volumes();
        let shares = discover_shares(&volumes_paths);
        let volumes = volumes_paths
            .iter()
            .map(|vpath| {
                json!({
                    "name": format!("💽 存储卷根目录 ({vpath})"),
                    "path": normalize(vpath),
                    "is_volume": true
                })
            })
            .collect();
        Self {
            shares,
            volumes,
            fallback_home: home_dir().map(|dir| normalize(&dir)),
            fallback_root: Path::new("/").exists(),
            synthetic: false,
        }
    }
}

/// Default TTL for re-discovering `/volN` volumes and user shares (legacy
/// rescanned on every request; a short TTL keeps new mounts visible without a
/// per-request `read_dir` storm).
pub const ROOTS_TTL: Duration = Duration::from_secs(5);

pub struct FsState {
    roots: Mutex<CachedRoots>,
    pub default_download_dir: String,
    ttl: Duration,
    refresh: bool,
}

struct CachedRoots {
    roots: FsRoots,
    discovered_at: Instant,
}

impl FsState {
    pub fn new(roots: FsRoots, default_download_dir: &str) -> Self {
        Self::with_ttl(roots, default_download_dir, ROOTS_TTL, true)
    }

    pub fn with_ttl(
        roots: FsRoots,
        default_download_dir: &str,
        ttl: Duration,
        refresh: bool,
    ) -> Self {
        let refresh = refresh && !roots.is_synthetic();
        Self {
            roots: Mutex::new(CachedRoots {
                roots,
                discovered_at: Instant::now(),
            }),
            default_download_dir: normalize(default_download_dir.trim()),
            ttl,
            refresh,
        }
    }

    /// Current roots, re-discovering `/volN` mounts when the TTL elapsed.
    pub fn roots(&self) -> FsRoots {
        let mut guard = self.roots.lock().unwrap_or_else(|e| e.into_inner());
        if self.refresh && guard.discovered_at.elapsed() >= self.ttl {
            guard.roots = FsRoots::discover();
            guard.discovered_at = Instant::now();
        }
        guard.roots.clone()
    }

    /// Force a fresh discovery (ignores the TTL; synthetic states stay fixed).
    pub fn refresh_roots(&self) -> FsRoots {
        let mut guard = self.roots.lock().unwrap_or_else(|e| e.into_inner());
        if self.refresh {
            guard.roots = FsRoots::discover();
            guard.discovered_at = Instant::now();
        }
        guard.roots.clone()
    }
}

fn home_dir() -> Option<String> {
    for key in ["HOME", "USERPROFILE"] {
        if let Ok(value) = env::var(key) {
            let value = value.trim();
            if !value.is_empty() {
                return Some(value.to_string());
            }
        }
    }
    let drive = env::var("HOMEDRIVE").unwrap_or_default();
    let path = env::var("HOMEPATH").unwrap_or_default();
    if !drive.is_empty() || !path.is_empty() {
        return Some(format!("{drive}{path}"));
    }
    None
}

fn is_vol_mount(mount: &str) -> bool {
    mount
        .strip_prefix("/vol")
        .map(|rest| !rest.is_empty() && rest.chars().all(|ch| ch.is_ascii_digit()))
        .unwrap_or(false)
}

fn discover_volumes() -> Vec<String> {
    let mut volumes: Vec<String> = Vec::new();
    if let Ok(content) = fs::read_to_string("/proc/mounts") {
        for line in content.lines() {
            if let Some(mount) = line.split_whitespace().nth(1)
                && is_vol_mount(mount)
                && !volumes.iter().any(|existing| existing == mount)
            {
                volumes.push(mount.to_string());
            }
        }
    }
    for index in 0..=32 {
        for candidate in [format!("/vol{index}"), format!("/vol{index:02}")] {
            if Path::new(&candidate).is_dir() && !volumes.iter().any(|v| v == &candidate) {
                volumes.push(candidate);
            }
        }
    }
    volumes.sort_by_key(|value| {
        value
            .chars()
            .filter(|ch| ch.is_ascii_digit())
            .collect::<String>()
            .parse::<u64>()
            .unwrap_or(0)
    });
    volumes
}

fn discover_shares(volumes: &[String]) -> Vec<Value> {
    let mut shares = Vec::new();
    for volume in volumes {
        let v_name = Path::new(volume)
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_default();
        let Ok(entries) = fs::read_dir(volume) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(file_type) = fs::metadata(entry.path()) else {
                continue;
            };
            if !file_type.is_dir() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            let is_uid = name.chars().all(|ch| ch.is_ascii_digit())
                && name.parse::<u64>().map(|uid| uid >= 1000).unwrap_or(false);
            if !is_uid {
                continue;
            }
            let Ok(inner) = fs::read_dir(entry.path()) else {
                continue;
            };
            for share in inner.flatten() {
                let Ok(meta) = fs::metadata(share.path()) else {
                    continue;
                };
                if !meta.is_dir() {
                    continue;
                }
                let share_name = share.file_name().to_string_lossy().to_string();
                if share_name.starts_with('.') || share_name.starts_with('@') {
                    continue;
                }
                shares.push(json!({
                    "name": format!("{share_name}  [{v_name}]"),
                    "path": normalize(&share.path().to_string_lossy()),
                    "is_share": true
                }));
            }
        }
    }
    shares.sort_by_key(|item| {
        item.get("name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_lowercase()
    });
    shares
}

/// Response for `GET /api/fs/browse` without a `path` query parameter.
pub fn browse_roots(roots: &FsRoots) -> Value {
    let mut folders = roots.shares.clone();
    folders.extend(roots.volumes.iter().cloned());
    if folders.is_empty() {
        if let Some(home) = &roots.fallback_home {
            folders.push(json!({
                "name": format!("🏠 用户主目录 ({home})"),
                "path": normalize(home)
            }));
        }
        if roots.fallback_root {
            folders.push(json!({"name": "根目录 (/)", "path": "/"}));
        }
    }
    json!({"currentPath": "", "folders": folders, "files": []})
}

/// Response for `GET /api/fs/browse?path=...`. Error status codes mirror the
/// legacy server: missing path 400, permission 403, other I/O 500.
pub fn browse_path(target_path: &str, include_files: bool) -> Result<Value, (u16, Value)> {
    if target_path.contains('\0') {
        return Err((
            400,
            json!({"error": "Path does not exist", "folders": [], "files": []}),
        ));
    }
    let root = Path::new(target_path);
    if !root.exists() {
        return Err((
            400,
            json!({"error": "Path does not exist", "folders": [], "files": []}),
        ));
    }
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => {
            return Err((
                403,
                json!({
                    "error": format!("无权限访问该目录: {target_path}"),
                    "folders": [],
                    "files": []
                }),
            ));
        }
        Err(err) => {
            return Err((
                500,
                json!({"error": err.to_string(), "folders": [], "files": []}),
            ));
        }
    };
    // Legacy `shutil.disk_usage(target_path)` is evaluated after the scan; keep
    // it after `read_dir` so permission failures still map to 403.
    let usage = disk_usage(target_path);

    let mut folders: Vec<Value> = Vec::new();
    let mut files: Vec<Value> = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') || name.starts_with('@') {
            continue;
        }
        let Ok(meta) = fs::metadata(entry.path()) else {
            continue;
        };
        let path = normalize(&entry.path().to_string_lossy());
        if meta.is_dir() {
            let display_name = if name.chars().all(|ch| ch.is_ascii_digit())
                && name.parse::<u64>().map(|uid| uid >= 1000).unwrap_or(false)
            {
                format!("用户空间 ({name})")
            } else {
                name
            };
            folders.push(json!({"name": display_name, "path": path, "is_dir": true}));
        } else if include_files && meta.is_file() {
            files.push(json!({
                "name": name,
                "path": path,
                "size": meta.len(),
                "is_dir": false
            }));
        }
    }
    folders.sort_by_key(|item| {
        item.get("name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_lowercase()
    });
    files.sort_by_key(|item| {
        item.get("name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_lowercase()
    });

    Ok(json!({
        "currentPath": normalize(target_path),
        "folders": folders,
        "files": files,
        "freeBytes": usage.0,
        "totalBytes": usage.1
    }))
}

/// `(free, total)` bytes for the filesystem containing `path`, mirroring
/// Python `shutil.disk_usage(path)`. Fails closed to `(0, 0)` like the legacy
/// `except Exception: pass` fallback.
pub fn disk_usage(path: &str) -> (u64, u64) {
    #[cfg(all(target_os = "linux", target_pointer_width = "64"))]
    {
        use std::ffi::CString;
        use std::os::raw::{c_char, c_int};
        #[repr(C)]
        struct StatVfs {
            f_bsize: u64,
            f_frsize: u64,
            f_blocks: u64,
            f_bfree: u64,
            f_bavail: u64,
            _rest: [u64; 24],
        }
        unsafe extern "C" {
            fn statvfs(path: *const c_char, buf: *mut StatVfs) -> c_int;
        }
        let Ok(c_path) = CString::new(path) else {
            return (0, 0);
        };
        let mut buf = StatVfs {
            f_bsize: 0,
            f_frsize: 0,
            f_blocks: 0,
            f_bfree: 0,
            f_bavail: 0,
            _rest: [0; 24],
        };
        // SAFETY: `c_path` is a valid NUL-terminated path and `buf` is a
        // zeroed, properly aligned statvfs buffer owned by this frame.
        let rc = unsafe { statvfs(c_path.as_ptr(), &mut buf) };
        if rc != 0 {
            return (0, 0);
        }
        let block = if buf.f_frsize > 0 {
            buf.f_frsize
        } else {
            buf.f_bsize
        };
        let free = buf.f_bavail.saturating_mul(block);
        let total = buf.f_blocks.saturating_mul(block);
        (free, total)
    }
    #[cfg(not(all(target_os = "linux", target_pointer_width = "64")))]
    {
        let _ = path;
        (0, 0)
    }
}

pub(super) fn split_extension(file_name: &str) -> (String, String) {
    // Mirrors Python os.path.splitext: the extension starts at the last dot,
    // except for leading-dot and all-dot names (`"."`, `".."`, `"..."`,
    // `".hidden"`), which Python treats as having no extension.
    if let Some(index) = file_name.rfind('.')
        && file_name[..index].chars().any(|ch| ch != '.')
    {
        return (
            file_name[..index].to_string(),
            file_name[index..].to_string(),
        );
    }
    (file_name.to_string(), String::new())
}

/// Response for `GET /api/fs/check-file`.
pub fn check_file(target_dir: &str, file_name: &str) -> Value {
    let safe_name = sanitize_fs_name(file_name);
    let dir = if target_dir.is_empty() {
        ""
    } else {
        target_dir
    };
    let full_path: PathBuf = if dir.is_empty() {
        PathBuf::from(&safe_name)
    } else {
        Path::new(dir).join(&safe_name)
    };
    let exists = full_path.exists();
    let mut suggested_name = safe_name.clone();
    if exists {
        let (base, ext) = split_extension(&safe_name);
        for counter in 1..=100_000u32 {
            let candidate = format!("{base} ({counter}){ext}");
            if !Path::new(dir).join(&candidate).exists() {
                suggested_name = candidate;
                break;
            }
        }
    }
    json!({
        "exists": exists,
        "path": normalize(&full_path.to_string_lossy()),
        "suggestedName": suggested_name
    })
}

/// Validate and create a directory for `POST /api/fs/mkdir`.
/// Returns the trimmed path on success or `(status, payload)` on error.
pub fn mkdir(raw_path: &str) -> Result<String, (u16, Value)> {
    let new_path = raw_path.trim();
    if new_path.is_empty() {
        return Err((400, json!({"error": "Empty path"})));
    }
    if new_path.contains('\0') {
        return Err((400, json!({"error": "Invalid path"})));
    }
    match fs::create_dir_all(new_path) {
        Ok(()) => {
            // D46/G-05: legacy `/api/fs/mkdir` calls `fix_permissions(new_path)`.
            crate::host_env::fix_permissions(new_path);
            Ok(new_path.to_string())
        }
        Err(err) => Err((500, json!({"error": err.to_string()}))),
    }
}

/// Timestamp used only by tests as a sanity bound.
#[allow(dead_code)]
pub fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}
