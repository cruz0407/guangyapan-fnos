//! D66: in-app fnOS auto update.
//!
//! The web process never downloads packages or talks to the App Center socket
//! itself. `POST /api/update/start` spawns the hidden `update-worker` CLI
//! through `systemd-run --unit=guangyapan-rust-updater --collect` so the
//! download/verify/stage/install flow survives a web server restart (the App
//! Center restarts the app after installation). State is persisted atomically
//! in a fixed state directory and guarded by a PID lock file so concurrent or
//! duplicate submissions are rejected.
//!
//! Security boundaries:
//! * Only HTTPS requests to the fixed GitHub repository
//!   `cruz0407/guangyapan-fnos` are allowed; redirects are validated hop by hop
//!   and may only lead to HTTPS GitHub asset CDN hosts.
//! * The downloaded FPK is verified against the release `SHA256SUMS.txt` AND
//!   its locally computed SHA-256, plus the GitHub release asset digest when
//!   the API provides one (the Releases-page fallback has no asset digest).
//! * The FPK manifest must declare appname `guangyapan-rust`, port `8999` and
//!   a version strictly greater than the running version.
//! * App Center RPC calls go over the fixed local Unix socket
//!   `/var/run/com.trim.app.center.sock`; HTTP redirects are never followed.
//! * Unsigned/unverified packages are never silently accepted: the worker
//!   pauses in `awaiting_confirmation` with the App Center fingerprint and
//!   only submits `signatureConfirmation` after an explicit user confirmation
//!   bound to the stored package SHA-256 and fingerprint.
//! * Non-Unix platforms (Windows dev builds) never touch Unix sockets and
//!   report the feature as unsupported with manual-download fallback.

use crate::crypto::{Sha256, hex_encode};
use crate::web::{GITHUB_REPO_URL, runtime_profile_version, version_is_newer};
use flate2::read::GzDecoder;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const APP_CENTER_SOCKET: &str = "/var/run/com.trim.app.center.sock";
pub const DEFAULT_STATE_DIR: &str = "/var/tmp/guangyapan-rust-update";
#[cfg_attr(not(unix), allow(dead_code))]
pub const UPDATE_UNIT: &str = "guangyapan-rust-updater";
pub const RUST_APPNAME: &str = "guangyapan-rust";
pub const RUST_PORT: &str = "8999";
const RELEASE_DOWNLOAD_PREFIX: &str = "/cruz0407/guangyapan-fnos/releases/download/";
const MAX_FPK_BYTES: u64 = 512 * 1024 * 1024;
const MAX_SUMS_BYTES: usize = 1024 * 1024;
#[cfg_attr(not(unix), allow(dead_code))]
const MAX_HTTP_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
const STALE_LOCK_SECS: f64 = 900.0;
const ACTIVE_STALE_SECS: u64 = 900;
/// Confirmation state is valid for one hour (mirrors `can_confirm`).
const CONFIRM_TTL_SECS: u64 = 3600;

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

fn now_unix() -> u64 {
    now_secs() as u64
}

fn state_dir_from_env() -> PathBuf {
    std::env::var("GYP_UPDATE_STATE_DIR")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(DEFAULT_STATE_DIR))
}

pub fn state_dir() -> PathBuf {
    state_dir_from_env()
}

fn socket_path() -> PathBuf {
    std::env::var("GYP_APPCENTER_SOCKET")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(APP_CENTER_SOCKET))
}

fn installed_manifest_override() -> Option<PathBuf> {
    std::env::var("GYP_UPDATE_INSTALLED_MANIFEST")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

// ---------------------------------------------------------------------------
// Platform support
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SupportInfo {
    pub supported: bool,
    pub reason: String,
}

fn support_for(unix: bool, socket_exists: bool, systemd_run: bool) -> SupportInfo {
    if !unix {
        return SupportInfo {
            supported: false,
            reason: "当前平台不支持 fnOS 应用中心自动更新，请手动下载安装包更新".to_string(),
        };
    }
    if !socket_exists {
        return SupportInfo {
            supported: false,
            reason:
                "未检测到 fnOS 应用中心服务（缺少 /var/run/com.trim.app.center.sock），请手动下载安装包更新"
                    .to_string(),
        };
    }
    if !systemd_run {
        return SupportInfo {
            supported: false,
            reason: "当前环境缺少 systemd-run，无法后台执行更新，请手动下载安装包更新".to_string(),
        };
    }
    SupportInfo {
        supported: true,
        reason: String::new(),
    }
}

#[cfg(unix)]
fn systemd_run_available() -> bool {
    let Some(paths) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&paths).any(|dir| dir.join("systemd-run").is_file())
}

pub fn platform_support() -> SupportInfo {
    #[cfg(unix)]
    {
        support_for(true, socket_path().exists(), systemd_run_available())
    }
    #[cfg(not(unix))]
    {
        support_for(false, false, false)
    }
}

// ---------------------------------------------------------------------------
// Atomic state persistence and process lock
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct UpdateState {
    pub stage: String,
    pub progress: u64,
    pub message: String,
    pub target_version: String,
    pub current_version: String,
    pub needs_confirmation: bool,
    pub fingerprint: String,
    pub package_sha256: String,
    #[serde(default)]
    pub staged_path: String,
    #[serde(default)]
    pub package_type: String,
    #[serde(default)]
    pub download_task_id: String,
    #[serde(default)]
    pub installed_volume_id: String,
    #[serde(default)]
    pub task_id: String,
    #[serde(default)]
    pub error: String,
    #[serde(default)]
    pub updated_at: u64,
}

fn state_path(dir: &Path) -> PathBuf {
    dir.join("state.json")
}

fn lock_path(dir: &Path) -> PathBuf {
    dir.join("update.lock")
}

fn write_json_atomic(path: &Path, data: &Value) -> io::Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o750));
    }
    let bytes = serde_json::to_vec_pretty(data)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
    let file_name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path has no file name"))?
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
        file.ok_or_else(|| io::Error::new(io::ErrorKind::AlreadyExists, "no temp name"))?;
    let result = (|| -> io::Result<()> {
        file.write_all(&bytes)?;
        file.flush()?;
        file.sync_all()?;
        drop(file);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
        }
        fs::rename(&tmp, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

fn write_state(dir: &Path, state: &UpdateState) -> Result<(), String> {
    let mut copy = state.clone();
    copy.updated_at = now_unix();
    let value = serde_json::to_value(&copy).map_err(|err| err.to_string())?;
    write_json_atomic(&state_path(dir), &value).map_err(|err| format!("状态写入失败: {err}"))
}

fn read_state(dir: &Path) -> Option<UpdateState> {
    let raw = fs::read(state_path(dir)).ok()?;
    serde_json::from_slice::<UpdateState>(&raw).ok()
}

fn pid_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    #[cfg(target_os = "linux")]
    {
        Path::new(&format!("/proc/{pid}")).exists()
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = pid;
        false
    }
}

fn lock_is_active(dir: &Path) -> bool {
    let path = lock_path(dir);
    let Ok(raw) = fs::read_to_string(&path) else {
        return false;
    };
    let mut lines = raw.lines();
    let pid = lines
        .next()
        .and_then(|value| value.trim().parse::<u32>().ok())
        .unwrap_or(0);
    if pid == std::process::id() {
        return true;
    }
    if pid_alive(pid) {
        return true;
    }
    // Unknown liveness (non-Linux) falls back to the recorded lock timestamp;
    // locks without a timestamp are legacy/abandoned and get reclaimed.
    let recorded = lines
        .next()
        .and_then(|value| value.trim().parse::<u64>().ok())
        .unwrap_or(0);
    !cfg!(target_os = "linux") && recorded > 0 && now_secs() - (recorded as f64) < STALE_LOCK_SECS
}

struct ProcessLock {
    path: PathBuf,
}

impl Drop for ProcessLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn acquire_lock(dir: &Path) -> Result<ProcessLock, String> {
    fs::create_dir_all(dir).map_err(|err| format!("无法创建更新状态目录: {err}"))?;
    let path = lock_path(dir);
    for _ in 0..2 {
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut file) => {
                let _ = writeln!(file, "{}\n{}", std::process::id(), now_unix());
                let _ = file.flush();
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
                }
                return Ok(ProcessLock { path });
            }
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
                if lock_is_active(dir) {
                    return Err("更新任务正在进行中".to_string());
                }
                let _ = fs::remove_file(&path);
            }
            Err(err) => return Err(format!("无法创建更新锁: {err}")),
        }
    }
    Err("更新任务正在进行中".to_string())
}

// ---------------------------------------------------------------------------
// Release metadata, URL validation, asset selection and download
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseAsset {
    pub name: String,
    pub download_url: String,
    pub digest: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseInfo {
    pub version: String,
    pub asset: ReleaseAsset,
    pub sums_name: String,
    pub sums_url: String,
}

fn asset_arch_tag(arch: &str) -> Result<&'static str, String> {
    match arch {
        "x86_64" => Ok("x86_64"),
        "aarch64" | "arm64" => Ok("arm"),
        other => Err(format!("当前架构 {other} 不受支持，请手动下载安装包更新")),
    }
}

fn is_safe_token(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_' | '+'))
}

fn strip_v(tag: &str) -> &str {
    let trimmed = tag.trim();
    trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed)
}

fn parse_https_url(raw: &str) -> Result<reqwest::Url, String> {
    let url = reqwest::Url::parse(raw.trim()).map_err(|_| "更新地址格式无效".to_string())?;
    if url.scheme() != "https" {
        return Err("拒绝非 HTTPS 更新地址".to_string());
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("拒绝包含凭据的更新地址".to_string());
    }
    if url.port().is_some_and(|port| port != 443) {
        return Err("拒绝非标准端口的更新地址".to_string());
    }
    if url.fragment().is_some() {
        return Err("拒绝包含片段的更新地址".to_string());
    }
    Ok(url)
}

fn validate_release_download_url(raw: &str, filename: &str) -> Result<reqwest::Url, String> {
    if filename.is_empty()
        || filename.contains('/')
        || filename.contains('\\')
        || filename.contains("..")
    {
        return Err("更新包文件名无效".to_string());
    }
    let url = parse_https_url(raw)?;
    if url.host_str() != Some("github.com") {
        return Err("更新地址必须指向 GitHub 固定仓库".to_string());
    }
    let path = url.path();
    if !path.starts_with(RELEASE_DOWNLOAD_PREFIX) {
        return Err("更新地址不属于固定 GitHub 仓库".to_string());
    }
    if path.contains("..") || !path.ends_with(&format!("/{filename}")) {
        return Err("更新地址与目标安装包不匹配".to_string());
    }
    Ok(url)
}

fn validate_redirect_url(
    current: &reqwest::Url,
    location: &str,
    filename: &str,
) -> Result<reqwest::Url, String> {
    let joined = current
        .join(location.trim())
        .map_err(|_| "更新包下载重定向地址无效".to_string())?;
    let url = parse_https_url(joined.as_str())?;
    match url.host_str() {
        Some("github.com") => validate_release_download_url(url.as_str(), filename),
        Some(
            "objects.githubusercontent.com"
            | "release-assets.githubusercontent.com"
            | "github-releases.githubusercontent.com",
        ) => Ok(url),
        _ => Err("拒绝重定向到非 GitHub/HTTPS 主机".to_string()),
    }
}

fn parse_digest(value: &str) -> Result<String, String> {
    let raw = value.trim();
    let Some(hash) = raw.strip_prefix("sha256:") else {
        return Err("GitHub 资产 digest 不是 SHA256 格式".to_string());
    };
    let hash = hash.trim().to_ascii_lowercase();
    if hash.len() != 64 || !hash.chars().all(|ch| ch.is_ascii_hexdigit()) {
        return Err("GitHub 资产 digest 无效".to_string());
    }
    Ok(hash)
}

fn parse_sha256sums(text: &str, filename: &str) -> Option<String> {
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let hash = parts.next()?;
        let name = parts.next()?.trim_start_matches('*');
        if name == filename {
            let hash = hash.to_ascii_lowercase();
            if hash.len() == 64 && hash.chars().all(|ch| ch.is_ascii_hexdigit()) {
                return Some(hash);
            }
            return None;
        }
    }
    None
}

/// Select the architecture asset from a GitHub `releases/latest` JSON payload.
pub fn select_release_asset(
    data: &Value,
    arch: &str,
    current_version: &str,
) -> Result<ReleaseInfo, String> {
    let tag = data
        .get("tag_name")
        .and_then(Value::as_str)
        .map(strip_v)
        .unwrap_or("");
    if !is_safe_token(tag) {
        return Err("GitHub Release 版本号无效".to_string());
    }
    if !version_is_newer(tag, current_version) {
        return Err("当前已是最新版本，无需更新".to_string());
    }
    let arch_tag = asset_arch_tag(arch)?;
    let expected_name = format!("guangyapan-{tag}-{arch_tag}.fpk");
    let assets = data
        .get("assets")
        .and_then(Value::as_array)
        .ok_or_else(|| "GitHub Release 缺少资产列表".to_string())?;
    let mut asset = None;
    let mut sums = None;
    for item in assets {
        let Some(name) = item.get("name").and_then(Value::as_str) else {
            continue;
        };
        if name == expected_name {
            let url = item
                .get("browser_download_url")
                .and_then(Value::as_str)
                .ok_or_else(|| "更新资产缺少下载地址".to_string())?;
            validate_release_download_url(url, name)?;
            let digest = match item.get("digest") {
                None | Some(Value::Null) => String::new(),
                Some(Value::String(raw)) => parse_digest(raw)?,
                Some(_) => return Err("GitHub 资产 digest 无效".to_string()),
            };
            asset = Some(ReleaseAsset {
                name: name.to_string(),
                download_url: url.to_string(),
                digest,
            });
        } else if name == "SHA256SUMS.txt" {
            let url = item
                .get("browser_download_url")
                .and_then(Value::as_str)
                .ok_or_else(|| "SHA256SUMS 资产缺少下载地址".to_string())?;
            validate_release_download_url(url, name)?;
            sums = Some((name.to_string(), url.to_string()));
        }
    }
    let asset = asset.ok_or_else(|| format!("Release v{tag} 未找到架构安装包 {expected_name}"))?;
    let (sums_name, sums_url) =
        sums.ok_or_else(|| format!("Release v{tag} 缺少 SHA256SUMS.txt，拒绝自动更新"))?;
    Ok(ReleaseInfo {
        version: tag.to_string(),
        asset,
        sums_name,
        sums_url,
    })
}

fn safe_reqwest_error(err: &reqwest::Error) -> String {
    if err.is_timeout() {
        "请求超时".to_string()
    } else if err.is_connect() {
        "无法连接下载服务器".to_string()
    } else if err.is_redirect() {
        "下载重定向被拒绝".to_string()
    } else {
        "下载请求失败".to_string()
    }
}

async fn get_checked(
    client: &reqwest::Client,
    mut url: reqwest::Url,
    filename: &str,
) -> Result<reqwest::Response, String> {
    for _ in 0..=5 {
        let response = client
            .get(url.clone())
            .send()
            .await
            .map_err(|err| safe_reqwest_error(&err))?;
        let status = response.status();
        if status.is_redirection() {
            let location = response
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|value| value.to_str().ok())
                .ok_or_else(|| "下载重定向缺少目标地址".to_string())?;
            url = validate_redirect_url(&url, location, filename)?;
            continue;
        }
        if status.as_u16() != 200 {
            return Err(format!("下载失败: HTTP {}", status.as_u16()));
        }
        return Ok(response);
    }
    Err("更新包下载重定向次数过多".to_string())
}

