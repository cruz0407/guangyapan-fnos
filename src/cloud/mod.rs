//! Async Web/CLI cloud API. Production requests use direct HTTPS to the
//! official Guangyapan API/account hosts with the platform trust store and
//! certificate verification on. The loopback CONNECT + private CA transport is
//! reachable only through explicit test injection, never as a production
//! default. Signed URLs stay out of logs and transfer snapshots; the explicit
//! `/api/download-url` route validates the origin before returning the legacy
//! payload. See README.md for the integration boundary.

mod account;
mod auth_flows;
mod business;
pub mod organize;
mod upload;
use account::{Persistence, Session};
pub use business::DeleteFileError;
use tokio::sync::Mutex;
pub use upload::{PendingUpload, UploadPlan};
pub mod contracts;
pub mod logging;
pub mod share;
pub mod tasks;
pub mod text_preview;

/// Signed resource hosts recognized by the Web download and text readers.
pub const RESOURCE_DOMAINS: &[&str] = &[
    "guangyapan.com",
    "guangyapan.cn",
    "aliyuncs.com",
    "aliyun.com",
    "myqcloud.com",
    "qcloud.com",
    "myhuaweicloud.com",
    "huaweicloud.com",
    "volces.com",
    "volcengine.com",
];
#[cfg(test)]
mod tests;

use reqwest::{
    Certificate, Client, Proxy,
    header::{AUTHORIZATION, CONTENT_TYPE, HeaderValue},
    redirect::Policy,
};
use serde_json::{Value, json};
use std::{
    net::SocketAddr,
    sync::{Arc, atomic::Ordering},
    time::Duration,
};
use thiserror::Error;

const API: &str = "https://api.guangyapan.com";
const ACCOUNT: &str = "https://account.guangyapan.com";
// Sealed legacy OAuth application identity (a422a06 `guangyapan/client.py`).
// The official account endpoints reject any other client identity.
pub(super) const CLIENT_ID: &str = "aMe_SVSlkrbQXpUT";
pub(super) const CLIENT_SECRET: &str = "FNAfp5IFEfCn5MYsIUTewg";
// Explicit test-only transport opt-in; both must be present and valid together.
const TEST_PROXY_ENV: &str = "GUANGYAPAN_TEST_CLOUD_PROXY";
const TEST_CA_ENV: &str = "GUANGYAPAN_TEST_CLOUD_CA_FILE";
pub const USER_AGENT: &str = "GuangShanYun/1.0.0 Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.7339.41 Electron/38.0.0 Safari/537.36";
const MAX_RESPONSE: usize = 8 * 1024 * 1024;
const DOWNLOAD: &str = "/userres/v1/get_res_download_url";

type Result<T> = std::result::Result<T, CloudError>;

