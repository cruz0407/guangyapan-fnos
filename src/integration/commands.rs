use super::pairing::{AuthClient, normalize_approved};
use super::text;
use super::{
    JobStore,
    cloud::{self, Cloud},
    public_job, verify,
};
use crate::crypto::{Sha256, hex_encode};
use guangyapan_hash::strm::sanitize_cloud_folder_name;
use serde_json::{Value, json};
use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};

mod delivery;
#[cfg(test)]
mod tests;

pub enum Action {
    List,
    Create,
    Resolve,
    Cancel(String),
    Retry(String),
}

type Shared = Mutex<Option<JobStore>>;
type Reply = (u16, Value);
type Result<T> = std::result::Result<T, Failure>;
#[derive(Debug)]
struct Failure(u16, &'static str, String);
impl From<io::Error> for Failure {
    fn from(_: io::Error) -> Self {
        Self(500, "internal", "联动作业存储不可用".into())
    }
}
fn invalid() -> Failure {
    Failure(400, "bad_request", "参数无效".into())
}
/// D46/G-27: create-job validation messages aligned with legacy
/// `integration.py:110-280` (`_validate_target_dir`, `_parse_magnet`,
/// `_normalize_selection`, `create_job`).
fn bad(message: &'static str) -> Failure {
    Failure(400, "bad_request", message.into())
}
fn bad_message(message: impl Into<String>) -> Failure {
    Failure(400, "bad_request", message.into())
}
fn forbidden() -> Failure {
    Failure(403, "forbidden", "目标目录不在允许范围内".into())
}
fn forbidden_target(message: &'static str) -> Failure {
    Failure(403, "forbidden", message.into())
}
fn conflict() -> Failure {
    Failure(409, "conflict", "当前状态不允许此操作".into())
}
fn conflict_message(message: &'static str) -> Failure {
    Failure(409, "conflict", message.into())
}
fn upstream(msg: String) -> Failure {
    Failure(502, "upstream", msg)
}

/// D75: resolve the paired-job cloud transport at call time without holding
/// the job store lock during any network request. Prefer the signed-in account
/// client shared with Web cloud-add/downloads; fall back to the explicit
/// isolation fixture pair only when configured; otherwise return a clear login
/// requirement.
struct JobCloud<'a> {
    shared: &'a Shared,
}

impl JobCloud<'_> {
    fn account_client(
        &self,
    ) -> std::result::Result<Option<guangyapan_hash::cloud::CloudClient>, String> {
        let guard = self
            .shared
            .lock()
            .map_err(|_| "联动作业存储不可用".to_owned())?;
        Ok(guard
            .as_ref()
            .and_then(|store| store.transfers.as_ref())
            .and_then(|scheduler| scheduler.integration_cloud.clone()))
    }

    fn transport(&self) -> std::result::Result<cloud::Transport, String> {
        cloud::select(self.account_client()?, cloud::isolation_proxy_configured())
    }
}

impl Cloud for JobCloud<'_> {
    fn preflight(&self) -> std::result::Result<(), String> {
        self.transport().map(|_| ())
    }

    fn post(&self, endpoint: &str, body: Value) -> std::result::Result<Value, String> {
        self.transport()?.post(endpoint, body)
    }

    fn list_children(&self, parent: &str) -> std::result::Result<Vec<Value>, String> {
        self.transport()?.list_children(parent)
    }

    fn ensure_folder(&self, name: &str, parent: &str) -> std::result::Result<String, String> {
        self.transport()?.ensure_folder(name, parent)
    }
}
fn now() -> Value {
    json!(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs_f64()
    )
}
fn random() -> Result<u64> {
    getrandom::u64().map_err(|_| io::Error::other("random unavailable").into())
}
fn digest(s: &str) -> String {
    hex_encode(&Sha256::digest(s.as_bytes()))
}
// Python used json.dumps(sort_keys=True, separators=(",", ":")) with
// ensure_ascii=True. Preserve those keys across upgrades, including surrogate pairs.
fn encoded_selection(selection: &Value) -> String {
    use std::fmt::Write;
    let mut encoded = String::new();
    for unit in selection.to_string().encode_utf16() {
        if unit < 127 {
            encoded.push(unit as u8 as char);
        } else {
            let _ = write!(encoded, "\\u{unit:04x}");
        }
    }
    encoded
}

