use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Map, Value, json};

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

pub fn resolve_config_path(explicit: Option<&str>, pkgvar: Option<&Path>) -> PathBuf {
    if let Some(path) = explicit.map(str::trim).filter(|value| !value.is_empty()) {
        return PathBuf::from(path.replace('\\', "/"));
    }
    let chosen = pkgvar
        .filter(|dir| {
            !dir.as_os_str().is_empty()
                && (dir.is_dir()
                    || fs::symlink_metadata(dir)
                        .map(|meta| meta.file_type().is_symlink())
                        .unwrap_or(false))
        })
        .map(Path::to_path_buf)
        .or_else(fallback_config_dir)
        .unwrap_or_default();
    let normalized = chosen.to_string_lossy().replace('\\', "/");
    let trimmed = normalized.trim_end_matches('/');
    let joined = if !trimmed.is_empty() {
        format!("{trimmed}/config.json")
    } else if normalized.starts_with('/') {
        "/config.json".to_string()
    } else {
        "config.json".to_string()
    };
    PathBuf::from(joined)
}

fn fallback_config_dir() -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(entries) = fs::read_dir("/") {
        let mut vols: Vec<PathBuf> = entries
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().starts_with("vol"))
            .map(|entry| entry.path().join("@appdata").join("guangyapan"))
            .collect();
        vols.sort();
        candidates.extend(vols);
    }
    candidates.push(PathBuf::from("/var/apps/guangyapan/var"));
    candidates.push(PathBuf::from("/usr/local/apps/@appdata/guangyapan"));
    if let Some(existing) = candidates.iter().find(|dir| dir.is_dir()) {
        return Some(existing.clone());
    }
    if let Some(first_vol) = candidates
        .iter()
        .find(|dir| dir.to_string_lossy().starts_with("/vol"))
    {
        return Some(first_vol.clone());
    }
    if Path::new("/var/apps/guangyapan").is_dir() {
        return Some(PathBuf::from("/var/apps/guangyapan/var"));
    }
    None
}

fn default_config() -> Map<String, Value> {
    json!({
        "access_token": "",
        "refresh_token": "",
        "sub": "",
        "expires_at": 0,
        "download_dir": "",
        "port": 8998,
        "use_aria2": true,
        "max_concurrent_downloads": 3,
        "max_concurrent_uploads": 2,
        "file_page_size": 20,
        "web_password_hash": "",
        "web_session_secret": "",
        "strm_config": {
            "enabled": false,
            "base_url": "",
            "output_dir": "",
            "cloud_parent_id": "",
            "cloud_folder_path": "全部文件",
            "download_subtitles": true,
            "download_metadata": false,
            "overwrite": true,
            "clean_orphans": false,
            "auto_sync_offline": true,
            "schedule_interval_min": 0,
            "use_proxy": false
        }
    })
    .as_object()
    .expect("default config is an object")
    .clone()
}

pub fn generate_session_secret() -> String {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).expect("OS randomness must be available");
    let mut out = String::with_capacity(bytes.len() * 2);
    const HEX: &[u8; 16] = b"0123456789abcdef";
    for byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

fn secret_is_valid(data: &Map<String, Value>) -> bool {
    data.get("web_session_secret")
        .and_then(Value::as_str)
        .map(str::trim)
        .map(|secret| secret.len() >= 32)
        .unwrap_or(false)
}

fn ensure_secret(data: &mut Map<String, Value>) -> bool {
    if secret_is_valid(data) {
        return false;
    }
    data.insert(
        "web_session_secret".to_string(),
        Value::String(generate_session_secret()),
    );
    true
}

fn parse_object(bytes: &[u8]) -> Option<Map<String, Value>> {
    serde_json::from_slice::<Value>(bytes)
        .ok()?
        .as_object()
        .cloned()
}

fn backup_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(".bak");
    PathBuf::from(name)
}

fn set_mode(path: &Path, mode: u32) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(mode));
    }
    #[cfg(not(unix))]
    {
        let _ = (path, mode);
    }
}

#[cfg(windows)]
fn replace_file(tmp: &Path, dest: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn MoveFileExW(existing: *const u16, new: *const u16, flags: u32) -> i32;
    }
    const MOVEFILE_REPLACE_EXISTING: u32 = 0x1;
    const MOVEFILE_WRITE_THROUGH: u32 = 0x8;
    let existing: Vec<u16> = tmp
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
fn replace_file(tmp: &Path, dest: &Path) -> io::Result<()> {
    fs::rename(tmp, dest)
}

