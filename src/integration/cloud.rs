//! Integration cloud transports. Production paired jobs use the signed-in
//! Guangyapan account client (same official `cloudcollection` endpoints, token
//! rotation/persistence and TLS/device headers as normal Web cloud-add). The
//! loopback HTTPS CONNECT proxy remains only for explicit isolation fixtures;
//! it is never selected just because the account is logged out.
use guangyapan_hash::cloud::{CloudClient, CloudError};
use serde_json::{Value, json};
use std::io::Write;
use std::net::SocketAddr;
use std::process::{Command, Stdio};

pub(super) const NOT_LOGGED_IN: &str = "光鸭账号未登录，请先在光鸭登录账号后再提交联动作业";

pub(super) trait Cloud {
    fn post(&self, endpoint: &str, body: Value) -> Result<Value, String>;
    /// Local transport availability check, run before mutating job attempts.
    fn preflight(&self) -> Result<(), String> {
        Ok(())
    }
    /// List every direct child entry of a cloud folder (`""` is the root).
    fn list_children(&self, _parent: &str) -> Result<Vec<Value>, String> {
        Err("当前联动云通道不支持读取云盘目录".to_owned())
    }
    /// Reuse or create a same-name cloud folder through the account client.
    fn ensure_folder(&self, _name: &str, _parent: &str) -> Result<String, String> {
        Err("当前联动云通道不支持创建同名文件夹".to_owned())
    }
    /// Official Skill 1.0.3 `list_task` lookup by task ids
    /// (`{cursor:"",pageSize:1..=100,taskIds}`). Transports that do not
    /// implement it return `None` and keep the paginated account scan.
    fn list_tasks_by_ids(&self, _ids: &[String]) -> Option<Result<Value, String>> {
        None
    }
}

pub(super) struct ProxyCloud;

fn loopback_proxy(raw: &str) -> Option<SocketAddr> {
    raw.strip_prefix("http://")
        .and_then(|s| s.parse::<SocketAddr>().ok())
        .filter(|a| a.ip().is_loopback() && a.port() != 0)
}

fn isolation_proxy_value(proxy: Option<String>, ca: Option<std::ffi::OsString>) -> bool {
    proxy
        .as_deref()
        .map(str::trim)
        .and_then(loopback_proxy)
        .is_some()
        && ca.is_some_and(|s| !s.is_empty())
}

/// Explicit isolation fixture transport: requires both a loopback
/// `HTTPS_PROXY` and a non-empty `SSL_CERT_FILE`. Generic host proxy/CA
/// variables never select the account path, and the account path never needs
/// them.
pub(super) fn isolation_proxy_configured() -> bool {
    isolation_proxy_value(
        std::env::var("HTTPS_PROXY").ok(),
        std::env::var_os("SSL_CERT_FILE"),
    )
}

impl ProxyCloud {
    fn call(&self, url: &str, body: Value) -> Result<Value, String> {
        let proxy = std::env::var("HTTPS_PROXY").unwrap_or_default();
        let addr = loopback_proxy(&proxy).ok_or("隔离云通道不可用")?;
        let ca = std::env::var_os("SSL_CERT_FILE")
            .filter(|s| !s.is_empty())
            .ok_or("隔离云通道不可用")?;
        // Windows may select the system Schannel client ahead of PATH. Let
        // operators pin a CA-capable curl binary without changing system trust.
        let curl = std::env::var_os("GUANGYAPAN_CURL")
            .filter(|s| std::path::Path::new(s).is_absolute())
            .unwrap_or_else(|| "curl".into());
        let mut child = Command::new(curl)
            .args(["-q", "--silent", "--fail", "--proto", "=https", "--proxy"])
            .arg(format!("http://{addr}"))
            .args(["--noproxy", "", "--cacert"])
            .arg(ca)
            .args([
                "--connect-timeout",
                "3",
                "--max-time",
                "8",
                "--max-filesize",
                "4194304",
                "--header",
                "Content-Type: application/json",
                "--data-binary",
                "@-",
            ])
            .arg(url)
            .env_remove("GUANGYAPAN_INTEGRATION_TOKEN")
            .env_remove("SSLKEYLOGFILE")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| "无法启动 TLS 客户端")?;
        let written = child
            .stdin
            .take()
            .ok_or("请求写入失败")?
            .write_all(body.to_string().as_bytes());
        let output = child.wait_with_output().map_err(|_| "云端请求失败")?;
        if written.is_err() || !output.status.success() {
            return Err("云端请求失败".into());
        }
        let res: Value = serde_json::from_slice(&output.stdout).map_err(|_| "云端返回格式无效")?;
        if res["code"] != 0 {
            let msg = res["msg"].as_str().unwrap_or("云端请求失败");
            return Err(if msg.to_ascii_lowercase().contains("magnet:") {
                "云端请求失败".into()
            } else {
                msg.chars().take(256).collect()
            });
        }
        Ok(res["data"].clone())
    }
}