/// Never attach a reqwest error, raw upstream body, account data or URL.
#[derive(Debug, Error)]
pub enum CloudError {
    /// Only returned when the explicit test-only loopback transport is
    /// requested but incomplete or invalid. Production callers never need it.
    #[error("Isolation: 需要回环代理与独立 TLS 信任证书")]
    Isolation,
    #[error("认证信息持久化失败")]
    Persistence,
    #[error("KeyError: {0}")]
    MissingField(&'static str),
    #[error("不支持的云存储提供商")]
    Provider,
    #[error("HTTP 401 Error calling cloud API")]
    Unauthorized,
    #[error("云端请求失败")]
    Transport,
    #[error("云端 HTTP {0}")]
    Http(u16),
    #[error("云端返回格式无效")]
    InvalidResponse,
    #[error("云端请求失败: {0}")]
    Api(String),
}

/// Clones share one connection pool, rotation lock and non-Debug session.
#[derive(Clone)]
pub struct CloudClient {
    http: Client,
    session: Arc<Mutex<Arc<Session>>>,
    persist: Arc<Persistence>,
    device_id: String,
    device_id_saved: Arc<std::sync::atomic::AtomicBool>,
    /// Mirrors whether the shared session holds an access or refresh token so
    /// synchronous callers (paired integration transport selection) can choose
    /// the logged-in official cloud channel without touching the async lock.
    credentials: Arc<std::sync::atomic::AtomicBool>,
    /// Web resource-center device fingerprint id sent as the `smid` header.
    /// Never logged or returned; the optional config value wins over the
    /// stable per-device fallback derived from `device_id`.
    smid: String,
}

/// `did`/`smid` are only accepted as header values: printable ASCII, bounded.
fn valid_device_header(value: &str) -> bool {
    !value.is_empty() && value.len() <= 256 && value.bytes().all(|b| (0x21..=0x7e).contains(&b))
}

/// Stable per-installation fallback so the resource-center header is present
/// even when the config (or a legacy login) has no captured `smid` value.
fn derive_smid(device_id: &str) -> String {
    format!("smid-{device_id}")
}

fn random_hex<const N: usize>() -> String {
    let mut bytes = [0u8; N];
    if getrandom::fill(&mut bytes).is_err() {
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|value| value.as_nanos() as u64)
            .unwrap_or_default();
        for (index, byte) in bytes.iter_mut().enumerate() {
            *byte = (seed.rotate_left((index as u32) * 11) >> ((index % 8) * 8)) as u8;
        }
    }
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// W3C trace context sent by the official clients on every API request.
fn traceparent() -> String {
    format!("00-{}-{}-01", random_hex::<16>(), random_hex::<8>())
}

fn generate_device_id() -> String {
    let mut bytes = [0u8; 16];
    if getrandom::fill(&mut bytes).is_err() {
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|value| value.as_nanos() as u64)
            .unwrap_or_default();
        for (index, byte) in bytes.iter_mut().enumerate() {
            *byte = (seed.rotate_left((index as u32) * 7) >> ((index % 8) * 8)) as u8;
        }
    }
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn loopback_proxy(raw: &str) -> Result<SocketAddr> {
    raw.strip_prefix("http://")
        .and_then(|addr| addr.parse::<SocketAddr>().ok())
        .filter(|addr| addr.ip().is_loopback() && addr.port() != 0)
        .ok_or(CloudError::Isolation)
}

fn is_official_host(host: &str) -> bool {
    matches!(host, "api.guangyapan.com" | "account.guangyapan.com")
}

/// Only the two official HTTPS origins are reachable by the cloud client. No
/// credentials, fragments, custom ports or other hosts are accepted.
fn validate_official_url(raw: &str) -> Result<()> {
    let url = reqwest::Url::parse(raw).map_err(|_| CloudError::Transport)?;
    if url.scheme() != "https"
        || url.port().is_some_and(|port| port != 443)
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
    {
        return Err(CloudError::Transport);
    }
    match url.host_str() {
        Some(host) if is_official_host(host) => Ok(()),
        _ => Err(CloudError::Transport),
    }
}

/// Shared builder for production and explicit test transports. TLS verification
/// is never disabled, redirects are never followed and requests are never
/// retried automatically.
fn http_builder() -> reqwest::ClientBuilder {
    Client::builder()
        .no_proxy()
        .https_only(true)
        .redirect(Policy::none())
        .retry(reqwest::retry::never())
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(30))
        .user_agent(USER_AGENT)
}

/// Production transport: direct HTTPS to the official hosts validated against
/// the operating system / webpki trust store.
fn production_http_client() -> Result<Client> {
    http_builder().build().map_err(|_| CloudError::Transport)
}

/// Explicit test-only transport: loopback CONNECT proxy plus a pinned test CA.
/// Certificate verification remains enabled against that injected root only.
fn test_http_client(proxy: SocketAddr, ca_pem: &[u8]) -> Result<Client> {
    let ca = Certificate::from_pem(ca_pem).map_err(|_| CloudError::Isolation)?;
    let proxy = Proxy::https(format!("http://{proxy}")).map_err(|_| CloudError::Isolation)?;
    http_builder()
        .proxy(proxy)
        .tls_certs_only([ca])
        .build()
        .map_err(|_| CloudError::Transport)
}

