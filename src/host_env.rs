//! Host-environment helpers shared by the Rust web host and the library
//! modules (`local_admin`, `strm`).
//!
//! - `fix_permissions`: legacy `downloader.py:13-50` fnOS ownership/mode fix
//!   (`chown uid:gid` + `chmod 775/664`, silent on failure, no-op on Windows).
//! - `detect_default_download_dir`: legacy `detect_default_download_dir()`
//!   three-step probe (`/volN/<uid>=1000>/光鸭网盘` → `/volN/光鸭网盘` →
//!   `~/Downloads/光鸭网盘`).
//! - `detect_local_ip` / cached probe: legacy `detect_local_ip()` UDP probe
//!   against 223.5.5.5 with hostname fallback on Unix/fnOS; Windows skips the
//!   UDP bind (hostname → 127.0.0.1 only) so local tests/dev runs never bind
//!   `0.0.0.0` and never trigger Windows Firewall prompts (D64).
//! - `runtime_port`: the port the Rust host actually listens on (never a
//!   hard-coded 8998 in generated STRM URLs; the FPK package sets PORT=8999).
//! - `aria2_available`: runtime `aria2c` probe backing `GET /api/settings`'s
//!   `use_aria2` field (legacy `use_aria2 and shutil.which("aria2c")`).

use std::collections::HashSet;
use std::fs;
#[cfg(not(windows))]
use std::net::UdpSocket;
use std::path::Path;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU16, AtomicU64, Ordering};
#[cfg(not(windows))]
use std::time::Duration;

/// Normalise path separators the way the legacy code did (`.replace("\\", "/")`).
fn slash(path: &str) -> String {
    path.replace('\\', "/")
}

fn strip_trailing(path: &str) -> String {
    let normalized = slash(path);
    normalized
        .trim_end_matches('/')
        .to_string()
        .trim()
        .to_string()
}

// ---------------------------------------------------------------------------
// fix_permissions (legacy downloader.py:13-50)
// ---------------------------------------------------------------------------

/// Legacy `_FNOS_VOL_UID_RE = ^/vol\d+/(\d+)(?:/|$)` mapped to `(uid, gid)`.
/// Only UIDs >= 1000 are user space; the default fnOS `Users` group is 1001.
pub fn vol_uid_owner(path: &str) -> Option<(u32, u32)> {
    let normalized = slash(path);
    let rest = normalized.strip_prefix("/vol")?;
    let (vol_part, after_vol) = rest.split_once('/')?;
    if vol_part.is_empty() || !vol_part.chars().all(|ch| ch.is_ascii_digit()) {
        return None;
    }
    let segment = after_vol.split('/').next()?;
    if segment.is_empty() || !segment.chars().all(|ch| ch.is_ascii_digit()) {
        return None;
    }
    let uid: u32 = segment.parse().ok()?;
    (uid >= 1000).then_some((uid, 1001))
}

/// Combine the volume-UID rule with the parent-directory stat rule of the
/// legacy `fix_permissions`:
/// `parent.uid >= 1000` overrides both uid and gid; otherwise a parent
/// `gid >= 100` only replaces the group while the volume UID stays.
pub fn infer_owner(path: &str, parent_owner: Option<(u32, u32)>) -> Option<(u32, u32)> {
    let mut uid = None;
    let mut gid = None;
    if let Some((candidate, group)) = vol_uid_owner(path) {
        uid = Some(candidate);
        gid = Some(group);
    }
    if let Some((parent_uid, parent_gid)) = parent_owner {
        if parent_uid >= 1000 {
            uid = Some(parent_uid);
            gid = Some(parent_gid);
        } else if uid.is_some() && parent_gid >= 100 {
            gid = Some(parent_gid);
        }
    }
    uid.map(|uid| (uid, gid.unwrap_or(uid)))
}

/// Target permission bits: directories 0o775, other entries 0o664.
pub fn target_mode(is_dir: bool) -> u32 {
    if is_dir { 0o775 } else { 0o664 }
}