pub(crate) fn write_json_atomic(path: &Path, data: &Value) -> io::Result<()> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    set_mode(parent, 0o755);
    let bytes = serde_json::to_vec_pretty(data)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
    let file_name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "config path has no file name"))?
        .to_string_lossy()
        .into_owned();
    let mut tmp = PathBuf::new();
    let mut file = None;
    for _ in 0..16 {
        let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        tmp = parent.join(format!("{}.tmp.{}.{}", file_name, std::process::id(), seq));
        match OpenOptions::new().write(true).create_new(true).open(&tmp) {
            Ok(opened) => {
                file = Some(opened);
                break;
            }
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err),
        }
    }
    let mut file =
        file.ok_or_else(|| io::Error::new(io::ErrorKind::AlreadyExists, "no temp name available"))?;
    let result = (|| -> io::Result<()> {
        file.write_all(&bytes)?;
        file.flush()?;
        file.sync_all()?;
        drop(file);
        set_mode(&tmp, 0o600);
        replace_file(&tmp, path)?;
        set_mode(path, 0o600);
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// Remove legacy handwritten integration token configuration. Old manual
/// tokens are not read anywhere anymore; paired clients are established only
/// through the pairing approval flow. Returns true when the config changed.
fn migrate_integration(data: &mut Map<String, Value>) -> bool {
    let Some(integration) = data.get_mut("integration").and_then(Value::as_object_mut) else {
        return false;
    };
    let mut changed = false;
    for key in [
        "token_hash",
        "allowed_roots",
        "token",
        "integration_token",
        "env_token",
        "manual_token",
    ] {
        if integration.remove(key).is_some() {
            changed = true;
        }
    }
    changed
}

pub struct ConfigStore {
    path: PathBuf,
    data: Map<String, Value>,
    writable: bool,
}

impl ConfigStore {
    pub fn initialize(path: PathBuf) -> io::Result<Self> {
        if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            fs::create_dir_all(parent)?;
            set_mode(parent, 0o755);
        }
        let bak = backup_path(&path);
        if !path.exists() {
            let mut data = default_config();
            ensure_secret(&mut data);
            let mut store = Self {
                path,
                data,
                writable: true,
            };
            store.persist()?;
            return Ok(store);
        }

        let raw = fs::read(&path)?;
        if let Some(mut data) = parse_object(&raw) {
            let mut store = Self {
                path: path.clone(),
                data: Map::new(),
                writable: true,
            };
            // Keep a point-in-time backup of the existing valid config.
            write_json_atomic(&bak, &Value::Object(data.clone()))?;
            let secret_changed = ensure_secret(&mut data);
            let migrated = migrate_integration(&mut data);
            if secret_changed || migrated {
                store.data = data;
                store.persist()?;
            } else {
                store.data = data;
                set_mode(&path, 0o600);
                set_mode(&bak, 0o600);
            }
            return Ok(store);
        }

        if let Ok(raw_bak) = fs::read(&bak)
            && let Some(mut data) = parse_object(&raw_bak)
        {
            // Main file is corrupt but backup is valid: recover the main file.
            let mut store = Self {
                path,
                data: Map::new(),
                writable: true,
            };
            ensure_secret(&mut data);
            store.data = data;
            store.persist()?;
            return Ok(store);
        }

        // Both files are unreadable: never overwrite evidence on disk.
        Ok(Self {
            path,
            data: Map::new(),
            writable: false,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn data(&self) -> &Map<String, Value> {
        &self.data
    }

    pub fn writable(&self) -> bool {
        self.writable
    }

    /// D74: `integration.enabled` defaults to false when the section or field
    /// is missing; only a literal boolean `true` enables the integration API.
    pub fn integration_enabled(&self) -> bool {
        self.data
            .get("integration")
            .and_then(|value| value.get("enabled"))
            == Some(&Value::Bool(true))
    }

    /// D74: build the integration object with `enabled` replaced while
    /// preserving every other existing integration field (stability_seconds,
    /// max_attempts, reconcile_interval_seconds, jobs_file, clients_file, ...).
    /// A missing or non-object `integration` section is created.
    pub fn integration_with_enabled(&self, enabled: bool) -> Value {
        let mut integration = match self.data.get("integration") {
            Some(Value::Object(map)) => map.clone(),
            _ => Map::new(),
        };
        integration.insert("enabled".to_string(), Value::Bool(enabled));
        Value::Object(integration)
    }

    /// D74: atomically persist `integration.enabled` (plus preserved fields).
    pub fn set_integration_enabled(&mut self, enabled: bool) -> io::Result<Value> {
        if !self.writable {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "配置文件只读，无法保存联动开关",
            ));
        }
        let value = self.integration_with_enabled(enabled);
        let mut updates = Map::new();
        updates.insert("integration".to_string(), value.clone());
        self.update(updates)?;
        Ok(value)
    }

    fn persist(&mut self) -> io::Result<()> {
        let value = Value::Object(self.data.clone());
        write_json_atomic(&self.path, &value)?;
        write_json_atomic(&backup_path(&self.path), &value)?;
        Ok(())
    }

    pub fn update(&mut self, updates: Map<String, Value>) -> io::Result<()> {
        if !self.writable {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "existing config is corrupt and preserved read-only",
            ));
        }
        for (key, value) in updates {
            self.data.insert(key, value);
        }
        self.persist()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "gyp-c1-{}-{}-{}",
            name,
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn read_json(path: &Path) -> Value {
        serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap()
    }

    #[test]
    fn sc01_explicit_config_path_wins_and_is_normalised() {
        let dir = temp_dir("sc01");
        let resolved = resolve_config_path(Some(" custom/config.json "), Some(&dir));
        assert_eq!(resolved.to_string_lossy(), "custom/config.json");

        let explicit = dir.join("explicit").join("cfg.json");
        let explicit_str = explicit.to_string_lossy().replace('\\', "/");
        let resolved = resolve_config_path(Some(&explicit_str), Some(&dir));
        assert_eq!(resolved.to_string_lossy(), explicit_str);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn sc03_trim_pkgvar_is_used_when_explicit_is_absent() {
        let dir = temp_dir("sc03");
        let expected = format!("{}/config.json", dir.to_string_lossy().replace('\\', "/"));
        let resolved = resolve_config_path(None, Some(&dir));
        assert_eq!(resolved.to_string_lossy(), expected);
        let blank = resolve_config_path(Some("   "), Some(&dir));
        assert_eq!(blank.to_string_lossy(), expected);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn sc02_first_init_writes_defaults_secret_backup_without_temp_leftovers() {
        let dir = temp_dir("sc02");
        let path = dir.join("data").join("config.json");
        let store = ConfigStore::initialize(path.clone()).unwrap();
        let cfg = read_json(&path);
        for key in [
            "access_token",
            "refresh_token",
            "sub",
            "expires_at",
            "download_dir",
            "port",
            "use_aria2",
            "max_concurrent_downloads",
            "max_concurrent_uploads",
            "file_page_size",
            "web_password_hash",
            "web_session_secret",
            "strm_config",
        ] {
            assert!(cfg.get(key).is_some(), "default key missing: {key}");
        }
        assert_eq!(cfg["port"], json!(8998));
        assert_eq!(cfg["max_concurrent_downloads"], json!(3));
        assert_eq!(cfg["max_concurrent_uploads"], json!(2));
        assert_eq!(cfg["file_page_size"], json!(20));
        assert_eq!(cfg["use_aria2"], json!(true));
        assert_eq!(cfg["strm_config"]["enabled"], json!(false));
        assert_eq!(cfg["strm_config"]["cloud_folder_path"], json!("全部文件"));
        assert_eq!(cfg["strm_config"]["download_subtitles"], json!(true));
        assert_eq!(cfg["strm_config"]["download_metadata"], json!(false));
        let secret = cfg["web_session_secret"].as_str().unwrap();
        assert_eq!(secret.len(), 64);
        assert!(secret.chars().all(|c| c.is_ascii_hexdigit()));
        assert_eq!(store.data(), cfg.as_object().unwrap());
        assert!(store.writable());
        assert!(dir.join("data").join("config.json.bak").is_file());
        assert_eq!(read_json(&dir.join("data").join("config.json.bak")), cfg);
        let leftovers: Vec<_> = fs::read_dir(dir.join("data"))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with("config.json.tmp."))
            .collect();
        assert!(leftovers.is_empty(), "temp leftovers: {leftovers:?}");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn sc02_secret_is_random_across_fresh_installs() {
        let a = temp_dir("rand-a");
        let b = temp_dir("rand-b");
        ConfigStore::initialize(a.join("config.json")).unwrap();
        ConfigStore::initialize(b.join("config.json")).unwrap();
        let sa = read_json(&a.join("config.json"))["web_session_secret"]
            .as_str()
            .unwrap()
            .to_owned();
        let sb = read_json(&b.join("config.json"))["web_session_secret"]
            .as_str()
            .unwrap()
            .to_owned();
        assert_ne!(sa, sb);
        assert_eq!(sa.len(), 64);
        assert_eq!(sb.len(), 64);
        fs::remove_dir_all(&a).unwrap();
        fs::remove_dir_all(&b).unwrap();
    }

    #[test]
    fn sc02p_config_and_backup_are_0600_on_posix() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let dir = temp_dir("mode");
            let path = dir.join("config.json");
            ConfigStore::initialize(path.clone()).unwrap();
            let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            let bak = fs::metadata(dir.join("config.json.bak"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
            assert_eq!(bak, 0o600);
            fs::remove_dir_all(&dir).unwrap();
        }
    }

    #[test]
    fn rc01_restart_preserves_fields_unknown_keys_and_existing_secret() {
        let dir = temp_dir("rc01");
        let path = dir.join("config.json");
        let original = json!({
            "access_token": "tok",
            "refresh_token": "ref",
            "download_dir": "/data/downloads",
            "port": 9001,
            "web_password_hash": "pbkdf2_sha256$aa$bb",
            "web_session_secret": "s".repeat(64),
            "unknown_future_key": {"nested": [1, 2, 3]},
            "custom_flag": "keep-me"
        });
        fs::write(&path, serde_json::to_string_pretty(&original).unwrap()).unwrap();

        let store = ConfigStore::initialize(path.clone()).unwrap();
        assert!(store.writable());
        let after = read_json(&path);
        assert_eq!(
            after, original,
            "existing config must be preserved byte-semantics"
        );
        assert!(dir.join("config.json.bak").is_file());
        let bak = read_json(&dir.join("config.json.bak"));
        assert_eq!(
            bak.get("unknown_future_key"),
            Some(&json!({"nested": [1, 2, 3]}))
        );

        // Simulate settings write-back, then a process restart.
        let mut store = store;
        let mut updates = Map::new();
        updates.insert("download_dir".into(), json!("/data/downloads2"));
        store.update(updates).unwrap();
        let written = read_json(&path);
        assert_eq!(written["download_dir"], json!("/data/downloads2"));
        assert_eq!(written["web_password_hash"], original["web_password_hash"]);
        assert_eq!(
            written["web_session_secret"],
            original["web_session_secret"]
        );
        assert_eq!(
            written["unknown_future_key"],
            original["unknown_future_key"]
        );
        assert_eq!(written["custom_flag"], original["custom_flag"]);
        assert_eq!(read_json(&dir.join("config.json.bak")), written);

        let restarted = ConfigStore::initialize(path.clone()).unwrap();
        assert_eq!(
            restarted.data().get("download_dir"),
            Some(&json!("/data/downloads2"))
        );
        assert_eq!(
            restarted.data().get("web_password_hash"),
            original.get("web_password_hash")
        );
        assert_eq!(
            restarted.data().get("web_session_secret"),
            original.get("web_session_secret")
        );
        assert_eq!(
            restarted.data().get("unknown_future_key"),
            original.get("unknown_future_key")
        );
        let leftovers: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with("config.json.tmp."))
            .collect();
        assert!(leftovers.is_empty(), "temp leftovers: {leftovers:?}");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn existing_config_without_secret_gets_one_and_keeps_unknown_keys() {
        let dir = temp_dir("nosecret");
        let path = dir.join("config.json");
        let original = json!({"download_dir": "/d", "custom": 7});
        fs::write(&path, serde_json::to_string(&original).unwrap()).unwrap();
        ConfigStore::initialize(path.clone()).unwrap();
        let after = read_json(&path);
        assert_eq!(after["download_dir"], json!("/d"));
        assert_eq!(after["custom"], json!(7));
        let secret = after["web_session_secret"].as_str().unwrap();
        assert_eq!(secret.len(), 64);
        assert!(dir.join("config.json.bak").is_file());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn legacy_manual_integration_fields_are_removed_and_old_token_path_closed() {
        let dir = temp_dir("integration-migrate");
        let path = dir.join("config.json");
        let original = json!({
            "download_dir": "/d",
            "web_session_secret": "x".repeat(64),
            "integration": {
                "enabled": true,
                "token_hash": "pbkdf2_sha256$aa$bb",
                "allowed_roots": ["/tmp/old-root"],
                "token": "legacy-plain",
                "stability_seconds": 9,
                "max_attempts": 4,
                "reconcile_interval_seconds": 7
            }
        });
        fs::write(&path, serde_json::to_string(&original).unwrap()).unwrap();
        let _store = ConfigStore::initialize(path.clone()).unwrap();
        let after = read_json(&path);
        let integration = after["integration"].as_object().unwrap();
        for key in ["token_hash", "allowed_roots", "token"] {
            assert!(!integration.contains_key(key), "{key} must be removed");
        }
        assert_eq!(integration.get("enabled"), Some(&json!(true)));
        assert_eq!(integration.get("stability_seconds"), Some(&json!(9)));
        assert_eq!(integration.get("max_attempts"), Some(&json!(4)));
        assert_eq!(
            integration.get("reconcile_interval_seconds"),
            Some(&json!(7))
        );
        // Both main config and backup no longer retain legacy token material.
        for file in [&path, &dir.join("config.json.bak")] {
            let content = fs::read_to_string(file).unwrap();
            assert!(!content.contains("token_hash"), "{file:?}");
            assert!(!content.contains("allowed_roots"), "{file:?}");
            assert!(!content.contains("legacy-plain"), "{file:?}");
        }
        let restarted = ConfigStore::initialize(path).unwrap();
        assert_eq!(
            restarted.data().get("integration"),
            after.get("integration")
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn old_config_without_integration_never_enables_it() {
        let dir = temp_dir("integration");
        let path = dir.join("config.json");
        let original = json!({"download_dir": "/d", "web_session_secret": "x".repeat(64)});
        fs::write(&path, serde_json::to_string(&original).unwrap()).unwrap();
        let store = ConfigStore::initialize(path.clone()).unwrap();
        let after = read_json(&path);
        assert!(
            !after
                .get("integration")
                .and_then(|v| v.get("enabled"))
                .and_then(Value::as_bool)
                .unwrap_or(false)
        );
        assert_eq!(store.data().get("integration"), None);
        assert_eq!(after.get("integration"), None);

        let fresh_dir = temp_dir("integration-fresh");
        ConfigStore::initialize(fresh_dir.join("config.json")).unwrap();
        let fresh = read_json(&fresh_dir.join("config.json"));
        assert!(
            !fresh
                .get("integration")
                .and_then(|v| v.get("enabled"))
                .and_then(Value::as_bool)
                .unwrap_or(false)
        );
        fs::remove_dir_all(&dir).unwrap();
        fs::remove_dir_all(&fresh_dir).unwrap();
    }

    #[test]
    fn d74_integration_toggle_preserves_fields_creates_section_and_persists() {
        let dir = temp_dir("d74-integration-fields");
        let path = dir.join("config.json");
        let original = json!({
            "download_dir": "/d",
            "web_session_secret": "x".repeat(64),
            "integration": {
                "enabled": false,
                "stability_seconds": 9,
                "max_attempts": 4,
                "reconcile_interval_seconds": 7,
                "jobs_file": "/tmp/custom-jobs.json",
                "clients_file": "/tmp/custom-clients.json",
                "future_field": {"keep": true}
            }
        });
        fs::write(&path, serde_json::to_string_pretty(&original).unwrap()).unwrap();
        let mut store = ConfigStore::initialize(path.clone()).unwrap();
        assert!(!store.integration_enabled());

        store.set_integration_enabled(true).unwrap();
        assert!(store.integration_enabled());
        let after = read_json(&path);
        let integration = after["integration"].as_object().unwrap();
        assert_eq!(integration.get("enabled"), Some(&json!(true)));
        assert_eq!(integration.get("stability_seconds"), Some(&json!(9)));
        assert_eq!(integration.get("max_attempts"), Some(&json!(4)));
        assert_eq!(
            integration.get("reconcile_interval_seconds"),
            Some(&json!(7))
        );
        assert_eq!(
            integration.get("jobs_file"),
            Some(&json!("/tmp/custom-jobs.json"))
        );
        assert_eq!(
            integration.get("clients_file"),
            Some(&json!("/tmp/custom-clients.json"))
        );
        assert_eq!(
            integration.get("future_field"),
            Some(&json!({"keep": true}))
        );
        assert_eq!(read_json(&dir.join("config.json.bak")), after);

        store.set_integration_enabled(false).unwrap();
        assert!(!store.integration_enabled());
        let after_off = read_json(&path);
        assert_eq!(after_off["integration"]["enabled"], json!(false));
        assert_eq!(after_off["integration"]["stability_seconds"], json!(9));

        // Missing integration section is created on demand.
        let missing_dir = temp_dir("d74-integration-missing");
        let missing_path = missing_dir.join("config.json");
        fs::write(
            &missing_path,
            serde_json::to_string(&json!({
                "download_dir": "/d",
                "web_session_secret": "y".repeat(64),
                "custom": 7
            }))
            .unwrap(),
        )
        .unwrap();
        let mut missing = ConfigStore::initialize(missing_path.clone()).unwrap();
        assert!(!missing.integration_enabled());
        missing.set_integration_enabled(true).unwrap();
        let created = read_json(&missing_path);
        assert_eq!(created["integration"], json!({"enabled": true}));
        assert_eq!(created["custom"], json!(7));

        fs::remove_dir_all(&dir).unwrap();
        fs::remove_dir_all(&missing_dir).unwrap();
    }

    #[test]
    fn d74_readonly_store_rejects_integration_toggle_without_overwriting() {
        let dir = temp_dir("d74-readonly");
        let path = dir.join("config.json");
        let bak = dir.join("config.json.bak");
        fs::write(&path, b"{ broken").unwrap();
        fs::write(&bak, b"[broken]").unwrap();
        let mut store = ConfigStore::initialize(path.clone()).unwrap();
        assert!(!store.writable());
        let err = store.set_integration_enabled(true).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(fs::read(&path).unwrap(), b"{ broken");
        assert_eq!(fs::read(&bak).unwrap(), b"[broken]");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn sc11_corrupt_main_config_recovers_from_valid_backup() {
        let dir = temp_dir("corrupt-recover");
        let path = dir.join("config.json");
        let broken = b"{ not valid json";
        fs::write(&path, broken).unwrap();
        let bak = dir.join("config.json.bak");
        let backup = json!({
            "download_dir": "/ok",
            "web_password_hash": "pbkdf2_sha256$aa$bb",
            "web_session_secret": "s".repeat(64),
            "unknown": true
        });
        fs::write(&bak, serde_json::to_string_pretty(&backup).unwrap()).unwrap();

        let mut store = ConfigStore::initialize(path.clone()).unwrap();
        assert!(store.writable());
        let repaired = read_json(&path);
        assert_eq!(repaired, backup, "main config must be repaired from .bak");
        assert_eq!(store.data(), repaired.as_object().unwrap());
        assert_eq!(read_json(&bak).get("unknown"), Some(&json!(true)));
        let leftovers: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with("config.json.tmp."))
            .collect();
        assert!(leftovers.is_empty(), "temp leftovers: {leftovers:?}");

        let mut updates = Map::new();
        updates.insert("download_dir".into(), json!("/after"));
        store.update(updates).unwrap();
        assert_eq!(read_json(&path)["download_dir"], json!("/after"));
        assert_eq!(read_json(&bak)["download_dir"], json!("/after"));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn sc11_both_corrupt_preserves_original_files_without_overwrite() {
        let dir = temp_dir("corrupt-both");
        let path = dir.join("config.json");
        let bak = dir.join("config.json.bak");
        let broken_main = b"{ not valid json";
        let broken_bak = b"[not, an, object]";
        fs::write(&path, broken_main).unwrap();
        fs::write(&bak, broken_bak).unwrap();

        let mut store = ConfigStore::initialize(path.clone()).unwrap();
        assert!(!store.writable(), "both-corrupt must never overwrite files");
        assert!(store.data().is_empty());
        assert_eq!(fs::read(&path).unwrap(), broken_main);
        assert_eq!(fs::read(&bak).unwrap(), broken_bak);
        let mut updates = Map::new();
        updates.insert("download_dir".into(), json!("/new"));
        assert!(store.update(updates).is_err());
        assert_eq!(fs::read(&path).unwrap(), broken_main);
        assert_eq!(fs::read(&bak).unwrap(), broken_bak);
        let leftovers: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with("config.json.tmp."))
            .collect();
        assert!(leftovers.is_empty(), "temp leftovers: {leftovers:?}");
        fs::remove_dir_all(&dir).unwrap();
    }
}