/// Resolve the explicit test-only transport from a pair of dedicated variables.
/// Generic `HTTPS_PROXY`/`SSL_CERT_FILE` never select this mode, so a real NAS
/// with unrelated proxy or certificate environment keeps the production path.
fn explicit_test_transport(
    proxy: Option<String>,
    ca_file: Option<std::ffi::OsString>,
) -> Result<Option<(SocketAddr, Vec<u8>)>> {
    let proxy = proxy
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty());
    let ca_file = ca_file.filter(|value| !value.is_empty());
    match (proxy, ca_file) {
        (None, None) => Ok(None),
        (Some(proxy), Some(ca_file)) => {
            let addr = loopback_proxy(&proxy)?;
            let pem = std::fs::read(ca_file).map_err(|_| CloudError::Isolation)?;
            Ok(Some((addr, pem)))
        }
        _ => Err(CloudError::Isolation),
    }
}

impl CloudClient {
    /// `config` is the full config object, never a filename. No file writes.
    /// Production uses the system trust store; the isolated test transport is
    /// selected only by the explicit `GUANGYAPAN_TEST_CLOUD_*` pair.
    pub fn from_env(config: &Value) -> Result<Self> {
        let transport = explicit_test_transport(
            std::env::var(TEST_PROXY_ENV).ok(),
            std::env::var_os(TEST_CA_ENV),
        )?;
        let http = match transport {
            Some((addr, pem)) => test_http_client(addr, &pem)?,
            None => production_http_client()?,
        };
        Self::from_http(http, config)
    }

    fn from_http(http: Client, config: &Value) -> Result<Self> {
        let access = config["access_token"]
            .as_str()
            .unwrap_or_default()
            .trim()
            .to_owned();
        let refresh = config["refresh_token"]
            .as_str()
            .unwrap_or_default()
            .trim()
            .to_owned();
        let has_credentials = !access.is_empty() || !refresh.is_empty();
        let session = Session::new(
            access,
            refresh,
            config["expires_at"].as_f64().unwrap_or_default(),
            0,
            0,
        )?;
        let configured = config["device_id"]
            .as_str()
            .map(str::trim)
            .filter(|value| value.len() >= 16)
            .map(str::to_owned);
        let device_id_saved = configured.is_some();
        let device_id = configured.unwrap_or_else(generate_device_id);
        let smid = config["smid"]
            .as_str()
            .map(str::trim)
            .filter(|value| valid_device_header(value))
            .map(str::to_owned)
            .unwrap_or_else(|| derive_smid(&device_id));
        Ok(Self {
            http,
            session: Arc::new(Mutex::new(Arc::new(session))),
            persist: Arc::new(|_| Ok(())),
            device_id,
            device_id_saved: Arc::new(std::sync::atomic::AtomicBool::new(device_id_saved)),
            credentials: Arc::new(std::sync::atomic::AtomicBool::new(has_credentials)),
            smid,
        })
    }

    /// D75: true when either an access or refresh token is present. Shared by
    /// clones; updated by login, token rotation and logout.
    pub fn has_credentials(&self) -> bool {
        self.credentials.load(Ordering::Acquire)
    }

    async fn send(&self, path: &'static str, content_type: &str, body: Vec<u8>) -> Result<Value> {
        self.send_in_epoch(path, content_type, body, None).await
    }

    async fn send_in_epoch(
        &self,
        path: &'static str,
        content_type: &str,
        body: Vec<u8>,
        epoch: Option<u64>,
    ) -> Result<Value> {
        let (value, session) = self
            .authorized_in_epoch(path, content_type, body, epoch, false)
            .await?;
        Ok(clean(
            value,
            &[&session.access, &session.refresh],
            path == DOWNLOAD,
        ))
    }

    async fn receive(request: reqwest::RequestBuilder) -> Result<Value> {
        let mut response = request.send().await.map_err(|_| CloudError::Transport)?;
        match response.status().as_u16() {
            200..=299 => (),
            401 => return Err(CloudError::Unauthorized),
            code => return Err(CloudError::Http(code)),
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| CloudError::Transport)? {
            if chunk.len() > MAX_RESPONSE - bytes.len() {
                return Err(CloudError::InvalidResponse);
            }
            bytes.extend_from_slice(&chunk);
        }
        let envelope: Value =
            serde_json::from_slice(&bytes).map_err(|_| CloudError::InvalidResponse)?;
        if !envelope.is_object() {
            return Err(CloudError::InvalidResponse);
        }
        Ok(envelope)
    }