#[cfg(unix)]
fn parent_owner(path: &Path) -> Option<(u32, u32)> {
    use std::os::unix::fs::MetadataExt;
    let parent = path.parent()?;
    if parent.as_os_str().is_empty() || !parent.exists() {
        return None;
    }
    let meta = fs::metadata(parent).ok()?;
    Some((meta.uid(), meta.gid()))
}

/// Best-effort fnOS permission fix. Every failure is silently ignored, exactly
/// like the legacy `try: ... except Exception: pass` blocks.
pub fn fix_permissions(path: &str) {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return;
    }
    let target = Path::new(trimmed);
    let Ok(meta) = fs::symlink_metadata(target) else {
        return;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let normalized = match fs::canonicalize(target) {
            Ok(resolved) => slash(&resolved.to_string_lossy()),
            Err(_) => slash(trimmed),
        };
        let owner = infer_owner(&normalized, parent_owner(target));
        if let Some((uid, gid)) = owner {
            let _ = std::os::unix::fs::chown(target, Some(uid), Some(gid));
        }
        let mode = target_mode(meta.is_dir());
        let _ = fs::set_permissions(target, fs::Permissions::from_mode(mode));
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
    }
}

// ---------------------------------------------------------------------------
// detect_default_download_dir (legacy web_server.py:135-157)
// ---------------------------------------------------------------------------

/// Is the mount point a fnOS storage volume (`/vol1`, `/vol01`, `/vol2`...)?
pub fn is_vol_mount(mount: &str) -> bool {
    mount
        .strip_prefix("/vol")
        .map(|rest| !rest.is_empty() && rest.chars().all(|ch| ch.is_ascii_digit()))
        .unwrap_or(false)
}

/// Storage volumes discovered from `/proc/mounts` plus `/vol0../vol32` probes.
pub fn discover_storage_volumes() -> Vec<String> {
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

/// First `uid >= 1000` directory directly under a volume (follows symlinks,
/// like `DirEntry.is_dir(follow_symlinks=True)`).
pub fn first_uid_space(volume: &str) -> Option<String> {
    let entries = fs::read_dir(volume).ok()?;
    let mut candidates: Vec<(u64, String)> = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if !name.chars().all(|ch| ch.is_ascii_digit()) {
            continue;
        }
        let Ok(uid) = name.parse::<u64>() else {
            continue;
        };
        if uid < 1000 {
            continue;
        }
        if !fs::metadata(entry.path())
            .map(|m| m.is_dir())
            .unwrap_or(false)
        {
            continue;
        }
        candidates.push((uid, slash(&entry.path().to_string_lossy())));
    }
    candidates.sort_by_key(|(uid, _)| *uid);
    candidates.into_iter().next().map(|(_, path)| path)
}

fn home_dir() -> String {
    for key in ["HOME", "USERPROFILE"] {
        if let Ok(value) = std::env::var(key) {
            let trimmed = value.trim();
            if !trimmed.is_empty() {
                return slash(trimmed);
            }
        }
    }
    let drive = std::env::var("HOMEDRIVE").unwrap_or_default();
    let path = std::env::var("HOMEPATH").unwrap_or_default();
    if !drive.is_empty() || !path.is_empty() {
        return slash(&format!("{drive}{path}"));
    }
    ".".to_string()
}

/// Pure decision core of the three-step probe.
///
/// 1. a configured directory that exists on disk wins;
/// 2. `/volN/<uid>=1000>/光鸭网盘` for the first volume with a user space;
/// 3. `/volN/光鸭网盘` for the first volume;
/// 4. `$HOME/Downloads/光鸭网盘` (Windows fallback included).
pub fn choose_default_download_dir(
    preferred: &str,
    preferred_exists: bool,
    volumes: &[String],
    first_uid_space: &dyn Fn(&str) -> Option<String>,
    home: &str,
) -> String {
    let cleaned = strip_trailing(preferred);
    if !cleaned.is_empty() && preferred_exists {
        return cleaned;
    }
    for volume in volumes {
        if let Some(space) = first_uid_space(volume) {
            return format!("{}/光鸭网盘", strip_trailing(&space));
        }
    }
    if let Some(volume) = volumes.first() {
        return format!("{}/光鸭网盘", strip_trailing(volume));
    }
    format!("{}/Downloads/光鸭网盘", strip_trailing(home))
}