fn legacy_key(client_id: &str, hash: &str, selection: &Value, target: &str) -> String {
    let encoded = encoded_selection(selection);
    digest(&format!("{client_id}|{hash}|{encoded}|{target}"))
}

/// v1.3.14 default key (without client_id), used only for same-client upgrade
/// deduplication; cross-client matching is still blocked by client_id.
fn legacy_key_pre_client(hash: &str, selection: &Value, target: &str) -> String {
    let encoded = encoded_selection(selection);
    digest(&format!("{hash}|{encoded}|{target}"))
}

/// D86 default key for explicit wrap folder: include wrap_folder_name (and
/// client_id) so different wrap names never deduplicate into each other.
fn wrap_key(client_id: &str, hash: &str, selection: &Value, target: &str, wrap: &str) -> String {
    let encoded = encoded_selection(selection);
    digest(&format!("{client_id}|{hash}|{encoded}|{target}|{wrap}"))
}

fn normalized_landing(raw: &str) -> String {
    raw.replace('\\', "/")
        .trim_end_matches('/')
        .to_ascii_lowercase()
}

fn slash(path: &Path) -> String {
    path.to_string_lossy()
        .trim_start_matches(r"\\?\")
        .replace('\\', "/")
}

fn locked<T>(shared: &Shared, f: impl FnOnce(&mut JobStore) -> Result<T>) -> Result<T> {
    let mut store = shared
        .lock()
        .map_err(|_| io::Error::other("store poisoned"))?;
    f(store
        .as_mut()
        .ok_or_else(|| io::Error::other("store unavailable"))?)
}

impl JobStore {
    fn jobs(&self) -> &[Value] {
        self.data["jobs"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default()
    }
    fn find(&self, id: &str) -> Result<Value> {
        self.jobs()
            .iter()
            .find(|j| j["job_id"] == id)
            .cloned()
            .ok_or_else(|| Failure(404, "not_found", "作业不存在".into()))
    }
    fn find_for(&self, id: &str, client_id: &str) -> Result<Value> {
        self.jobs()
            .iter()
            .find(|j| j["job_id"] == id && j["client_id"] == client_id)
            .cloned()
            .ok_or_else(|| Failure(404, "not_found", "作业不存在".into()))
    }
    fn duplicate(
        &self,
        key: &Value,
        client_id: &str,
        wrap_filter: Option<&str>,
        legacy_v1315: Option<&str>,
        legacy_v1314: Option<&str>,
    ) -> Option<Reply> {
        self.jobs()
            .iter()
            .find(|j| {
                if j["client_id"] != client_id {
                    return false;
                }
                if let Some(wrap) = wrap_filter {
                    let existing_wrap = j["wrap_folder_name"].as_str().unwrap_or("");
                    if existing_wrap != wrap {
                        return false;
                    }
                    j["idempotency_key"] == *key
                        || legacy_v1315.is_some_and(|old| j["idempotency_key"] == old)
                        || legacy_v1314.is_some_and(|old| j["idempotency_key"] == old)
                } else {
                    // Explicit idempotency_key preserves historical behavior:
                    // same client + key deduplicates regardless of other fields.
                    j["idempotency_key"] == *key
                }
            })
            .map(|j| (200, json!({"job":public_job(j),"deduplicated":true})))
    }
    fn save(&mut self, mut job: Value) -> Result<Value> {
        let mut data = self.data.clone();
        let stamp = now();
        data["updated_at"] = stamp.clone();
        job["updated_at"] = stamp;
        let jobs = data["jobs"]
            .as_array_mut()
            .ok_or_else(|| io::Error::other("invalid jobs"))?;
        let view = public_job(&job);
        if let Some(slot) = jobs.iter_mut().find(|j| j["job_id"] == job["job_id"]) {
            *slot = job;
        } else {
            jobs.push(job);
        }
        self.commit(data)?;
        Ok(view)
    }
}

fn approved_target(client: &AuthClient) -> Result<String> {
    normalize_approved(&client.approved_dir).ok_or_else(|| forbidden_target("客户端批准目录不可用"))
}

fn check_requested_target(raw: Option<&Value>, approved: &str) -> Result<()> {
    let requested = match raw {
        None | Some(Value::Null) => return Ok(()),
        Some(Value::String(text)) if text.trim().is_empty() => return Ok(()),
        Some(Value::String(text)) => text.trim().to_string(),
        Some(_) => return Err(bad("target_dir 必须是绝对路径")),
    };
    if requested.contains('\0') {
        return Err(bad("target_dir 非法"));
    }
    let normalized = requested.replace('\\', "/");
    if normalized.split('/').any(|s| s == "..") {
        return Err(forbidden_target("target_dir 不允许包含 .."));
    }
    let path = Path::new(&normalized);
    if !path.is_absolute() {
        return Err(bad("target_dir 必须是绝对路径"));
    }
    if normalized.starts_with("//") {
        return Err(forbidden_target("target_dir 不在允许的下载根目录内"));
    }
    let mut current = PathBuf::new();
    for component in path.components() {
        current.push(component);
        if let Ok(meta) = fs::symlink_metadata(&current)
            && meta.file_type().is_symlink()
        {
            return Err(forbidden_target("target_dir 不允许包含符号链接"));
        }
    }
    let meta = fs::symlink_metadata(path)
        .map_err(|_| forbidden_target("target_dir 不在允许的下载根目录内"))?;
    if !meta.is_dir() || meta.file_type().is_symlink() {
        return Err(forbidden_target("target_dir 不在允许的下载根目录内"));
    }
    let real = fs::canonicalize(path)
        .map_err(|_| forbidden_target("target_dir 不在允许的下载根目录内"))?;
    if slash(&real) != approved {
        return Err(forbidden_target("target_dir 不在允许的下载根目录内"));
    }
    Ok(())
}

fn parse_wrap_folder_name(body: &Value) -> Result<String> {
    let raw = match body
        .get("wrap_folder_name")
        .or_else(|| body.get("wrapFolderName"))
    {
        None | Some(Value::Null) => return Ok(String::new()),
        Some(Value::String(text)) => text.as_str(),
        Some(_) => return Err(bad_message("wrap_folder_name 必须是字符串")),
    };
    // D86: path separators, traversal, control chars and internal incomplete
    // directory names are rejected rather than silently rewritten.
    if raw.contains(['/', '\\']) {
        return Err(bad("wrap_folder_name 不能包含路径分隔符"));
    }
    if raw.chars().any(char::is_control) {
        return Err(bad("wrap_folder_name 不能包含控制字符"));
    }
    if raw.contains("..") {
        return Err(bad("wrap_folder_name 不允许包含 .."));
    }
    if raw.trim().is_empty() || raw.trim_matches(|c| c == ' ' || c == '.').is_empty() {
        return Err(bad("wrap_folder_name 不能为空"));
    }
    if raw.trim().eq_ignore_ascii_case(".guangyapan-incomplete") {
        return Err(bad("wrap_folder_name 不能使用半成品目录名"));
    }
    // Same safe cleanup as cloud-add for remaining forbidden chars (e.g.
    // Windows-invalid characters); legal names stay byte-for-byte unchanged.
    let cleaned = sanitize_cloud_folder_name(raw);
    if cleaned.is_empty()
        || cleaned == "."
        || cleaned == ".."
        || cleaned
            .trim()
            .eq_ignore_ascii_case(".guangyapan-incomplete")
        || cleaned.contains(['/', '\\', '\0'])
        || cleaned.chars().any(char::is_control)
    {
        return Err(bad("wrap_folder_name 清理后非法"));
    }
    verify::wrap_leaf(&cleaned).map_err(|_| bad("wrap_folder_name 清理后非法"))?;
    Ok(cleaned)
}

fn wrap_path_conflict(job: &Value) -> Result<()> {
    let wrap = job["wrap_folder_name"].as_str().unwrap_or("");
    if wrap.is_empty() {
        return Ok(());
    }
    let target = job["target_dir"].as_str().unwrap_or_default();
    let path = Path::new(target).join(wrap);
    match fs::symlink_metadata(&path) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Ok(meta) if meta.file_type().is_symlink() => {
            Err(forbidden_target("目标同名文件夹不允许符号链接"))
        }
        Ok(meta) if meta.is_dir() => Err(conflict_message("目标同名文件夹已存在")),
        Ok(_) => Err(conflict_message("目标同名文件夹已存在且不是目录")),
        Err(_) => Err(forbidden_target("目标同名文件夹不可用")),
    }
}

fn reserved_wrap_conflict(store: &JobStore, job: &Value) -> Result<()> {
    let wrap = job["wrap_folder_name"].as_str().unwrap_or("");
    if wrap.is_empty() {
        return Ok(());
    }
    let expected = normalized_landing(job["landing_dir"].as_str().unwrap_or_default());
    for other in store.jobs() {
        if other["job_id"] == job["job_id"] {
            continue;
        }
        // Cancelled jobs have already moved their landing to quarantine and
        // cannot be retried; they do not reserve the visible folder anymore.
        if other["status"] == "cancelled" {
            continue;
        }
        let other_landing = normalized_landing(other["landing_dir"].as_str().unwrap_or_default());
        let same_visible_folder = other["wrap_folder_name"].as_str().unwrap_or("") == wrap
            && normalized_landing(other["target_dir"].as_str().unwrap_or_default())
                == normalized_landing(job["target_dir"].as_str().unwrap_or_default());
        if other_landing == expected || same_visible_folder {
            return Err(conflict_message("目标同名文件夹已被其他作业占用"));
        }
    }
    Ok(())
}

fn wrap_landing_conflict(store: &JobStore, job: &Value) -> Result<()> {
    reserved_wrap_conflict(store, job)?;
    wrap_path_conflict(job)
}

fn selection(raw: &Value) -> Result<Value> {
    if !raw.is_null() && !raw.is_object() {
        return Err(bad("selection 格式无效"));
    }
    let mut out = json!({});
    for key in ["file_indexes", "file_names"] {
        let mut values = Vec::new();
        if !raw[key].is_null() {
            let items = raw[key]
                .as_array()
                .filter(|v| v.len() <= 1000)
                .ok_or_else(|| {
                    if key == "file_indexes" {
                        bad("selection.file_indexes 必须是最多 1000 项的数组")
                    } else {
                        bad("selection.file_names 必须是最多 1000 项的数组")
                    }
                })?;
            for item in items {
                let v = if key == "file_indexes" {
                    json!(
                        item.as_u64()
                            .filter(|_| item.is_u64())
                            .ok_or_else(|| bad("selection.file_indexes 必须是非负整数"))?
                    )
                } else {
                    json!(
                        item.as_str()
                            .and_then(|s| s.trim().rsplit(['/', '\\']).next())
                            .filter(|s| !s.is_empty())
                            .ok_or_else(|| bad("selection.file_names 必须是非空字符串"))?
                    )
                };
                if !values.contains(&v) {
                    values.push(v);
                }
            }
        }
        out[key] = Value::Array(values);
    }
    Ok(out)
}

fn prepare(body: &Value, client: &AuthClient) -> Result<Value> {
    let magnet_raw = match body.get("magnet") {
        None | Some(Value::Null) => return Err(bad("磁力链接不能为空")),
        Some(Value::String(text)) => text.trim(),
        Some(_) => return Err(bad("磁力链接不能为空")),
    };
    if magnet_raw.is_empty() {
        return Err(bad("磁力链接不能为空"));
    }
    if magnet_raw.chars().count() > 8192 {
        return Err(bad("磁力链接过长"));
    }
    let magnet = magnet_raw;
    let lower = magnet.to_ascii_lowercase();
    if !lower.starts_with("magnet:") {
        return Err(bad("仅支持磁力链接 (magnet:)"));
    }
    let hash = lower
        .split_once("urn:btih:")
        .map(|(_, rest)| {
            rest.chars()
                .take_while(|c| c.is_ascii_alphanumeric())
                .take(40)
                .collect::<String>()
        })
        .filter(|value| value.len() >= 32)
        .ok_or_else(|| bad("磁力链接缺少有效的 btih"))?
        .to_ascii_uppercase();
    let selection = selection(&body["selection"])?;
    let target = approved_target(client)?;
    check_requested_target(body.get("target_dir"), &target)?;
    let base = target.clone();
    let wrap_folder_name = parse_wrap_folder_name(body)?;
    let key = if body["idempotency_key"].is_null() {
        if wrap_folder_name.is_empty() {
            legacy_key(&client.client_id, &hash, &selection, &target)
        } else {
            wrap_key(
                &client.client_id,
                &hash,
                &selection,
                &target,
                &wrap_folder_name,
            )
        }
    } else {
        body["idempotency_key"]
            .as_str()
            .filter(|v| v.chars().count() <= 256)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| bad("idempotency_key 无效"))?
            .to_owned()
    };
    let id = format!("gy-{:016x}", random()?);
    let name = body["name"]
        .as_str()
        .unwrap_or_default()
        .trim()
        .chars()
        .take(200)
        .collect::<String>();
    let landing_component = if wrap_folder_name.is_empty() {
        id.clone()
    } else {
        wrap_folder_name.clone()
    };
    Ok(json!({
        "job_id":id,"idempotency_key":key,"name":name,"client_id":client.client_id,"btih":hash,"magnet":magnet,"magnet_hash":digest(magnet),
        "selection":selection,"target_dir":target,"base_dir":base,"landing_dir":slash(&Path::new(&target).join(&landing_component)),
        "cloud_parent_id":body["cloud_parent_id"].as_str().unwrap_or_default().trim(),"cloud_task_id":"","cloud_status":null,
        "wrap_folder_name":wrap_folder_name,"cloud_wrap_folder_id":"",
        "cloud_done":false,"delivered_files":[],"expected_files":[],"auto_download":body["auto_download"].as_bool().unwrap_or(true),
        "status":"cloud_pending","files":[],"attempts":0,"last_error":"","can_retry":false,"quarantine_dir":"","created_at":now()
    }))
}