fn entry_is_folder(item: &Value) -> bool {
    item["resType"] == 2 || item["resType"] == "2" || item["isDir"] == true
}

fn entry_name(item: &Value) -> &str {
    item["fileName"]
        .as_str()
        .or_else(|| item["name"].as_str())
        .unwrap_or_default()
        .trim()
}

fn folder_by_name(items: &[Value], name: &str) -> Option<String> {
    items.iter().find_map(|item| {
        if !entry_is_folder(item) || entry_name(item) != name.trim() {
            return None;
        }
        item["fileId"]
            .as_str()
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(str::to_owned)
    })
}

fn list_all_children(call: impl Fn(u32) -> Result<Value, String>) -> Result<Vec<Value>, String> {
    let mut all = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for page in 0..500u32 {
        let data = call(page)?;
        let items = data["list"].as_array().cloned().unwrap_or_default();
        if items.is_empty() {
            break;
        }
        let mut new_count = 0usize;
        for item in &items {
            let id = item["fileId"]
                .as_str()
                .unwrap_or_default()
                .trim()
                .to_owned();
            if !id.is_empty() && seen.insert(id) {
                all.push(item.clone());
                new_count += 1;
            }
        }
        let total = data["total"]
            .as_u64()
            .or_else(|| data["totalCount"].as_u64())
            .unwrap_or(0);
        if new_count == 0
            || (total > 0 && all.len() as u64 >= total)
            || (total == 0 && items.len() < 100)
        {
            break;
        }
    }
    Ok(all)
}

impl Cloud for ProxyCloud {
    fn post(&self, endpoint: &str, body: Value) -> Result<Value, String> {
        self.call(
            &format!("https://api.guangyapan.com/cloudcollection/{endpoint}"),
            body,
        )
    }

    fn list_tasks_by_ids(&self, ids: &[String]) -> Option<Result<Value, String>> {
        let ids: Vec<String> = ids
            .iter()
            .map(|id| id.trim().to_owned())
            .filter(|id| !id.is_empty() && id.len() <= 40)
            .collect();
        if ids.is_empty() || ids.len() > 100 {
            return None;
        }
        let page_size = ids.len();
        Some(
            self.call(
                "https://api.guangyapan.com/cloudcollection/v1/list_task",
                json!({"cursor":"","pageSize":page_size,"taskIds":ids}),
            )
            .map(guangyapan_hash::cloud::tasks::normalize_list),
        )
    }

    fn list_children(&self, parent: &str) -> Result<Vec<Value>, String> {
        list_all_children(|page| {
            self.call(
                "https://api.guangyapan.com/userres/v1/file/get_file_list",
                json!({"parentId":parent,"page":page,"pageSize":100,"orderBy":3,"sortType":1}),
            )
        })
    }

    fn ensure_folder(&self, name: &str, parent: &str) -> Result<String, String> {
        let name = name.trim();
        if name.is_empty() {
            return Err("文件夹名称不能为空".into());
        }
        if let Ok(items) = self.list_children(parent)
            && let Some(id) = folder_by_name(&items, name)
        {
            return Ok(id);
        }
        let data = self.call(
            "https://api.guangyapan.com/userres/v1/file/create_dir",
            json!({"dirName":name,"name":name,"parentId":parent,"failIfNameExist":false}),
        )?;
        let id = data
            .as_str()
            .map(str::to_owned)
            .or_else(|| data["fileId"].as_str().map(str::to_owned))
            .unwrap_or_default();
        let id = id.trim();
        if !id.is_empty() {
            return Ok(id.to_owned());
        }
        if let Ok(items) = self.list_children(parent)
            && let Some(id) = folder_by_name(&items, name)
        {
            return Ok(id);
        }
        Err("创建文件夹失败：未返回文件夹ID".into())
    }
}

/// Production paired-job transport over the currently logged-in account
/// client. Clones share the same session, token rotation lock and config
/// persistence as normal cloud-add and download resolution.
pub(super) struct AccountCloud {
    client: CloudClient,
}

impl AccountCloud {
    pub(super) fn new(client: CloudClient) -> Self {
        Self { client }
    }
}

fn safe_text(message: &str) -> String {
    let message = message.trim();
    let lower = message.to_ascii_lowercase();
    if message.is_empty()
        || message == "[redacted]"
        || [
            "magnet:", "http://", "https://", "bearer ", "token", "secret",
        ]
        .iter()
        .any(|marker| lower.contains(marker))
    {
        "云端请求失败".to_owned()
    } else {
        message.chars().take(256).collect()
    }
}

fn safe_cloud_error(error: CloudError) -> String {
    match error {
        CloudError::Isolation => "云端请求失败".to_owned(),
        CloudError::Api(message) => safe_text(&message),
        other => other.to_string(),
    }
}

