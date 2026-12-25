//! Pairing authorization and persistent paired clients.
//!
//! External clients (JavSP) create a short-lived pairing request containing
//! only a high-entropy one-time poll token. A Guangyapan administrator approves
//! the request from the Web settings page (bounding it to one existing writable
//! directory inside the allowed host scope). The first poll after approval
//! receives the one-time `client_id` + `credential`; only an irreversible
//! salted HMAC digest of the credential is persisted (0600 atomic write).
//! There is no handwritten/manual integration token path anymore.

use crate::crypto::{HmacSha256, constant_time_eq, hex_decode, hex_encode, random_bytes};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

pub const PAIR_REQUEST_TTL_SECS: f64 = 300.0;
pub const PAIR_RECORD_RETENTION_SECS: f64 = 3600.0;
pub const PAIR_RATE_WINDOW_SECS: f64 = 60.0;
pub const PAIR_RATE_MAX_PER_WINDOW: usize = 5;
pub const PAIR_MAX_PENDING: usize = 20;

pub fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs_f64())
        .unwrap_or(0.0)
}

fn slash(path: &Path) -> String {
    path.to_string_lossy()
        .trim_start_matches(r"\\?\")
        .replace('\\', "/")
}

fn trim_slash(text: &str) -> String {
    let trimmed = text.trim_end_matches('/');
    if trimmed.is_empty() && text.starts_with('/') {
        "/".to_string()
    } else {
        trimmed.to_string()
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[derive(Debug, Clone)]
pub struct PairFailure {
    pub status: u16,
    pub code: &'static str,
    pub message: String,
}

impl PairFailure {
    fn new(status: u16, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: message.into(),
        }
    }
    fn bad(message: impl Into<String>) -> Self {
        Self::new(400, "bad_request", message)
    }
    fn forbidden(message: impl Into<String>) -> Self {
        Self::new(403, "forbidden", message)
    }
    fn not_found() -> Self {
        Self::new(404, "not_found", "配对请求或客户端不存在")
    }
    fn conflict(message: impl Into<String>) -> Self {
        Self::new(409, "conflict", message)
    }
    fn rate_limited(message: impl Into<String>) -> Self {
        Self::new(429, "rate_limited", message)
    }
    fn expired() -> Self {
        Self::new(410, "expired", "配对请求已过期")
    }
    fn consumed() -> Self {
        Self::new(410, "consumed", "配对请求已使用")
    }
    fn rejected() -> Self {
        Self::new(403, "rejected", "配对请求已被拒绝")
    }
    fn internal() -> Self {
        Self::new(500, "internal", "联动授权存储不可用")
    }
    pub fn body(&self) -> Value {
        let mut body = json!({"error": self.message, "code": self.code});
        if matches!(self.code, "rejected" | "expired" | "consumed") {
            body["status"] = json!(self.code);
        }
        body
    }
}

#[derive(Debug, Clone)]
pub struct AuthClient {
    pub client_id: String,
    #[allow(dead_code)]
    pub client_name: String,
    pub approved_dir: String,
}

#[derive(Debug, Clone, PartialEq)]
enum PairStatus {
    Pending,
    Approved,
    Rejected,
    Consumed,
    Expired,
}

impl PairStatus {
    fn as_str(&self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Approved => "approved",
            Self::Rejected => "rejected",
            Self::Consumed => "consumed",
            Self::Expired => "expired",
        }
    }
}

#[derive(Debug, Clone)]
struct ClientRecord {
    client_id: String,
    client_name: String,
    client_version: String,
    credential_hash: String,
    approved_dir: String,
    source_ip: String,
    created_at: f64,
    last_seen_at: f64,
    revoked_at: Option<f64>,
}

impl ClientRecord {
    fn to_json(&self) -> Value {
        json!({
            "client_id": self.client_id,
            "client_name": self.client_name,
            "client_version": self.client_version,
            "credential_hash": self.credential_hash,
            "approved_dir": self.approved_dir,
            "source_ip": self.source_ip,
            "created_at": self.created_at,
            "last_seen_at": self.last_seen_at,
            "revoked_at": self.revoked_at,
        })
    }

    fn public_view(&self) -> Value {
        json!({
            "client_id": self.client_id,
            "client_name": self.client_name,
            "client_version": self.client_version,
            "source_ip": self.source_ip,
            "approved_dir": self.approved_dir,
            "connected_at": self.created_at,
            "last_seen_at": self.last_seen_at,
        })
    }

    fn from_json(value: &Value) -> io::Result<Self> {
        let text = |key: &str| -> io::Result<String> {
            value
                .get(key)
                .and_then(Value::as_str)
                .map(str::to_string)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "invalid client record"))
        };
        let number = |key: &str| -> io::Result<f64> {
            value
                .get(key)
                .and_then(Value::as_f64)
                .filter(|n| n.is_finite())
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "invalid client record"))
        };
        let credential_hash = text("credential_hash")?;
        if !credential_hash.starts_with("sha256$") {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid credential hash",
            ));
        }
        let approved_dir = text("approved_dir")?;
        if !approved_dir.starts_with('/') && !Path::new(&approved_dir).is_absolute() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid approved dir",
            ));
        }
        let revoked_at = match value.get("revoked_at") {
            None | Some(Value::Null) => None,
            Some(v) => Some(v.as_f64().filter(|n| n.is_finite()).ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData, "invalid revoked timestamp")
            })?),
        };
        Ok(Self {
            client_id: text("client_id")?,
            client_name: text("client_name")?,
            client_version: value
                .get("client_version")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            credential_hash,
            approved_dir,
            source_ip: value
                .get("source_ip")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            created_at: number("created_at")?,
            last_seen_at: number("last_seen_at")?,
            revoked_at,
        })
    }
}