async fn fetch_small_checked(
    client: &reqwest::Client,
    raw_url: &str,
    filename: &str,
    max_bytes: usize,
) -> Result<Vec<u8>, String> {
    let url = validate_release_download_url(raw_url, filename)?;
    let mut response = get_checked(client, url, filename).await?;
    let mut out = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|err| safe_reqwest_error(&err))?
    {
        if out.len() + chunk.len() > max_bytes {
            return Err("下载内容超出大小限制".to_string());
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

fn verify_download_digest(local_sha256: &str, expected_digest: &str) -> Result<(), String> {
    if !expected_digest.is_empty() && local_sha256 != expected_digest {
        return Err("更新包 SHA256 与 GitHub 资产 digest 不一致".to_string());
    }
    Ok(())
}

fn verify_download_sums(local_sha256: &str, sums_text: &str, filename: &str) -> Result<(), String> {
    let expected = parse_sha256sums(sums_text, filename)
        .ok_or_else(|| format!("SHA256SUMS.txt 缺少 {filename} 的校验值"))?;
    if expected != local_sha256 {
        return Err("更新包 SHA256 与 SHA256SUMS.txt 不一致".to_string());
    }
    Ok(())
}

async fn download_package_once(
    client: &reqwest::Client,
    release: &ReleaseInfo,
    dir: &Path,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<(PathBuf, String), String> {
    let url = validate_release_download_url(&release.asset.download_url, &release.asset.name)?;
    let mut response = get_checked(client, url, &release.asset.name).await?;
    let total = response.content_length().unwrap_or(0);
    let part_path = dir.join(format!("{}.part", release.asset.name));
    let _ = fs::remove_file(&part_path);
    let mut file = File::create(&part_path).map_err(|err| format!("无法写入更新包: {err}"))?;
    let mut hasher = Sha256::new();
    let mut written = 0u64;
    let download_result: Result<(), String> = async {
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|err| safe_reqwest_error(&err))?
        {
            written += chunk.len() as u64;
            if written > MAX_FPK_BYTES {
                return Err("更新包大小超出限制".to_string());
            }
            file.write_all(&chunk)
                .map_err(|err| format!("写入更新包失败: {err}"))?;
            hasher.update(&chunk);
            progress(written, total);
        }
        file.flush()
            .map_err(|err| format!("写入更新包失败: {err}"))?;
        file.sync_all()
            .map_err(|err| format!("刷新更新包失败: {err}"))?;
        Ok(())
    }
    .await;
    drop(file);
    if let Err(err) = download_result {
        let _ = fs::remove_file(&part_path);
        return Err(err);
    }
    Ok((part_path, hex_encode(&hasher.finalize())))
}

async fn download_and_verify(
    client: &reqwest::Client,
    release: &ReleaseInfo,
    dir: &Path,
    current_version: &str,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<(PathBuf, String, String), String> {
    fs::create_dir_all(dir).map_err(|err| format!("无法创建更新下载目录: {err}"))?;
    // One bounded retry for transient network failures. Each attempt writes a
    // fresh .part file (removed on failure), so partial bytes are never mixed.
    let (part_path, sha256) = match download_package_once(client, release, dir, progress).await {
        Ok(result) => result,
        Err(_) => download_package_once(client, release, dir, progress).await?,
    };
    let final_path = dir.join(&release.asset.name);
    if let Err(message) = verify_download_digest(&sha256, &release.asset.digest) {
        let _ = fs::remove_file(&part_path);
        return Err(message);
    }
    let sums_bytes = match fetch_small_checked(
        client,
        &release.sums_url,
        &release.sums_name,
        MAX_SUMS_BYTES,
    )
    .await
    {
        Ok(bytes) => bytes,
        Err(err) => {
            let _ = fs::remove_file(&part_path);
            return Err(err);
        }
    };
    let sums_text = String::from_utf8_lossy(&sums_bytes);
    if let Err(message) = verify_download_sums(&sha256, &sums_text, &release.asset.name) {
        let _ = fs::remove_file(&part_path);
        return Err(message);
    }
    if let Err(err) = fs::rename(&part_path, &final_path) {
        let _ = fs::remove_file(&part_path);
        return Err(format!("保存更新包失败: {err}"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&final_path, fs::Permissions::from_mode(0o600));
    }
    let manifest_version = read_fpk_manifest(&final_path)?;
    if let Err(message) =
        validate_downloaded_manifest(&manifest_version, &release.version, current_version)
    {
        let _ = fs::remove_file(&final_path);
        return Err(message);
    }
    Ok((
        final_path,
        sha256,
        manifest_version.get("version").cloned().unwrap_or_default(),
    ))
}

// ---------------------------------------------------------------------------
// FPK manifest parsing/validation
// ---------------------------------------------------------------------------

fn tar_field(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).trim().to_string()
}

fn parse_octal(bytes: &[u8]) -> Result<usize, String> {
    let text = tar_field(bytes);
    if text.is_empty() {
        return Ok(0);
    }
    usize::from_str_radix(&text, 8).map_err(|_| "FPK tar 头部大小无效".to_string())
}

fn read_some<R: Read>(reader: &mut R, buf: &mut [u8]) -> Result<usize, String> {
    let mut filled = 0;
    while filled < buf.len() {
        let read = reader
            .read(&mut buf[filled..])
            .map_err(|_| "读取 FPK 失败".to_string())?;
        if read == 0 {
            break;
        }
        filled += read;
    }
    Ok(filled)
}

fn skip_bytes<R: Read>(reader: &mut R, mut count: u64) -> Result<(), String> {
    let mut buf = [0u8; 4096];
    while count > 0 {
        let take = count.min(buf.len() as u64) as usize;
        let got = read_some(reader, &mut buf[..take])?;
        if got == 0 {
            return Err("FPK 文件不完整".to_string());
        }
        count -= got as u64;
    }
    Ok(())
}

fn parse_manifest_text(text: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        if key.is_empty() {
            continue;
        }
        let value = value.trim();
        let value = value
            .strip_prefix('"')
            .and_then(|v| v.strip_suffix('"'))
            .or_else(|| value.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')))
            .unwrap_or(value);
        map.insert(key.to_string(), value.to_string());
    }
    map
}

fn manifest_strings(text: &str) -> HashMap<String, String> {
    parse_manifest_text(text)
}

/// Read `manifest` from a gzip-compressed USTAR FPK outer archive.
pub fn read_fpk_manifest(path: &Path) -> Result<HashMap<String, String>, String> {
    let file = File::open(path).map_err(|err| format!("无法读取更新包: {err}"))?;
    let mut decoder = GzDecoder::new(BufReader::new(file));
    let mut header = [0u8; 512];
    loop {
        let got = read_some(&mut decoder, &mut header)?;
        if got == 0 {
            return Err("FPK 缺少 manifest".to_string());
        }
        if got < 512 {
            return Err("FPK 文件不完整".to_string());
        }
        if header.iter().all(|&byte| byte == 0) {
            return Err("FPK 缺少 manifest".to_string());
        }
        let name = tar_field(&header[0..100]);
        let prefix = tar_field(&header[345..500]);
        let full_name = if prefix.is_empty() {
            name
        } else {
            format!("{prefix}/{name}")
        };
        let size = parse_octal(&header[124..136])?;
        let typeflag = header[156];
        let padded = size + (512 - size % 512) % 512;
        if (typeflag == 0 || typeflag == b'0')
            && (full_name == "manifest" || full_name == "./manifest")
        {
            if size == 0 || size > MAX_SUMS_BYTES {
                return Err("FPK manifest 大小无效".to_string());
            }
            let mut data = vec![0u8; size];
            if read_some(&mut decoder, &mut data)? < size {
                return Err("FPK manifest 不完整".to_string());
            }
            let text =
                String::from_utf8(data).map_err(|_| "FPK manifest 不是 UTF-8".to_string())?;
            return Ok(manifest_strings(&text));
        }
        skip_bytes(&mut decoder, padded as u64)?;
    }
}

pub fn validate_manifest_for_update(
    manifest: &HashMap<String, String>,
    current_version: &str,
) -> Result<(), String> {
    let appname = manifest.get("appname").map(String::as_str).unwrap_or("");
    if appname != RUST_APPNAME {
        return Err(format!(
            "更新包 appname 为 {appname:?}，不是 {RUST_APPNAME}，已拒绝安装"
        ));
    }
    let port = manifest
        .get("service_port")
        .map(String::as_str)
        .unwrap_or("");
    if port != RUST_PORT {
        return Err(format!(
            "更新包 service_port 为 {port:?}，不是 {RUST_PORT}，已拒绝安装"
        ));
    }
    let version = manifest.get("version").map(String::as_str).unwrap_or("");
    if !is_safe_token(version) {
        return Err("更新包 manifest 版本号无效".to_string());
    }
    if !version_is_newer(version, current_version) {
        return Err(format!(
            "更新包版本 {version} 不高于当前版本 {current_version}，拒绝降级/重复安装"
        ));
    }
    Ok(())
}

/// D72: the downloaded package must target the requested release and be newer
/// than the actually running version (`current_version`), never compared
/// against the release target itself.
fn validate_downloaded_manifest(
    manifest: &HashMap<String, String>,
    release_version: &str,
    current_version: &str,
) -> Result<(), String> {
    validate_manifest_for_update(manifest, current_version)?;
    let manifest_version = manifest.get("version").map(String::as_str).unwrap_or("");
    if !release_version.is_empty() && manifest_version != release_version {
        return Err(format!(
            "更新包 manifest 版本 {manifest_version} 与目标版本 {release_version} 不一致"
        ));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// App Center RPC transport and state machine
// ---------------------------------------------------------------------------

#[cfg_attr(not(unix), allow(dead_code))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RpcError {
    Code(i64, String),
    Transport(String),
    Protocol(String),
}

impl std::fmt::Display for RpcError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Code(code, message) => write!(formatter, "应用中心返回错误 {code}: {message}"),
            Self::Transport(message) => write!(formatter, "应用中心连接失败: {message}"),
            Self::Protocol(message) => write!(formatter, "应用中心响应无效: {message}"),
        }
    }
}

pub trait RpcCall {
    fn call(&mut self, path: &str, payload: &Value) -> Result<Value, RpcError>;
}

#[derive(Debug, Clone)]
pub enum UpdateError {
    Failed(String),
    Revalidate(String),
    Unknown(String),
}

#[cfg_attr(not(unix), allow(dead_code))]
fn rpc_code(value: &Value) -> Option<i64> {
    value.get("code").and_then(|code| {
        code.as_i64()
            .or_else(|| code.as_str().and_then(|text| text.trim().parse().ok()))
    })
}

fn response_code(value: &Value) -> Option<i64> {
    let status = value.get("status")?;
    status
        .as_i64()
        .or_else(|| status.as_str().and_then(|text| text.trim().parse().ok()))
}

#[cfg_attr(not(unix), allow(dead_code))]
fn decode_chunked(body: &[u8]) -> Result<Vec<u8>, RpcError> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    loop {
        let line_end = body[pos..]
            .windows(2)
            .position(|window| window == b"\r\n")
            .map(|offset| pos + offset)
            .ok_or_else(|| RpcError::Protocol("chunked 响应不完整".to_string()))?;
        let line = std::str::from_utf8(&body[pos..line_end])
            .map_err(|_| RpcError::Protocol("chunked 长度无效".to_string()))?;
        let size_text = line.split(';').next().unwrap_or("").trim();
        let size = usize::from_str_radix(size_text, 16)
            .map_err(|_| RpcError::Protocol("chunked 长度无效".to_string()))?;
        pos = line_end + 2;
        if size == 0 {
            break;
        }
        if pos + size > body.len() {
            return Err(RpcError::Protocol("chunked 数据不完整".to_string()));
        }
        out.extend_from_slice(&body[pos..pos + size]);
        pos += size;
        if body[pos..].starts_with(b"\r\n") {
            pos += 2;
        }
    }
    Ok(out)
}

#[cfg_attr(not(unix), allow(dead_code))]
fn parse_http_response(raw: &[u8]) -> Result<Value, RpcError> {
    if raw.len() > MAX_HTTP_RESPONSE_BYTES {
        return Err(RpcError::Protocol("响应超出限制".to_string()));
    }
    let split = raw
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .ok_or_else(|| RpcError::Protocol("HTTP 响应不完整".to_string()))?;
    let head = std::str::from_utf8(&raw[..split])
        .map_err(|_| RpcError::Protocol("HTTP 头无效".to_string()))?;
    let mut lines = head.split("\r\n");
    let status_line = lines
        .next()
        .ok_or_else(|| RpcError::Protocol("缺少 HTTP 状态行".to_string()))?;
    let status_code = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse::<u16>().ok())
        .ok_or_else(|| RpcError::Protocol("HTTP 状态行无效".to_string()))?;
    if status_code != 200 {
        return Err(RpcError::Protocol(format!("HTTP 状态码 {status_code}")));
    }
    let mut content_length = None;
    let mut chunked = false;
    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let name = name.trim().to_ascii_lowercase();
        let value = value.trim();
        if name == "content-length" {
            content_length = value.parse::<usize>().ok();
        } else if name == "transfer-encoding" && value.to_ascii_lowercase().contains("chunked") {
            chunked = true;
        }
    }
    let raw_body = &raw[split + 4..];
    let body = if chunked {
        decode_chunked(raw_body)?
    } else if let Some(length) = content_length {
        if raw_body.len() < length {
            return Err(RpcError::Protocol("HTTP 响应体不完整".to_string()));
        }
        raw_body[..length].to_vec()
    } else {
        raw_body.to_vec()
    };
    let envelope: Value = serde_json::from_slice(&body)
        .map_err(|_| RpcError::Protocol("响应不是有效 JSON".to_string()))?;
    if !envelope.is_object() {
        return Err(RpcError::Protocol("响应不是 JSON 对象".to_string()));
    }
    let code =
        rpc_code(&envelope).ok_or_else(|| RpcError::Protocol("响应缺少 code".to_string()))?;
    let message = envelope
        .get("msg")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if code != 0 {
        return Err(RpcError::Code(code, message));
    }
    Ok(envelope.get("data").cloned().unwrap_or(Value::Null))
}

#[cfg(unix)]
pub struct UnixRpc {
    socket: PathBuf,
}

#[cfg(unix)]
impl UnixRpc {
    pub fn new(socket: PathBuf) -> Self {
        Self { socket }
    }
}

#[cfg(unix)]
impl RpcCall for UnixRpc {
    fn call(&mut self, path: &str, payload: &Value) -> Result<Value, RpcError> {
        if !path.starts_with("/rpc/v1/")
            || !path
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '/' | '_' | '-' | '.'))
        {
            return Err(RpcError::Protocol("RPC 路径无效".to_string()));
        }
        use std::os::unix::net::UnixStream;
        let mut stream = UnixStream::connect(&self.socket)
            .map_err(|err| RpcError::Transport(format!("无法连接应用中心 socket: {err}")))?;
        let _ = stream.set_read_timeout(Some(Duration::from_secs(20)));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
        let body = serde_json::to_string(payload)
            .map_err(|_| RpcError::Protocol("请求序列化失败".to_string()))?;
        let request = format!(
            "POST {path} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        stream
            .write_all(request.as_bytes())
            .map_err(|err| RpcError::Transport(format!("发送请求失败: {err}")))?;
        stream
            .flush()
            .map_err(|err| RpcError::Transport(format!("发送请求失败: {err}")))?;
        let mut raw = Vec::new();
        let mut buf = [0u8; 8192];
        loop {
            let read = stream
                .read(&mut buf)
                .map_err(|err| RpcError::Transport(format!("读取响应失败: {err}")))?;
            if read == 0 {
                break;
            }
            raw.extend_from_slice(&buf[..read]);
            if raw.len() > MAX_HTTP_RESPONSE_BYTES {
                return Err(RpcError::Protocol("响应超出限制".to_string()));
            }
            if !raw.windows(4).any(|window| window == b"\r\n\r\n") {
                continue;
            }
            if let Ok(parsed) = parse_http_response(&raw) {
                return Ok(parsed);
            }
        }
        parse_http_response(&raw)
    }
}

#[cfg(not(unix))]
pub struct UnixRpc;

#[cfg(not(unix))]
impl UnixRpc {
    pub fn new(_socket: PathBuf) -> Self {
        Self
    }
}

#[cfg(not(unix))]
impl RpcCall for UnixRpc {
    fn call(&mut self, _path: &str, _payload: &Value) -> Result<Value, RpcError> {
        Err(RpcError::Transport(
            "当前平台不支持 fnOS 应用中心 Unix socket".to_string(),
        ))
    }
}

#[derive(Debug, Clone, Copy)]
pub struct PollPolicy {
    pub interval: Duration,
    pub max_attempts: u32,
}

impl Default for PollPolicy {
    fn default() -> Self {
        Self {
            interval: Duration::from_secs(2),
            max_attempts: 300,
        }
    }
}

fn token_string(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(text)) => text.trim().to_string(),
        Some(Value::Number(number)) => number.to_string(),
        _ => String::new(),
    }
}

fn validate_fingerprint(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 256 {
        return Err("包校验指纹无效".to_string());
    }
    if !trimmed.chars().all(|ch| {
        ch.is_ascii_alphanumeric() || matches!(ch, ':' | '-' | '_' | '.' | '/' | '=' | '+')
    }) {
        return Err("包校验指纹格式无效".to_string());
    }
    Ok(trimmed.to_string())
}