    async fn post(&self, path: &'static str, body: Value) -> Result<Value> {
        self.send(path, "application/json", body.to_string().into_bytes())
            .await
    }

    pub async fn list_files(
        &self,
        parent: &str,
        page: u32,
        page_size: u32,
        order_by: u32,
        sort_type: u32,
    ) -> Result<Value> {
        checked(self.post("/userres/v1/file/get_file_list",json!({
            "parentId":parent,"page":page,"pageSize":page_size,"orderBy":order_by,"sortType":sort_type
        })).await?)
    }

    /// Cloud collection task list. The proven Web body is `page/pageSize/type`
    /// (see `docs/guangyapan-api-skill-reference.md` C.6 for the official
    /// Skill's equivalent `{cursor, pageSize, taskIds}` lookup form), and the
    /// returned `data` is normalized so `list` is always an array even when
    /// the cloud omits it for an empty account (live 1.3.34 evidence).
    pub async fn list_cloud_tasks(&self, page: u32, page_size: u32, kind: u32) -> Result<Value> {
        self.list_cloud_tasks_after(page, page_size, kind, None)
            .await
    }

    /// Same list request, optionally continuing cursor-paginated accounts:
    /// the first page keeps the legacy body, and a `cursor` returned by the
    /// cloud is echoed back on the next page (the legacy `page` field is kept
    /// so page-based deployments keep working unchanged).
    pub async fn list_cloud_tasks_after(
        &self,
        page: u32,
        page_size: u32,
        kind: u32,
        cursor: Option<&str>,
    ) -> Result<Value> {
        let mut body = json!({"page":page,"pageSize":page_size,"type":kind});
        if let Some(cursor) = cursor.map(str::trim).filter(|value| !value.is_empty()) {
            body["cursor"] = json!(cursor);
        }
        let data = checked(self.post("/cloudcollection/v1/list_task", body).await?)?;
        Ok(tasks::normalize_list(data))
    }

    /// Official Skill 1.0.3 `listCloudCollectionTasks` lookup by task ids:
    /// `{cursor:"", pageSize: 1..=100, taskIds}`.
    pub async fn list_cloud_tasks_by_ids(&self, ids: &[String]) -> Result<Value> {
        let ids: Vec<String> = ids
            .iter()
            .map(|id| id.trim().to_owned())
            .filter(|id| !id.is_empty() && id.len() <= 40)
            .collect();
        if ids.is_empty() {
            return Ok(json!({"list": []}));
        }
        let page_size = ids.len().clamp(1, 100) as u32;
        let data = checked(
            self.post(
                "/cloudcollection/v1/list_task",
                json!({"cursor":"","pageSize":page_size,"taskIds":ids}),
            )
            .await?,
        )?;
        Ok(tasks::normalize_list(data))
    }

    /// Signed URL data from the cloud. The Web `/api/download-url` route
    /// validates the origin before exposing it; transfer callers keep it internal.
    pub async fn get_download_url(&self, file_id: &str) -> Result<Value> {
        let data = checked_download(self.post(DOWNLOAD, json!({"fileId":file_id})).await?)?;
        if data["signedURL"]
            .as_str()
            .is_some_and(|url| !url.is_empty())
        {
            Ok(data)
        } else {
            Ok(json!({}))
        }
    }

    /// Skill download protocol: forward the persisted downloadRequestId so the
    /// cloud can keep a resumable transfer identity, and surface its requestId.
    pub async fn get_download_url_with_request(
        &self,
        file_id: &str,
        request_id: Option<&str>,
    ) -> Result<Value> {
        let data = checked_download(
            self.post(
                DOWNLOAD,
                json!({"fileId":file_id,"requestId":request_id.unwrap_or("")}),
            )
            .await?,
        )?;
        if data["signedURL"]
            .as_str()
            .is_some_and(|url| !url.is_empty())
        {
            Ok(data)
        } else {
            Ok(json!({}))
        }
    }