#[derive(Debug, Clone)]
struct PendingRequest {
    request_id: String,
    poll_token_hash: String,
    client_name: String,
    client_version: String,
    proposed_dir: String,
    source_ip: String,
    created_at: f64,
    expires_at: f64,
    status: PairStatus,
    approved_dir: Option<String>,
}

struct Inner {
    clients: Vec<ClientRecord>,
    pending: Vec<PendingRequest>,
    rates: HashMap<String, Vec<f64>>,
}

pub struct PairManager {
    inner: Mutex<Inner>,
    path: PathBuf,
}

fn hash_secret(secret: &str) -> String {
    let salt = random_bytes::<16>();
    let mac = HmacSha256::new(&salt);
    let digest = mac.mac(secret.as_bytes());
    format!("sha256${}${}", hex_encode(&salt), hex_encode(&digest))
}

fn verify_secret(secret: &str, stored: &str) -> bool {
    let mut parts = stored.split('$');
    let (Some("sha256"), Some(salt_hex), Some(digest_hex), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    let Some(salt) = hex_decode(salt_hex) else {
        return false;
    };
    let Some(expected) = hex_decode(digest_hex) else {
        return false;
    };
    let actual = HmacSha256::new(&salt).mac(secret.as_bytes());
    constant_time_eq(&actual, &expected)
}

fn clean_label(raw: &str, fallback: &str, max_chars: usize) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(max_chars)
        .collect();
    if cleaned.is_empty() {
        fallback.to_string()
    } else {
        cleaned
    }
}

fn read_snapshot(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_file() => fs::read(path).map(Some),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "not a regular clients file",
        )),
    }
}