fn extract_fingerprint(data: &Value) -> Option<String> {
    let keys = [
        "fingerprint",
        "packageFingerprint",
        "verifyFingerprint",
        "signatureConfirmation",
        "verifyCode",
    ];
    let mut containers = Vec::new();
    if let Some(pv) = data.get("packageVerification") {
        containers.push(pv);
    }
    containers.push(data);
    for container in containers {
        for key in keys {
            if let Some(value) = container.get(key).and_then(Value::as_str) {
                let trimmed = value.trim();
                if !trimmed.is_empty() {
                    return Some(trimmed.to_string());
                }
            }
        }
    }
    None
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StageContext {
    pub download_task_id: String,
    pub package_type: String,
    pub installed_volume_id: String,
    pub fingerprint: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StageDecision {
    AutoSubmit(StageContext),
    NeedsConfirmation(StageContext),
    ExistingTask(String),
}

fn map_rpc_error(err: RpcError, context: &str) -> UpdateError {
    match err {
        RpcError::Code(10900, _) => {
            UpdateError::Revalidate("应用中心要求重新验证，请重试更新".to_string())
        }
        RpcError::Code(code, message) => {
            UpdateError::Failed(format!("{context}失败({code}): {message}"))
        }
        RpcError::Transport(message) | RpcError::Protocol(message) => {
            UpdateError::Failed(format!("{context}失败: {message}"))
        }
    }
}

fn bool_flag_or(value: Option<&Value>, default: bool) -> bool {
    match value {
        Some(Value::Bool(flag)) => *flag,
        Some(Value::Number(number)) => number.as_f64().is_some_and(|value| value != 0.0),
        Some(Value::String(text)) => {
            matches!(text.trim().to_ascii_lowercase().as_str(), "true" | "1")
        }
        _ => default,
    }
}

/// D72: fnOS App Center exposes the wizard flag under both `wizardInfo` and
/// `wizard`; either one requires the manual wizard flow.
fn wizard_required(info: &Value) -> bool {
    bool_flag_or(
        info.get("wizardInfo")
            .and_then(|wizard_info| wizard_info.get("hasWizard")),
        false,
    ) || bool_flag_or(
        info.get("wizard")
            .and_then(|wizard| wizard.get("hasWizard")),
        false,
    )
}

/// D72: fnOS App Center reports package verification either as
/// `status=="verified"` or `verified==true`; a missing `requiresConfirmation`
/// is treated as requiring explicit user confirmation.
fn package_verification(info: &Value) -> (bool, bool) {
    let verification = info.get("packageVerification");
    let verified = verification.is_some_and(|value| {
        bool_flag_or(value.get("verified"), false)
            || value
                .get("status")
                .and_then(Value::as_str)
                .is_some_and(|status| status.trim().eq_ignore_ascii_case("verified"))
    });
    let requires_confirmation = verification
        .and_then(|value| {
            value
                .get("requiresConfirmation")
                .or_else(|| value.get("requireConfirmation"))
        })
        .map(|value| bool_flag_or(Some(value), true))
        .unwrap_or(true);
    (verified, requires_confirmation)
}

fn stage_package(
    rpc: &mut dyn RpcCall,
    package_path: &str,
    target_version: &str,
    policy: PollPolicy,
) -> Result<StageDecision, UpdateError> {
    let create_payload = json!({"packageSourceType": "file", "path": package_path});
    let task_data = rpc
        .call("/rpc/v1/download/task", &create_payload)
        .map_err(|err| map_rpc_error(err, "创建暂存任务"))?;
    let download_task_id = token_string(task_data.get("downloadTaskId"));
    if download_task_id.is_empty() {
        return Err(UpdateError::Failed(
            "应用中心未返回暂存任务编号".to_string(),
        ));
    }
    let mut done = false;
    let mut attempts = 0;
    while attempts < policy.max_attempts {
        attempts += 1;
        let status = rpc
            .call(
                "/rpc/v1/download/status",
                &json!({"downloadTaskId": download_task_id}),
            )
            .map_err(|err| map_rpc_error(err, "查询暂存状态"))?;
        match response_code(&status) {
            Some(2) => {
                done = true;
                break;
            }
            Some(3) => {
                return Err(UpdateError::Failed("应用中心暂存安装包失败".to_string()));
            }
            Some(_) => {
                if !policy.interval.is_zero() {
                    std::thread::sleep(policy.interval);
                }
            }
            None => {
                return Err(UpdateError::Failed(
                    "应用中心暂存状态缺少有效 status".to_string(),
                ));
            }
        }
    }
    if !done {
        return Err(UpdateError::Failed(
            "等待应用中心暂存超时，请重试".to_string(),
        ));
    }
    let status_data = rpc
        .call(
            "/rpc/v1/download/status",
            &json!({"downloadTaskId": download_task_id}),
        )
        .map_err(|err| map_rpc_error(err, "读取暂存结果"))?;
    let app_name = token_string(
        status_data
            .get("appName")
            .or_else(|| status_data.get("app_name")),
    );
    if app_name != RUST_APPNAME {
        return Err(UpdateError::Failed(format!(
            "暂存包 appName 为 {app_name:?}，不是 {RUST_APPNAME}"
        )));
    }
    let version = token_string(
        status_data
            .get("version")
            .or_else(|| status_data.get("updateVersion")),
    );
    if version != target_version {
        return Err(UpdateError::Failed(format!(
            "暂存包版本 {version:?} 与目标版本 {target_version} 不一致"
        )));
    }
    if status_data.get("installed").and_then(Value::as_bool) != Some(true) {
        return Err(UpdateError::Failed(
            "应用中心没有将更新目标识别为已安装应用，已中止升级".to_string(),
        ));
    }
    let package_type = token_string(status_data.get("packageType"));
    if package_type.is_empty() {
        return Err(UpdateError::Failed("暂存结果缺少 packageType".to_string()));
    }

    let info_payload = json!({
        "appName": RUST_APPNAME,
        "updateVersion": target_version,
        "packageType": package_type,
        "language": "zh-CN",
    });
    let info = rpc
        .call("/rpc/v1/update/info", &info_payload)
        .map_err(|err| map_rpc_error(err, "获取更新信息"))?;
    if let Some(task_id) = task_id_from_update_info(&info) {
        return Ok(StageDecision::ExistingTask(task_id));
    }
    if wizard_required(&info) {
        return Err(UpdateError::Failed(
            "应用中心要求使用安装向导，已拒绝应用内手动更新，请前往应用中心手动安装".to_string(),
        ));
    }
    let installed_volume_id = token_string(
        info.get("wizardInfo")
            .and_then(|wizard_info| wizard_info.get("installedVolumeID"))
            .or_else(|| {
                info.get("wizard")
                    .and_then(|wizard| wizard.get("installedVolumeID"))
            }),
    );
    if installed_volume_id.is_empty() {
        return Err(UpdateError::Failed(
            "应用中心未返回安装卷信息，无法安全提交更新".to_string(),
        ));
    }
    let (verified, requires_confirmation) = package_verification(&info);
    let fingerprint = extract_fingerprint(&info).unwrap_or_default();
    if verified && !requires_confirmation {
        return Ok(StageDecision::AutoSubmit(StageContext {
            download_task_id,
            package_type,
            installed_volume_id,
            fingerprint,
        }));
    }
    if fingerprint.is_empty() {
        return Err(UpdateError::Failed(
            "应用中心未返回有效的包校验指纹，已拒绝未确认安装".to_string(),
        ));
    }
    let fingerprint = validate_fingerprint(&fingerprint).map_err(UpdateError::Failed)?;
    Ok(StageDecision::NeedsConfirmation(StageContext {
        download_task_id,
        package_type,
        installed_volume_id,
        fingerprint,
    }))
}

fn task_id_from_update_info(info: &Value) -> Option<String> {
    let candidates = [
        info.get("taskId"),
        info.get("updateTaskId"),
        info.get("task").and_then(|task| task.get("taskId")),
    ];
    candidates
        .into_iter()
        .map(|value| token_string(value))
        .find(|value| !value.is_empty())
}

fn recheck_confirmation(
    rpc: &mut dyn RpcCall,
    state: &UpdateState,
    fingerprint: &str,
) -> Result<StageDecision, UpdateError> {
    let payload = json!({
        "appName": RUST_APPNAME,
        "updateVersion": state.target_version,
        "packageType": state.package_type,
        "language": "zh-CN",
    });
    let info = rpc
        .call("/rpc/v1/update/info", &payload)
        .map_err(|err| map_rpc_error(err, "重新获取更新信息"))?;
    if let Some(task_id) = task_id_from_update_info(&info) {
        return Ok(StageDecision::ExistingTask(task_id));
    }
    if wizard_required(&info) {
        return Err(UpdateError::Failed(
            "应用中心要求使用安装向导，已拒绝应用内手动更新".to_string(),
        ));
    }
    let (verified, requires_confirmation) = package_verification(&info);
    let current_fp = extract_fingerprint(&info).unwrap_or_default();
    let installed_volume_id = token_string(
        info.get("wizardInfo")
            .and_then(|wizard_info| wizard_info.get("installedVolumeID"))
            .or_else(|| {
                info.get("wizard")
                    .and_then(|wizard| wizard.get("installedVolumeID"))
            }),
    );
    if installed_volume_id.is_empty() {
        return Err(UpdateError::Failed("应用中心未返回安装卷信息".to_string()));
    }
    if verified && !requires_confirmation {
        return Ok(StageDecision::AutoSubmit(StageContext {
            download_task_id: state.download_task_id.clone(),
            package_type: state.package_type.clone(),
            installed_volume_id,
            fingerprint: current_fp,
        }));
    }
    if current_fp.is_empty() || current_fp != fingerprint {
        return Err(UpdateError::Failed(
            "应用中心包校验指纹已变化，请重新检查更新".to_string(),
        ));
    }
    Ok(StageDecision::NeedsConfirmation(StageContext {
        download_task_id: state.download_task_id.clone(),
        package_type: state.package_type.clone(),
        installed_volume_id,
        fingerprint: current_fp,
    }))
}

fn status_is_success(data: &Value) -> bool {
    if response_code(data) == Some(2) {
        return true;
    }
    let text = data
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_ascii_lowercase();
    matches!(
        text.as_str(),
        "success" | "done" | "completed" | "finished" | "ok" | "installed"
    )
}

fn failure_message(data: &Value) -> String {
    token_string(
        data.get("message")
            .or_else(|| data.get("outputText"))
            .or_else(|| data.get("msg")),
    )
}

fn status_is_failure(data: &Value) -> Option<String> {
    if let Some(code) = response_code(data) {
        if matches!(code, 1 | 2 | 5) {
            return None;
        }
        let message = failure_message(data);
        return Some(if message.is_empty() {
            format!("status={code}")
        } else {
            message
        });
    }
    let text = data
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_ascii_lowercase();
    if matches!(
        text.as_str(),
        "failed" | "fail" | "error" | "cancelled" | "canceled"
    ) {
        let message = failure_message(data);
        return Some(if message.is_empty() { text } else { message });
    }
    None
}

fn status_is_running(data: &Value) -> bool {
    if response_code(data) == Some(1) {
        return true;
    }
    let text = data
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_ascii_lowercase();
    matches!(
        text.as_str(),
        "running"
            | "pending"
            | "processing"
            | "installing"
            | "downloading"
            | "waiting"
            | "in_progress"
    )
}

fn default_installed_manifest_candidates() -> Vec<PathBuf> {
    let mut candidates = vec![
        PathBuf::from("/var/apps/guangyapan-rust/manifest"),
        PathBuf::from("/usr/local/apps/@appcenter/guangyapan-rust/manifest"),
    ];
    for volume in 0..=32 {
        candidates.push(PathBuf::from(format!(
            "/vol{volume}/@appcenter/guangyapan-rust/manifest"
        )));
    }
    candidates
}

fn verify_installed_manifest(
    target_version: &str,
    override_path: Option<&Path>,
) -> Result<(), String> {
    let candidates = match override_path {
        Some(path) => vec![path.to_path_buf()],
        None => default_installed_manifest_candidates(),
    };
    for path in candidates {
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        let manifest = manifest_strings(&text);
        if manifest.get("appname").map(String::as_str) != Some(RUST_APPNAME) {
            continue;
        }
        let installed = manifest.get("version").map(String::as_str).unwrap_or("");
        if installed == target_version {
            return Ok(());
        }
        return Err(format!(
            "已安装 manifest 版本为 {installed:?}，与目标版本 {target_version} 不一致"
        ));
    }
    Err("未找到已安装 manifest 文件".to_string())
}

fn poll_update_task(
    rpc: &mut dyn RpcCall,
    task_id: &str,
    target_version: &str,
    policy: PollPolicy,
    installed_manifest: Option<&Path>,
    progress: &mut dyn FnMut(&str, u64),
) -> Result<(), UpdateError> {
    for _ in 0..policy.max_attempts {
        let result = rpc.call("/rpc/v1/common/status", &json!({"taskId": task_id}));
        let data = match result {
            Ok(data) => data,
            Err(RpcError::Code(10900, _)) => {
                return Err(UpdateError::Revalidate(
                    "应用中心要求重新验证，请重新检查更新后重试".to_string(),
                ));
            }
            Err(err) => {
                return Err(UpdateError::Unknown(format!(
                    "查询更新状态失败（{err}），需前往应用中心确认，请勿重复提交"
                )));
            }
        };
        if response_code(&data) == Some(5) {
            if verify_installed_manifest(target_version, installed_manifest).is_ok() {
                progress("restarting", 98);
                return Ok(());
            }
            return Err(UpdateError::Unknown(
                "应用中心返回状态 5，但已安装 manifest 版本与目标不一致，需前往应用中心确认，请勿重复提交"
                    .to_string(),
            ));
        }
        if status_is_success(&data) {
            progress("restarting", 98);
            return verify_installed_manifest(target_version, installed_manifest).map_err(
                |message| {
                    UpdateError::Unknown(format!(
                        "应用中心报告更新完成，但{message}，需前往应用中心确认，请勿重复提交"
                    ))
                },
            );
        }
        if let Some(message) = status_is_failure(&data) {
            return Err(UpdateError::Failed(format!("应用中心更新失败: {message}")));
        }
        if status_is_running(&data) {
            if let Some(value) = data
                .get("progress")
                .and_then(Value::as_f64)
                .filter(|value| value.is_finite())
            {
                let scaled = 75 + ((value.clamp(0.0, 100.0) / 100.0) * 20.0) as u64;
                progress("installing", scaled);
            }
        } else {
            return Err(UpdateError::Unknown(
                "应用中心返回未知更新状态，需前往应用中心确认，请勿重复提交".to_string(),
            ));
        }
        if !policy.interval.is_zero() {
            std::thread::sleep(policy.interval);
        }
    }
    Err(UpdateError::Unknown(
        "等待更新完成超时，需前往应用中心确认，请勿重复提交".to_string(),
    ))
}

#[cfg_attr(not(test), allow(dead_code))]
fn submit_and_poll(
    rpc: &mut dyn RpcCall,
    context: &StageContext,
    target_version: &str,
    confirmation: Option<&str>,
    policy: PollPolicy,
    installed_manifest: Option<&Path>,
    progress: &mut dyn FnMut(&str, u64),
) -> Result<String, UpdateError> {
    submit_and_poll_with_hook(
        rpc,
        context,
        target_version,
        confirmation,
        policy,
        installed_manifest,
        progress,
        &mut |_| {},
    )
}

/// D80 H2: persist the App Center task id as soon as `/rpc/v1/update/task`
/// returns it, before polling starts, so a worker/process interruption can be
/// resumed by `resume_after_restart` instead of leaving an unrecoverable state.
#[allow(clippy::too_many_arguments)]
fn submit_and_poll_with_hook(
    rpc: &mut dyn RpcCall,
    context: &StageContext,
    target_version: &str,
    confirmation: Option<&str>,
    policy: PollPolicy,
    installed_manifest: Option<&Path>,
    progress: &mut dyn FnMut(&str, u64),
    on_task_id: &mut dyn FnMut(&str),
) -> Result<String, UpdateError> {
    let system_parameters = json!({
        "agreedToProtocol": true,
        "installVolumeID": context.installed_volume_id,
        "dataVolumeId": context.installed_volume_id,
        "immediateStart": true,
        "signatureConfirmation": confirmation.unwrap_or(""),
    });
    let payload = json!({
        "appName": RUST_APPNAME,
        "updateVersion": target_version,
        "packageType": context.package_type,
        "language": "zh-CN",
        "systemParameters": system_parameters,
        "customParameters": [],
    });
    progress("installing", 75);
    let task_data = match rpc.call("/rpc/v1/update/task", &payload) {
        Ok(data) => data,
        Err(RpcError::Code(10900, _)) => {
            return Err(UpdateError::Revalidate(
                "应用中心要求重新验证，请重新检查更新后重试".to_string(),
            ));
        }
        Err(RpcError::Code(code, message)) => {
            return Err(UpdateError::Failed(format!(
                "提交更新任务失败({code}): {message}"
            )));
        }
        Err(err) => {
            return Err(UpdateError::Unknown(format!(
                "提交更新任务结果未知（{err}），需前往应用中心确认，请勿重复提交"
            )));
        }
    };
    let task_id = token_string(task_data.get("taskId").or_else(|| task_data.get("id")));
    if task_id.is_empty() {
        return Err(UpdateError::Unknown(
            "应用中心未返回更新任务编号，需前往应用中心确认，请勿重复提交".to_string(),
        ));
    }
    on_task_id(&task_id);
    poll_update_task(
        rpc,
        &task_id,
        target_version,
        policy,
        installed_manifest,
        progress,
    )?;
    Ok(task_id)
}

// ---------------------------------------------------------------------------
// Worker orchestration
// ---------------------------------------------------------------------------

fn make_progress_updater(dir: PathBuf, base: UpdateState) -> impl FnMut(&str, u64) {
    // D84-1: always merge into the latest persisted state so progress callbacks
    // never overwrite fields written concurrently (notably App Center task_id,
    // target/package metadata and confirmation fingerprints).
    let mut fallback = base;
    move |stage, progress| {
        let mut state = read_state(&dir).unwrap_or_else(|| fallback.clone());
        state.stage = stage.to_string();
        state.progress = progress.min(100);
        state.updated_at = now_unix();
        fallback = state.clone();
        let _ = write_state(&dir, &state);
    }
}

fn state_init(target_version: &str, current_version: &str) -> UpdateState {
    UpdateState {
        stage: "checking".to_string(),
        progress: 2,
        message: "正在检查新版本...".to_string(),
        target_version: target_version.to_string(),
        current_version: current_version.to_string(),
        updated_at: now_unix(),
        ..UpdateState::default()
    }
}

fn cleanup_package(state: &UpdateState) {
    if !state.staged_path.is_empty() {
        let path = Path::new(&state.staged_path);
        let _ = fs::remove_file(path);
        if let Some(parent) = path.parent()
            && let Ok(entries) = fs::read_dir(parent)
        {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.starts_with(&format!(
                    "{}.part",
                    path.file_name().and_then(|n| n.to_str()).unwrap_or("")
                )) {
                    let _ = fs::remove_file(entry.path());
                }
            }
        }
    }
}

fn finish_outcome(
    dir: &Path,
    mut state: UpdateState,
    result: Result<String, UpdateError>,
    installed_manifest: Option<&Path>,
) -> Result<(), String> {
    let _ = installed_manifest;
    match result {
        Ok(task_id) => {
            if !task_id.is_empty() {
                state.task_id = task_id;
            }
            state.stage = "success".to_string();
            state.progress = 100;
            state.message = "更新完成，请重新加载页面或等待应用重启".to_string();
            state.error.clear();
            state.needs_confirmation = false;
            cleanup_package(&state);
            write_state(dir, &state)
        }
        Err(UpdateError::Failed(message)) => {
            state.stage = "failed".to_string();
            state.message = message.clone();
            state.error = message;
            state.needs_confirmation = false;
            cleanup_package(&state);
            write_state(dir, &state)
        }
        Err(UpdateError::Revalidate(message)) => {
            state.stage = "failed".to_string();
            state.message = message.clone();
            state.error = message;
            state.needs_confirmation = false;
            cleanup_package(&state);
            write_state(dir, &state)
        }
        Err(UpdateError::Unknown(message)) => {
            state.stage = "unknown".to_string();
            state.message = message.clone();
            state.error = message;
            state.needs_confirmation = false;
            write_state(dir, &state)
        }
    }
}

fn persist_worker_error(dir: &Path, message: &str) {
    if let Some(mut state) = read_state(dir) {
        state.stage = "failed".to_string();
        state.message = message.to_string();
        state.error = message.to_string();
        state.needs_confirmation = false;
        state.updated_at = now_unix();
        let _ = write_state(dir, &state);
    }
}

async fn run_prepare(dir: &Path, requested_version: &str) -> Result<(), String> {
    let current = runtime_profile_version().to_string();
    let mut state = state_init(requested_version, &current);
    write_state(dir, &state)?;

    let support = platform_support();
    if !support.supported {
        state.stage = "unsupported".to_string();
        state.message = support.reason.clone();
        state.error.clear();
        state.needs_confirmation = false;
        return write_state(dir, &state);
    }
    if requested_version.is_empty() || !is_safe_token(requested_version) {
        return finish_outcome(
            dir,
            state,
            Err(UpdateError::Failed("目标版本无效".to_string())),
            None,
        );
    }
    let client = match crate::web::version_routes::github_client() {
        Ok(client) => client,
        Err(message) => {
            return finish_outcome(
                dir,
                state,
                Err(UpdateError::Failed(format!(
                    "更新检查客户端不可用: {message}"
                ))),
                None,
            );
        }
    };
    let release_data = match crate::web::version_routes::fetch_latest_release(&client).await {
        Ok(data) => data,
        Err(message) => {
            return finish_outcome(
                dir,
                state,
                Err(UpdateError::Failed(format!(
                    "无法获取 GitHub 最新版本: {message}"
                ))),
                None,
            );
        }
    };
    let release = match select_release_asset(&release_data, std::env::consts::ARCH, &current) {
        Ok(release) => release,
        Err(message) => {
            return finish_outcome(dir, state, Err(UpdateError::Failed(message)), None);
        }
    };
    if release.version != requested_version {
        return finish_outcome(
            dir,
            state,
            Err(UpdateError::Failed(
                "GitHub 最新版本已变化，请重新检查更新".to_string(),
            )),
            None,
        );
    }
    // Version checks keep the short fast-fail client; the large FPK and
    // SHA256SUMS.txt download uses the dedicated download-budget client.
    let download_client = match crate::web::version_routes::github_download_client() {
        Ok(client) => client,
        Err(message) => {
            return finish_outcome(
                dir,
                state,
                Err(UpdateError::Failed(format!(
                    "更新下载客户端不可用: {message}"
                ))),
                None,
            );
        }
    };
    state.stage = "downloading".to_string();
    state.progress = 5;
    state.message = "正在下载更新包...".to_string();
    write_state(dir, &state)?;

    let dir_owned = dir.to_path_buf();
    let mut download_progress = |written: u64, total: u64| {
        let pct = if total > 0 {
            5 + ((written.min(total) as f64 / total as f64) * 45.0) as u64
        } else {
            25
        };
        state.progress = pct.min(50);
        state.updated_at = now_unix();
        let _ = write_state(&dir_owned, &state);
    };
    let downloaded = download_and_verify(
        &download_client,
        &release,
        dir,
        &current,
        &mut download_progress,
    )
    .await;
    let _ = download_progress;
    let (package_path, sha256, manifest_version) = match downloaded {
        Ok(value) => value,
        Err(message) => {
            return finish_outcome(dir, state, Err(UpdateError::Failed(message)), None);
        }
    };
    state.stage = "verifying".to_string();
    state.progress = 55;
    state.message = "安装包校验通过，正在准备暂存...".to_string();
    state.package_sha256 = sha256;
    state.staged_path = package_path.display().to_string();
    write_state(dir, &state)?;
    let _ = manifest_version;

    state.stage = "staging".to_string();
    state.progress = 62;
    state.message = "正在暂存安装包到应用中心...".to_string();
    write_state(dir, &state)?;

    let installed_manifest = installed_manifest_override();
    let policy = PollPolicy::default();
    let stage_result = {
        let mut rpc = UnixRpc::new(socket_path());
        stage_package(&mut rpc, &state.staged_path, &release.version, policy)
    };
    match stage_result {
        Ok(StageDecision::ExistingTask(task_id)) => {
            state.task_id = task_id.clone();
            state.stage = "installing".to_string();
            state.progress = 78;
            state.message = "检测到应用中心已有更新任务，正在跟踪进度...".to_string();
            write_state(dir, &state)?;
            let mut progress = make_progress_updater(dir.to_path_buf(), state.clone());
            let result = {
                let mut rpc = UnixRpc::new(socket_path());
                poll_update_task(
                    &mut rpc,
                    &task_id,
                    &release.version,
                    policy,
                    installed_manifest.as_deref(),
                    &mut progress,
                )
                .map(|_| task_id)
            };
            finish_outcome(dir, state, result, installed_manifest.as_deref())
        }
        Ok(StageDecision::AutoSubmit(context)) => {
            state.package_type = context.package_type.clone();
            state.download_task_id = context.download_task_id.clone();
            state.installed_volume_id = context.installed_volume_id.clone();
            state.stage = "installing".to_string();
            state.progress = 75;
            state.message = "应用中心已校验安装包，正在提交更新任务...".to_string();
            write_state(dir, &state)?;
            let mut progress = make_progress_updater(dir.to_path_buf(), state.clone());
            let result = {
                let mut rpc = UnixRpc::new(socket_path());
                let mut record_task_id = |task_id: &str| {
                    state.task_id = task_id.to_owned();
                    let _ = write_state(dir, &state);
                };
                submit_and_poll_with_hook(
                    &mut rpc,
                    &context,
                    &release.version,
                    None,
                    policy,
                    installed_manifest.as_deref(),
                    &mut progress,
                    &mut record_task_id,
                )
            };
            finish_outcome(dir, state, result, installed_manifest.as_deref())
        }
        Ok(StageDecision::NeedsConfirmation(context)) => {
            state.stage = "awaiting_confirmation".to_string();
            state.progress = 70;
            state.message = "检测到未签名/未自动验证的安装包，需要您确认后才能继续安装".to_string();
            state.needs_confirmation = true;
            state.fingerprint = context.fingerprint.clone();
            state.package_type = context.package_type.clone();
            state.download_task_id = context.download_task_id.clone();
            state.installed_volume_id = context.installed_volume_id.clone();
            state.error.clear();
            write_state(dir, &state)
        }
        Err(err) => finish_outcome(dir, state, Err(err), installed_manifest.as_deref()),
    }
}

fn file_sha256(path: &Path) -> Result<String, String> {
    let mut file = File::open(path).map_err(|err| format!("无法读取已暂存更新包: {err}"))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let read = file
            .read(&mut buf)
            .map_err(|err| format!("读取已暂存更新包失败: {err}"))?;
        if read == 0 {
            break;
        }
        hasher.update(&buf[..read]);
    }
    Ok(hex_encode(&hasher.finalize()))
}