fn run_cloud_future<T>(
    future: impl std::future::Future<Output = Result<T, CloudError>>,
) -> Result<T, String> {
    let runtime = tokio::runtime::Handle::try_current()
        .map_err(|_| "联动云通道不可用：当前环境没有异步运行时".to_owned())?;
    runtime.block_on(future).map_err(safe_cloud_error)
}

impl Cloud for AccountCloud {
    fn post(&self, endpoint: &str, body: Value) -> Result<Value, String> {
        run_cloud_future(self.client.integration_cloud_post(endpoint, body))
    }

    fn list_children(&self, parent: &str) -> Result<Vec<Value>, String> {
        run_cloud_future(self.client.list_all_files(parent))
    }

    fn ensure_folder(&self, name: &str, parent: &str) -> Result<String, String> {
        let id = run_cloud_future(self.client.get_or_create_folder(name, parent))?;
        let id = id.trim();
        if id.is_empty() {
            Err("创建同名文件夹失败：未返回文件夹ID".to_owned())
        } else {
            Ok(id.to_owned())
        }
    }

    fn list_tasks_by_ids(&self, ids: &[String]) -> Option<Result<Value, String>> {
        if ids.is_empty() || ids.len() > 100 {
            return None;
        }
        Some(run_cloud_future(self.client.list_cloud_tasks_by_ids(ids)))
    }
}

pub(super) enum Transport {
    Account(AccountCloud),
    Proxy(ProxyCloud),
}

impl Cloud for Transport {
    fn post(&self, endpoint: &str, body: Value) -> Result<Value, String> {
        match self {
            Self::Account(cloud) => cloud.post(endpoint, body),
            Self::Proxy(cloud) => cloud.post(endpoint, body),
        }
    }

    fn list_children(&self, parent: &str) -> Result<Vec<Value>, String> {
        match self {
            Self::Account(cloud) => cloud.list_children(parent),
            Self::Proxy(cloud) => cloud.list_children(parent),
        }
    }

    fn ensure_folder(&self, name: &str, parent: &str) -> Result<String, String> {
        match self {
            Self::Account(cloud) => cloud.ensure_folder(name, parent),
            Self::Proxy(cloud) => cloud.ensure_folder(name, parent),
        }
    }

    fn list_tasks_by_ids(&self, ids: &[String]) -> Option<Result<Value, String>> {
        match self {
            Self::Account(cloud) => cloud.list_tasks_by_ids(ids),
            Self::Proxy(cloud) => cloud.list_tasks_by_ids(ids),
        }
    }
}

/// Prefer the signed-in account client over the isolation fixture. Missing
/// both is a clear login requirement, never an isolation-proxy diagnostic.
pub(super) fn select(
    account: Option<CloudClient>,
    proxy_configured: bool,
) -> Result<Transport, String> {
    if let Some(client) = account.filter(CloudClient::has_credentials) {
        return Ok(Transport::Account(AccountCloud::new(client)));
    }
    if proxy_configured {
        return Ok(Transport::Proxy(ProxyCloud));
    }
    Err(NOT_LOGGED_IN.to_owned())
}

pub(super) enum ResolveError {
    BadRequest(String),
    Upstream(String),
}

/// D77: shared resolve payload for the paired integration resolve endpoint.
pub(super) fn resolve_payload(cloud: &impl Cloud, url: &str) -> Result<Value, String> {
    let resolved = cloud
        .post("v1/resolve_res", json!({"url": url}))
        .map_err(|err| safe_text(&err))?;
    Ok(crate::web::cloud_routes::json_url_payload(&resolved, url))
}