fn atomic_save(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    if !parent.exists() {
        fs::create_dir_all(parent)?;
    }
    let nonce = getrandom::u64().map_err(|_| io::Error::other("temporary name unavailable"))?;
    let temp = path.with_file_name(format!(".integration_clients.{nonce:016x}.tmp"));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&temp)?;
    let result = (|| {
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

fn has_symlink_component(path: &Path) -> bool {
    let mut current = PathBuf::new();
    for component in path.components() {
        current.push(component);
        if let Ok(meta) = fs::symlink_metadata(&current)
            && meta.file_type().is_symlink()
        {
            return true;
        }
    }
    false
}

fn probe_writable(dir: &Path) -> bool {
    let Ok(nonce) = getrandom::u64() else {
        return false;
    };
    let probe = dir.join(format!(".guangyapan-link-write-{nonce:016x}.tmp"));
    match OpenOptions::new().write(true).create_new(true).open(&probe) {
        Ok(_) => {
            let _ = fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

fn validate_link_dir(raw: &str, allowed_roots: &[PathBuf]) -> Result<String, PairFailure> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(PairFailure::bad("联动目录不能为空"));
    }
    if trimmed.contains('\0') {
        return Err(PairFailure::bad("联动目录非法"));
    }
    let normalized = trimmed.replace('\\', "/");
    let path = Path::new(&normalized);
    if !path.is_absolute() {
        return Err(PairFailure::bad("联动目录必须是绝对路径"));
    }
    if normalized.split('/').any(|s| s == "..") {
        return Err(PairFailure::forbidden("联动目录不允许包含 .."));
    }
    if normalized.starts_with("//") {
        return Err(PairFailure::forbidden("联动目录不能使用网络路径"));
    }
    if path
        .components()
        .any(|c| c.as_os_str().eq_ignore_ascii_case(".guangyapan-incomplete"))
    {
        return Err(PairFailure::forbidden("联动目录不能位于半成品隔离目录内"));
    }
    if has_symlink_component(path) {
        return Err(PairFailure::forbidden("联动目录不能包含符号链接"));
    }
    let meta = fs::symlink_metadata(path)
        .map_err(|_| PairFailure::forbidden("联动目录不存在或不可访问"))?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err(PairFailure::forbidden("联动目录必须是已存在的普通目录"));
    }
    let real =
        fs::canonicalize(path).map_err(|_| PairFailure::forbidden("联动目录不存在或不可访问"))?;
    if !probe_writable(&real) {
        return Err(PairFailure::forbidden("联动目录不可写"));
    }
    let roots: Vec<PathBuf> = allowed_roots
        .iter()
        .filter_map(|root| fs::canonicalize(root).ok())
        .collect();
    if roots.is_empty() || !roots.iter().any(|root| real.starts_with(root)) {
        return Err(PairFailure::forbidden("联动目录不在允许的范围内"));
    }
    Ok(slash(&real))
}

impl PairManager {
    pub fn open(config_path: &Path, integration: &Value) -> io::Result<Self> {
        let path = match integration.get("clients_file").and_then(Value::as_str) {
            Some(value) if !value.trim().is_empty() => PathBuf::from(value.trim()),
            _ => config_path.with_file_name("integration_clients.json"),
        };
        let snapshot = read_snapshot(&path)?;
        let mut clients: Vec<ClientRecord> = Vec::new();
        if let Some(bytes) = snapshot {
            let data: Value = serde_json::from_slice(&bytes)
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid clients file"))?;
            if data.get("version").and_then(Value::as_u64) != Some(1) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "unsupported clients version",
                ));
            }
            let list = data
                .get("clients")
                .and_then(Value::as_array)
                .ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidData, "invalid clients list")
                })?;
            let mut ids = std::collections::HashSet::new();
            for item in list {
                let record = ClientRecord::from_json(item)?;
                if !ids.insert(record.client_id.clone()) {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "duplicate client id",
                    ));
                }
                clients.push(record);
            }
        }
        #[cfg(unix)]
        if path.exists() {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
        }
        let _ = config_path;
        Ok(Self {
            inner: Mutex::new(Inner {
                clients,
                pending: Vec::new(),
                rates: HashMap::new(),
            }),
            path,
        })
    }

    #[cfg(test)]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// D74: drop in-memory pending pairing requests when the integration
    /// switch is turned off. Persisted clients/jobs stay untouched.
    pub fn clear_pending(&self) {
        let mut inner = lock(&self.inner);
        inner.pending.clear();
        inner.rates.clear();
    }

    fn persist(&self, inner: &Inner) -> Result<(), PairFailure> {
        let data = json!({
            "version": 1,
            "updated_at": now_secs(),
            "clients": inner.clients.iter().map(ClientRecord::to_json).collect::<Vec<_>>(),
        });
        let bytes = serde_json::to_vec_pretty(&data).map_err(|_| PairFailure::internal())?;
        atomic_save(&self.path, &bytes).map_err(|_| PairFailure::internal())
    }

    fn purge_locked(inner: &mut Inner, now: f64) {
        inner.pending.retain(|request| {
            let retention_end = request.expires_at + PAIR_RECORD_RETENTION_SECS;
            now < retention_end
        });
        inner.rates.retain(|_, timestamps| {
            timestamps.retain(|stamp| now - *stamp < PAIR_RATE_WINDOW_SECS);
            !timestamps.is_empty()
        });
    }

    fn request_view(request: &PendingRequest, now: f64) -> Value {
        let remaining = (request.expires_at - now).max(0.0);
        let status = if matches!(request.status, PairStatus::Pending | PairStatus::Approved)
            && now >= request.expires_at
        {
            PairStatus::Expired
        } else {
            request.status.clone()
        };
        json!({
            "request_id": request.request_id,
            "status": status.as_str(),
            "client_name": request.client_name,
            "client_version": request.client_version,
            "source_ip": request.source_ip,
            "proposed_dir": request.proposed_dir,
            "created_at": request.created_at,
            "expires_at": request.expires_at,
            "remaining_seconds": remaining,
            "approved_dir": request.approved_dir,
        })
    }

    pub fn create_request(
        &self,
        client_name: &str,
        client_version: &str,
        proposed_dir: &str,
        source_ip: &str,
    ) -> Result<Value, PairFailure> {
        self.create_request_at(
            client_name,
            client_version,
            proposed_dir,
            source_ip,
            now_secs(),
        )
    }

    pub(crate) fn create_request_at(
        &self,
        client_name: &str,
        client_version: &str,
        proposed_dir: &str,
        source_ip: &str,
        now: f64,
    ) -> Result<Value, PairFailure> {
        if proposed_dir.contains('\0') || proposed_dir.chars().count() > 4096 {
            return Err(PairFailure::bad("proposed_dir 非法"));
        }
        let mut inner = lock(&self.inner);
        Self::purge_locked(&mut inner, now);
        let source = clean_label(source_ip, "unknown", 128);
        let recent = inner.rates.entry(source.clone()).or_default();
        recent.retain(|stamp| now - *stamp < PAIR_RATE_WINDOW_SECS && *stamp <= now);
        if recent.len() >= PAIR_RATE_MAX_PER_WINDOW {
            return Err(PairFailure::rate_limited("配对请求过于频繁，请稍后再试"));
        }
        let active_pending = inner
            .pending
            .iter()
            .filter(|request| request.status == PairStatus::Pending && now < request.expires_at)
            .count();
        if active_pending >= PAIR_MAX_PENDING {
            return Err(PairFailure::rate_limited(
                "待确认的配对请求过多，请稍后再试",
            ));
        }
        let request_id = format!("pair-{}", hex_encode(&random_bytes::<16>()));
        let poll_token = hex_encode(&random_bytes::<32>());
        let expires_at = now + PAIR_REQUEST_TTL_SECS;
        inner.pending.push(PendingRequest {
            request_id: request_id.clone(),
            poll_token_hash: hash_secret(&poll_token),
            client_name: clean_label(client_name, "JavSP", 100),
            client_version: clean_label(client_version, "", 100),
            proposed_dir: proposed_dir.trim().chars().take(4096).collect(),
            source_ip: source,
            created_at: now,
            expires_at,
            status: PairStatus::Pending,
            approved_dir: None,
        });
        inner
            .rates
            .entry(clean_label(source_ip, "unknown", 128))
            .or_default()
            .push(now);
        Ok(json!({
            "request_id": request_id,
            "poll_token": poll_token,
            "expires_at": expires_at,
        }))
    }

    pub fn poll(&self, request_id: &str, poll_token: &str) -> Result<Value, PairFailure> {
        self.poll_at(request_id, poll_token, now_secs())
    }

    pub(crate) fn poll_at(
        &self,
        request_id: &str,
        poll_token: &str,
        now: f64,
    ) -> Result<Value, PairFailure> {
        let mut inner = lock(&self.inner);
        Self::purge_locked(&mut inner, now);
        let Some(index) = inner
            .pending
            .iter()
            .position(|request| request.request_id == request_id)
        else {
            return Err(PairFailure::not_found());
        };
        let token_hash = inner.pending[index].poll_token_hash.clone();
        if !verify_secret(poll_token.trim(), &token_hash) {
            return Err(PairFailure::new(403, "forbidden", "配对令牌无效"));
        }
        let status = inner.pending[index].status.clone();
        if now >= inner.pending[index].expires_at
            && matches!(status, PairStatus::Pending | PairStatus::Approved)
        {
            inner.pending[index].status = PairStatus::Expired;
            return Err(PairFailure::expired());
        }
        match status {
            PairStatus::Pending => {
                let view = Self::request_view(&inner.pending[index], now);
                Ok(json!({
                    "status": "pending",
                    "request_id": view["request_id"],
                    "client_name": view["client_name"],
                    "expires_at": view["expires_at"],
                    "remaining_seconds": view["remaining_seconds"],
                }))
            }
            PairStatus::Rejected => Err(PairFailure::rejected()),
            PairStatus::Expired => Err(PairFailure::expired()),
            PairStatus::Consumed => Err(PairFailure::consumed()),
            PairStatus::Approved => {
                let approved_dir = inner.pending[index]
                    .approved_dir
                    .clone()
                    .ok_or_else(PairFailure::internal)?;
                let request = inner.pending[index].clone();
                let client_id = format!("client-{}", hex_encode(&random_bytes::<12>()));
                let credential = hex_encode(&random_bytes::<32>());
                let record = ClientRecord {
                    client_id: client_id.clone(),
                    client_name: request.client_name.clone(),
                    client_version: request.client_version.clone(),
                    credential_hash: hash_secret(&credential),
                    approved_dir: approved_dir.clone(),
                    source_ip: request.source_ip.clone(),
                    created_at: now,
                    last_seen_at: now,
                    revoked_at: None,
                };
                inner.clients.push(record);
                let client_index = inner.clients.len() - 1;
                inner.pending[index].status = PairStatus::Consumed;
                inner.pending[index].approved_dir = Some(approved_dir.clone());
                if let Err(failure) = self.persist(&inner) {
                    inner.clients.remove(client_index);
                    inner.pending[index].status = PairStatus::Approved;
                    return Err(failure);
                }
                Ok(json!({
                    "status": "approved",
                    "request_id": request_id,
                    "client_id": client_id,
                    "credential": credential,
                    "approved_dir": approved_dir,
                    "target_dir": approved_dir,
                }))
            }
        }
    }

    pub fn list_pending(&self) -> Result<Value, PairFailure> {
        self.list_pending_at(now_secs())
    }

    pub(crate) fn list_pending_at(&self, now: f64) -> Result<Value, PairFailure> {
        let mut inner = lock(&self.inner);
        Self::purge_locked(&mut inner, now);
        let mut requests: Vec<Value> = inner
            .pending
            .iter()
            .filter(|request| request.status == PairStatus::Pending && now < request.expires_at)
            .map(|request| Self::request_view(request, now))
            .collect();
        requests.sort_by(|a, b| {
            b["created_at"]
                .as_f64()
                .unwrap_or_default()
                .total_cmp(&a["created_at"].as_f64().unwrap_or_default())
        });
        Ok(json!({"requests": requests}))
    }

    pub fn approve(
        &self,
        request_id: &str,
        requested_dir: Option<&str>,
        allowed_roots: &[PathBuf],
    ) -> Result<Value, PairFailure> {
        self.approve_at(request_id, requested_dir, allowed_roots, now_secs())
    }

    pub(crate) fn approve_at(
        &self,
        request_id: &str,
        requested_dir: Option<&str>,
        allowed_roots: &[PathBuf],
        now: f64,
    ) -> Result<Value, PairFailure> {
        let mut inner = lock(&self.inner);
        Self::purge_locked(&mut inner, now);
        let Some(index) = inner
            .pending
            .iter()
            .position(|request| request.request_id == request_id)
        else {
            return Err(PairFailure::not_found());
        };
        let status = inner.pending[index].status.clone();
        if matches!(status, PairStatus::Pending | PairStatus::Approved)
            && now >= inner.pending[index].expires_at
        {
            inner.pending[index].status = PairStatus::Expired;
            return Err(PairFailure::expired());
        }
        match status {
            PairStatus::Rejected => return Err(PairFailure::conflict("配对请求已被拒绝")),
            PairStatus::Consumed => return Err(PairFailure::conflict("配对请求已使用")),
            PairStatus::Expired => return Err(PairFailure::expired()),
            PairStatus::Approved | PairStatus::Pending => (),
        }
        let desired = requested_dir
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| inner.pending[index].proposed_dir.trim().to_string());
        let validated = validate_link_dir(&desired, allowed_roots)?;
        if status == PairStatus::Approved {
            let existing = inner.pending[index].approved_dir.as_deref().unwrap_or("");
            if existing == validated {
                return Ok(json!({
                    "status": "approved",
                    "request_id": request_id,
                    "approved_dir": validated,
                    "expires_at": inner.pending[index].expires_at,
                }));
            }
            return Err(PairFailure::conflict("联动目录已确认，不能更改"));
        }
        inner.pending[index].status = PairStatus::Approved;
        inner.pending[index].approved_dir = Some(validated.clone());
        Ok(json!({
            "status": "approved",
            "request_id": request_id,
            "approved_dir": validated,
            "expires_at": inner.pending[index].expires_at,
        }))
    }

    pub fn reject(&self, request_id: &str) -> Result<Value, PairFailure> {
        self.reject_at(request_id, now_secs())
    }

    pub(crate) fn reject_at(&self, request_id: &str, now: f64) -> Result<Value, PairFailure> {
        let mut inner = lock(&self.inner);
        Self::purge_locked(&mut inner, now);
        let Some(index) = inner
            .pending
            .iter()
            .position(|request| request.request_id == request_id)
        else {
            return Err(PairFailure::not_found());
        };
        let status = inner.pending[index].status.clone();
        if matches!(status, PairStatus::Pending | PairStatus::Approved)
            && now >= inner.pending[index].expires_at
        {
            inner.pending[index].status = PairStatus::Expired;
            return Err(PairFailure::expired());
        }
        match status {
            PairStatus::Pending => {
                inner.pending[index].status = PairStatus::Rejected;
                Ok(json!({"status": "rejected", "request_id": request_id}))
            }
            PairStatus::Rejected => Ok(json!({"status": "rejected", "request_id": request_id})),
            PairStatus::Approved | PairStatus::Consumed => {
                Err(PairFailure::conflict("配对请求已确认，不能拒绝"))
            }
            PairStatus::Expired => Err(PairFailure::expired()),
        }
    }

    pub fn list_clients(&self) -> Result<Value, PairFailure> {
        self.list_clients_at(now_secs())
    }

    pub(crate) fn list_clients_at(&self, _now: f64) -> Result<Value, PairFailure> {
        let inner = lock(&self.inner);
        let clients: Vec<Value> = inner
            .clients
            .iter()
            .filter(|client| client.revoked_at.is_none())
            .map(ClientRecord::public_view)
            .collect();
        Ok(json!({"clients": clients}))
    }

    pub fn revoke(&self, client_id: &str) -> Result<Value, PairFailure> {
        self.revoke_at(client_id, now_secs())
    }

    pub(crate) fn revoke_at(&self, client_id: &str, now: f64) -> Result<Value, PairFailure> {
        let mut inner = lock(&self.inner);
        let Some(index) = inner
            .clients
            .iter()
            .position(|client| client.client_id == client_id)
        else {
            return Err(PairFailure::not_found());
        };
        if inner.clients[index].revoked_at.is_none() {
            inner.clients[index].revoked_at = Some(now);
            if let Err(failure) = self.persist(&inner) {
                inner.clients[index].revoked_at = None;
                return Err(failure);
            }
        }
        Ok(json!({"success": true, "client_id": client_id, "revoked": true}))
    }

    pub fn authenticate(&self, token: &str) -> Result<Option<AuthClient>, PairFailure> {
        self.authenticate_at(token, now_secs())
    }

    pub(crate) fn authenticate_at(
        &self,
        token: &str,
        now: f64,
    ) -> Result<Option<AuthClient>, PairFailure> {
        let token = token.trim();
        if token.is_empty() {
            return Ok(None);
        }
        let mut inner = lock(&self.inner);
        let mut matched: Option<usize> = None;
        for (index, client) in inner.clients.iter().enumerate() {
            if client.revoked_at.is_none() && verify_secret(token, &client.credential_hash) {
                matched = Some(index);
            }
        }
        let Some(index) = matched else {
            return Ok(None);
        };
        if now > inner.clients[index].last_seen_at {
            inner.clients[index].last_seen_at = now;
            self.persist(&inner)?;
        }
        let client = &inner.clients[index];
        Ok(Some(AuthClient {
            client_id: client.client_id.clone(),
            client_name: client.client_name.clone(),
            approved_dir: client.approved_dir.clone(),
        }))
    }

    pub fn all_client_dirs(&self) -> Vec<PathBuf> {
        let inner = lock(&self.inner);
        inner
            .clients
            .iter()
            .filter(|client| client.revoked_at.is_none())
            .map(|client| PathBuf::from(&client.approved_dir))
            .collect()
    }

    pub fn revoked_client_ids(&self) -> std::collections::HashSet<String> {
        let inner = lock(&self.inner);
        inner
            .clients
            .iter()
            .filter(|client| client.revoked_at.is_some())
            .map(|client| client.client_id.clone())
            .collect()
    }

    pub fn active_client_count(&self) -> usize {
        let inner = lock(&self.inner);
        inner
            .clients
            .iter()
            .filter(|client| client.revoked_at.is_none())
            .count()
    }
}