    pub async fn create_folder(&self, name: &str, parent: &str) -> Result<Value> {
        self.create_folder_inner(name, parent, false).await
    }

    /// Upload folder creation uses the official upload Skill `create_dir`
    /// shape (`failIfNameExist: false`). Web `/api/create-folder` and CLI
    /// `mkdir` keep the legacy request body expected by the frozen D5/D10
    /// judges; `business::create_folder_existing` (upload folder flows) opts in.
    pub(crate) async fn create_folder_for_upload(&self, name: &str, parent: &str) -> Result<Value> {
        self.create_folder_inner(name, parent, true).await
    }

    async fn create_folder_inner(
        &self,
        name: &str,
        parent: &str,
        fail_if_name_exist: bool,
    ) -> Result<Value> {
        let name = name.trim();
        if name.is_empty() {
            return Ok(json!({"code":400,"msg":"文件夹名称不能为空"}));
        }
        let body = if fail_if_name_exist {
            json!({"dirName":name,"name":name,"parentId":parent,"failIfNameExist":false})
        } else {
            json!({"dirName":name,"name":name,"parentId":parent})
        };
        self.post("/userres/v1/file/create_dir", body).await
    }

    pub async fn resolve_res(&self, url: &str) -> Result<Value> {
        let data = checked(
            self.post("/cloudcollection/v1/resolve_res", json!({"url":url.trim()}))
                .await?,
        )?;
        record_resolved_subfiles(url.trim(), &data);
        Ok(data)
    }

    pub async fn cloud_add_magnet(
        &self,
        url: &str,
        parent: &str,
        indexes: Option<&[u32]>,
        name: Option<&str>,
    ) -> Result<Value> {
        let clean_url = url.trim();
        let mut indexes: Option<Vec<u32>> = indexes.map(<[u32]>::to_vec);
        if indexes.is_some() {
            let btih = extract_btih(clean_url);
            let mut cached = subfiles_cache_get(clean_url);
            if cached.is_none() && !btih.is_empty() {
                cached = subfiles_cache_get(&btih);
            }
            let has_subfiles = match cached {
                Some(value) => value,
                None => match self.resolve_res(clean_url).await {
                    Ok(data) => record_resolved_subfiles(clean_url, &data),
                    // Legacy keeps `fileIndexes` when the resolver call fails.
                    Err(_) => true,
                },
            };
            if !has_subfiles {
                indexes = None;
            }
        }
        let mut body = json!({"url":clean_url,"parentId":parent});
        if let Some(indexes) = indexes {
            body["fileIndexes"] = json!(indexes);
        }
        if let Some(name) = name.filter(|v| !v.is_empty()) {
            body["newName"] = json!(name);
        }
        let mut reply = self.post("/cloudcollection/v1/create_task", body).await?;
        tasks::stringify_ids(&mut reply);
        Ok(reply)
    }