fn create(shared: &Shared, body: &Value, cloud: &impl Cloud, client: &AuthClient) -> Result<Reply> {
    let mut job = prepare(body, client)?;
    let explicit_key = !body.get("idempotency_key").is_none_or(Value::is_null);
    let wrap = job["wrap_folder_name"].as_str().unwrap_or("").to_owned();
    let legacy_v1315 = if explicit_key {
        None
    } else {
        Some(legacy_key(
            &client.client_id,
            job["btih"].as_str().unwrap_or(""),
            &job["selection"],
            job["target_dir"].as_str().unwrap_or(""),
        ))
    };
    let legacy_v1314 = if explicit_key || !wrap.is_empty() {
        None
    } else {
        Some(legacy_key_pre_client(
            job["btih"].as_str().unwrap_or(""),
            &job["selection"],
            job["target_dir"].as_str().unwrap_or(""),
        ))
    };
    let wrap_filter = if explicit_key {
        None
    } else {
        Some(wrap.as_str())
    };
    if let Some(reply) = locked(shared, |s| {
        Ok(s.duplicate(
            &job["idempotency_key"],
            &client.client_id,
            wrap_filter,
            legacy_v1315.as_deref(),
            legacy_v1314.as_deref(),
        ))
    })? {
        return Ok(reply);
    }
    locked(shared, |s| wrap_landing_conflict(s, &job))?;
    cloud.preflight().map_err(upstream)?;
    match cloud::resolve(cloud, &mut job) {
        Ok(()) => (),
        Err(cloud::ResolveError::BadRequest(message)) => return Err(bad_message(message)),
        Err(cloud::ResolveError::Upstream(message)) => return Err(upstream(message)),
    }
    // Resolve is read-only. Atomically check again and durably reserve before submitting.
    let existing = locked(shared, |s| {
        if let Some(reply) = s.duplicate(
            &job["idempotency_key"],
            &client.client_id,
            wrap_filter,
            legacy_v1315.as_deref(),
            legacy_v1314.as_deref(),
        ) {
            return Ok(Some(reply));
        }
        if s.jobs().iter().any(|j| j["job_id"] == job["job_id"]) {
            return Err(conflict());
        }
        wrap_landing_conflict(s, &job)?;
        s.save(job.clone())?;
        if job["auto_download"] == true {
            s.live.insert(text(&job, "job_id")?.to_owned());
        }
        Ok(None)
    })?;
    if let Some(reply) = existing {
        return Ok(reply);
    }
    let view = submit(shared, &job, cloud)?;
    Ok((201, json!({"job":view,"deduplicated":false})))
}