pub(crate) fn normalize_approved(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return None;
    }
    let normalized = trimmed.replace('\\', "/");
    let path = Path::new(&normalized);
    if !path.is_absolute() || normalized.split('/').any(|s| s == "..") {
        return None;
    }
    if has_symlink_component(path) {
        return None;
    }
    let real = fs::canonicalize(path).ok()?;
    if !real.is_dir() {
        return None;
    }
    Some(trim_slash(&slash(&real)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    struct Fixture {
        dir: PathBuf,
        root: PathBuf,
        link: PathBuf,
        config: PathBuf,
        integration: Value,
    }

    impl Fixture {
        fn new() -> Self {
            let dir = std::env::temp_dir().join(format!(
                "gy-pair-{}-{:016x}",
                std::process::id(),
                getrandom::u64().unwrap()
            ));
            let root = dir.join("media");
            let link = root.join("11");
            fs::create_dir_all(&link).unwrap();
            let config = dir.join("config.json");
            Self {
                dir,
                root,
                link,
                config,
                integration: json!({"enabled": true}),
            }
        }
        fn manager(&self) -> PairManager {
            PairManager::open(&self.config, &self.integration).unwrap()
        }
        fn allowed(&self) -> Vec<PathBuf> {
            vec![self.root.clone()]
        }
        fn link_text(&self) -> String {
            slash(&self.link)
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    fn create(mgr: &PairManager, fx: &Fixture, ip: &str, now: f64) -> Value {
        mgr.create_request_at("JavSP", "1.2.3", &fx.link_text(), ip, now)
            .unwrap()
    }

    fn pair_client(mgr: &PairManager, fx: &Fixture, ip: &str, now: f64) -> (String, String) {
        let created = create(mgr, fx, ip, now);
        let request_id = created["request_id"].as_str().unwrap().to_string();
        let poll_token = created["poll_token"].as_str().unwrap().to_string();
        mgr.approve_at(&request_id, None, &fx.allowed(), now + 1.0)
            .unwrap();
        let approved = mgr.poll_at(&request_id, &poll_token, now + 2.0).unwrap();
        (
            approved["client_id"].as_str().unwrap().to_string(),
            approved["credential"].as_str().unwrap().to_string(),
        )
    }

    #[test]
    fn pairing_flow_is_once_only_and_wrong_token_rejected() {
        let fx = Fixture::new();
        let mgr = fx.manager();
        let created = create(&mgr, &fx, "192.0.2.10", 1000.0);
        let request_id = created["request_id"].as_str().unwrap().to_string();
        let poll_token = created["poll_token"].as_str().unwrap().to_string();
        assert!(request_id.starts_with("pair-"));
        assert_eq!(poll_token.len(), 64);
        assert_eq!(created["expires_at"], json!(1300.0));

        // Self-approval is impossible: a poll never approves anything.
        let pending = mgr.poll_at(&request_id, &poll_token, 1001.0).unwrap();
        assert_eq!(pending["status"], "pending");
        assert!(pending.get("credential").is_none());

        // Wrong or missing X-Pair-Token is rejected.
        let wrong = mgr.poll_at(&request_id, "wrong", 1002.0).unwrap_err();
        assert_eq!(wrong.status, 403);
        assert!(mgr.poll_at(&request_id, "", 1002.0).is_err());

        let admin = mgr
            .approve_at(&request_id, None, &fx.allowed(), 1010.0)
            .unwrap();
        assert_eq!(admin["status"], "approved");
        assert_eq!(admin["approved_dir"], json!(fx.link_text()));
        assert!(admin.get("credential").is_none());

        let approved = mgr.poll_at(&request_id, &poll_token, 1011.0).unwrap();
        assert_eq!(approved["status"], "approved");
        assert_eq!(approved["approved_dir"], json!(fx.link_text()));
        assert_eq!(approved["target_dir"], json!(fx.link_text()));
        let client_id = approved["client_id"].as_str().unwrap().to_string();
        let credential = approved["credential"].as_str().unwrap().to_string();
        assert_eq!(credential.len(), 64);
        assert!(approved.get("poll_token").is_none());

        // One-time: second poll cannot reveal the credential again.
        let consumed = mgr.poll_at(&request_id, &poll_token, 1012.0).unwrap_err();
        assert_eq!(consumed.status, 410);
        assert_eq!(consumed.code, "consumed");

        // Credential authenticates exactly the persisted client.
        let auth = mgr.authenticate_at(&credential, 1020.0).unwrap().unwrap();
        assert_eq!(auth.client_id, client_id);
        assert_eq!(auth.approved_dir, fx.link_text());
        assert!(
            mgr.authenticate_at("wrong-credential", 1020.0)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn request_expiry_and_retention_cleanup() {
        let fx = Fixture::new();
        let mgr = fx.manager();
        let created = create(&mgr, &fx, "192.0.2.11", 2000.0);
        let request_id = created["request_id"].as_str().unwrap().to_string();
        let poll_token = created["poll_token"].as_str().unwrap().to_string();

        let expired = mgr
            .poll_at(&request_id, &poll_token, 2000.0 + 301.0)
            .unwrap_err();
        assert_eq!(expired.status, 410);
        assert_eq!(expired.code, "expired");
        let list = mgr.list_pending_at(2001.0).unwrap();
        assert_eq!(list["requests"].as_array().unwrap().len(), 0);

        let stale = create(&mgr, &fx, "192.0.2.12", 2001.0);
        let stale_id = stale["request_id"].as_str().unwrap().to_string();
        assert_eq!(
            mgr.list_pending_at(2002.0).unwrap()["requests"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        // Past TTL + retention the record is purged entirely.
        assert_eq!(
            mgr.list_pending_at(2001.0 + PAIR_REQUEST_TTL_SECS + PAIR_RECORD_RETENTION_SECS + 1.0)
                .unwrap()["requests"]
                .as_array()
                .unwrap()
                .len(),
            0
        );
        let gone = mgr
            .poll_at(
                &stale_id,
                stale["poll_token"].as_str().unwrap(),
                2002.0 + 5000.0,
            )
            .unwrap_err();
        assert_eq!(gone.status, 404);
    }

    #[test]
    fn create_is_rate_limited_per_source_and_pending_cap() {
        let fx = Fixture::new();
        let mgr = fx.manager();
        for i in 0..PAIR_RATE_MAX_PER_WINDOW {
            mgr.create_request_at(
                "JavSP",
                "1",
                &fx.link_text(),
                "192.0.2.20",
                3000.0 + i as f64,
            )
            .unwrap();
        }
        let limited = mgr
            .create_request_at("JavSP", "1", &fx.link_text(), "192.0.2.20", 3010.0)
            .unwrap_err();
        assert_eq!(limited.status, 429);
        assert_eq!(limited.code, "rate_limited");
        // Another source still works, and the window frees later.
        mgr.create_request_at("JavSP", "1", &fx.link_text(), "192.0.2.21", 3010.0)
            .unwrap();
        let ok = mgr
            .create_request_at("JavSP", "1", &fx.link_text(), "192.0.2.20", 3061.0)
            .unwrap();
        assert!(ok["request_id"].is_string());
    }

    #[test]
    fn approve_reject_idempotency_and_permissions() {
        let fx = Fixture::new();
        let mgr = fx.manager();
        let one = create(&mgr, &fx, "192.0.2.30", 4000.0);
        let one_id = one["request_id"].as_str().unwrap().to_string();
        let one_token = one["poll_token"].as_str().unwrap().to_string();

        // Admin approval is idempotent for the same directory.
        let first = mgr
            .approve_at(&one_id, None, &fx.allowed(), 4010.0)
            .unwrap();
        let second = mgr
            .approve_at(&one_id, None, &fx.allowed(), 4011.0)
            .unwrap();
        assert_eq!(first["approved_dir"], second["approved_dir"]);
        // Changing the directory after approval is a conflict.
        let other = fx.root.join("other");
        fs::create_dir_all(&other).unwrap();
        let conflict = mgr
            .approve_at(&one_id, other.to_str(), &fx.allowed(), 4012.0)
            .unwrap_err();
        assert_eq!(conflict.status, 409);

        let two = create(&mgr, &fx, "192.0.2.31", 4020.0);
        let two_id = two["request_id"].as_str().unwrap().to_string();
        let two_token = two["poll_token"].as_str().unwrap().to_string();
        let rejected = mgr.reject_at(&two_id, 4021.0).unwrap();
        assert_eq!(rejected["status"], "rejected");
        assert!(mgr.reject_at(&two_id, 4022.0).is_ok());
        let poll_rejected = mgr.poll_at(&two_id, &two_token, 4023.0).unwrap_err();
        assert_eq!(poll_rejected.status, 403);
        assert_eq!(poll_rejected.code, "rejected");
        assert_eq!(
            mgr.approve_at(&two_id, None, &fx.allowed(), 4024.0)
                .unwrap_err()
                .status,
            409
        );

        // The approved request still yields exactly one client.
        let approved = mgr.poll_at(&one_id, &one_token, 4030.0).unwrap();
        let client_id = approved["client_id"].as_str().unwrap().to_string();
        let credential = approved["credential"].as_str().unwrap().to_string();
        assert_eq!(
            mgr.list_clients_at(4031.0).unwrap()["clients"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert!(mgr.revoke_at(&client_id, 4032.0).is_ok());
        assert!(mgr.authenticate_at(&credential, 4033.0).unwrap().is_none());
        // Revoked clients are no longer listed as connected.
        assert_eq!(
            mgr.list_clients_at(4034.0).unwrap()["clients"]
                .as_array()
                .unwrap()
                .len(),
            0
        );
    }

    #[test]
    fn concurrent_approval_is_idempotent_and_issues_one_client() {
        let fx = Fixture::new();
        let mgr = Arc::new(fx.manager());
        let created = create(&mgr, &fx, "192.0.2.40", 5000.0);
        let request_id = created["request_id"].as_str().unwrap().to_string();
        let poll_token = created["poll_token"].as_str().unwrap().to_string();
        let barrier = Arc::new(std::sync::Barrier::new(2));
        let results: Vec<_> = std::thread::scope(|scope| {
            let mut handles = Vec::new();
            for _ in 0..2 {
                let mgr = mgr.clone();
                let barrier = barrier.clone();
                let request_id = request_id.clone();
                let allowed = fx.allowed();
                handles.push(scope.spawn(move || {
                    barrier.wait();
                    mgr.approve_at(&request_id, None, &allowed, 5010.0)
                }));
            }
            handles.into_iter().map(|h| h.join().unwrap()).collect()
        });
        assert!(results.iter().all(|result| result.is_ok()));
        let approved = mgr.poll_at(&request_id, &poll_token, 5011.0).unwrap();
        assert!(approved["credential"].is_string());
        assert_eq!(
            mgr.list_clients_at(5012.0).unwrap()["clients"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn directory_validation_rejects_traversal_outside_scope_missing_and_symlink() {
        let fx = Fixture::new();
        let mgr = fx.manager();
        let request = create(&mgr, &fx, "192.0.2.50", 6000.0);
        let id = request["request_id"].as_str().unwrap().to_string();

        let traversal = format!("{}/../outside", fx.link_text());
        assert_eq!(
            mgr.approve_at(&id, Some(&traversal), &fx.allowed(), 6001.0)
                .unwrap_err()
                .status,
            403
        );
        assert_eq!(
            mgr.approve_at(&id, Some("relative/path"), &fx.allowed(), 6001.0)
                .unwrap_err()
                .status,
            400
        );
        let outside = fx.dir.join("outside");
        fs::create_dir_all(&outside).unwrap();
        assert_eq!(
            mgr.approve_at(&id, outside.to_str(), &fx.allowed(), 6001.0)
                .unwrap_err()
                .status,
            403
        );
        assert_eq!(
            mgr.approve_at(&id, fx.root.join("missing").to_str(), &fx.allowed(), 6001.0)
                .unwrap_err()
                .status,
            403
        );
        assert_eq!(
            mgr.approve_at(
                &id,
                fx.root
                    .join("media")
                    .join(".guangyapan-incomplete")
                    .to_str(),
                &fx.allowed(),
                6001.0
            )
            .unwrap_err()
            .status,
            403
        );
        // A file is not a directory.
        let file = fx.root.join("not-a-dir");
        fs::write(&file, b"x").unwrap();
        assert_eq!(
            mgr.approve_at(&id, file.to_str(), &fx.allowed(), 6001.0)
                .unwrap_err()
                .status,
            403
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            let symlink_dir = fx.root.join("escape");
            symlink(&outside, &symlink_dir).unwrap();
            assert_eq!(
                mgr.approve_at(&id, symlink_dir.to_str(), &fx.allowed(), 6001.0)
                    .unwrap_err()
                    .status,
                403
            );
        }
        // A valid request was not consumed by any rejected approval.
        assert!(mgr.approve_at(&id, None, &fx.allowed(), 6002.0).is_ok());
    }

    #[test]
    fn restart_preserves_clients_and_store_has_no_plaintext_credentials() {
        let fx = Fixture::new();
        let mgr = fx.manager();
        let created = create(&mgr, &fx, "192.0.2.60", 7000.0);
        let request_id = created["request_id"].as_str().unwrap().to_string();
        let poll_token = created["poll_token"].as_str().unwrap().to_string();
        mgr.approve_at(&request_id, None, &fx.allowed(), 7010.0)
            .unwrap();
        let approved = mgr.poll_at(&request_id, &poll_token, 7011.0).unwrap();
        let credential = approved["credential"].as_str().unwrap().to_string();
        drop(mgr);

        let file = fs::read_to_string(fx.manager().path()).unwrap();
        assert!(!file.contains(&credential), "plaintext credential leaked");
        assert!(!file.contains(&poll_token), "poll token persisted");
        assert!(file.contains("credential_hash"));
        assert!(file.contains("sha256$"));
        assert!(!file.contains("\"credential\""));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(fx.manager().path())
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
        }

        // Reopened manager still authenticates the paired client.
        let reopened = fx.manager();
        let auth = reopened
            .authenticate_at(&credential, 7020.0)
            .unwrap()
            .unwrap();
        assert_eq!(auth.client_id, approved["client_id"].as_str().unwrap());
        let list = reopened.list_clients_at(7021.0).unwrap();
        let rendered = list.to_string();
        assert!(!rendered.contains(&credential));
        assert!(!rendered.contains("credential_hash"));
        assert!(rendered.contains(&fx.link_text()));
    }
    #[test]
    fn revoke_only_targets_one_client_and_persists_across_restart() {
        let fx = Fixture::new();
        let mgr = fx.manager();
        let (id_a, cred_a) = pair_client(&mgr, &fx, "192.0.2.70", 8000.0);
        let (id_b, cred_b) = pair_client(&mgr, &fx, "192.0.2.71", 8100.0);
        assert_ne!(id_a, id_b);
        assert!(mgr.authenticate_at(&cred_a, 8200.0).unwrap().is_some());
        assert!(mgr.authenticate_at(&cred_b, 8200.0).unwrap().is_some());

        mgr.revoke_at(&id_a, 8300.0).unwrap();
        assert!(mgr.authenticate_at(&cred_a, 8301.0).unwrap().is_none());
        assert_eq!(
            mgr.authenticate_at(&cred_b, 8301.0)
                .unwrap()
                .unwrap()
                .client_id,
            id_b
        );
        let listed = mgr.list_clients_at(8302.0).unwrap();
        let clients = listed["clients"].as_array().unwrap();
        assert_eq!(clients.len(), 1);
        assert_eq!(clients[0]["client_id"], json!(id_b));
        assert_eq!(mgr.revoked_client_ids().len(), 1);
        assert!(mgr.revoked_client_ids().contains(&id_a));
        // Revoked client dirs are excluded while B's shared dir stays allowed.
        assert_eq!(mgr.all_client_dirs().len(), 1);

        // Reopen: A stays revoked, B stays connected.
        drop(mgr);
        let reopened = fx.manager();
        assert!(reopened.authenticate_at(&cred_a, 8400.0).unwrap().is_none());
        assert_eq!(
            reopened
                .authenticate_at(&cred_b, 8400.0)
                .unwrap()
                .unwrap()
                .client_id,
            id_b
        );
        let file = fs::read_to_string(reopened.path()).unwrap();
        assert!(!file.contains(&cred_a));
        assert!(!file.contains(&cred_b));
        assert!(file.contains("revoked_at"));
        assert_eq!(
            reopened.list_clients_at(8401.0).unwrap()["clients"]
                .as_array()
                .unwrap()
                .len(),
            1
        );

        // Revoking B after restart also persists.
        reopened.revoke_at(&id_b, 8500.0).unwrap();
        assert!(reopened.all_client_dirs().is_empty());
        drop(reopened);
        let after = fx.manager();
        assert!(after.all_client_dirs().is_empty());
        assert!(after.authenticate_at(&cred_b, 8600.0).unwrap().is_none());
        assert_eq!(
            after.list_clients_at(8601.0).unwrap()["clients"]
                .as_array()
                .unwrap()
                .len(),
            0
        );
    }
}