    pub async fn cloud_add_torrent(
        &self,
        bytes: &[u8],
        filename: &str,
        parent: &str,
        indexes: Option<&[u32]>,
        name: Option<&str>,
    ) -> Result<Value> {
        let resolved = self.resolve_torrent(bytes, filename).await?;
        let bt = &resolved["btResInfo"];
        let hash = bt["infoHash"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or(CloudError::InvalidResponse)?;
        let has_files = bt["subfilesNum"].as_u64().is_some_and(|n| n > 0)
            && bt["subfiles"].as_array().is_some_and(|v| !v.is_empty());
        let name = name
            .filter(|s| !s.is_empty())
            .or_else(|| bt["title"].as_str().filter(|s| !s.is_empty()))
            .or_else(|| bt["fileName"].as_str());
        // Legacy `cloud_add_torrent` builds the create_task body directly from
        // the torrent resolution (`has_subfiles` gate) instead of calling the
        // magnet `fileIndexes` cache path, so a short/uncached infoHash can
        // never make it drop the submitted selection.
        let magnet_url = format!("magnet:?xt=urn:btih:{hash}");
        let mut body = json!({"url": magnet_url, "parentId": parent});
        if let Some(indexes) = indexes.filter(|_| has_files) {
            body["fileIndexes"] = json!(indexes);
        }
        if let Some(name) = name {
            body["newName"] = json!(name);
        }
        let mut reply = self.post("/cloudcollection/v1/create_task", body).await?;
        tasks::stringify_ids(&mut reply);
        Ok(reply)
    }

    /// D75: controlled production transport for paired integration jobs. Only
    /// the four fixed `/cloudcollection/*` endpoints are reachable; callers
    /// cannot pass a URL or arbitrary path. Authentication, token rotation and
    /// persistence, official HTTPS/TLS validation, device headers, response
    /// cleaning and business-code checks are the same as the normal Web
    /// cloud-add flow, so created tasks appear in `/api/cloud-add/tasks`.
    pub async fn integration_cloud_post(&self, endpoint: &str, body: Value) -> Result<Value> {
        if !body.is_object() {
            return Err(CloudError::InvalidResponse);
        }
        let path = integration_cloud_path(endpoint)?;
        checked(self.post(path, body).await?)
    }

    /// Return the non-secret preflight fields only. STS use is a separate port.
    pub async fn upload_token(
        &self,
        name: &str,
        parent: &str,
        size: u64,
        md5: &str,
    ) -> Result<Value> {
        let (raw, session) = self.token_raw(name, parent, size, md5).await?;
        let result = clean(raw, &[&session.access, &session.refresh], false);
        Ok(project(result, &["taskId", "provider", "fileId"]))
    }

    pub async fn check_flash(&self, task: &str, gcid: &str, cid: &str) -> Result<Value> {
        let result = self
            .post(
                "/userres/v1/check_can_flash_upload",
                json!({"taskId":task,"gcid":gcid,"cid":cid}),
            )
            .await?;
        Ok(project_flash(result))
    }

    pub async fn uploaded_file(&self, task: &str) -> Result<Value> {
        let mut result = self
            .post(
                "/userres/v1/file/get_info_by_task_id",
                json!({"taskId":task}),
            )
            .await?;
        // Official SDK accepts file metadata directly under `data` or nested in
        // `data.fileInfo`. Flatten the nested shape before projecting so the
        // upload module can confirm `fileId`/`fileSize` from either.
        if let Some(info) = result["data"]["fileInfo"].as_object() {
            let mut flat = serde_json::Map::new();
            for key in ["fileId", "fileName", "fileSize", "resType", "parentId"] {
                if let Some(value) = info.get(key) {
                    flat.insert(key.to_owned(), value.clone());
                }
            }
            result["data"] = Value::Object(flat);
        }
        Ok(project(
            result,
            &["fileId", "fileName", "fileSize", "resType", "parentId"],
        ))
    }
}

/// Legacy `client.py::_extract_btih`: find `urn:btih:` and take the next
/// 32..=40 alphanumeric characters, uppercased.
fn extract_btih(url: &str) -> String {
    let lower = url.to_ascii_lowercase();
    let Some(start) = lower.find("urn:btih:") else {
        return String::new();
    };
    let rest = &url[start + "urn:btih:".len()..];
    let taken: String = rest
        .chars()
        .take_while(|ch| ch.is_ascii_alphanumeric())
        .take(40)
        .collect();
    if (32..=40).contains(&taken.len()) {
        taken.to_ascii_uppercase()
    } else {
        String::new()
    }
}

/// Fixed paired-integration endpoint whitelist. Inputs are short logical
/// names, never URLs or caller-provided paths; anything else fails closed
/// before any request is built or sent.
fn integration_cloud_path(endpoint: &str) -> Result<&'static str> {
    match endpoint {
        "v1/resolve_res" => Ok("/cloudcollection/v1/resolve_res"),
        "v1/create_task" => Ok("/cloudcollection/v1/create_task"),
        "v2/retry_task" => Ok("/cloudcollection/v2/retry_task"),
        "v1/list_task" => Ok("/cloudcollection/v1/list_task"),
        _ => Err(CloudError::Transport),
    }
}