/// Legacy `detect_default_download_dir(preferred)` with real host probes.
pub fn detect_default_download_dir(preferred: &str) -> String {
    let cleaned = strip_trailing(preferred);
    let preferred_exists = !cleaned.is_empty() && Path::new(&cleaned).is_dir();
    let volumes = discover_storage_volumes();
    choose_default_download_dir(
        &cleaned,
        preferred_exists,
        &volumes,
        &first_uid_space,
        &home_dir(),
    )
}

// ---------------------------------------------------------------------------
// detect_local_ip (legacy web_server.py:51-70)
// ---------------------------------------------------------------------------

/// Legacy `detect_local_ip()` on Unix/fnOS: UDP probe to 223.5.5.5:80,
/// hostname fallback, final fallback 127.0.0.1. Loopback results are rejected
/// at every step.
///
/// Linux production (including fnOS) keeps this exact UDP probe.  Windows uses
/// the hostname-only variant below (D64) so `cargo test` and local development
/// never bind `0.0.0.0:0`, which triggers a Windows Firewall prompt per fresh
/// test/debug binary.
#[cfg(not(windows))]
pub fn detect_local_ip() -> String {
    if let Ok(socket) = UdpSocket::bind("0.0.0.0:0") {
        let _ = socket.set_read_timeout(Some(Duration::from_millis(500)));
        if socket.connect("223.5.5.5:80").is_ok()
            && let Ok(addr) = socket.local_addr()
        {
            let ip = addr.ip().to_string();
            if !ip.is_empty() && !ip.starts_with("127.") && ip != "0.0.0.0" {
                return ip;
            }
        }
    }
    hostname_ip().unwrap_or_else(|| "127.0.0.1".to_string())
}

/// Windows variant of `detect_local_ip()` (D64): resolve the hostname and fall
/// back to 127.0.0.1 without opening any socket, so Windows local tests and
/// dev runs never bind `0.0.0.0`.  Production fnOS runs the Unix variant above
/// with the legacy UDP probe unchanged.
#[cfg(windows)]
pub fn detect_local_ip() -> String {
    hostname_ip().unwrap_or_else(|| "127.0.0.1".to_string())
}

fn hostname_ip() -> Option<String> {
    let hostname = std::env::var("HOSTNAME")
        .ok()
        .filter(|v| !v.trim().is_empty())?;
    let addrs: HashSet<_> = std::net::ToSocketAddrs::to_socket_addrs(&(hostname.as_str(), 0))
        .ok()?
        .map(|addr| addr.ip().to_string())
        .collect();
    addrs
        .into_iter()
        .find(|ip| !ip.starts_with("127.") && ip != "0.0.0.0")
}

/// Probe-injectable variant used by unit tests (no network access).
pub fn detect_local_ip_with(probe: &dyn Fn() -> Option<String>) -> String {
    match probe() {
        Some(ip) if !ip.is_empty() && !ip.starts_with("127.") => ip,
        _ => "127.0.0.1".to_string(),
    }
}

/// Process-wide cached detection so `.strm` writes and status reads agree and
/// no request repeatedly blocks on a socket probe.
pub fn cached_local_ip() -> String {
    static CACHE: OnceLock<String> = OnceLock::new();
    CACHE.get_or_init(detect_local_ip).clone()
}

// ---------------------------------------------------------------------------
// runtime port (never hard-code the legacy 8998 in generated STRM URLs)
// ---------------------------------------------------------------------------