fn submit(shared: &Shared, job: &Value, cloud: &impl Cloud) -> Result<Value> {
    let id = job["job_id"].as_str().ok_or_else(invalid)?;
    let mut attempt = job.clone();
    let result = cloud::submit(cloud, &mut attempt);
    let wrap_folder_id = attempt["cloud_wrap_folder_id"].clone();
    let cloud_parent_id = attempt["cloud_parent_id"].clone();
    let task_id = locked(shared, |s| {
        let mut current = s.find(id)?;
        if current["status"] != "cloud_pending" || current["attempts"] != job["attempts"] {
            return Err(conflict());
        }
        current["cloud_wrap_folder_id"] = wrap_folder_id;
        current["cloud_parent_id"] = cloud_parent_id;
        match result {
            Ok(task_id) => {
                current["cloud_task_id"] = json!(task_id);
                s.save(current)?;
                Ok(task_id)
            }
            Err(msg) => {
                current["status"] = json!("failed");
                current["last_error"] = json!(msg);
                current["can_retry"] = json!(true);
                s.save(current)?;
                Err(upstream(msg))
            }
        }
    })?;
    poll_pending(shared, id, &task_id, &job["attempts"], cloud)?;
    locked(shared, |s| {
        delivery::drive(s, id)?;
        s.get_job(id)?.ok_or_else(invalid)
    })
}