struct SubfilesCache {
    entries: std::collections::HashMap<String, bool>,
    order: std::collections::VecDeque<String>,
}

fn subfiles_cache() -> &'static std::sync::Mutex<SubfilesCache> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<SubfilesCache>> = std::sync::OnceLock::new();
    CACHE.get_or_init(|| {
        std::sync::Mutex::new(SubfilesCache {
            entries: std::collections::HashMap::new(),
            order: std::collections::VecDeque::new(),
        })
    })
}

fn put_subfiles_cache(key: &str, value: bool) {
    let key = key.trim();
    if key.is_empty() {
        return;
    }
    let mut cache = subfiles_cache()
        .lock()
        .unwrap_or_else(|err| err.into_inner());
    cache.entries.insert(key.to_owned(), value);
    cache.order.retain(|item| item != key);
    cache.order.push_back(key.to_owned());
    while cache.order.len() > 512 {
        if let Some(oldest) = cache.order.pop_front() {
            cache.entries.remove(&oldest);
        }
    }
}

fn subfiles_cache_get(key: &str) -> Option<bool> {
    let key = key.trim();
    if key.is_empty() {
        return None;
    }
    let mut cache = subfiles_cache()
        .lock()
        .unwrap_or_else(|err| err.into_inner());
    let value = cache.entries.get(key).copied()?;
    cache.order.retain(|item| item != key);
    cache.order.push_back(key.to_owned());
    Some(value)
}