static RUNTIME_PORT: AtomicU16 = AtomicU16::new(0);

/// Called by `main.rs` once the effective listen port is resolved (CLI flag,
/// `PORT` env from the FPK package = 8999, or the binary default).
pub fn set_runtime_port(port: u16) {
    RUNTIME_PORT.store(port, Ordering::Relaxed);
}

/// Port resolution core kept pure so tests do not mutate process globals.
pub fn resolve_runtime_port(stored: u16, env_port: Option<u16>) -> u16 {
    if stored != 0 {
        return stored;
    }
    match env_port {
        Some(port) if port != 0 => port,
        _ => crate::strm::DEFAULT_PORT,
    }
}

/// Port used when composing default STRM base URLs. Order: explicit runtime
/// port (main.rs) → `PORT` env → `GYP_PORT` → binary default 8998.
pub fn runtime_port() -> u16 {
    let env_port = ["PORT", "GYP_PORT"].iter().find_map(|key| {
        std::env::var(key)
            .ok()
            .and_then(|raw| raw.trim().parse::<u16>().ok())
    });
    resolve_runtime_port(RUNTIME_PORT.load(Ordering::Relaxed), env_port)
}

// ---------------------------------------------------------------------------
// aria2 runtime probe (legacy downloader.py:99 `use_aria2 and which("aria2c")`)
// ---------------------------------------------------------------------------