fn poll_pending(
    shared: &Shared,
    id: &str,
    task_id: &str,
    attempts: &Value,
    cloud: &impl Cloud,
) -> Result<()> {
    let Some(task) = cloud::poll(cloud, task_id) else {
        return Ok(());
    };
    let expanded = delivery::expand(shared, id, &task)?;
    locked(shared, |s| {
        let mut current = s.find(id)?;
        if current["status"] == "cloud_pending"
            && current["cloud_task_id"] == task_id
            && current["attempts"] == *attempts
        {
            let before = current.clone();
            cloud::apply_task(&mut current, &task);
            if current["status"] == "cloud_pending"
                && let Some(files) = expanded
            {
                current["delivered_files"] = Value::Array(files);
                current["cloud_done"] = json!(true);
                current["status"] = json!("cloud_done");
            }
            if current != before {
                s.save(current)?;
            }
        }
        Ok(())
    })
}

/// GET may refresh a submitted task, but never resubmits a pending reservation.
pub fn refresh(shared: &Mutex<Option<JobStore>>, id: &str) -> io::Result<()> {
    refresh_inner(shared, id, None)
}

pub fn refresh_for_client(
    shared: &Mutex<Option<JobStore>>,
    id: &str,
    client_id: &str,
) -> io::Result<()> {
    refresh_inner(shared, id, Some(client_id))
}