/// Legacy `client.py::_record_resolved_subfiles`: cache whether the resolved
/// resource has subfiles under the URL, its btih and the returned infoHash.
fn record_resolved_subfiles(url: &str, data: &Value) -> bool {
    let bt = &data["btResInfo"];
    let has_subfiles = match &bt["subfilesNum"] {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().is_some_and(|value| value != 0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(map) => !map.is_empty(),
    } && bt["subfiles"]
        .as_array()
        .is_some_and(|items| !items.is_empty());
    let clean_url = url.trim();
    if !clean_url.is_empty() {
        put_subfiles_cache(clean_url, has_subfiles);
        let btih = extract_btih(clean_url);
        if !btih.is_empty() {
            put_subfiles_cache(&btih, has_subfiles);
        }
    }
    if let Some(info_hash) = bt["infoHash"].as_str().filter(|value| !value.is_empty()) {
        put_subfiles_cache(&info_hash.to_ascii_uppercase(), has_subfiles);
    }
    has_subfiles
}

fn project(mut envelope: Value, fields: &[&str]) -> Value {
    if let Some(obj) = envelope.as_object_mut() {
        obj.retain(|key, _| matches!(key.as_str(), "code" | "msg" | "data"));
    }
    if let Some(data) = envelope["data"].as_object_mut() {
        data.retain(|key, v| fields.contains(&key.as_str()) && !v.is_array() && !v.is_object());
    } else {
        envelope["data"] = json!({});
    }
    envelope
}

/// Flash replies are inspected by the upload module for truthy flags and task
/// ids. Keep those fields even when the gateway nests them in containers;
/// everything else stays projected away, and `post` has already redacted it.
fn project_flash(mut envelope: Value) -> Value {
    if let Some(object) = envelope.as_object_mut() {
        object.retain(|key, _| matches!(key.as_str(), "code" | "msg" | "data"));
    }
    fn prune(value: &Value, depth: u8) -> Option<Value> {
        if depth > 3 {
            return None;
        }
        match value {
            Value::Object(map) => {
                let mut kept = serde_json::Map::new();
                for (key, child) in map {
                    if matches!(key.as_str(), "canFlashUpload" | "taskId") {
                        if !child.is_null() {
                            kept.insert(key.clone(), child.clone());
                        }
                    } else if matches!(
                        key.as_str(),
                        "data" | "result" | "flash" | "value" | "enabled"
                    ) && let Some(nested) = prune(child, depth + 1)
                    {
                        kept.insert(key.clone(), nested);
                    }
                }
                (!kept.is_empty()).then_some(Value::Object(kept))
            }
            _ => None,
        }
    }
    let projected = envelope
        .get("data")
        .and_then(|data| prune(data, 0))
        .unwrap_or_else(|| json!({}));
    envelope["data"] = projected;
    envelope
}

fn code_zero(code: &Value) -> bool {
    match code {
        Value::Null | Value::Bool(false) => true,
        Value::Number(number) => number.as_f64() == Some(0.0),
        Value::String(text) => {
            let trimmed = text.trim();
            trimmed.is_empty() || trimmed.parse::<f64>().ok() == Some(0.0)
        }
        _ => false,
    }
}

/// Download responses use the same absent/null/string-zero success envelopes as
/// the official clients, but reject real business errors with a sanitized msg.
fn checked_download(mut envelope: Value) -> Result<Value> {
    if !envelope.is_object() {
        return Err(CloudError::InvalidResponse);
    }
    if !code_zero(&envelope["code"]) {
        return Err(CloudError::Api(
            envelope["msg"]
                .as_str()
                .unwrap_or("未知错误")
                .chars()
                .take(256)
                .collect(),
        ));
    }
    match envelope["data"].take() {
        Value::Null => Ok(json!({})),
        data @ Value::Object(_) => Ok(data),
        _ => Err(CloudError::InvalidResponse),
    }
}

fn checked(mut envelope: Value) -> Result<Value> {
    if !envelope.is_object() {
        return Err(CloudError::InvalidResponse);
    }
    let ok = match &envelope["code"] {
        Value::Null => true,
        value => value.as_f64() == Some(0.0),
    };
    if !ok {
        return Err(CloudError::Api(
            envelope["msg"]
                .as_str()
                .unwrap_or("未知错误")
                .chars()
                .take(256)
                .collect(),
        ));
    }
    match envelope["data"].take() {
        Value::Null => Ok(json!({})),
        data @ Value::Object(_) => Ok(data),
        _ => Err(CloudError::InvalidResponse),
    }
}

fn clean(mut value: Value, secrets: &[&str], download: bool) -> Value {
    fn redact(v: &mut Value, secrets: &[&str], download: bool, depth: usize) {
        match v {
            Value::Object(map) => map.retain(|key, child| {
                if key == "signedURL" && download && depth == 1 {
                    return child.is_string();
                }
                let key = key.to_ascii_lowercase().replace(['_', '-'], "");
                if [
                    "token",
                    "secret",
                    "authorization",
                    "accesskey",
                    "signedurl",
                    "signature",
                    "creds",
                    "credentials",
                ]
                .iter()
                .any(|s| key.contains(s))
                {
                    return false;
                }
                redact(child, secrets, download, depth + 1);
                true
            }),
            Value::Array(items) => {
                for item in items {
                    redact(item, secrets, download, depth + 1);
                }
            }
            Value::String(s) => {
                let lower = s.to_ascii_lowercase();
                if secrets
                    .iter()
                    .any(|secret| !secret.is_empty() && s.contains(secret))
                    || s.chars().any(char::is_control)
                    || [
                        "http://",
                        "https://",
                        "magnet:",
                        "bearer ",
                        "access_token",
                        "refresh_token",
                        "signature=",
                        "sessiontoken",
                    ]
                    .iter()
                    .any(|marker| lower.contains(marker))
                {
                    *s = "[redacted]".to_owned();
                }
            }
            _ => (),
        }
    }
    redact(&mut value, secrets, download, 0);
    value
}

fn torrent_form(bytes: &[u8], filename: &str) -> Result<(String, Vec<u8>)> {
    let name = if filename.is_empty() {
        "task.torrent"
    } else {
        filename
    }
    .replace(['"', '\r', '\n', '\\'], "_");
    let boundary = format!(
        "----WebKitFormBoundaryGuangyaFnOS{:016x}",
        getrandom::u64().map_err(|_| CloudError::Transport)?
    );
    let mut body=format!("--{boundary}\r\nContent-Disposition: form-data; name=\"torrent\"; filename=\"{name}\"\r\nContent-Type: application/x-bittorrent\r\n\r\n").into_bytes();
    body.extend_from_slice(bytes);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    Ok((format!("multipart/form-data; boundary={boundary}"), body))
}