async fn run_confirm(dir: &Path, fingerprint: &str) -> Result<(), String> {
    let Some(mut state) = read_state(dir) else {
        return Err("没有待确认的更新任务".to_string());
    };
    if state.stage != "awaiting_confirmation" || !state.needs_confirmation {
        return Err("当前更新状态不需要确认".to_string());
    }
    let now = now_unix();
    if let Some(reason) = confirmation_invalid_reason(&state, now) {
        clear_awaiting_confirmation_for(dir, state, reason, now);
        return Err(format!("{reason}，请重新检查更新"));
    }
    let stored = state.fingerprint.trim().to_string();
    if stored.is_empty()
        || validate_fingerprint(fingerprint).ok().as_deref() != Some(stored.as_str())
    {
        state.stage = "failed".to_string();
        state.message = "确认指纹与内部校验结果不一致，请重新检查更新".to_string();
        state.error = state.message.clone();
        state.needs_confirmation = false;
        state.fingerprint.clear();
        state.staged_path.clear();
        state.package_sha256.clear();
        cleanup_package(&state);
        write_state(dir, &state)?;
        return Err("确认指纹与内部校验结果不一致".to_string());
    }
    let package_path = PathBuf::from(&state.staged_path);
    if !package_path.is_file() {
        state.stage = "failed".to_string();
        state.message = "暂存的更新包已丢失，请重新检查更新".to_string();
        state.error = state.message.clone();
        state.needs_confirmation = false;
        state.fingerprint.clear();
        state.staged_path.clear();
        state.package_sha256.clear();
        write_state(dir, &state)?;
        return Err("暂存的更新包已丢失".to_string());
    }
    let sha = match file_sha256(&package_path) {
        Ok(sha) => sha,
        Err(message) => {
            return finish_outcome(dir, state, Err(UpdateError::Failed(message)), None);
        }
    };
    if sha != state.package_sha256 {
        state.stage = "failed".to_string();
        state.message = "暂存更新包 SHA256 与校验记录不一致，已拒绝安装".to_string();
        state.error = state.message.clone();
        state.needs_confirmation = false;
        state.fingerprint.clear();
        state.staged_path.clear();
        state.package_sha256.clear();
        cleanup_package(&state);
        write_state(dir, &state)?;
        return Err("暂存更新包校验失败".to_string());
    }
    state.stage = "installing".to_string();
    state.progress = 72;
    state.message = "已确认安装，正在提交更新任务...".to_string();
    state.needs_confirmation = false;
    write_state(dir, &state)?;

    let installed_manifest = installed_manifest_override();
    let policy = PollPolicy::default();
    let target_version = state.target_version.clone();
    let result = {
        let mut rpc = UnixRpc::new(socket_path());
        match recheck_confirmation(&mut rpc, &state, &stored) {
            Ok(StageDecision::ExistingTask(task_id)) => {
                state.task_id = task_id.clone();
                write_state(dir, &state)?;
                let mut progress = make_progress_updater(dir.to_path_buf(), state.clone());
                poll_update_task(
                    &mut rpc,
                    &task_id,
                    &target_version,
                    policy,
                    installed_manifest.as_deref(),
                    &mut progress,
                )
                .map(|_| task_id)
            }
            Ok(StageDecision::NeedsConfirmation(context)) => {
                let mut progress = make_progress_updater(dir.to_path_buf(), state.clone());
                let mut record_task_id = |task_id: &str| {
                    state.task_id = task_id.to_owned();
                    let _ = write_state(dir, &state);
                };
                submit_and_poll_with_hook(
                    &mut rpc,
                    &context,
                    &target_version,
                    Some(&stored),
                    policy,
                    installed_manifest.as_deref(),
                    &mut progress,
                    &mut record_task_id,
                )
            }
            Ok(StageDecision::AutoSubmit(context)) => {
                let mut progress = make_progress_updater(dir.to_path_buf(), state.clone());
                let mut record_task_id = |task_id: &str| {
                    state.task_id = task_id.to_owned();
                    let _ = write_state(dir, &state);
                };
                submit_and_poll_with_hook(
                    &mut rpc,
                    &context,
                    &target_version,
                    None,
                    policy,
                    installed_manifest.as_deref(),
                    &mut progress,
                    &mut record_task_id,
                )
            }
            Err(err) => Err(err),
        }
    };
    let task_id_for_state = result.as_ref().ok().cloned();
    if let Some(task_id) = &task_id_for_state {
        state.task_id = task_id.clone();
    }
    finish_outcome(dir, state, result, installed_manifest.as_deref())
}

async fn run_resume(dir: &Path) -> Result<(), String> {
    let Some(mut state) = read_state(dir) else {
        return Ok(());
    };
    if state.task_id.is_empty() || !matches!(state.stage.as_str(), "installing" | "restarting") {
        return Ok(());
    }
    state.stage = "installing".to_string();
    state.message = "正在恢复跟踪更新任务...".to_string();
    write_state(dir, &state)?;
    let installed_manifest = installed_manifest_override();
    let mut progress = make_progress_updater(dir.to_path_buf(), state.clone());
    let result = {
        let mut rpc = UnixRpc::new(socket_path());
        poll_update_task(
            &mut rpc,
            &state.task_id,
            &state.target_version,
            PollPolicy::default(),
            installed_manifest.as_deref(),
            &mut progress,
        )
        .map(|_| state.task_id.clone())
    };
    finish_outcome(dir, state, result, installed_manifest.as_deref())
}

/// Hidden CLI entry point (`guangyapan-rs update-worker --action ...`).
pub async fn run_worker(
    action: &str,
    version: Option<&str>,
    fingerprint: Option<&str>,
    state_dir_override: Option<&Path>,
) -> Result<(), String> {
    let dir = state_dir_override
        .map(Path::to_path_buf)
        .unwrap_or_else(state_dir_from_env);
    let _lock = acquire_lock(&dir)?;
    let result = match action {
        "prepare" => run_prepare(&dir, version.unwrap_or("")).await,
        "confirm" => run_confirm(&dir, fingerprint.unwrap_or("")).await,
        "resume" => run_resume(&dir).await,
        other => Err(format!("未知的更新动作: {other}")),
    };
    if let Err(message) = &result {
        persist_worker_error(&dir, message);
    }
    result
}

// ---------------------------------------------------------------------------
// Web-facing helpers
// ---------------------------------------------------------------------------

fn active_stage(stage: &str) -> bool {
    matches!(
        stage,
        "checking"
            | "downloading"
            | "verifying"
            | "staging"
            | "awaiting_confirmation"
            | "installing"
            | "restarting"
    )
}

fn state_is_obsolete_for(state: &UpdateState, current_version: &str) -> bool {
    let target = state.target_version.trim();
    !target.is_empty() && !version_is_newer(target, current_version)
}

fn clear_obsolete_state_for(
    dir: &Path,
    mut state: UpdateState,
    current_version: &str,
) -> UpdateState {
    cleanup_package(&state);
    state.stage = "idle".to_string();
    state.progress = 0;
    state.message.clear();
    state.error.clear();
    state.needs_confirmation = false;
    state.fingerprint.clear();
    state.package_sha256.clear();
    state.staged_path.clear();
    state.package_type.clear();
    state.download_task_id.clear();
    state.installed_volume_id.clear();
    state.task_id.clear();
    state.target_version.clear();
    state.current_version = current_version.to_string();
    let _ = write_state(dir, &state);
    state
}

fn confirmation_invalid_reason(state: &UpdateState, now: u64) -> Option<&'static str> {
    if state.stage != "awaiting_confirmation" {
        return None;
    }
    if now.saturating_sub(state.updated_at) > CONFIRM_TTL_SECS {
        return Some("确认已过期");
    }
    if state.staged_path.trim().is_empty() || !Path::new(&state.staged_path).is_file() {
        return Some("暂存的更新包已失效");
    }
    if !state.needs_confirmation || state.fingerprint.trim().is_empty() {
        return Some("确认状态无效");
    }
    None
}

fn confirmation_valid_at(state: &UpdateState, now: u64) -> bool {
    state.stage == "awaiting_confirmation" && confirmation_invalid_reason(state, now).is_none()
}

fn clear_awaiting_confirmation_for(
    dir: &Path,
    mut state: UpdateState,
    reason: &str,
    now: u64,
) -> UpdateState {
    cleanup_package(&state);
    state.stage = "failed".to_string();
    state.message = format!("{reason}，请重新检查更新");
    state.error = state.message.clone();
    state.needs_confirmation = false;
    state.fingerprint.clear();
    state.staged_path.clear();
    state.package_sha256.clear();
    state.task_id.clear();
    state.updated_at = now;
    let _ = write_state(dir, &state);
    state
}

fn effective_state_for(dir: &Path, current_version: &str) -> Option<UpdateState> {
    let state = read_state(dir)?;
    if state_is_obsolete_for(&state, current_version) {
        return Some(clear_obsolete_state_for(dir, state, current_version));
    }
    let now = now_unix();
    if let Some(reason) = confirmation_invalid_reason(&state, now) {
        return Some(clear_awaiting_confirmation_for(dir, state, reason, now));
    }
    Some(state)
}