fn refresh_inner(
    shared: &Mutex<Option<JobStore>>,
    id: &str,
    client_id: Option<&str>,
) -> io::Result<()> {
    let pending = {
        let guard = shared
            .lock()
            .map_err(|_| io::Error::other("store poisoned"))?;
        guard
            .as_ref()
            .and_then(|s| {
                let owned = client_id.is_none_or(|client_id| s.owns(id, client_id));
                if !owned {
                    return None;
                }
                s.jobs().iter().find(|j| {
                    j["job_id"] == id
                        && j["status"] == "cloud_pending"
                        && j["cloud_done"] != true
                        && !s.client_revoked(j)
                })
            })
            .and_then(|j| {
                j["cloud_task_id"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(|task| (task.to_owned(), j["attempts"].clone()))
            })
    };
    if let Some((task, attempts)) = pending {
        let cloud = JobCloud { shared };
        poll_pending(shared, id, &task, &attempts, &cloud)
            .map_err(|_| io::Error::other("poll commit failed"))?;
    }
    locked(shared, |s| {
        if client_id.is_some_and(|client_id| !s.owns(id, client_id)) {
            return Ok(());
        }
        delivery::drive(s, id)
    })
    .map_err(|_| io::Error::other("local delivery failed"))
}

fn retry(shared: &Shared, id: &str, cloud: &impl Cloud, client_id: &str) -> Result<Reply> {
    // A missing login or transport is a local configuration error and must not
    // consume a job attempt; real upstream failures below still do.
    cloud.preflight().map_err(upstream)?;
    let job = locked(shared, |s| {
        let mut job = s.find_for(id, client_id)?;
        let attempts = job["attempts"].as_u64().ok_or_else(conflict)?;
        if job["status"] != "failed" || attempts >= s.max_attempts {
            return Err(conflict());
        }
        // Retry reuses this job's own landing directory, but must never share
        // it with another non-cancelled job (quarantine would corrupt both).
        if let Some(landing) = job["landing_dir"].as_str() {
            let normalized = normalized_landing(landing);
            if s.jobs().iter().any(|other| {
                other["job_id"] != job["job_id"]
                    && other["status"] != "cancelled"
                    && normalized_landing(other["landing_dir"].as_str().unwrap_or_default())
                        == normalized
            }) {
                return Err(conflict_message("目标同名文件夹已被其他作业占用"));
            }
        }
        verify::landing(&job, &s.roots).map_err(|_| forbidden())?;
        job["attempts"] = json!(attempts + 1);
        job["last_error"] = json!("");
        job["can_retry"] = json!(false);
        job["files"] = json!([]);
        if job["cloud_done"] == true {
            job["status"] = json!("cloud_done");
            job["quarantine_dir"] = json!("");
            verify::reconcile(&mut job, &s.roots, s.stability_seconds, SystemTime::now())?;
            if job["status"] == "local_done" {
                job["completed_at"] = now();
            }
        } else {
            job["status"] = json!("cloud_pending");
        }
        s.save(job.clone())?;
        if job["auto_download"] == true {
            s.live.insert(id.to_owned());
            delivery::drive(s, id)?;
        }
        s.find(id)
    })?;
    let view = if job["cloud_done"] == true {
        public_job(&job)
    } else {
        submit(shared, &job, cloud)?
    };
    Ok((200, json!({"job":view})))
}

/// D80 M2 / D81 F2: stop every queued/in-flight job owned by a revoked
/// client, cancel its managed downloads, quarantine partial landing dirs and
/// clear live ids so background reconcile no longer touches them.
pub fn revoke_client_jobs(shared: &Mutex<Option<JobStore>>, client_id: &str) -> io::Result<()> {
    let mut guard = shared
        .lock()
        .map_err(|_| io::Error::other("store poisoned"))?;
    let Some(store) = guard.as_mut() else {
        return Ok(());
    };
    store.revoked_clients.insert(client_id.to_owned());
    let jobs: Vec<Value> = store
        .jobs()
        .iter()
        .filter(|job| {
            job["client_id"] == client_id
                && !matches!(job["status"].as_str(), Some("local_done" | "cancelled"))
        })
        .cloned()
        .collect();
    for job in jobs {
        let id = job["job_id"].as_str().unwrap_or_default().to_owned();
        if finish(store, job.clone(), false).is_err() {
            if let Some(mut current) = store.jobs().iter().find(|j| j["job_id"] == id).cloned() {
                current["status"] = json!("cancelled");
                current["last_error"] = json!("客户端授权已吊销");
                current["can_retry"] = json!(false);
                let _ = store.save(current);
            }
            store.live.remove(&id);
        }
    }
    // Even completed/cancelled ids must not remain live for revoked owners.
    let ids: Vec<String> = store
        .jobs()
        .iter()
        .filter(|job| job["client_id"] == client_id)
        .filter_map(|job| job["job_id"].as_str().map(str::to_owned))
        .collect();
    for id in ids {
        store.live.remove(&id);
    }
    Ok(())
}

fn cancel(store: &mut JobStore, id: &str, client_id: &str) -> Result<Reply> {
    let job = store.find_for(id, client_id)?;
    if job["status"] == "local_done" {
        return Err(conflict());
    }
    if job["status"] == "cancelled" {
        return Ok((200, json!({"job":public_job(&job)})));
    }
    finish(store, job, false)
}

fn finish(store: &mut JobStore, mut job: Value, failed: bool) -> Result<Reply> {
    let id = text(&job, "job_id")?.to_owned();
    // Stop managed downloads before landing validation so a revoked/broken
    // target directory can never leave a managed transfer running.
    delivery::stop(store, &job);
    let landing = verify::landing(&job, &store.roots)
        .map_err(|_| forbidden())?
        .to_owned();
    let mut moved = None;
    if landing.try_exists()? {
        let base = fs::canonicalize(
            job["base_dir"]
                .as_str()
                .or_else(|| job["target_dir"].as_str())
                .ok_or_else(forbidden)?,
        )?;
        if !fs::canonicalize(&landing)?.starts_with(&base)
            || !store
                .roots
                .iter()
                .any(|r| fs::canonicalize(r).is_ok_and(|r| base.starts_with(r)))
        {
            return Err(forbidden());
        }
        let root = base.join(".guangyapan-incomplete");
        if !root.try_exists()? {
            fs::create_dir(&root)?;
        }
        if !fs::symlink_metadata(&root)?.is_dir() || fs::canonicalize(&root)? != root {
            return Err(forbidden());
        }
        let dest = root.join(format!("{id}-{:016x}", random()?));
        if dest.try_exists()? {
            return Err(conflict());
        }
        for file in job["files"].as_array_mut().into_iter().flatten() {
            if !file.is_object() {
                return Err(invalid());
            }
            file["state"] = json!("quarantined");
            file["path"] = Value::Null;
        }
        fs::rename(&landing, &dest)?;
        job["quarantine_dir"] = json!(slash(&dest));
        moved = Some(dest);
    }
    job["status"] = json!(if failed { "failed" } else { "cancelled" });
    job["last_error"] = json!(if failed { "本地下载失败" } else { "" });
    job["can_retry"] = json!(failed);
    match store.save(job) {
        Ok(view) => {
            store.live.remove(&id);
            Ok((200, json!({"job":view})))
        }
        Err(e) => {
            if let Some(dest) = moved
                && !landing.try_exists()?
            {
                fs::rename(dest, landing)?;
            }
            Err(e)
        }
    }
}

fn resolve_url(shared: &Shared, body: &Value) -> Result<Reply> {
    let url = body["url"]
        .as_str()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| bad_message("URL 不能为空"))?;
    if url.chars().count() > 8192 {
        return Err(bad_message("URL 过长"));
    }
    let cloud = JobCloud { shared };
    cloud.preflight().map_err(upstream)?;
    let payload = cloud::resolve_payload(&cloud, url).map_err(upstream)?;
    Ok((200, payload))
}