fn executable_in(dir: &Path, name: &str) -> bool {
    let candidate = dir.join(name);
    let Ok(meta) = fs::metadata(candidate) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// True when an `aria2c` executable is reachable through `PATH`.
pub fn aria2_available() -> bool {
    aria2_available_in(std::env::var_os("PATH").as_deref())
}

pub fn aria2_available_in(path: Option<&std::ffi::OsStr>) -> bool {
    let Some(path) = path else {
        return false;
    };
    std::env::split_paths(path)
        .any(|dir| executable_in(&dir, "aria2c") || executable_in(&dir, "aria2c.exe"))
}

static ARIA2_CACHE: AtomicU64 = AtomicU64::new(0);

/// Cached runtime probe so `GET /api/settings` does not scan `PATH` on every
/// poll but still reflects availability discovered after startup.
pub fn cached_aria2_available() -> bool {
    let cached = ARIA2_CACHE.load(Ordering::Relaxed);
    if cached != 0 {
        return cached == 2;
    }
    let available = aria2_available();
    ARIA2_CACHE.store(if available { 2 } else { 1 }, Ordering::Relaxed);
    available
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vol_uid_owner_matches_legacy_regex() {
        assert_eq!(vol_uid_owner("/vol1/1000/光鸭网盘"), Some((1000, 1001)));
        assert_eq!(vol_uid_owner("/vol12/1001"), Some((1001, 1001)));
        assert_eq!(vol_uid_owner("/vol1/999/x"), None);
        assert_eq!(vol_uid_owner("/vol1/abc/x"), None);
        assert_eq!(vol_uid_owner("/volume1/1000/x"), None);
    }

    #[test]
    fn infer_owner_mirrors_parent_stat_rules() {
        // Volume UID rule only.
        assert_eq!(infer_owner("/vol1/1000/x", None), Some((1000, 1001)));
        // Parent owned by a fnOS user overrides both uid and gid.
        assert_eq!(
            infer_owner("/vol1/1000/x", Some((1002, 1003))),
            Some((1002, 1003))
        );
        // Non-user parent keeps the volume UID but inherits gid >= 100.
        assert_eq!(
            infer_owner("/vol1/1000/x", Some((0, 101))),
            Some((1000, 101))
        );
        // gid < 100 is ignored.
        assert_eq!(
            infer_owner("/vol1/1000/x", Some((0, 0))),
            Some((1000, 1001))
        );
        // No volume UID and a system parent: nothing to chown.
        assert_eq!(infer_owner("/tmp/x", Some((0, 0))), None);
        // Parent >= 1000 alone is enough.
        assert_eq!(
            infer_owner("/tmp/x", Some((1000, 1001))),
            Some((1000, 1001))
        );
    }

    #[test]
    fn target_modes_are_legacy_775_and_664() {
        assert_eq!(target_mode(true), 0o775);
        assert_eq!(target_mode(false), 0o664);
    }

    #[test]
    fn fix_permissions_is_silent_for_missing_and_empty_paths() {
        fix_permissions("");
        fix_permissions("   ");
        fix_permissions("/definitely/not/a/real/path/for/d46");
    }

    #[test]
    fn default_download_dir_prefers_configured_existing_dir() {
        let volumes = vec!["/vol1".to_string()];
        let got = choose_default_download_dir(
            "/data/existing/",
            true,
            &volumes,
            &|_| Some("/vol1/1000".to_string()),
            "/home/nas",
        );
        assert_eq!(got, "/data/existing");
    }

    #[test]
    fn default_download_dir_uses_uid_space_then_volume_then_home() {
        let volumes = vec!["/vol1".to_string(), "/vol2".to_string()];
        let uid = choose_default_download_dir(
            "",
            false,
            &volumes,
            &|vol| (vol == "/vol2").then(|| "/vol2/1005".to_string()),
            "/home/nas",
        );
        assert_eq!(uid, "/vol2/1005/光鸭网盘");
        let plain = choose_default_download_dir("", false, &volumes, &|_| None, "/home/nas");
        assert_eq!(plain, "/vol1/光鸭网盘");
        let home = choose_default_download_dir("", false, &[], &|_| None, "/home/nas/");
        assert_eq!(home, "/home/nas/Downloads/光鸭网盘");
        // Configured but missing falls through to the probe.
        let missing = choose_default_download_dir(
            "/missing",
            false,
            &volumes,
            &|_| Some("/vol1/1000".to_string()),
            "/home/nas",
        );
        assert_eq!(missing, "/vol1/1000/光鸭网盘");
    }

    /// D64: the real Windows detection path must not open a `0.0.0.0` UDP
    /// socket (the old probe triggered Windows Firewall prompts in `cargo test`).
    #[cfg(windows)]
    #[test]
    fn windows_local_ip_detection_uses_hostname_without_unspecified_bind() {
        let ip = detect_local_ip();
        assert!(!ip.trim().is_empty());
        assert!(ip == "127.0.0.1" || !ip.starts_with("127."));
    }

    #[test]
    fn local_ip_probe_rejects_loopback_and_empty() {
        assert_eq!(
            detect_local_ip_with(&|| Some("127.0.0.1".to_string())),
            "127.0.0.1"
        );
        assert_eq!(detect_local_ip_with(&|| Some(String::new())), "127.0.0.1");
        assert_eq!(detect_local_ip_with(&|| None), "127.0.0.1");
        assert_eq!(
            detect_local_ip_with(&|| Some("192.168.1.50".to_string())),
            "192.168.1.50"
        );
    }

    #[test]
    fn runtime_port_resolution_prefers_explicit_then_env_then_default() {
        assert_eq!(resolve_runtime_port(8999, Some(9000)), 8999);
        assert_eq!(resolve_runtime_port(0, Some(8999)), 8999);
        assert_eq!(resolve_runtime_port(0, None), 8998);
        assert_eq!(resolve_runtime_port(0, Some(0)), 8998);
    }

    #[test]
    fn aria2_probe_checks_path_entries() {
        assert!(!aria2_available_in(None));
        let dir = std::env::temp_dir().join(format!("gyp-d46-aria2-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        assert!(!aria2_available_in(Some(dir.as_os_str())));
        let bin = dir.join("aria2c");
        fs::write(&bin, b"#!/bin/sh\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
        }
        assert!(aria2_available_in(Some(dir.as_os_str())));
        fs::remove_dir_all(&dir).unwrap();
    }
}