pub(super) fn resolve(cloud: &impl Cloud, job: &mut Value) -> Result<(), ResolveError> {
    let url = job["magnet"].as_str().unwrap_or_default().to_owned();
    let res = cloud
        .post("v1/resolve_res", json!({"url": url}))
        .map_err(|err| ResolveError::Upstream(safe_text(&err)))?;
    let payload = crate::web::cloud_routes::json_url_payload(&res, &url);
    if job["name"] == "" {
        let bt = &res["btResInfo"];
        job["name"] = json!(
            bt["fileName"]
                .as_str()
                .or_else(|| bt["title"].as_str())
                .unwrap_or_default()
                .chars()
                .take(200)
                .collect::<String>()
        );
    }
    let files = payload["files"].as_array().cloned().unwrap_or_default();
    let has_subfiles = payload["hasSubfiles"].as_bool().unwrap_or(false);
    let names = job["selection"]["file_names"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let indexes = job["selection"]["file_indexes"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let mut expected = Vec::new();
    for file in &files {
        let index = file["fileIndex"].as_u64().or_else(|| {
            file["fileIndex"]
                .as_i64()
                .and_then(|v| u64::try_from(v).ok())
        });
        let raw_name = file["fileName"].as_str().unwrap_or_default();
        let name = raw_name.rsplit(['/', '\\']).next().unwrap_or_default();
        let selected = if !names.is_empty() {
            names.iter().any(|v| v == name)
        } else if !indexes.is_empty() {
            indexes
                .iter()
                .any(|v| index.is_some_and(|idx| v == &json!(idx)))
        } else {
            file["selected"].as_bool().unwrap_or(true)
        };
        if !selected {
            continue;
        }
        expected.push(json!({
            "file_index": index,
            "file_name": name,
            "size": file["fileSize"].as_u64().or_else(|| file["fileSize"].as_i64().and_then(|v| u64::try_from(v).ok())).unwrap_or_default(),
        }));
    }
    if job["wrap_folder_name"]
        .as_str()
        .is_some_and(|s| !s.is_empty())
    {
        let explicit_count = names.len().max(indexes.len());
        if explicit_count > 1 || (has_subfiles && expected.len() != 1) {
            return Err(ResolveError::BadRequest(
                "同名文件夹仅支持无子文件或仅选择 1 个文件".to_owned(),
            ));
        }
    }
    job["expected_files"] = Value::Array(expected);
    Ok(())
}

/// Legacy cloud-add default destination folder. Mirrors the Web UI's root
/// discovery: a folder whose name contains `来自：云添加` or `来自: 云添加`,
/// or equals `云添加`.
pub(super) const DEFAULT_PARENT_NAME: &str = "来自：云添加";

pub(super) fn default_parent_matches(name: &str) -> bool {
    let name = name.trim();
    name.contains("来自：云添加") || name.contains("来自: 云添加") || name == "云添加"
}

/// First folder entry in cloud listing order matching the legacy cloud-add
/// names. Non-folder entries (even same-named files) and empty ids are skipped,
/// mirroring `assets/web/index.html` (`resType === 2` + `list.find`).
pub(super) fn find_default_parent(entries: &[Value]) -> Option<String> {
    entries.iter().find_map(|item| {
        if !entry_is_folder(item) || !default_parent_matches(entry_name(item)) {
            return None;
        }
        item["fileId"]
            .as_str()
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(str::to_owned)
    })
}

/// D267: when `cloud_parent_id` is empty, reuse the same default folder as
/// manual cloud-add in the account root, or create `来自：云添加` there when
/// missing. Any listing/creation failure is a sanitized upstream error; it
/// never silently falls back to the root (`""`).
pub(super) fn resolve_default_parent(cloud: &impl Cloud) -> Result<String, String> {
    let entries = cloud
        .list_children("")
        .map_err(|err| format!("解析默认云文件夹失败: {}", safe_text(&err)))?;
    if let Some(id) = find_default_parent(&entries) {
        return Ok(id);
    }
    let id = cloud
        .ensure_folder(DEFAULT_PARENT_NAME, "")
        .map_err(|err| format!("创建默认云文件夹失败: {}", safe_text(&err)))?;
    let id = id.trim();
    if id.is_empty() {
        return Err("创建默认云文件夹失败：未返回文件夹ID".to_owned());
    }
    Ok(id.to_owned())
}

pub(super) fn submit(cloud: &impl Cloud, job: &mut Value) -> Result<String, String> {
    if let Some(id) = job["cloud_task_id"].as_str().filter(|s| !s.is_empty()) {
        cloud
            .post("v2/retry_task", json!({"taskIds":[id]}))
            .map_err(|err| safe_text(&err))?;
        return Ok(id.to_owned());
    }
    let mut parent = job["cloud_parent_id"]
        .as_str()
        .unwrap_or("")
        .trim()
        .to_owned();
    if parent.is_empty() {
        parent = resolve_default_parent(cloud)?;
        job["cloud_parent_id"] = json!(parent);
    }
    let wrap_name = job["wrap_folder_name"]
        .as_str()
        .unwrap_or("")
        .trim()
        .to_owned();
    if !wrap_name.is_empty() {
        let existing = job["cloud_wrap_folder_id"]
            .as_str()
            .unwrap_or("")
            .trim()
            .to_owned();
        let folder_id = if existing.is_empty() {
            let id = cloud
                .ensure_folder(&wrap_name, &parent)
                .map_err(|err| format!("创建同名文件夹失败: {}", safe_text(&err)))?;
            let id = id.trim().to_owned();
            if id.is_empty() {
                return Err("创建同名文件夹失败：未返回文件夹ID".into());
            }
            job["cloud_wrap_folder_id"] = json!(id);
            id
        } else {
            existing
        };
        parent = folder_id;
    }
    let mut request = json!({"url":job["magnet"],"parentId":parent});
    if job["name"].as_str().is_some_and(|s| !s.is_empty()) {
        request["newName"] = job["name"].clone();
    }
    let mut indexes = job["selection"]["file_indexes"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let names_provided = job["selection"]["file_names"]
        .as_array()
        .is_some_and(|names| !names.is_empty());
    if indexes.is_empty() {
        indexes = job["expected_files"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|f| f["file_index"].as_u64().map(Value::from))
            .collect();
        if names_provided && indexes.is_empty() {
            return Err("所选文件不存在".into());
        }
    }
    if !indexes.is_empty() {
        request["fileIndexes"] = Value::Array(indexes);
    }
    let data = cloud
        .post("v1/create_task", request)
        .map_err(|err| safe_text(&err))?;
    // Accept the official string id and a numeric 64-bit id without losing
    // digits; an absent/empty id stays an error.
    guangyapan_hash::cloud::tasks::task_id(&data).ok_or_else(|| "未返回任务ID".into())
}

#[derive(Debug, PartialEq)]
pub(super) enum ScanEnd {
    Complete,
    Upstream,
    Window,
    Stopped,
}

/// Retain matching tasks only; unrelated account entries never enter a cache.
/// The first page keeps the proven `{page,pageSize,type}` body; a cursor
/// returned by cursor-paginated cloud deployments is echoed on later pages,
/// and a missing `list` (live API omits it for an empty account) is an empty
/// page rather than an upstream failure.
pub(super) fn scan(
    cloud: &impl Cloud,
    wanted: &std::collections::HashSet<&str>,
    mut live: impl FnMut() -> bool,
) -> (std::collections::HashMap<String, Value>, ScanEnd) {
    let mut found = std::collections::HashMap::new();
    let collect = |list: &[Value], found: &mut std::collections::HashMap<String, Value>| {
        for task in list {
            if let Some(id) = guangyapan_hash::cloud::tasks::task_id(task)
                .filter(|id| wanted.contains(id.as_str()))
            {
                found.entry(id).or_insert_with(|| task.clone());
            }
        }
    };
    let mut cursor: Option<String> = None;
    let mut page = 0u64;
    // Official Skill lookup by task ids for the common case of tracking a
    // small known set; transports without it keep the page scan below.
    let wanted_ids: Vec<String> = wanted.iter().map(|id| (*id).to_owned()).collect();
    if !wanted_ids.is_empty()
        && wanted_ids.len() <= 100
        && live()
        && let Some(result) = cloud.list_tasks_by_ids(&wanted_ids)
    {
        let Ok(data) = result else {
            return (found, ScanEnd::Upstream);
        };
        let list = guangyapan_hash::cloud::tasks::list_of(&data);
        collect(&list, &mut found);
        if found.len() == wanted.len() {
            return (found, ScanEnd::Complete);
        }
        match guangyapan_hash::cloud::tasks::continuation(&data, list.len(), 0, 100, None) {
            guangyapan_hash::cloud::tasks::Continue::Next(next) => {
                cursor = next;
                page = 1;
            }
            guangyapan_hash::cloud::tasks::Continue::Stop => {
                return (found, ScanEnd::Complete);
            }
        }
    }
    while page < 20 {
        if !live() {
            return (found, ScanEnd::Stopped);
        }
        let mut body = json!({"page":page,"pageSize":100,"type":0});
        if let Some(cursor) = cursor.as_deref() {
            body["cursor"] = json!(cursor);
        }
        let Ok(data) = cloud.post("v1/list_task", body) else {
            return (found, ScanEnd::Upstream);
        };
        let list = guangyapan_hash::cloud::tasks::list_of(&data);
        collect(&list, &mut found);
        if found.len() == wanted.len() {
            return (found, ScanEnd::Complete);
        }
        // Cursor responses follow hasMore/cursor; legacy pages use
        // total/pageSize (see `cloud::tasks::continuation`).
        match guangyapan_hash::cloud::tasks::continuation(
            &data,
            list.len(),
            page as u32,
            100,
            cursor.as_deref(),
        ) {
            guangyapan_hash::cloud::tasks::Continue::Next(next) => {
                cursor = next;
                page += 1;
            }
            guangyapan_hash::cloud::tasks::Continue::Stop => {
                return (found, ScanEnd::Complete);
            }
        }
    }
    (found, ScanEnd::Window)
}

#[cfg(test)]
pub(super) fn poll(cloud: &impl Cloud, id: &str) -> Option<Value> {
    scan(cloud, &[id].into_iter().collect(), || true)
        .0
        .remove(id)
}

pub(super) fn apply_task(job: &mut Value, task: &Value) {
    job["cloud_status"] = task["status"].clone();
    if guangyapan_hash::cloud::tasks::failed(task) {
        job["status"] = json!("failed");
        job["can_retry"] = json!(true);
        job["last_error"] = json!("云端离线失败");
        return;
    }
    // Completion follows the official status code (2, or 5 partial); a
    // placeholder `fileId` reported while the task is still running must not
    // mark the job done. Payloads without status keep the legacy fileId path.
    if !guangyapan_hash::cloud::tasks::succeeded(task) {
        return;
    }
    let Some(file_id) = task["fileId"].as_str().filter(|s| !s.is_empty()) else {
        return;
    };
    // Folder expansion and multi-file matching need the separate cloud file port.
    if task["resType"] == 2
        || task["resType"] == "2"
        || ["files", "fileList", "subfiles"]
            .iter()
            .any(|key| task[key].as_array().is_some_and(|v| !v.is_empty()))
        || job["expected_files"]
            .as_array()
            .is_some_and(|f| f.len() > 1)
    {
        return;
    }
    let Some(name) = task["fileName"].as_str().filter(|s| !s.is_empty()) else {
        return;
    };
    if super::verify::leaf(name).is_err() {
        job["status"] = json!("failed");
        job["can_retry"] = json!(true);
        job["last_error"] = json!("云端文件名无效");
        return;
    }
    let size = task["fileSize"]
        .as_u64()
        .filter(|n| *n > 0)
        .or_else(|| job["expected_files"][0]["size"].as_u64())
        .unwrap_or_default();
    job["delivered_files"] = json!([{"file_id":file_id,"file_name":name,"size":size,"res_type":1}]);
    job["status"] = json!("cloud_done");
    job["cloud_done"] = json!(true);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn client(config: Value) -> CloudClient {
        CloudClient::from_env(&config).expect("client construction performs no network access")
    }

    #[test]
    fn d75_account_transport_is_preferred_over_isolation_proxy() {
        let account = client(json!({"access_token":"access-only"}));
        assert!(account.has_credentials());
        assert!(matches!(
            select(Some(account), true).expect("account transport"),
            Transport::Account(_)
        ));
        let anonymous = client(json!({"access_token":"","refresh_token":""}));
        assert!(!anonymous.has_credentials());
        assert!(matches!(
            select(Some(anonymous), true).expect("isolation fallback"),
            Transport::Proxy(_)
        ));
        assert!(matches!(
            select(None, true).expect("isolation fallback"),
            Transport::Proxy(_)
        ));
        assert_eq!(select(None, false).err().unwrap(), NOT_LOGGED_IN);
    }

    #[test]
    fn d75_isolation_detection_requires_loopback_proxy_and_certificate() {
        assert!(isolation_proxy_value(
            Some("http://127.0.0.1:43210".into()),
            Some("ca.pem".into())
        ));
        for (proxy, ca) in [
            (None, Some("ca.pem".into())),
            (Some("http://127.0.0.1:43210".into()), None),
            (Some("http://10.0.0.2:43210".into()), Some("ca.pem".into())),
            (Some("http://127.0.0.1:0".into()), Some("ca.pem".into())),
            (
                Some("https://127.0.0.1:43210".into()),
                Some("ca.pem".into()),
            ),
            (Some("http://127.0.0.1:43210".into()), Some("".into())),
        ] {
            assert!(!isolation_proxy_value(proxy, ca));
        }
    }

    #[test]
    fn d75_account_cloud_without_runtime_returns_error_instead_of_panicking() {
        let cloud = AccountCloud::new(client(json!({
            "access_token":"secret-access-token",
            "refresh_token":"secret-refresh-token",
        })));
        let error = cloud
            .post("v1/list_task", json!({"page":0,"pageSize":100,"type":0}))
            .unwrap_err();
        assert!(error.contains("异步运行时"), "{error}");
        assert!(!error.contains("secret-access-token"));
        assert!(!error.contains("secret-refresh-token"));
    }

    #[test]
    fn d75_account_error_mapping_never_leaks_sensitive_response_text() {
        assert_eq!(safe_cloud_error(CloudError::Isolation), "云端请求失败");
        for message in [
            "magnet:?xt=urn:btih:synthetic",
            "https://api.guangyapan.com/?access_token=synthetic",
            "Bearer synthetic",
            "access_token=synthetic",
            "refresh_token=synthetic",
            "[redacted]",
            "",
        ] {
            let safe = safe_cloud_error(CloudError::Api(message.to_owned()));
            assert_eq!(safe, "云端请求失败", "{message}");
        }
        assert_eq!(
            safe_cloud_error(CloudError::Api("quota exceeded".into())),
            "quota exceeded"
        );
        assert_eq!(
            safe_cloud_error(CloudError::Unauthorized),
            "HTTP 401 Error calling cloud API"
        );
    }

    #[test]
    fn d267_default_parent_matches_legacy_cloud_add_names() {
        for name in ["来自：云添加", "来自: 云添加", "云添加", " 来自：云添加 "]
        {
            assert!(default_parent_matches(name), "{name}");
        }
        for name in ["来自云添加", "云添加任务", "Other", ""] {
            assert!(!default_parent_matches(name), "{name}");
        }
        assert_eq!(DEFAULT_PARENT_NAME, "来自：云添加");
    }

    struct ScriptedCloud {
        pages: std::cell::RefCell<Vec<Result<Value, String>>>,
        requests: std::cell::RefCell<Vec<Value>>,
    }

    impl ScriptedCloud {
        fn new(pages: Vec<Result<Value, String>>) -> Self {
            Self {
                pages: std::cell::RefCell::new(pages),
                requests: std::cell::RefCell::new(Vec::new()),
            }
        }
    }

    impl Cloud for ScriptedCloud {
        fn post(&self, endpoint: &str, body: Value) -> Result<Value, String> {
            assert_eq!(endpoint, "v1/list_task");
            self.requests.borrow_mut().push(body);
            let mut pages = self.pages.borrow_mut();
            if pages.is_empty() {
                return Ok(json!({"list": []}));
            }
            pages.remove(0)
        }
    }

    #[test]
    fn cloud_task_scan_accepts_missing_list_and_cursor_pages() {
        let wanted = ["t1"].into_iter().collect::<std::collections::HashSet<_>>();
        // Live API omits `list` for an empty account: complete, not upstream error.
        let cloud = ScriptedCloud::new(vec![Ok(json!({"statusCounts": [{}, {"status": 1}]}))]);
        let (found, end) = scan(&cloud, &wanted, || true);
        assert!(found.is_empty());
        assert_eq!(end, ScanEnd::Complete);
        assert_eq!(
            cloud.requests.borrow()[0],
            json!({"page":0,"pageSize":100,"type":0})
        );

        // Cursor continuation echoes the cloud cursor on the next request.
        let cloud = ScriptedCloud::new(vec![
            Ok(json!({"list":[{"taskId":"other","status":1}],"hasMore":true,"cursor":"c2"})),
            Ok(
                json!({"list":[{"taskId":"t1","status":2,"fileId":"f1","fileName":"a.mp4"}],"hasMore":false}),
            ),
        ]);
        let (found, end) = scan(&cloud, &wanted, || true);
        assert_eq!(end, ScanEnd::Complete);
        assert_eq!(found["t1"]["taskId"], json!("t1"));
        let requests = cloud.requests.borrow();
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[0], json!({"page":0,"pageSize":100,"type":0}));
        assert_eq!(
            requests[1],
            json!({"page":1,"pageSize":100,"type":0,"cursor":"c2"})
        );

        // A non-advancing cursor stops instead of looping.
        let cloud = ScriptedCloud::new(vec![
            Ok(json!({"list":[{"taskId":"other","status":1}],"hasMore":true,"cursor":"c2"})),
            Ok(json!({"list":[{"taskId":"other","status":1}],"hasMore":true,"cursor":"c2"})),
        ]);
        let (found, end) = scan(&cloud, &wanted, || true);
        assert!(found.is_empty());
        assert_eq!(end, ScanEnd::Complete);
        assert_eq!(cloud.requests.borrow().len(), 2);
    }

    struct LookupCloud {
        lookup: Result<Value, String>,
        looked_up: std::cell::RefCell<Vec<String>>,
        posts: std::cell::RefCell<Vec<Value>>,
        post_reply: Value,
    }

    impl Cloud for LookupCloud {
        fn post(&self, endpoint: &str, body: Value) -> Result<Value, String> {
            assert_eq!(endpoint, "v1/list_task");
            self.posts.borrow_mut().push(body);
            Ok(self.post_reply.clone())
        }

        fn list_tasks_by_ids(&self, ids: &[String]) -> Option<Result<Value, String>> {
            self.looked_up.borrow_mut().extend(ids.iter().cloned());
            Some(self.lookup.clone())
        }
    }

    #[test]
    fn cloud_task_scan_uses_official_task_ids_lookup_when_available() {
        let wanted = ["t1"].into_iter().collect::<std::collections::HashSet<_>>();
        // Lookup found the task in one call; no page scan follows.
        let cloud = LookupCloud {
            lookup: Ok(json!({
                "list": [{"taskId": "t1", "status": 2, "fileId": "f1", "fileName": "a.mp4"}],
                "hasMore": false
            })),
            looked_up: std::cell::RefCell::new(Vec::new()),
            posts: std::cell::RefCell::new(Vec::new()),
            post_reply: json!({"list": []}),
        };
        let (found, end) = scan(&cloud, &wanted, || true);
        assert_eq!(end, ScanEnd::Complete);
        assert_eq!(found["t1"]["taskId"], json!("t1"));
        assert_eq!(*cloud.looked_up.borrow(), vec!["t1".to_owned()]);
        assert!(
            cloud.posts.borrow().is_empty(),
            "lookup replaces the page scan"
        );

        // Lookup error is an upstream failure like the page scan.
        let cloud = LookupCloud {
            lookup: Err("private detail".into()),
            looked_up: std::cell::RefCell::new(Vec::new()),
            posts: std::cell::RefCell::new(Vec::new()),
            post_reply: json!({"list": []}),
        };
        let (found, end) = scan(&cloud, &wanted, || true);
        assert!(found.is_empty());
        assert_eq!(end, ScanEnd::Upstream);

        // A cursor continuation from the lookup falls through to the page scan.
        let cloud = LookupCloud {
            lookup: Ok(json!({
                "list": [{"taskId": "other", "status": 1}],
                "hasMore": true,
                "cursor": "c2"
            })),
            looked_up: std::cell::RefCell::new(Vec::new()),
            posts: std::cell::RefCell::new(Vec::new()),
            post_reply: json!({
                "list": [{"taskId": "t1", "status": 2, "fileId": "f1", "fileName": "a.mp4"}],
                "hasMore": false
            }),
        };
        let (found, end) = scan(&cloud, &wanted, || true);
        assert_eq!(end, ScanEnd::Complete);
        assert_eq!(found["t1"]["taskId"], json!("t1"));
        assert_eq!(
            cloud.posts.borrow().as_slice(),
            &[json!({"page":1,"pageSize":100,"type":0,"cursor":"c2"})]
        );
    }

    #[test]
    fn apply_task_requires_terminal_status_not_placeholder_file_id() {
        let mut job = json!({"status": "cloud_pending", "expected_files": []});
        let running = json!({"status": 1, "fileId": "placeholder", "fileName": "SNOS-334.mp4", "fileSize": 26_242_646_022_u64, "resType": 1, "errCode": "0"});
        apply_task(&mut job, &running);
        assert_eq!(
            job["status"],
            json!("cloud_pending"),
            "running task with placeholder fileId stays pending"
        );
        assert_eq!(job["can_retry"], Value::Null);

        let task = json!({"status": 2, "fileId": "f-done", "fileName": "Done.mp4", "fileSize": 10, "resType": 1});
        let mut job = json!({"status": "cloud_pending", "expected_files": []});
        apply_task(&mut job, &task);
        assert_eq!(job["status"], json!("cloud_done"));
        assert_eq!(job["delivered_files"][0]["file_id"], json!("f-done"));

        let failed_task = json!({"status": 3, "errCode": 7, "fileName": "Bad.mp4"});
        let mut job = json!({"status": "cloud_pending", "expected_files": []});
        apply_task(&mut job, &failed_task);
        assert_eq!(job["status"], json!("failed"));
        assert_eq!(job["can_retry"], json!(true));

        // Legacy payload without status keeps the fileId completion fallback.
        let legacy =
            json!({"fileId": "f-legacy", "fileName": "Legacy.mp4", "fileSize": 4, "resType": 1});
        let mut job = json!({"status": "cloud_pending", "expected_files": []});
        apply_task(&mut job, &legacy);
        assert_eq!(job["status"], json!("cloud_done"));

        // Partial completion (status 5) is terminal success.
        let partial = json!({"status": 5, "fileId": "f-partial", "fileName": "Part.mp4", "fileSize": 4, "resType": 1});
        let mut job = json!({"status": "cloud_pending", "expected_files": []});
        apply_task(&mut job, &partial);
        assert_eq!(job["status"], json!("cloud_done"));
    }

    #[test]
    fn d267_find_default_parent_uses_listing_order_and_ignores_files_and_empty_ids() {
        let entries = vec![
            json!({"fileId":"f1","fileName":"来自：云添加","resType":1}),
            json!({"fileId":"d0","fileName":"Other","resType":2}),
            json!({"fileId":"","fileName":"来自：云添加","resType":2}),
            json!({"fileId":"d1","fileName":"来自: 云添加","resType":2}),
            json!({"fileId":"d2","fileName":"云添加","resType":"2"}),
        ];
        assert_eq!(find_default_parent(&entries).as_deref(), Some("d1"));
        assert!(
            find_default_parent(&entries[..2]).is_none(),
            "a same-named file or unrelated folder is not a default parent"
        );
        // The Web UI uses `list.find`, so the first matching folder wins even
        // when the legacy exact `云添加` folder appears first.
        let ordered = vec![
            json!({"fileId":"legacy","fileName":"云添加","resType":2}),
            json!({"fileId":"canonical","fileName":"来自：云添加","resType":2}),
        ];
        assert_eq!(find_default_parent(&ordered).as_deref(), Some("legacy"));
        assert_eq!(
            find_default_parent(&[json!({"fileId":"","fileName":"云添加","resType":2})]),
            None
        );
    }
}