pub fn execute(
    shared: &Mutex<Option<JobStore>>,
    action: Action,
    body: Value,
    query: std::collections::HashMap<String, String>,
    client: &AuthClient,
) -> (u16, Value) {
    let cloud = JobCloud { shared };
    let result = match action {
        Action::Create => create(shared, &body, &cloud, client),
        Action::Resolve => resolve_url(shared, &body),
        Action::Cancel(id) => locked(shared, |s| cancel(s, &id, &client.client_id)),
        Action::Retry(id) => retry(shared, &id, &cloud, &client.client_id),
        Action::List => locked(shared, |s| {
            let status = query.get("status").map(|s| s.trim()).unwrap_or_default();
            let limit = query
                .get("limit")
                .and_then(|s| s.parse::<i64>().ok())
                .unwrap_or(100)
                .clamp(1, 500) as usize;
            let mut jobs: Vec<_> = s
                .jobs()
                .iter()
                .filter(|j| j["client_id"] == client.client_id)
                .filter(|j| status.is_empty() || j["status"] == status)
                .collect();
            jobs.sort_by(|a, b| {
                b["updated_at"]
                    .as_f64()
                    .unwrap_or_default()
                    .total_cmp(&a["updated_at"].as_f64().unwrap_or_default())
            });
            Ok((
                200,
                json!({"jobs":jobs.into_iter().take(limit).map(public_job).collect::<Vec<_>>()}),
            ))
        }),
    };
    result.unwrap_or_else(|Failure(status, code, message)| {
        (status, json!({"code":code,"error":message}))
    })
}