fn start_block_reason_for(dir: &Path, current_version: &str) -> Option<String> {
    if lock_is_active(dir) {
        return Some("更新任务正在进行中".to_string());
    }
    let state = effective_state_for(dir, current_version)?;
    if state.stage == "unknown" {
        return Some("上一次更新结果需前往应用中心确认，请勿重复提交".to_string());
    }
    if active_stage(&state.stage) {
        let age = now_unix().saturating_sub(state.updated_at);
        if state.stage == "awaiting_confirmation" {
            if age <= CONFIRM_TTL_SECS {
                return Some("更新任务正在进行中".to_string());
            }
        } else if age < ACTIVE_STALE_SECS {
            return Some("更新任务正在进行中".to_string());
        }
    }
    None
}

pub fn start_block_reason(dir: &Path) -> Option<String> {
    start_block_reason_for(dir, runtime_profile_version())
}

pub fn begin_prepare(
    dir: &Path,
    target_version: &str,
    current_version: &str,
) -> Result<UpdateState, String> {
    let state = state_init(target_version, current_version);
    write_state(dir, &state)?;
    Ok(state)
}

pub fn mark_start_failed(dir: &Path, message: &str) -> Result<(), String> {
    let mut state = read_state(dir).unwrap_or_default();
    state.stage = "failed".to_string();
    state.message = message.to_string();
    state.error = message.to_string();
    state.needs_confirmation = false;
    write_state(dir, &state)
}

pub fn can_confirm(dir: &Path, fingerprint: &str) -> Result<String, String> {
    let state = effective_state_for(dir, runtime_profile_version())
        .ok_or_else(|| "没有待确认的更新任务".to_string())?;
    if state.stage != "awaiting_confirmation" || !state.needs_confirmation {
        return Err("当前更新状态不需要确认".to_string());
    }
    let stored = state.fingerprint.trim();
    if stored.is_empty() || validate_fingerprint(fingerprint).ok().as_deref() != Some(stored) {
        return Err("确认信息无效或更新状态已变化，请重新检查更新".to_string());
    }
    if state.staged_path.is_empty() || !Path::new(&state.staged_path).is_file() {
        return Err("暂存的更新包已失效，请重新检查更新".to_string());
    }
    if now_unix().saturating_sub(state.updated_at) > 3600 {
        return Err("确认已过期，请重新检查更新".to_string());
    }
    Ok(state.target_version)
}

fn public_status_for(dir: &Path, current_version: &str) -> Value {
    let support = platform_support();
    let state = effective_state_for(dir, current_version).unwrap_or_else(|| UpdateState {
        stage: "idle".to_string(),
        message: "尚未开始更新".to_string(),
        current_version: current_version.to_string(),
        ..UpdateState::default()
    });
    let lock_active = lock_is_active(dir);
    let status_now = now_unix();
    let needs_confirmation = confirmation_valid_at(&state, status_now);
    let stage = if state.stage.is_empty() {
        "idle".to_string()
    } else {
        state.stage.clone()
    };
    // D80 H2: a crashed/interrupted active stage must not stay "active" forever.
    // Awaiting confirmation keeps its own TTL/confirm flow; other active stages
    // become retryable once the worker lock is gone and the heartbeat is stale.
    let age = status_now.saturating_sub(state.updated_at);
    let stale_active = !lock_active
        && active_stage(&stage)
        && if stage == "awaiting_confirmation" {
            age > CONFIRM_TTL_SECS
        } else {
            age >= ACTIVE_STALE_SECS
        };
    let active = lock_active || (active_stage(&stage) && !stale_active);
    let mut payload = json!({
        "ok": true,
        "supported": support.supported,
        "support_reason": support.reason,
        "fallback_manual": !support.supported,
        "release_url": format!("{GITHUB_REPO_URL}/releases"),
        "stage": stage,
        "progress": state.progress.min(100),
        "message": state.message,
        "needs_confirmation": needs_confirmation,
        "fingerprint": if needs_confirmation { state.fingerprint.clone() } else { String::new() },
        "target_version": state.target_version,
        "current_version": if state.current_version.is_empty() {
            current_version.to_string()
        } else {
            state.current_version
        },
        "package_sha256": state.package_sha256,
        "error": state.error,
        "active": active,
        "stale": stale_active,
        "can_retry": matches!(stage.as_str(), "idle" | "failed" | "success" | "unsupported")
            || stale_active,
    });
    if let Some(reason) = start_block_reason_for(dir, current_version) {
        payload["blocked_reason"] = json!(reason);
    }
    payload
}

pub fn public_status(dir: &Path) -> Value {
    public_status_for(dir, runtime_profile_version())
}

/// Spawn the hidden worker through systemd-run (never blocks the Web host and
/// survives a Web restart). Never accepts caller-supplied executable arguments.
pub fn spawn_worker(
    action: &str,
    version: Option<&str>,
    fingerprint: Option<&str>,
) -> Result<(), String> {
    if !matches!(action, "prepare" | "confirm" | "resume") {
        return Err("未知的更新动作".to_string());
    }
    if let Some(value) = version
        && !is_safe_token(value)
    {
        return Err("目标版本无效".to_string());
    }
    if let Some(value) = fingerprint
        && validate_fingerprint(value).is_err()
    {
        return Err("包校验指纹无效".to_string());
    }
    #[cfg(unix)]
    {
        if !systemd_run_available() {
            return Err("当前环境缺少 systemd-run，无法后台执行更新".to_string());
        }
        let exe = std::env::current_exe().map_err(|err| format!("无法定位当前程序: {err}"))?;
        let dir = state_dir();
        let mut command = std::process::Command::new("systemd-run");
        command
            .arg(format!("--unit={UPDATE_UNIT}"))
            .arg("--collect")
            .arg("--quiet")
            .arg(exe)
            .arg("update-worker")
            .arg("--action")
            .arg(action)
            .arg("--state-dir")
            .arg(&dir);
        if let Some(value) = version {
            command.arg("--version").arg(value);
        }
        if let Some(value) = fingerprint {
            command.arg("--fingerprint").arg(value.trim());
        }
        let output = command
            .output()
            .map_err(|err| format!("无法启动 systemd-run: {err}"))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let detail: String = stderr.trim().chars().take(160).collect();
            return Err(if detail.is_empty() {
                "无法启动后台更新进程".to_string()
            } else {
                format!("无法启动后台更新进程: {detail}")
            });
        }
        Ok(())
    }
    #[cfg(not(unix))]
    {
        let _ = (action, version, fingerprint);
        Err("当前平台不支持 fnOS 应用中心自动更新".to_string())
    }
}

/// Called once when the Web server starts: if the previous process went down
/// while an App Center update task was installing, re-launch the worker to
/// resume polling that task (never re-submits).
/// D80 H2 startup recovery helper. Returns true when an installing task has a
/// persisted App Center task id and the caller should spawn the resume worker.
fn recover_interrupted_update(dir: &Path, current_version: &str) -> bool {
    let Some(mut state) = effective_state_for(dir, current_version) else {
        return false;
    };
    if matches!(state.stage.as_str(), "installing" | "restarting") && !state.task_id.is_empty() {
        return true;
    }
    // No worker holds the lock and no resumable task exists. Recover
    // interrupted active states (allow a short grace period for a just-spawned
    // worker to take its lock) instead of leaving a permanent active status.
    let age = now_unix().saturating_sub(state.updated_at);
    let interrupted = active_stage(&state.stage)
        && if state.stage == "awaiting_confirmation" {
            age > CONFIRM_TTL_SECS
        } else {
            age >= 5
        };
    if interrupted {
        state.stage = "failed".to_string();
        state.message = "上次更新已中断，请重新开始更新".to_string();
        state.error = state.message.clone();
        state.needs_confirmation = false;
        cleanup_package(&state);
        let _ = write_state(dir, &state);
    }
    false
}

pub fn resume_after_restart() {
    let dir = state_dir();
    if lock_is_active(&dir) {
        return;
    }
    if recover_interrupted_update(&dir, runtime_profile_version()) {
        let _ = spawn_worker("resume", None, None);
    }
}

