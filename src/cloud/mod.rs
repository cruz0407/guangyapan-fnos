//! Async Web/CLI cloud API. Only the explicit loopback CONNECT + private CA
//! transport is enabled in this phase. No fallback to a direct connection.
//! Signed URLs stay out of logs and transfer snapshots; the explicit
//! `/api/download-url` route validates the origin before returning the legacy
//! payload. See README.md for the integration boundary.

mod account;
mod auth_flows;
mod business;
mod upload;
use account::{Persistence, Session};
use tokio::sync::Mutex;
pub use upload::{PendingUpload, UploadPlan};
pub mod contracts;
#[cfg(test)]
mod tests;

use reqwest::{
    Certificate, Client, Proxy,
    header::{AUTHORIZATION, CONTENT_TYPE, HeaderValue},
    redirect::Policy,
};
use serde_json::{Value, json};
use std::{net::SocketAddr, sync::Arc, time::Duration};
use thiserror::Error;

const API: &str = "https://api.guangyapan.com";
pub const USER_AGENT: &str = "GuangShanYun/1.0.0 Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.7339.41 Electron/38.0.0 Safari/537.36";
const MAX_RESPONSE: usize = 8 * 1024 * 1024;
const DOWNLOAD: &str = "/userres/v1/get_res_download_url";

type Result<T> = std::result::Result<T, CloudError>;

/// Never attach a reqwest error, raw upstream body, account data or URL.
#[derive(Debug, Error)]
pub enum CloudError {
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

impl CloudClient {
    /// `config` is the full config object, never a filename. No file writes.
    pub fn from_env(config: &Value) -> Result<Self> {
        let proxy = std::env::var("HTTPS_PROXY").map_err(|_| CloudError::Isolation)?;
        let addr = loopback_proxy(&proxy)?;
        let ca_path = std::env::var_os("SSL_CERT_FILE").ok_or(CloudError::Isolation)?;
        let pem = std::fs::read(ca_path).map_err(|_| CloudError::Isolation)?;
        let ca = Certificate::from_pem(&pem).map_err(|_| CloudError::Isolation)?;
        let proxy = Proxy::https(format!("http://{addr}")).map_err(|_| CloudError::Isolation)?;
        let http = Client::builder()
            .no_proxy()
            .proxy(proxy)
            .https_only(true)
            .tls_certs_only([ca])
            .redirect(Policy::none())
            .retry(reqwest::retry::never())
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(30))
            .user_agent(USER_AGENT)
            .build()
            .map_err(|_| CloudError::Transport)?;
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
        Ok(Self {
            http,
            session: Arc::new(Mutex::new(Arc::new(session))),
            persist: Arc::new(|_| Ok(())),
            device_id,
            device_id_saved: Arc::new(std::sync::atomic::AtomicBool::new(device_id_saved)),
        })
    }

    async fn send(&self, path: &'static str, content_type: &str, body: Vec<u8>) -> Result<Value> {
        let (value, session) = self.authorized(path, content_type, body).await?;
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

    pub async fn list_cloud_tasks(&self, page: u32, page_size: u32, kind: u32) -> Result<Value> {
        checked(
            self.post(
                "/cloudcollection/v1/list_task",
                json!({"page":page,"pageSize":page_size,"type":kind}),
            )
            .await?,
        )
    }

    /// Signed URL data from the cloud. The Web `/api/download-url` route
    /// validates the origin before exposing it; transfer callers keep it internal.
    pub async fn get_download_url(&self, file_id: &str) -> Result<Value> {
        let data = checked(self.post(DOWNLOAD, json!({"fileId":file_id})).await?)?;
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
        let name = name.trim();
        if name.is_empty() {
            return Ok(json!({"code":400,"msg":"文件夹名称不能为空"}));
        }
        self.post(
            "/userres/v1/file/create_dir",
            json!({"dirName":name,"name":name,"parentId":parent}),
        )
        .await
    }

    pub async fn resolve_res(&self, url: &str) -> Result<Value> {
        checked(
            self.post("/cloudcollection/v1/resolve_res", json!({"url":url.trim()}))
                .await?,
        )
    }

    pub async fn cloud_add_magnet(
        &self,
        url: &str,
        parent: &str,
        indexes: Option<&[u32]>,
        name: Option<&str>,
    ) -> Result<Value> {
        let mut body = json!({"url":url.trim(),"parentId":parent});
        if let Some(indexes) = indexes {
            body["fileIndexes"] = json!(indexes);
        }
        if let Some(name) = name.filter(|v| !v.is_empty()) {
            body["newName"] = json!(name);
        }
        self.post("/cloudcollection/v1/create_task", body).await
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
        self.cloud_add_magnet(
            &format!("magnet:?xt=urn:btih:{hash}"),
            parent,
            indexes.filter(|_| has_files),
            name,
        )
        .await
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
        Ok(project(result, &["canFlashUpload"]))
    }

    pub async fn uploaded_file(&self, task: &str) -> Result<Value> {
        let result = self
            .post(
                "/userres/v1/file/get_info_by_task_id",
                json!({"taskId":task}),
            )
            .await?;
        Ok(project(
            result,
            &["fileId", "fileName", "fileSize", "resType", "parentId"],
        ))
    }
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