#[cfg(unix)]
/// Minimal synchronous HTTP-over-Unix-socket helper used by the worker and
/// the Unix mock tests.
#[cfg_attr(not(test), allow(dead_code))]
pub fn rpc_call_unix(socket: &Path, path: &str, payload: &Value) -> Result<Value, RpcError> {
    UnixRpc::new(socket.to_path_buf()).call(path, payload)
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::Compression;
    use flate2::write::GzEncoder;
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};

    type RpcCalls = Arc<Mutex<Vec<(String, Value)>>>;

    struct ScriptedRpc {
        responses: Arc<Mutex<VecDeque<Result<Value, RpcError>>>>,
        calls: RpcCalls,
    }

    impl ScriptedRpc {
        fn new(items: Vec<Result<Value, RpcError>>) -> (Self, RpcCalls) {
            let calls = Arc::new(Mutex::new(Vec::new()));
            (
                Self {
                    responses: Arc::new(Mutex::new(items.into())),
                    calls: calls.clone(),
                },
                calls,
            )
        }
    }

    impl RpcCall for ScriptedRpc {
        fn call(&mut self, path: &str, payload: &Value) -> Result<Value, RpcError> {
            self.calls
                .lock()
                .unwrap()
                .push((path.to_string(), payload.clone()));
            self.responses
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or_else(|| Err(RpcError::Protocol("no scripted response".to_string())))
        }
    }

    fn ok(data: Value) -> Result<Value, RpcError> {
        Ok(data)
    }

    fn release_json(tag: &str, files: &[(&str, &str, Option<&str>)]) -> Value {
        let assets: Vec<Value> = files
            .iter()
            .map(|(name, url, digest)| {
                let mut asset = json!({"name": name, "browser_download_url": url});
                if let Some(digest) = digest {
                    asset["digest"] = json!(digest);
                }
                asset
            })
            .collect();
        json!({"tag_name": format!("v{tag}"), "assets": assets})
    }

    fn test_policy() -> PollPolicy {
        PollPolicy {
            interval: Duration::ZERO,
            max_attempts: 5,
        }
    }

    fn make_fpk(manifest: &str) -> Vec<u8> {
        // Minimal outer gzip USTAR archive with `manifest` entry.
        let data = manifest.as_bytes();
        let mut tar = vec![0u8; 512];
        let name = b"manifest";
        tar[..name.len()].copy_from_slice(name);
        tar[100..108].copy_from_slice(b"0000644\0");
        tar[108..116].copy_from_slice(b"0000000\0");
        tar[116..124].copy_from_slice(b"0000000\0");
        tar[124..136].copy_from_slice(format!("{:011o}\0", data.len()).as_bytes());
        tar[136..148].copy_from_slice(b"00000000000\0");
        tar[148..156].copy_from_slice(b"        ");
        tar[156] = b'0';
        tar[257..263].copy_from_slice(b"ustar\0");
        tar[263..265].copy_from_slice(b"00");
        let checksum: u32 = tar.iter().map(|&b| u32::from(b)).sum();
        tar[148..156].copy_from_slice(format!("{:06o}\0 ", checksum).as_bytes());
        tar.extend_from_slice(data);
        let pad = (512 - data.len() % 512) % 512;
        tar.resize(tar.len() + pad, 0);
        tar.resize(tar.len() + 1024, 0);
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(&tar).unwrap();
        encoder.finish().unwrap()
    }

    fn manifest_text(version: &str) -> String {
        format!("appname=\"guangyapan-rust\"\nversion=\"{version}\"\nservice_port=\"8999\"\n")
    }

    #[test]
    fn d66_arch_and_asset_selection() {
        assert_eq!(asset_arch_tag("x86_64").unwrap(), "x86_64");
        assert_eq!(asset_arch_tag("aarch64").unwrap(), "arm");
        assert_eq!(asset_arch_tag("arm64").unwrap(), "arm");
        assert!(asset_arch_tag("riscv64").is_err());

        let hash = "a".repeat(64);
        let digest = format!("sha256:{hash}");
        let files = [
            (
                "guangyapan-1.3.2-x86_64.fpk",
                "https://github.com/cruz0407/guangyapan-fnos/releases/download/v1.3.2/guangyapan-1.3.2-x86_64.fpk",
                Some(digest.as_str()),
            ),
            (
                "guangyapan-1.3.2-arm.fpk",
                "https://github.com/cruz0407/guangyapan-fnos/releases/download/v1.3.2/guangyapan-1.3.2-arm.fpk",
                Some(digest.as_str()),
            ),
            (
                "SHA256SUMS.txt",
                "https://github.com/cruz0407/guangyapan-fnos/releases/download/v1.3.2/SHA256SUMS.txt",
                None,
            ),
        ];
        let data = release_json("1.3.2", &files);
        let x86 = select_release_asset(&data, "x86_64", "1.3.1").unwrap();
        assert_eq!(x86.asset.name, "guangyapan-1.3.2-x86_64.fpk");
        assert_eq!(x86.version, "1.3.2");
        let arm = select_release_asset(&data, "aarch64", "1.3.1").unwrap();
        assert_eq!(arm.asset.name, "guangyapan-1.3.2-arm.fpk");
        // Same version is not an update.
        assert!(select_release_asset(&data, "x86_64", "1.3.2").is_err());
        // Missing matching arch asset and missing SHA256SUMS are rejected.
        let only_x86: Vec<_> = files[..1].to_vec();
        assert!(
            select_release_asset(&release_json("1.3.2", &only_x86), "aarch64", "1.3.1").is_err()
        );
        assert!(
            select_release_asset(&release_json("1.3.2", &files[..2]), "x86_64", "1.3.1").is_err()
        );
    }

    #[test]
    fn d66_digest_sha256sums_and_url_validation_reject_unsafe_inputs() {
        let hash = "0123456789abcdef".repeat(4);
        assert_eq!(parse_digest(&format!("sha256:{hash}")).unwrap(), hash);
        assert!(parse_digest("md5:abc").is_err());
        assert!(parse_digest("sha256:xyz").is_err());
        let sums = format!("{hash}  guangyapan-1.3.2-x86_64.fpk\nffff  other.fpk\n");
        assert_eq!(
            parse_sha256sums(&sums, "guangyapan-1.3.2-x86_64.fpk").unwrap(),
            hash
        );
        assert!(parse_sha256sums(&sums, "missing.fpk").is_none());

        let good = "https://github.com/cruz0407/guangyapan-fnos/releases/download/v1.3.2/guangyapan-1.3.2-x86_64.fpk";
        assert!(validate_release_download_url(good, "guangyapan-1.3.2-x86_64.fpk").is_ok());
        for (bad, name) in [
            (
                "http://github.com/cruz0407/guangyapan-fnos/releases/download/v1.3.2/guangyapan-1.3.2-x86_64.fpk",
                "guangyapan-1.3.2-x86_64.fpk",
            ),
            (
                "https://evil.example/cruz0407/guangyapan-fnos/releases/download/v1.3.2/guangyapan-1.3.2-x86_64.fpk",
                "guangyapan-1.3.2-x86_64.fpk",
            ),
            (
                "https://github.com/other/repo/releases/download/v1.3.2/guangyapan-1.3.2-x86_64.fpk",
                "guangyapan-1.3.2-x86_64.fpk",
            ),
            (
                "https://github.com/cruz0407/guangyapan-fnos/releases/download/v1.3.2/other.fpk",
                "guangyapan-1.3.2-x86_64.fpk",
            ),
        ] {
            assert!(validate_release_download_url(bad, name).is_err(), "{bad}");
        }
        let base = reqwest::Url::parse(good).unwrap();
        let redirect = validate_redirect_url(
            &base,
            "https://release-assets.githubusercontent.com/github-production-release-asset/1",
            "guangyapan-1.3.2-x86_64.fpk",
        );
        assert!(redirect.is_ok());
        for bad in [
            "http://release-assets.githubusercontent.com/x",
            "https://evil.example/x",
            "//evil.example/x",
            "https://github.com/other/repo/releases/download/v1.3.2/guangyapan-1.3.2-x86_64.fpk",
        ] {
            assert!(
                validate_redirect_url(&base, bad, "guangyapan-1.3.2-x86_64.fpk").is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn d66_fpk_manifest_parsing_and_downgrade_rejection() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ok.fpk");
        fs::write(&path, make_fpk(&manifest_text("1.3.2"))).unwrap();
        let manifest = read_fpk_manifest(&path).unwrap();
        assert_eq!(
            manifest.get("appname").map(String::as_str),
            Some(RUST_APPNAME)
        );
        assert_eq!(manifest.get("version").map(String::as_str), Some("1.3.2"));
        assert_eq!(
            manifest.get("service_port").map(String::as_str),
            Some("8999")
        );
        assert!(validate_manifest_for_update(&manifest, "1.3.1").is_ok());
        // Downgrade / same version rejected.
        assert!(validate_manifest_for_update(&manifest, "1.3.2").is_err());
        assert!(validate_manifest_for_update(&manifest, "1.3.4").is_err());
        // Wrong appname / port rejected.
        let wrong_app =
            manifest_strings(&manifest_text("1.3.2").replace(RUST_APPNAME, "guangyapan"));
        assert!(validate_manifest_for_update(&wrong_app, "1.3.1").is_err());
        let wrong_port = manifest_strings(&manifest_text("1.3.2").replace("8999", "8998"));
        assert!(validate_manifest_for_update(&wrong_port, "1.3.1").is_err());
        // Corrupt / non-manifest archive rejected.
        let bad_path = dir.path().join("bad.fpk");
        fs::write(&bad_path, b"not gzip").unwrap();
        assert!(read_fpk_manifest(&bad_path).is_err());
    }

    #[test]
    fn d66_platform_support_is_manual_fallback_when_unavailable() {
        assert!(!support_for(false, true, true).supported);
        assert!(!support_for(true, false, true).supported);
        assert!(!support_for(true, true, false).supported);
        assert!(support_for(true, true, true).supported);
        #[cfg(not(unix))]
        assert!(!platform_support().supported);
    }

    #[test]
    fn d66_state_atomic_write_and_lock_prevent_duplicates() {
        let dir = tempfile::tempdir().unwrap();
        let state = begin_prepare(dir.path(), "1.3.2", "1.3.1").unwrap();
        assert_eq!(state.stage, "checking");
        assert!(!dir.path().join("state.json.tmp").exists());
        let raw = fs::read_to_string(dir.path().join("state.json")).unwrap();
        assert!(raw.contains("\"target_version\": \"1.3.2\""));
        assert!(read_state(dir.path()).is_some());

        let lock = acquire_lock(dir.path()).unwrap();
        assert!(
            acquire_lock(dir.path()).is_err(),
            "second lock must be rejected"
        );
        assert!(lock_is_active(dir.path()));
        assert!(start_block_reason(dir.path()).is_some());
        drop(lock);
        assert!(!lock_is_active(dir.path()));

        // A stale lock from a dead PID is reclaimed.
        fs::write(lock_path(dir.path()), "999999999\n").unwrap();
        let lock = acquire_lock(dir.path()).unwrap();
        drop(lock);
    }

    #[test]
    fn d66_public_status_never_exposes_paths_or_credentials() {
        let dir = tempfile::tempdir().unwrap();
        let staged = dir.path().join("secret.fpk");
        fs::write(&staged, b"staged").unwrap();
        let mut state = UpdateState {
            stage: "awaiting_confirmation".to_string(),
            target_version: "1.3.2".to_string(),
            fingerprint: "fp-123456".to_string(),
            needs_confirmation: true,
            staged_path: staged.display().to_string(),
            download_task_id: "dl-secret".to_string(),
            task_id: "task-secret".to_string(),
            ..UpdateState::default()
        };
        write_state(dir.path(), &state).unwrap();
        let payload = public_status(dir.path());
        let text = payload.to_string();
        assert!(!text.contains("secret.fpk"), "{text}");
        assert!(!text.contains("dl-secret"));
        assert!(!text.contains("task-secret"));
        assert_eq!(payload["needs_confirmation"], json!(true));
        assert_eq!(payload["fingerprint"], json!("fp-123456"));
        assert_eq!(payload["target_version"], json!("1.3.2"));

        state.stage = "failed".to_string();
        state.needs_confirmation = false;
        write_state(dir.path(), &state).unwrap();
        let payload = public_status(dir.path());
        assert_eq!(payload["needs_confirmation"], json!(false));
        assert_eq!(payload["fingerprint"], json!(""));
    }

    #[test]
    fn d66_stage_auto_submit_verified_and_needs_confirmation() {
        let verified_info = json!({
            "wizard": {"hasWizard": false},
            "wizardInfo": {"installedVolumeID": "vol1"},
            "packageVerification": {"verified": true, "requiresConfirmation": false}
        });
        let mut rpc = ScriptedRpc::new(vec![
            ok(json!({"downloadTaskId": "dl-1"})),
            ok(json!({"status": 2, "appName": "guangyapan-rust", "version": "1.3.2", "installed": true, "packageType": "thirdparty"})),
            ok(json!({"status": 2, "appName": "guangyapan-rust", "version": "1.3.2", "installed": true, "packageType": "thirdparty"})),
            ok(verified_info),
        ])
        .0;
        let decision = stage_package(&mut rpc, "/tmp/x.fpk", "1.3.2", test_policy()).unwrap();
        match decision {
            StageDecision::AutoSubmit(ctx) => {
                assert_eq!(ctx.download_task_id, "dl-1");
                assert_eq!(ctx.package_type, "thirdparty");
                assert_eq!(ctx.installed_volume_id, "vol1");
            }
            other => panic!("expected auto submit, got {other:?}"),
        }

        let unsigned_info = json!({
            "wizard": {"hasWizard": false},
            "wizardInfo": {"installedVolumeID": "vol1"},
            "packageVerification": {"verified": false, "requiresConfirmation": true, "fingerprint": "abc123:def"}
        });
        let mut rpc = ScriptedRpc::new(vec![
            ok(json!({"downloadTaskId": "dl-2"})),
            ok(json!({"status": 2, "appName": "guangyapan-rust", "version": "1.3.2", "installed": true, "packageType": "thirdparty"})),
            ok(json!({"status": 2, "appName": "guangyapan-rust", "version": "1.3.2", "installed": true, "packageType": "thirdparty"})),
            ok(unsigned_info),
        ])
        .0;
        let decision = stage_package(&mut rpc, "/tmp/x.fpk", "1.3.2", test_policy()).unwrap();
        match decision {
            StageDecision::NeedsConfirmation(ctx) => assert_eq!(ctx.fingerprint, "abc123:def"),
            other => panic!("expected needs confirmation, got {other:?}"),
        }
    }

    #[test]
    fn d66_stage_rejects_wizard_and_missing_fingerprint_and_mismatched_package() {
        let wizard_info = json!({
            "wizard": {"hasWizard": true},
            "wizardInfo": {"installedVolumeID": "vol1"},
            "packageVerification": {"verified": true, "requiresConfirmation": false}
        });
        let base = vec![
            ok(json!({"downloadTaskId": "dl"})),
            ok(
                json!({"status": 2, "appName": "guangyapan-rust", "version": "1.3.2", "installed": true, "packageType": "thirdparty"}),
            ),
            ok(
                json!({"status": 2, "appName": "guangyapan-rust", "version": "1.3.2", "installed": true, "packageType": "thirdparty"}),
            ),
        ];
        let mut rpc = ScriptedRpc::new([base.clone(), vec![ok(wizard_info)]].concat()).0;
        let err = stage_package(&mut rpc, "/tmp/x.fpk", "1.3.2", test_policy()).unwrap_err();
        assert!(matches!(err, UpdateError::Failed(ref m) if m.contains("向导")));

        let no_fp = json!({
            "wizard": {"hasWizard": false},
            "wizardInfo": {"installedVolumeID": "vol1"},
            "packageVerification": {"verified": false, "requiresConfirmation": true}
        });
        let mut rpc = ScriptedRpc::new([base.clone(), vec![ok(no_fp)]].concat()).0;
        let err = stage_package(&mut rpc, "/tmp/x.fpk", "1.3.2", test_policy()).unwrap_err();
        assert!(matches!(err, UpdateError::Failed(ref m) if m.contains("指纹")));

        let wrong_app = vec![
            ok(json!({"downloadTaskId": "dl"})),
            ok(
                json!({"status": 2, "appName": "other", "version": "1.3.2", "installed": true, "packageType": "thirdparty"}),
            ),
            ok(
                json!({"status": 2, "appName": "other", "version": "1.3.2", "installed": true, "packageType": "thirdparty"}),
            ),
        ];
        let mut rpc = ScriptedRpc::new(wrong_app).0;
        assert!(stage_package(&mut rpc, "/tmp/x.fpk", "1.3.2", test_policy()).is_err());
    }

    #[test]
    fn d66_submit_poll_success_failure_10900_unknown_and_existing_task() {
        let ctx = StageContext {
            download_task_id: "dl-1".to_string(),
            package_type: "thirdparty".to_string(),
            installed_volume_id: "vol1".to_string(),
            fingerprint: "fp-1".to_string(),
        };
        let manifest_dir = tempfile::tempdir().unwrap();
        let manifest_path = manifest_dir.path().join("manifest");
        fs::write(&manifest_path, manifest_text("1.3.2")).unwrap();

        let (mut rpc, calls) = ScriptedRpc::new(vec![
            ok(json!({"taskId": "task-1"})),
            ok(json!({"status": 1, "progress": 40})),
            ok(json!({"status": 2})),
        ]);
        let mut progress = |_: &str, _: u64| {};
        let task = submit_and_poll(
            &mut rpc,
            &ctx,
            "1.3.2",
            Some("fp-1"),
            test_policy(),
            Some(&manifest_path),
            &mut progress,
        )
        .unwrap();
        assert_eq!(task, "task-1");
        let recorded = calls.lock().unwrap();
        assert_eq!(recorded[0].0, "/rpc/v1/update/task");
        let payload = &recorded[0].1;
        assert_eq!(payload["systemParameters"]["agreedToProtocol"], json!(true));
        assert_eq!(
            payload["systemParameters"]["installVolumeID"],
            json!("vol1")
        );
        assert_eq!(payload["systemParameters"]["dataVolumeId"], json!("vol1"));
        assert_eq!(payload["systemParameters"]["immediateStart"], json!(true));
        assert_eq!(
            payload["systemParameters"]["signatureConfirmation"],
            json!("fp-1")
        );
        assert_eq!(recorded[1].0, "/rpc/v1/common/status");
        assert_eq!(recorded[1].1["taskId"], json!("task-1"));
        assert!(!payload["systemParameters"].to_string().contains("secret"));

        // 10900 requires re-verification/retry.
        let (mut rpc, _) = ScriptedRpc::new(vec![Err(RpcError::Code(10900, "verify".into()))]);
        let err = submit_and_poll(
            &mut rpc,
            &ctx,
            "1.3.2",
            Some("fp-1"),
            test_policy(),
            Some(&manifest_path),
            &mut progress,
        )
        .unwrap_err();
        assert!(matches!(err, UpdateError::Revalidate(m) if m.contains("重新验证")));

        // Failure terminal status.
        let (mut rpc, _) = ScriptedRpc::new(vec![
            ok(json!({"taskId": "task-2"})),
            ok(json!({"status": 3, "message": "disk full"})),
        ]);
        let err = submit_and_poll(
            &mut rpc,
            &ctx,
            "1.3.2",
            None,
            test_policy(),
            Some(&manifest_path),
            &mut progress,
        )
        .unwrap_err();
        assert!(matches!(err, UpdateError::Failed(m) if m.contains("disk full")));

        // Unknown status after submission must not trigger a resubmit.
        let (mut rpc, _) = ScriptedRpc::new(vec![
            ok(json!({"taskId": "task-3"})),
            ok(json!({"status": "mystery"})),
        ]);
        let err = submit_and_poll(
            &mut rpc,
            &ctx,
            "1.3.2",
            None,
            test_policy(),
            Some(&manifest_path),
            &mut progress,
        )
        .unwrap_err();
        assert!(matches!(err, UpdateError::Unknown(m) if m.contains("请勿重复提交")));

        // Ambiguous network error on update/task => unknown, never retried.
        let (mut rpc, calls) = ScriptedRpc::new(vec![Err(RpcError::Transport("timeout".into()))]);
        let err = submit_and_poll(
            &mut rpc,
            &ctx,
            "1.3.2",
            None,
            test_policy(),
            Some(&manifest_path),
            &mut progress,
        )
        .unwrap_err();
        assert!(matches!(err, UpdateError::Unknown(_)));
        assert_eq!(calls.lock().unwrap().len(), 1);

        // Success reported but installed manifest version mismatch => unknown.
        let (mut rpc, _) = ScriptedRpc::new(vec![
            ok(json!({"taskId": "task-4"})),
            ok(json!({"status": 2})),
        ]);
        fs::write(&manifest_path, manifest_text("1.3.1")).unwrap();
        let err = submit_and_poll(
            &mut rpc,
            &ctx,
            "1.3.2",
            None,
            test_policy(),
            Some(&manifest_path),
            &mut progress,
        )
        .unwrap_err();
        assert!(matches!(err, UpdateError::Unknown(m) if m.contains("不一致")));
    }

    #[test]
    fn d66_update_info_existing_task_is_tracked() {
        let info = json!({"taskId": "existing-9"});
        let (mut rpc, _) = ScriptedRpc::new(vec![
            ok(json!({"downloadTaskId": "dl-9"})),
            ok(
                json!({"status": 2, "appName": "guangyapan-rust", "version": "1.3.2", "installed": true, "packageType": "thirdparty"}),
            ),
            ok(
                json!({"status": 2, "appName": "guangyapan-rust", "version": "1.3.2", "installed": true, "packageType": "thirdparty"}),
            ),
            ok(info),
        ]);
        let decision = stage_package(&mut rpc, "/tmp/x.fpk", "1.3.2", test_policy()).unwrap();
        assert_eq!(
            decision,
            StageDecision::ExistingTask("existing-9".to_string())
        );
    }

    #[test]
    fn d66_confirmation_binds_fingerprint_and_rechecks_rpc_verification() {
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("package.fpk");
        fs::write(&package, b"verified package bytes").unwrap();
        let sha = file_sha256(&package).unwrap();
        let state = UpdateState {
            stage: "awaiting_confirmation".to_string(),
            target_version: "1.3.2".to_string(),
            current_version: "1.3.1".to_string(),
            needs_confirmation: true,
            fingerprint: "fp-valid".to_string(),
            package_sha256: sha.clone(),
            staged_path: package.display().to_string(),
            package_type: "thirdparty".to_string(),
            download_task_id: "dl-1".to_string(),
            updated_at: now_unix(),
            ..UpdateState::default()
        };
        write_state(dir.path(), &state).unwrap();
        assert!(can_confirm(dir.path(), "fp-wrong").is_err());
        assert!(can_confirm(dir.path(), "fp-valid").is_ok());
        // Fingerprint changed by App Center on recheck => refuse to submit.
        let info = json!({
            "wizard": {"hasWizard": false},
            "wizardInfo": {"installedVolumeID": "vol1"},
            "packageVerification": {"verified": false, "requiresConfirmation": true, "fingerprint": "fp-changed"}
        });
        let (mut rpc, _) = ScriptedRpc::new(vec![ok(info)]);
        let err = recheck_confirmation(&mut rpc, &state, "fp-valid").unwrap_err();
        assert!(matches!(err, UpdateError::Failed(ref m) if m.contains("指纹")));
        // Correct fingerprint + missing wizard volume => refuse.
        let info = json!({
            "wizard": {"hasWizard": false},
            "packageVerification": {"verified": false, "requiresConfirmation": true, "fingerprint": "fp-valid"}
        });
        let (mut rpc, _) = ScriptedRpc::new(vec![ok(info)]);
        assert!(recheck_confirmation(&mut rpc, &state, "fp-valid").is_err());
        // Correct fingerprint returns a confirmation context bound to the stored ids.
        let info = json!({
            "wizard": {"hasWizard": false},
            "wizardInfo": {"installedVolumeID": "vol1"},
            "packageVerification": {"verified": false, "requiresConfirmation": true, "fingerprint": "fp-valid"}
        });
        let (mut rpc, _) = ScriptedRpc::new(vec![ok(info)]);
        match recheck_confirmation(&mut rpc, &state, "fp-valid").unwrap() {
            StageDecision::NeedsConfirmation(ctx) => {
                assert_eq!(ctx.fingerprint, "fp-valid");
                assert_eq!(ctx.download_task_id, "dl-1");
                assert_eq!(ctx.installed_volume_id, "vol1");
            }
            other => panic!("unexpected {other:?}"),
        }
        // Staged package tampering is detected before submission.
        fs::write(&package, b"tampered").unwrap();
        assert_ne!(file_sha256(&package).unwrap(), sha);
        // Unknown state blocks duplicate starts and reports manual app-center check.
        let mut blocked = state;
        blocked.stage = "unknown".to_string();
        write_state(dir.path(), &blocked).unwrap();
        assert!(
            start_block_reason(dir.path())
                .unwrap()
                .contains("请勿重复提交")
        );
    }

    #[cfg(unix)]
    #[test]
    fn d66_unix_socket_mock_rpc_handles_http_envelope_and_errors() {
        use std::os::unix::net::UnixListener;
        use std::thread;

        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("appcenter.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let responses = vec![
            r#"{"code":0,"msg":"success","data":{"downloadTaskId":"dl-1"}}"#.to_string(),
            r#"{"code":10900,"msg":"need verify","data":null}"#.to_string(),
        ];
        let handle = thread::spawn(move || {
            for body in responses {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buf = [0u8; 4096];
                let _ = stream.read(&mut buf);
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                stream.write_all(response.as_bytes()).unwrap();
            }
        });
        let first = rpc_call_unix(
            &socket,
            "/rpc/v1/download/task",
            &json!({"packageSourceType": "file", "path": "/tmp/x.fpk"}),
        )
        .unwrap();
        assert_eq!(first["downloadTaskId"], json!("dl-1"));
        let second =
            rpc_call_unix(&socket, "/rpc/v1/common/status", &json!({"taskId": "t"})).unwrap_err();
        assert_eq!(second, RpcError::Code(10900, "need verify".to_string()));
        // Invalid path rejected before opening the socket.
        assert!(rpc_call_unix(&socket, "http://evil", &json!({})).is_err());
        handle.join().unwrap();
    }

    #[cfg(not(unix))]
    #[test]
    fn d66_windows_rpc_and_worker_report_unsupported_without_unix_socket() {
        let mut rpc = UnixRpc::new(PathBuf::from("/var/run/com.trim.app.center.sock"));
        assert!(matches!(
            rpc.call("/rpc/v1/download/task", &json!({})),
            Err(RpcError::Transport(_))
        ));
        assert!(!platform_support().supported);
        assert!(spawn_worker("prepare", Some("1.3.2"), None).is_err());
    }
    #[test]
    fn d72_manifest_validation_compares_against_real_current_version_not_target() {
        let manifest = manifest_strings(&manifest_text("1.3.4"));
        // Real upgrade path: running 1.3.2, target/manifest 1.3.4 => accepted.
        assert!(validate_downloaded_manifest(&manifest, "1.3.4", "1.3.2").is_ok());
        // Same version as running => rejected (the old bug passed target as current).
        assert!(validate_downloaded_manifest(&manifest, "1.3.4", "1.3.4").is_err());
        assert!(validate_manifest_for_update(&manifest, "1.3.4").is_err());
        assert!(validate_manifest_for_update(&manifest, "1.3.2").is_ok());
        // A package whose manifest does not match the requested release target.
        assert!(validate_downloaded_manifest(&manifest, "1.3.5", "1.3.2").is_err());
        // Older running version still accepted for a newer target.
        assert!(validate_downloaded_manifest(&manifest, "1.3.4", "1.3.3").is_ok());
    }

    fn stage_status(installed: Value, extra: Value) -> Vec<Result<Value, RpcError>> {
        let mut status = json!({
            "status": 2,
            "appName": RUST_APPNAME,
            "version": "1.3.4",
            "packageType": "thirdparty",
        });
        if let Value::Object(map) = extra {
            for (key, value) in map {
                status[key] = value;
            }
        }
        if !installed.is_null() {
            status["installed"] = installed;
        }
        vec![
            ok(json!({"downloadTaskId": "dl-d72"})),
            ok(status.clone()),
            ok(status),
        ]
    }

    #[test]
    fn d72_stage_requires_installed_true_and_matches_reference_verification() {
        let info = |verification: Value| {
            json!({
                "wizard": {"hasWizard": false},
                "wizardInfo": {"installedVolumeID": "vol1"},
                "packageVerification": verification
            })
        };

        // Missing / false installed must abort with the reference message.
        for installed in [Value::Null, json!(false)] {
            let mut rpc = ScriptedRpc::new(stage_status(installed, json!({}))).0;
            let err = stage_package(&mut rpc, "/tmp/x.fpk", "1.3.4", test_policy()).unwrap_err();
            assert!(
                matches!(err, UpdateError::Failed(ref m) if m == "应用中心没有将更新目标识别为已安装应用，已中止升级"),
                "{err:?}"
            );
        }

        // packageType must be non-empty.
        let mut rpc = ScriptedRpc::new(stage_status(json!(true), json!({"packageType": ""}))).0;
        let err = stage_package(&mut rpc, "/tmp/x.fpk", "1.3.4", test_policy()).unwrap_err();
        assert!(matches!(err, UpdateError::Failed(ref m) if m.contains("packageType")));

        // wizardInfo.hasWizard=true must also be rejected (not only wizard.hasWizard).
        let wizard_in_wizard_info = json!({
            "wizard": {"hasWizard": false},
            "wizardInfo": {"hasWizard": true, "installedVolumeID": "vol1"},
            "packageVerification": {"verified": true, "requiresConfirmation": false}
        });
        let mut rpc = ScriptedRpc::new(
            [
                stage_status(json!(true), json!({})),
                vec![ok(wizard_in_wizard_info)],
            ]
            .concat(),
        )
        .0;
        let err = stage_package(&mut rpc, "/tmp/x.fpk", "1.3.4", test_policy()).unwrap_err();
        assert!(matches!(err, UpdateError::Failed(ref m) if m.contains("向导")));

        // status=="verified" + requiresConfirmation=false => auto submit.
        let mut rpc = ScriptedRpc::new(
            [
                stage_status(json!(true), json!({})),
                vec![ok(info(
                    json!({"status": "verified", "requiresConfirmation": false}),
                ))],
            ]
            .concat(),
        )
        .0;
        match stage_package(&mut rpc, "/tmp/x.fpk", "1.3.4", test_policy()).unwrap() {
            StageDecision::AutoSubmit(ctx) => {
                assert_eq!(ctx.installed_volume_id, "vol1");
                assert_eq!(ctx.package_type, "thirdparty");
            }
            other => panic!("expected auto submit, got {other:?}"),
        }

        // Missing requiresConfirmation defaults to requiring confirmation.
        let mut rpc = ScriptedRpc::new(
            [
                stage_status(json!(true), json!({})),
                vec![ok(info(
                    json!({"status": "verified", "fingerprint": "fp-default-confirm"}),
                ))],
            ]
            .concat(),
        )
        .0;
        match stage_package(&mut rpc, "/tmp/x.fpk", "1.3.4", test_policy()).unwrap() {
            StageDecision::NeedsConfirmation(ctx) => {
                assert_eq!(ctx.fingerprint, "fp-default-confirm");
            }
            other => panic!("expected needs confirmation, got {other:?}"),
        }

        // Not verified + requiresConfirmation=false still cannot auto submit.
        let mut rpc = ScriptedRpc::new(
            [
                stage_status(json!(true), json!({})),
                vec![ok(info(json!({
                    "verified": false,
                    "requiresConfirmation": false,
                    "fingerprint": "fp-not-verified"
                })))],
            ]
            .concat(),
        )
        .0;
        match stage_package(&mut rpc, "/tmp/x.fpk", "1.3.4", test_policy()).unwrap() {
            StageDecision::NeedsConfirmation(ctx) => {
                assert_eq!(ctx.fingerprint, "fp-not-verified");
            }
            other => panic!("expected needs confirmation, got {other:?}"),
        }

        // verified:true wins even when status text is not "verified".
        let mut rpc = ScriptedRpc::new(
            [
                stage_status(json!(true), json!({})),
                vec![ok(info(json!({
                    "status": "unverified",
                    "verified": true,
                    "requiresConfirmation": false
                })))],
            ]
            .concat(),
        )
        .0;
        assert!(matches!(
            stage_package(&mut rpc, "/tmp/x.fpk", "1.3.4", test_policy()).unwrap(),
            StageDecision::AutoSubmit(_)
        ));
    }

    #[test]
    fn d72_update_task_payload_matches_app_center_reference() {
        let ctx = StageContext {
            download_task_id: "dl-1".to_string(),
            package_type: "thirdparty".to_string(),
            installed_volume_id: "vol1".to_string(),
            fingerprint: "fp-1".to_string(),
        };
        let dir = tempfile::tempdir().unwrap();
        let manifest_path = dir.path().join("manifest");
        fs::write(&manifest_path, manifest_text("1.3.4")).unwrap();
        let mut progress = |_: &str, _: u64| {};

        let (mut rpc, calls) = ScriptedRpc::new(vec![
            ok(json!({"taskId": "task-d72"})),
            ok(json!({"status": 1, "progress": 50})),
            ok(json!({"status": 2})),
        ]);
        let task = submit_and_poll(
            &mut rpc,
            &ctx,
            "1.3.4",
            Some("fp-1"),
            test_policy(),
            Some(&manifest_path),
            &mut progress,
        )
        .unwrap();
        assert_eq!(task, "task-d72");
        let recorded = calls.lock().unwrap();
        let payload = &recorded[0].1;
        assert_eq!(
            payload,
            &json!({
                "appName": RUST_APPNAME,
                "updateVersion": "1.3.4",
                "packageType": "thirdparty",
                "language": "zh-CN",
                "systemParameters": {
                    "agreedToProtocol": true,
                    "installVolumeID": "vol1",
                    "dataVolumeId": "vol1",
                    "immediateStart": true,
                    "signatureConfirmation": "fp-1"
                },
                "customParameters": []
            })
        );
        assert!(payload.get("downloadTaskId").is_none(), "{payload}");

        let (mut rpc, calls) = ScriptedRpc::new(vec![
            ok(json!({"taskId": "task-auto"})),
            ok(json!({"status": 2})),
        ]);
        submit_and_poll(
            &mut rpc,
            &ctx,
            "1.3.4",
            None,
            test_policy(),
            Some(&manifest_path),
            &mut progress,
        )
        .unwrap();
        let recorded = calls.lock().unwrap();
        assert_eq!(
            recorded[0].1["systemParameters"]["signatureConfirmation"],
            json!("")
        );
        assert_eq!(recorded[0].1["customParameters"], json!([]));
        assert!(recorded[0].1.get("downloadTaskId").is_none());
    }

    #[test]
    fn d72_common_status_handles_running_success_five_and_other_failures() {
        let ctx = StageContext {
            download_task_id: "dl-1".to_string(),
            package_type: "thirdparty".to_string(),
            installed_volume_id: "vol1".to_string(),
            fingerprint: "fp-1".to_string(),
        };
        let dir = tempfile::tempdir().unwrap();
        let manifest_path = dir.path().join("manifest");
        fs::write(&manifest_path, manifest_text("1.3.4")).unwrap();
        let mut progress = |_: &str, _: u64| {};

        // status=1 running then status=2 success with installed manifest == target.
        let (mut rpc, _) = ScriptedRpc::new(vec![
            ok(json!({"taskId": "task-1"})),
            ok(json!({"status": 1, "progress": 40})),
            ok(json!({"status": 2})),
        ]);
        assert_eq!(
            submit_and_poll(
                &mut rpc,
                &ctx,
                "1.3.4",
                None,
                test_policy(),
                Some(&manifest_path),
                &mut progress,
            )
            .unwrap(),
            "task-1"
        );

        // status=5 with installed manifest == target is a success.
        let (mut rpc, _) = ScriptedRpc::new(vec![
            ok(json!({"taskId": "task-5-ok"})),
            ok(json!({"status": 5})),
        ]);
        assert_eq!(
            submit_and_poll(
                &mut rpc,
                &ctx,
                "1.3.4",
                None,
                test_policy(),
                Some(&manifest_path),
                &mut progress,
            )
            .unwrap(),
            "task-5-ok"
        );

        // status=5 with a different installed manifest is unknown, not success.
        fs::write(&manifest_path, manifest_text("1.3.3")).unwrap();
        let (mut rpc, _) = ScriptedRpc::new(vec![
            ok(json!({"taskId": "task-5-unknown"})),
            ok(json!({"status": 5})),
        ]);
        let err = submit_and_poll(
            &mut rpc,
            &ctx,
            "1.3.4",
            None,
            test_policy(),
            Some(&manifest_path),
            &mut progress,
        )
        .unwrap_err();
        assert!(
            matches!(err, UpdateError::Unknown(ref m) if m.contains("不一致") && m.contains("请勿重复提交"))
        );

        // Other numeric statuses are failures using message/outputText.
        let (mut rpc, _) = ScriptedRpc::new(vec![
            ok(json!({"taskId": "task-output"})),
            ok(json!({"status": 6, "outputText": "install policy rejected"})),
        ]);
        let err = submit_and_poll(
            &mut rpc,
            &ctx,
            "1.3.4",
            None,
            test_policy(),
            Some(&manifest_path),
            &mut progress,
        )
        .unwrap_err();
        assert!(matches!(err, UpdateError::Failed(ref m) if m.contains("install policy rejected")));

        let (mut rpc, _) = ScriptedRpc::new(vec![
            ok(json!({"taskId": "task-status4"})),
            ok(json!({"status": 4})),
        ]);
        let err = submit_and_poll(
            &mut rpc,
            &ctx,
            "1.3.4",
            None,
            test_policy(),
            Some(&manifest_path),
            &mut progress,
        )
        .unwrap_err();
        assert!(matches!(err, UpdateError::Failed(ref m) if m.contains("status=4")));

        // status=0 is no longer treated as running; it is a failure with message.
        let (mut rpc, _) = ScriptedRpc::new(vec![
            ok(json!({"taskId": "task-status0"})),
            ok(json!({"status": 0, "message": "task not accepted"})),
        ]);
        let err = submit_and_poll(
            &mut rpc,
            &ctx,
            "1.3.4",
            None,
            test_policy(),
            Some(&manifest_path),
            &mut progress,
        )
        .unwrap_err();
        assert!(matches!(err, UpdateError::Failed(ref m) if m.contains("task not accepted")));
    }

    #[test]
    fn d72_recheck_confirmation_checks_both_wizard_fields_and_verification() {
        let state = UpdateState {
            stage: "awaiting_confirmation".to_string(),
            target_version: "1.3.4".to_string(),
            current_version: "1.3.2".to_string(),
            needs_confirmation: true,
            fingerprint: "fp-valid".to_string(),
            package_type: "thirdparty".to_string(),
            download_task_id: "dl-1".to_string(),
            ..UpdateState::default()
        };
        // wizardInfo.hasWizard=true is rejected on recheck.
        let (mut rpc, _) = ScriptedRpc::new(vec![ok(json!({
            "wizard": {"hasWizard": false},
            "wizardInfo": {"hasWizard": true, "installedVolumeID": "vol1"},
            "packageVerification": {"verified": false, "requiresConfirmation": true, "fingerprint": "fp-valid"}
        }))]);
        let err = recheck_confirmation(&mut rpc, &state, "fp-valid").unwrap_err();
        assert!(matches!(err, UpdateError::Failed(ref m) if m.contains("向导")));

        // status=="verified" + requiresConfirmation=false allows auto submit after recheck.
        let (mut rpc, _) = ScriptedRpc::new(vec![ok(json!({
            "wizard": {"hasWizard": false},
            "wizardInfo": {"installedVolumeID": "vol1"},
            "packageVerification": {"status": "verified", "requiresConfirmation": false}
        }))]);
        match recheck_confirmation(&mut rpc, &state, "fp-valid").unwrap() {
            StageDecision::AutoSubmit(ctx) => {
                assert_eq!(ctx.installed_volume_id, "vol1");
                assert_eq!(ctx.download_task_id, "dl-1");
            }
            other => panic!("expected auto submit, got {other:?}"),
        }

        // Missing requiresConfirmation still requires the matching fingerprint.
        let (mut rpc, _) = ScriptedRpc::new(vec![ok(json!({
            "wizard": {"hasWizard": false},
            "wizardInfo": {"installedVolumeID": "vol1"},
            "packageVerification": {"status": "verified", "fingerprint": "fp-valid"}
        }))]);
        assert!(matches!(
            recheck_confirmation(&mut rpc, &state, "fp-valid").unwrap(),
            StageDecision::NeedsConfirmation(_)
        ));

        // Missing requiresConfirmation and changed fingerprint is rejected.
        let (mut rpc, _) = ScriptedRpc::new(vec![ok(json!({
            "wizard": {"hasWizard": false},
            "wizardInfo": {"installedVolumeID": "vol1"},
            "packageVerification": {"status": "verified", "fingerprint": "fp-changed"}
        }))]);
        let err = recheck_confirmation(&mut rpc, &state, "fp-valid").unwrap_err();
        assert!(matches!(err, UpdateError::Failed(ref m) if m.contains("指纹")));
    }
    #[test]
    fn d73_obsolete_failed_state_is_cleared_and_does_not_block() {
        let dir = tempfile::tempdir().unwrap();
        let staged = dir.path().join("old-1.3.4.fpk");
        fs::write(&staged, b"old staged package").unwrap();
        let legacy_error = "更新包版本 1.3.4 不高于当前版本 1.3.4，拒绝降级/重复安装";
        let state = UpdateState {
            stage: "failed".to_string(),
            progress: 50,
            message: legacy_error.to_string(),
            error: legacy_error.to_string(),
            target_version: "1.3.4".to_string(),
            current_version: "1.3.4".to_string(),
            needs_confirmation: false,
            fingerprint: "fp-old".to_string(),
            package_sha256: "a".repeat(64),
            staged_path: staged.display().to_string(),
            package_type: "thirdparty".to_string(),
            download_task_id: "dl-old".to_string(),
            installed_volume_id: "vol1".to_string(),
            task_id: "task-old".to_string(),
            updated_at: now_unix(),
        };
        write_state(dir.path(), &state).unwrap();
        assert!(state_is_obsolete_for(&state, "1.3.5"));
        assert!(state_is_obsolete_for(&state, "1.3.4"));
        assert!(!state_is_obsolete_for(
            &UpdateState {
                target_version: "1.3.5".to_string(),
                ..UpdateState::default()
            },
            "1.3.4"
        ));
        assert!(!state_is_obsolete_for(&UpdateState::default(), "1.3.5"));

        // Running 1.3.5 leaves the stale 1.3.4 failure: status is idle/clean.
        assert!(start_block_reason_for(dir.path(), "1.3.5").is_none());
        let payload = public_status_for(dir.path(), "1.3.5");
        assert_eq!(payload["stage"], json!("idle"));
        assert_eq!(payload["progress"], json!(0));
        assert_eq!(payload["message"], json!(""));
        assert_eq!(payload["error"], json!(""));
        assert_eq!(payload["needs_confirmation"], json!(false));
        assert_eq!(payload["fingerprint"], json!(""));
        assert_eq!(payload["target_version"], json!(""));
        assert_eq!(payload["current_version"], json!("1.3.5"));
        assert_eq!(payload["active"], json!(false));
        assert_eq!(payload["can_retry"], json!(true));
        assert!(payload.get("blocked_reason").is_none(), "{payload}");
        assert!(!staged.exists(), "obsolete staged package must be cleaned");

        let persisted = read_state(dir.path()).expect("cleaned state persisted");
        assert_eq!(persisted.stage, "idle");
        assert_eq!(persisted.progress, 0);
        assert!(persisted.error.is_empty());
        assert!(persisted.message.is_empty());
        assert!(persisted.target_version.is_empty());
        assert!(persisted.task_id.is_empty());
        assert!(persisted.staged_path.is_empty());
        assert!(!persisted.needs_confirmation);

        // Repeated status stays clean and never resurrects the old error.
        let again = public_status_for(dir.path(), "1.3.5");
        assert_eq!(again["stage"], json!("idle"));
        assert_eq!(again["error"], json!(""));
    }

    #[test]
    fn d73_newer_target_failed_and_confirmation_or_active_states_are_preserved() {
        let dir = tempfile::tempdir().unwrap();
        let state = UpdateState {
            stage: "failed".to_string(),
            progress: 50,
            message: "real 1.3.5 failure".to_string(),
            error: "real 1.3.5 failure".to_string(),
            target_version: "1.3.5".to_string(),
            current_version: "1.3.4".to_string(),
            updated_at: now_unix(),
            ..UpdateState::default()
        };
        write_state(dir.path(), &state).unwrap();
        let payload = public_status_for(dir.path(), "1.3.4");
        assert_eq!(payload["stage"], json!("failed"));
        assert_eq!(payload["progress"], json!(50));
        assert_eq!(payload["error"], json!("real 1.3.5 failure"));
        assert_eq!(payload["target_version"], json!("1.3.5"));
        assert!(start_block_reason_for(dir.path(), "1.3.4").is_none());

        // Awaiting confirmation for a still newer version is untouched and blocks.
        let confirmation = UpdateState {
            stage: "awaiting_confirmation".to_string(),
            progress: 70,
            message: "需要确认".to_string(),
            target_version: "1.3.5".to_string(),
            current_version: "1.3.4".to_string(),
            needs_confirmation: true,
            fingerprint: "fp-ok".to_string(),
            staged_path: dir.path().join("staged.fpk").display().to_string(),
            updated_at: now_unix(),
            ..UpdateState::default()
        };
        fs::write(&confirmation.staged_path, b"staged").unwrap();
        write_state(dir.path(), &confirmation).unwrap();
        let payload = public_status_for(dir.path(), "1.3.4");
        assert_eq!(payload["stage"], json!("awaiting_confirmation"));
        assert_eq!(payload["needs_confirmation"], json!(true));
        assert_eq!(payload["fingerprint"], json!("fp-ok"));
        assert_eq!(payload["target_version"], json!("1.3.5"));
        assert_eq!(payload["active"], json!(true));
        assert!(payload["blocked_reason"].is_string());
        assert!(start_block_reason_for(dir.path(), "1.3.4").is_some());
        assert!(Path::new(&confirmation.staged_path).exists());

        // Fresh active install for a still newer version is untouched and blocks.
        let active = UpdateState {
            stage: "installing".to_string(),
            progress: 80,
            message: "正在安装".to_string(),
            target_version: "1.3.5".to_string(),
            current_version: "1.3.4".to_string(),
            task_id: "task-1.3.5".to_string(),
            updated_at: now_unix(),
            ..UpdateState::default()
        };
        write_state(dir.path(), &active).unwrap();
        let payload = public_status_for(dir.path(), "1.3.4");
        assert_eq!(payload["stage"], json!("installing"));
        assert_eq!(payload["active"], json!(true));
        assert!(start_block_reason_for(dir.path(), "1.3.4").is_some());
    }

    #[test]
    fn d73_fallback_release_without_digest_still_requires_sha256sums_and_local_hash() {
        let data = crate::web::version_routes::fallback_release_for_tag("1.3.6");
        let selected = select_release_asset(&data, "x86_64", "1.3.5").unwrap();
        assert_eq!(selected.version, "1.3.6");
        assert_eq!(selected.asset.name, "guangyapan-1.3.6-x86_64.fpk");
        assert_eq!(
            selected.asset.download_url,
            "https://github.com/cruz0407/guangyapan-fnos/releases/download/v1.3.6/guangyapan-1.3.6-x86_64.fpk"
        );
        assert!(
            selected.asset.digest.is_empty(),
            "fallback has no API digest"
        );
        assert_eq!(selected.sums_name, "SHA256SUMS.txt");
        assert_eq!(
            selected.sums_url,
            "https://github.com/cruz0407/guangyapan-fnos/releases/download/v1.3.6/SHA256SUMS.txt"
        );
        let arm = select_release_asset(&data, "aarch64", "1.3.5").unwrap();
        assert_eq!(arm.asset.name, "guangyapan-1.3.6-arm.fpk");
        assert!(arm.asset.digest.is_empty());
        assert!(select_release_asset(&data, "x86_64", "1.3.6").is_err());
        // Fixed official URL is allowed; arbitrary hosts are still rejected.
        assert!(
            validate_release_download_url(&selected.asset.download_url, &selected.asset.name)
                .is_ok()
        );
        for bad in [
            "https://evil.example/cruz0407/guangyapan-fnos/releases/download/v1.3.6/guangyapan-1.3.6-x86_64.fpk",
            "http://github.com/cruz0407/guangyapan-fnos/releases/download/v1.3.6/guangyapan-1.3.6-x86_64.fpk",
            "https://github.com/cruz0407/other/releases/download/v1.3.6/guangyapan-1.3.6-x86_64.fpk",
        ] {
            assert!(
                validate_release_download_url(bad, "guangyapan-1.3.6-x86_64.fpk").is_err(),
                "{bad}"
            );
        }

        // Digests provided by the API are still parsed/validated; invalid ones reject.
        let mut bad_digest = data.clone();
        bad_digest["assets"][0]["digest"] = json!("md5:abc");
        assert!(select_release_asset(&bad_digest, "x86_64", "1.3.5").is_err());
        let hash = "b".repeat(64);
        let mut with_digest = data.clone();
        with_digest["assets"][0]["digest"] = json!(format!("sha256:{hash}"));
        let selected_digest = select_release_asset(&with_digest, "x86_64", "1.3.5").unwrap();
        assert_eq!(selected_digest.asset.digest, hash);

        // Fallback release still passes through SHA256SUMS and local SHA-256 checks.
        let local_sha = "c".repeat(64);
        assert!(verify_download_digest(&local_sha, "").is_ok());
        assert!(verify_download_digest(&local_sha, &"d".repeat(64)).is_err());
        let sums = format!(
            "{local_sha}  guangyapan-1.3.6-x86_64.fpk\n{}  guangyapan-1.3.6-arm.fpk\n",
            "e".repeat(64)
        );
        assert!(verify_download_sums(&local_sha, &sums, "guangyapan-1.3.6-x86_64.fpk").is_ok());
        assert!(
            verify_download_sums(&"f".repeat(64), &sums, "guangyapan-1.3.6-x86_64.fpk").is_err()
        );
        assert!(verify_download_sums(&local_sha, &sums, "guangyapan-1.3.6-arm.fpk").is_err());
        assert!(verify_download_sums(&local_sha, &sums, "missing.fpk").is_err());
    }
    #[test]
    fn d80_submit_hook_records_task_id_before_polling() {
        let ctx = StageContext {
            download_task_id: "dl-1".to_string(),
            package_type: "thirdparty".to_string(),
            installed_volume_id: "vol1".to_string(),
            fingerprint: "fp-1".to_string(),
        };
        let dir = tempfile::tempdir().unwrap();
        let manifest_path = dir.path().join("manifest");
        fs::write(&manifest_path, manifest_text("1.3.14")).unwrap();
        let mut progress = |_: &str, _: u64| {};
        let (mut rpc, calls) = ScriptedRpc::new(vec![
            ok(json!({"taskId": "task-hook"})),
            ok(json!({"status": 2})),
        ]);
        let mut hooked = None;
        let mut hook = |task_id: &str| {
            hooked = Some(task_id.to_owned());
            assert_eq!(
                calls.lock().unwrap().len(),
                1,
                "task id must be persisted immediately after update/task, before polling"
            );
        };
        let task = submit_and_poll_with_hook(
            &mut rpc,
            &ctx,
            "1.3.14",
            None,
            test_policy(),
            Some(&manifest_path),
            &mut progress,
            &mut hook,
        )
        .unwrap();
        assert_eq!(task, "task-hook");
        assert_eq!(hooked.as_deref(), Some("task-hook"));
        assert_eq!(calls.lock().unwrap().len(), 2);
    }

    #[test]
    fn d80_stale_active_status_is_retryable_and_startup_recovers_interrupted() {
        let dir = tempfile::tempdir().unwrap();
        let stale = UpdateState {
            stage: "downloading".to_string(),
            progress: 30,
            message: "正在下载更新包...".to_string(),
            target_version: "1.3.99".to_string(),
            current_version: "1.3.14".to_string(),
            updated_at: now_unix().saturating_sub(ACTIVE_STALE_SECS + 10),
            ..UpdateState::default()
        };
        fs::write(state_path(dir.path()), serde_json::to_vec(&stale).unwrap()).unwrap();
        let payload = public_status_for(dir.path(), "1.3.14");
        assert_eq!(payload["stage"], json!("downloading"));
        assert_eq!(payload["active"], json!(false));
        assert_eq!(payload["stale"], json!(true));
        assert_eq!(payload["can_retry"], json!(true));
        assert!(payload.get("blocked_reason").is_none(), "{payload}");
        assert!(start_block_reason_for(dir.path(), "1.3.14").is_none());

        // A fresh active state still blocks/non-retryable.
        write_state(
            dir.path(),
            &UpdateState {
                updated_at: now_unix(),
                ..stale.clone()
            },
        )
        .unwrap();
        let fresh = public_status_for(dir.path(), "1.3.14");
        assert_eq!(fresh["active"], json!(true));
        assert_eq!(fresh["stale"], json!(false));
        assert_eq!(fresh["can_retry"], json!(false));
        assert!(start_block_reason_for(dir.path(), "1.3.14").is_some());

        // Restart recovery turns an interrupted non-resumable stage into failed/retryable.
        let interrupted = UpdateState {
            stage: "installing".to_string(),
            progress: 75,
            message: "正在安装".to_string(),
            target_version: "1.3.99".to_string(),
            current_version: "1.3.14".to_string(),
            task_id: String::new(),
            updated_at: now_unix().saturating_sub(30),
            ..UpdateState::default()
        };
        fs::write(
            state_path(dir.path()),
            serde_json::to_vec(&interrupted).unwrap(),
        )
        .unwrap();
        assert!(!recover_interrupted_update(dir.path(), "1.3.14"));
        let recovered = public_status_for(dir.path(), "1.3.14");
        assert_eq!(recovered["stage"], json!("failed"));
        assert_eq!(recovered["active"], json!(false));
        assert_eq!(recovered["can_retry"], json!(true));
        assert!(
            recovered["message"]
                .as_str()
                .unwrap()
                .contains("上次更新已中断")
        );

        // Expired awaiting_confirmation is no longer permanently blocked.
        let expired_confirmation = UpdateState {
            stage: "awaiting_confirmation".to_string(),
            target_version: "1.3.99".to_string(),
            current_version: "1.3.14".to_string(),
            needs_confirmation: true,
            fingerprint: "fp-old".to_string(),
            updated_at: now_unix().saturating_sub(CONFIRM_TTL_SECS + 30),
            ..UpdateState::default()
        };
        fs::write(
            state_path(dir.path()),
            serde_json::to_vec(&expired_confirmation).unwrap(),
        )
        .unwrap();
        let expired = public_status_for(dir.path(), "1.3.14");
        assert_eq!(expired["stage"], json!("failed"));
        assert_eq!(expired["active"], json!(false));
        assert_eq!(expired["stale"], json!(false));
        assert_eq!(expired["can_retry"], json!(true));
        assert_eq!(expired["needs_confirmation"], json!(false));
        assert!(start_block_reason_for(dir.path(), "1.3.14").is_none());
        assert!(!recover_interrupted_update(dir.path(), "1.3.14"));
        assert_eq!(
            public_status_for(dir.path(), "1.3.14")["stage"],
            json!("failed")
        );

        // Installing with a persisted task id is resumable after restart.
        let resumable = UpdateState {
            stage: "installing".to_string(),
            target_version: "1.3.99".to_string(),
            current_version: "1.3.14".to_string(),
            task_id: "task-99".to_string(),
            updated_at: now_unix().saturating_sub(30),
            ..UpdateState::default()
        };
        fs::write(
            state_path(dir.path()),
            serde_json::to_vec(&resumable).unwrap(),
        )
        .unwrap();
        assert!(recover_interrupted_update(dir.path(), "1.3.14"));
        assert_eq!(read_state(dir.path()).unwrap().task_id, "task-99");
    }
    #[test]
    fn d84_progress_updater_preserves_persisted_task_id_and_resume_path() {
        let dir = tempfile::tempdir().unwrap();
        let base = UpdateState {
            stage: "installing".to_string(),
            progress: 75,
            message: "正在提交更新任务...".to_string(),
            target_version: "1.3.16".to_string(),
            current_version: "1.3.15".to_string(),
            package_type: "thirdparty".to_string(),
            download_task_id: "dl-1".to_string(),
            installed_volume_id: "vol1".to_string(),
            updated_at: now_unix(),
            ..UpdateState::default()
        };
        let mut progress = make_progress_updater(dir.path().to_path_buf(), base.clone());
        // Simulate the submit hook persisting task_id after the progress
        // closure was created (D84-1 real ordering).
        let mut hooked = base.clone();
        hooked.task_id = "task-abc".to_string();
        write_state(dir.path(), &hooked).unwrap();
        progress("installing", 80);
        let after = read_state(dir.path()).unwrap();
        assert_eq!(
            after.task_id, "task-abc",
            "progress update must not erase persisted task_id"
        );
        assert_eq!(after.stage, "installing");
        assert_eq!(after.progress, 80);
        assert_eq!(after.target_version, "1.3.16");
        assert_eq!(after.package_type, "thirdparty");
        assert_eq!(after.download_task_id, "dl-1");
        progress("restarting", 98);
        let final_state = read_state(dir.path()).unwrap();
        assert_eq!(final_state.task_id, "task-abc");
        assert_eq!(final_state.stage, "restarting");
        assert_eq!(final_state.progress, 98);
        // Crash after progress callbacks: restart must still resume, not fail.
        assert!(recover_interrupted_update(dir.path(), "1.3.15"));
        assert_eq!(read_state(dir.path()).unwrap().task_id, "task-abc");
    }

    #[test]
    fn d84_expired_or_missing_confirmation_clears_state_and_allows_retry() {
        let dir = tempfile::tempdir().unwrap();
        let staged = dir.path().join("staged-1.3.16.fpk");
        fs::write(&staged, b"staged").unwrap();
        let fresh = UpdateState {
            stage: "awaiting_confirmation".to_string(),
            progress: 70,
            message: "等待确认".to_string(),
            target_version: "1.3.16".to_string(),
            current_version: "1.3.15".to_string(),
            needs_confirmation: true,
            fingerprint: "fp-valid".to_string(),
            staged_path: staged.display().to_string(),
            package_sha256: "a".repeat(64),
            updated_at: now_unix(),
            ..UpdateState::default()
        };
        write_state(dir.path(), &fresh).unwrap();
        let valid = public_status_for(dir.path(), "1.3.15");
        assert_eq!(valid["stage"], json!("awaiting_confirmation"));
        assert_eq!(valid["needs_confirmation"], json!(true));
        assert_eq!(valid["fingerprint"], json!("fp-valid"));

        // Expired while process stays up: status read cleans confirmation fields
        // into failed/retryable and removes the old fingerprint.
        let mut expired = fresh.clone();
        expired.updated_at = now_unix().saturating_sub(CONFIRM_TTL_SECS + 10);
        fs::write(
            state_path(dir.path()),
            serde_json::to_vec(&expired).unwrap(),
        )
        .unwrap();
        let cleaned = public_status_for(dir.path(), "1.3.15");
        assert_eq!(cleaned["stage"], json!("failed"));
        assert_eq!(cleaned["needs_confirmation"], json!(false));
        assert_eq!(cleaned["fingerprint"], json!(""));
        assert_eq!(cleaned["can_retry"], json!(true));
        assert!(cleaned.get("blocked_reason").is_none(), "{cleaned}");
        let persisted = read_state(dir.path()).unwrap();
        assert!(persisted.fingerprint.is_empty());
        assert!(persisted.staged_path.is_empty());
        assert!(!persisted.needs_confirmation);
        assert!(can_confirm(dir.path(), "fp-valid").is_err());
        assert_eq!(read_state(dir.path()).unwrap().stage, "failed");
        assert!(start_block_reason_for(dir.path(), "1.3.15").is_none());

        // Fresh confirmation but missing staged package: also recovered.
        let mut missing = fresh.clone();
        missing.staged_path = dir.path().join("gone.fpk").display().to_string();
        fs::write(
            state_path(dir.path()),
            serde_json::to_vec(&missing).unwrap(),
        )
        .unwrap();
        let cleaned = public_status_for(dir.path(), "1.3.15");
        assert_eq!(cleaned["stage"], json!("failed"));
        assert_eq!(cleaned["needs_confirmation"], json!(false));
        assert_eq!(cleaned["fingerprint"], json!(""));
        assert_eq!(cleaned["can_retry"], json!(true));
        assert!(cleaned.get("blocked_reason").is_none(), "{cleaned}");
        assert_eq!(read_state(dir.path()).unwrap().stage, "failed");
    }
}
