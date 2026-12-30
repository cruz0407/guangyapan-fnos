//! Remaining cloud business Web routes (file/user/trash/offline tasks) and the
//! upload task layer wired onto the shared cloud/upload ports.
use super::{
    AppState, effective_download_dir, error_json, is_authenticated, json_response, lock_config,
    parse_body, unauthorized_response, value_to_text,
};
use axum::Extension;
use axum::Router;
use axum::body::Bytes;
use axum::extract::rejection::BytesRejection;
use axum::extract::{DefaultBodyLimit, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::Response;
use axum::routing::{get, post};
use guangyapan_hash::cloud::organize::Action as FileAction;
use guangyapan_hash::cloud::{CloudClient, DeleteFileError, logging};
use guangyapan_hash::hash::CancelToken;
use guangyapan_hash::local_admin::LogStore;
use guangyapan_hash::strm::sanitize_cloud_folder_name;
use guangyapan_hash::upload::{self, Progress};
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::net::IpAddr;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// G-11 layered body limits mirroring legacy `_read_json_body` defaults.
const JSON_BODY_LIMIT: usize = 10 * 1024 * 1024;
const INIT_BROWSER_LIMIT: usize = 32 * 1024 * 1024;
const TORRENT_LIMIT: usize = 50 * 1024 * 1024;
/// Multipart uploads keep the existing memory-bounded 60 MiB ceiling (JSON
/// routes are now 10 MiB / init-browser 32 MiB) so real uploads are not hit by
/// the legacy JSON cap.
const MULTIPART_BODY_LIMIT: usize = 60 * 1024 * 1024;

pub(super) fn routes(
    runtime: Arc<super::strm_routes::StrmRuntime>,
    uploads: Arc<UploadRuntime>,
) -> Router<Arc<AppState>> {
    let json_routes = Router::new()
        .route("/api/user", get(get_user))
        .route("/api/account/rights", get(get_account_rights))
        .route("/api/files", get(get_files))
        .route("/api/files/search", get(get_files_search))
        .route("/api/trash", get(get_trash))
        .route("/api/download-url", get(get_download_url))
        .route(
            "/api/files/text",
            post(post_file_text).layer(DefaultBodyLimit::max(8192)),
        )
        .route("/api/cloud-add/tasks", get(get_cloud_tasks))
        .route("/api/cloud-add/magnet", post(post_magnet))
        .route("/api/cloud-add/clear-finished", post(post_clear_finished))
        .route("/api/cloud-add/delete", post(post_cloud_delete))
        .route("/api/cloud-add/retry", post(post_cloud_retry))
        .route("/api/cloud-add/pause", post(post_cloud_pause))
        .route("/api/create-folder", post(post_create_folder))
        .route("/api/files/move", post(post_move))
        .route(
            "/api/files/rename",
            post(post_organize).layer(Extension(FileAction::Rename)),
        )
        .route(
            "/api/files/copy",
            post(post_organize).layer(Extension(FileAction::Copy)),
        )
        .route(
            "/api/files/detail",
            post(post_organize).layer(Extension(FileAction::Detail)),
        )
        .route(
            "/api/files/copy-status",
            post(post_organize).layer(Extension(FileAction::CopyStatus)),
        )
        .route("/api/delete-file", post(post_delete_file))
        .route("/api/trash/restore", post(post_trash_restore))
        .route("/api/trash/delete", post(post_trash_delete))
        .route("/api/trash/clear", post(post_trash_clear))
        .route("/api/upload/status", get(get_upload_status))
        .route("/api/upload/folder/status", get(get_upload_status))
        .route("/api/transfers/summary", get(get_transfers_summary))
        .route("/api/transfers/uploads", get(get_upload_tasks))
        .route("/api/upload/tasks", get(get_upload_tasks))
        .route("/api/upload/cancel", post(post_upload_cancel))
        .route("/api/transfers/upload-cancel", post(post_upload_cancel))
        .route("/api/upload/clear-completed", post(post_upload_clear))
        .route("/api/transfers/upload-clear", post(post_upload_clear))
        .route("/api/upload/folder", post(post_upload_folder))
        .route(
            "/api/upload/folder/finish-browser",
            post(post_upload_browser_finish),
        )
        .layer(DefaultBodyLimit::max(JSON_BODY_LIMIT));
    // Legacy `/api/cloud-add/resolve` accepts 50 MiB torrent multipart bodies
    // (JSON branch is still capped at 10 MiB inside the handler).
    let resolve_routes = Router::new()
        .route("/api/cloud-add/resolve", post(post_resolve))
        .layer(DefaultBodyLimit::max(TORRENT_LIMIT));
    let torrent_routes = Router::new()
        .route("/api/cloud-add/torrent", post(post_torrent))
        .layer(DefaultBodyLimit::max(TORRENT_LIMIT));
    let init_routes = Router::new()
        .route(
            "/api/upload/folder/init-browser",
            post(post_upload_browser_init),
        )
        .layer(DefaultBodyLimit::max(INIT_BROWSER_LIMIT));
    let upload_routes = Router::new()
        .route("/api/upload", post(post_upload))
        .route(
            "/api/upload/folder/browser-file",
            post(post_upload_browser_file),
        )
        .layer(DefaultBodyLimit::max(MULTIPART_BODY_LIMIT));
    Router::new()
        .route(
            "/api/share/{action}",
            post(post_share).layer(DefaultBodyLimit::max(65536)),
        )
        .merge(json_routes)
        .merge(resolve_routes)
        .merge(torrent_routes)
        .merge(init_routes)
        .merge(upload_routes)
        .layer(Extension(uploads))
        .layer(Extension(runtime))
}

fn declared_length(headers: &HeaderMap) -> Option<u64> {
    headers
        .get(header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.trim().parse::<u64>().ok())
}

fn json_too_large(bytes: u64) -> Response {
    error_json(
        StatusCode::BAD_REQUEST,
        &format!("请求格式无效: JSON 请求体超出限制 ({bytes} bytes)"),
    )
}

fn json_too_large_for(headers: &HeaderMap) -> Response {
    match declared_length(headers) {
        Some(bytes) => json_too_large(bytes),
        None => error_json(StatusCode::BAD_REQUEST, "请求格式无效: JSON 请求体超出限制"),
    }
}

fn rejection_body(rejection: BytesRejection) -> Response {
    error_json(
        StatusCode::BAD_REQUEST,
        &format!("请求格式无效: {}", rejection.body_text()),
    )
}

fn take_json_body(
    body: Result<Bytes, BytesRejection>,
    headers: &HeaderMap,
) -> Result<Bytes, Response> {
    match body {
        Ok(bytes) => Ok(bytes),
        Err(rejection) if rejection.status() == StatusCode::PAYLOAD_TOO_LARGE => {
            Err(json_too_large_for(headers))
        }
        Err(rejection) => Err(rejection_body(rejection)),
    }
}

// One budget for both browser routes, charged before polling the body and
// retained through temporary-file deletion. Unknown lengths pay the ceiling.
const BROWSER_BUDGET: usize = 2 * MULTIPART_BODY_LIMIT;
type BodyPermit = tokio::sync::OwnedSemaphorePermit;

async fn take_multipart_body(
    body: axum::body::Body,
    headers: &HeaderMap,
    budget: &Arc<tokio::sync::Semaphore>,
) -> Result<(Bytes, BodyPermit), Response> {
    let length = declared_length(headers).unwrap_or(MULTIPART_BODY_LIMIT as u64);
    let limit = length.min(MULTIPART_BODY_LIMIT as u64) as usize;
    let permit = budget
        .clone()
        .try_acquire_many_owned(limit.max(64 * 1024) as u32)
        .map_err(|_| error_json(StatusCode::TOO_MANY_REQUESTS, "上传缓冲区已满，请稍后重试"))?;
    match tokio::time::timeout(Duration::from_secs(300), axum::body::to_bytes(body, limit)).await {
        Ok(Ok(bytes)) if length <= MULTIPART_BODY_LIMIT as u64 => Ok((bytes, permit)),
        Err(_) => Err(error_json(StatusCode::REQUEST_TIMEOUT, "接收上传文件超时")),
        _ => {
            if content_type(headers)
                .to_ascii_lowercase()
                .contains("application/json")
            {
                Err(json_too_large_for(headers))
            } else {
                Err(json_response(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    json!({"error": "请求体超出限制 (最大 60MB)"}),
                    None,
                ))
            }
        }
    }
}

fn spool_upload(dir: &str, data: &[u8]) -> std::io::Result<tempfile::TempPath> {
    use std::io::Write;
    let mut file = tempfile::Builder::new()
        .prefix(crate::transfers::UPLOAD_TMP_PREFIX)
        .tempfile_in(dir)?;
    file.write_all(data)?;
    Ok(file.into_temp_path())
}

fn take_resolve_body(
    body: Result<Bytes, BytesRejection>,
    headers: &HeaderMap,
) -> Result<Bytes, Response> {
    match body {
        Ok(bytes) => Ok(bytes),
        Err(rejection) if rejection.status() == StatusCode::PAYLOAD_TOO_LARGE => {
            if content_type(headers)
                .to_ascii_lowercase()
                .contains("multipart/form-data")
            {
                Err(error_json(
                    StatusCode::BAD_REQUEST,
                    "种子文件大小超出上限 (50MB)",
                ))
            } else {
                Err(json_too_large_for(headers))
            }
        }
        Err(rejection) => Err(rejection_body(rejection)),
    }
}

fn take_torrent_body(body: Result<Bytes, BytesRejection>) -> Result<Bytes, Response> {
    match body {
        Ok(bytes) => Ok(bytes),
        Err(rejection) if rejection.status() == StatusCode::PAYLOAD_TOO_LARGE => Err(error_json(
            StatusCode::BAD_REQUEST,
            "种子文件大小超出上限 (50MB)",
        )),
        Err(rejection) => Err(rejection_body(rejection)),
    }
}

fn python_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().is_some_and(|value| value != 0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(map) => !map.is_empty(),
    }
}

fn unauthorized(
    state: &AppState,
    headers: &HeaderMap,
    query: &HashMap<String, String>,
) -> Option<Response> {
    if is_authenticated(state, headers, Some(query)) {
        None
    } else {
        Some(unauthorized_response())
    }
}

pub(super) fn cloud_client(
    state: &Arc<AppState>,
) -> Result<CloudClient, guangyapan_hash::cloud::CloudError> {
    if let Some(client) = &state.cloud {
        return Ok(client.clone());
    }
    let snapshot = {
        let store = lock_config(state);
        Value::Object(store.data().clone())
    };
    let config = state.config.clone();
    let client = CloudClient::from_env(&snapshot)?;
    Ok(client.with_persistence(move |patch| {
        let updates = patch
            .as_object()
            .ok_or(guangyapan_hash::cloud::CloudError::Persistence)?;
        config
            .lock()
            .map_err(|_| guangyapan_hash::cloud::CloudError::Persistence)?
            .update(updates.clone())
            .map_err(|_| guangyapan_hash::cloud::CloudError::Persistence)
    }))
}

pub(super) fn has_account(state: &Arc<AppState>) -> bool {
    let store = lock_config(state);
    ["access_token", "refresh_token"].iter().any(|&key| {
        store
            .data()
            .get(key)
            .and_then(Value::as_str)
            .is_some_and(|value| !value.trim().is_empty())
    })
}

async fn post_share(
    State(state): State<Arc<AppState>>,
    axum::extract::Path(action): axum::extract::Path<String>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    if !is_authenticated(&state, &headers, None) {
        return unauthorized_response();
    }
    if !headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| {
            v.split(';')
                .next()
                .unwrap_or_default()
                .trim()
                .eq_ignore_ascii_case("application/json")
        })
    {
        return json_response(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            json!({"error":"请提交 JSON"}),
            None,
        );
    }
    let Ok(bytes) = body else {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({"code":"INVALID_REQUEST","retryable":false,"error":"请求体无效或超过 64 KiB"}),
            None,
        );
    };
    let Ok(body) = serde_json::from_slice(&bytes) else {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({"code":"INVALID_REQUEST","retryable":false,"error":"分享参数格式错误"}),
            None,
        );
    };
    let Ok(client) = cloud_client(&state) else {
        return json_response(
            StatusCode::BAD_GATEWAY,
            json!({"error":"云端连接不可用"}),
            None,
        );
    };
    let account_id = lock_config(&state)
        .data()
        .get("sub")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    match client.share(&action, body, &account_id).await {
        Ok(data) => json_response(StatusCode::OK, data, None),
        Err(e) => {
            let status = match e.code.as_str() {
                "LOGIN_REQUIRED" => StatusCode::UNAUTHORIZED,
                "REMOTE_API_ERROR_127" | "REMOTE_API_ERROR_429" => StatusCode::TOO_MANY_REQUESTS,
                "REMOTE_UNAVAILABLE"
                | "INVALID_API_RESPONSE"
                | "REMOTE_RESULT_UNKNOWN"
                | "REMOTE_TASK_STATUS_UNAVAILABLE" => StatusCode::BAD_GATEWAY,
                _ => StatusCode::BAD_REQUEST,
            };
            json_response(status, json!(e), None)
        }
    }
}

async fn get_user(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if let Some(response) = unauthorized(&state, &headers, &query) {
        return response;
    }
    let client = match cloud_client(&state) {
        Ok(client) => client,
        Err(_) => {
            if has_account(&state) {
                return error_json(StatusCode::INTERNAL_SERVER_ERROR, "云端客户端不可用");
            }
            return json_response(
                StatusCode::OK,
                json!({"is_logged_in": false, "name": "未登录", "nickname": "未登录"}),
                None,
            );
        }
    };
    let mut user = client.get_user_profile().await;
    if user["is_logged_in"] == true {
        let mut rights = client.get_account_rights().await;
        if let Some(assets) = rights.get("assets").filter(|value| value.is_object()) {
            user["assets"] = assets.clone();
        }
        if let Some(object) = rights.as_object_mut() {
            object.remove("assets");
        }
        user["rights"] = rights;
    }
    json_response(StatusCode::OK, user, None)
}

fn rights_unavailable_payload(status: &str, message: &str) -> Value {
    json!({
        "status": status,
        "is_logged_in": false,
        "reported": false,
        "space": Value::Null,
        "upload_traffic": Value::Null,
        "high_speed_download_traffic": Value::Null,
        "membership": Value::Null,
        "capabilities": Value::Null,
        "error": message
    })
}

async fn get_account_rights(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if let Some(response) = unauthorized(&state, &headers, &query) {
        return response;
    }
    if !has_account(&state) {
        return json_response(
            StatusCode::OK,
            rights_unavailable_payload("not_logged_in", "未登录光鸭网盘账号"),
            None,
        );
    }
    let client = match cloud_client(&state) {
        Ok(client) => client,
        Err(_) => {
            return json_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                rights_unavailable_payload("unavailable", "云端客户端不可用"),
                None,
            );
        }
    };
    let mut rights = client.get_account_rights().await;
    if let Some(object) = rights.as_object_mut() {
        object.remove("assets");
    }
    json_response(StatusCode::OK, rights, None)
}

const SEARCH_KEYWORD_MAX: usize = 200;
const SEARCH_PARENT_MAX: usize = 128;
const SEARCH_PAGE_SIZE_MAX: u32 = 100;
const SEARCH_FILE_TYPE_MAX: usize = 20;

fn query_u32_param(
    query: &HashMap<String, String>,
    key: &str,
    default: u32,
) -> std::result::Result<u32, String> {
    match query.get(key) {
        None => Ok(default),
        Some(raw) if raw.trim().is_empty() => Ok(default),
        Some(raw) => raw
            .trim()
            .parse::<u32>()
            .map_err(|_| format!("请求格式无效: 参数 {key} 必须是非负整数")),
    }
}

fn parse_search_file_types(raw: Option<&String>) -> std::result::Result<Option<Vec<u32>>, String> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    if raw.trim().is_empty() {
        return Ok(None);
    }
    let mut types: Vec<u32> = Vec::new();
    for token in raw.split(',') {
        let token = token.trim();
        if token.is_empty() {
            continue;
        }
        let kind = token
            .parse::<u32>()
            .map_err(|_| "请求格式无效: 参数 fileTypes 必须是整数列表".to_owned())?;
        if !(1..=11).contains(&kind) {
            return Err("请求格式无效: 参数 fileTypes 仅支持 1-11".to_owned());
        }
        if !types.contains(&kind) {
            types.push(kind);
        }
        if types.len() > SEARCH_FILE_TYPE_MAX {
            return Err("请求格式无效: 参数 fileTypes 超出数量上限".to_owned());
        }
    }
    Ok((!types.is_empty()).then_some(types))
}

fn search_item_payload(item: &Value, fallback_parent: &str) -> Value {
    let directory = item["type"].as_str() == Some("directory");
    let size = item["size"].as_u64().unwrap_or(0);
    let id = item["id"].clone();
    let name = item["name"].clone();
    let parent_id = item["parent_id"]
        .as_str()
        .filter(|value| !value.is_empty())
        .unwrap_or(fallback_parent)
        .to_owned();
    json!({
        "id": id,
        "name": name,
        "type": if directory { "directory" } else { "file" },
        "size": size,
        "parent_id": parent_id,
        "fileId": item["id"],
        "fileName": item["name"],
        "resType": if directory { 2 } else { 1 },
        "fileSize": size,
        "parentId": parent_id
    })
}

fn build_search_response(keyword: &str, data: &Value) -> Value {
    let items: Vec<Value> = data["items"]
        .as_array()
        .map(|array| {
            array
                .iter()
                .map(|item| search_item_payload(item, ""))
                .collect()
        })
        .unwrap_or_default();
    json!({
        "keyword": keyword,
        "items": items,
        "page": data["page"],
        "page_size": data["page_size"],
        "total": data["total"],
        "has_more": data["has_more"],
        "pageSize": data["page_size"],
        "hasMore": data["has_more"]
    })
}

async fn get_files_search(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if let Some(response) = unauthorized(&state, &headers, &query) {
        return response;
    }
    let keyword = query.get("keyword").map(|value| value.trim()).unwrap_or("");
    if keyword.is_empty() {
        return error_json(StatusCode::BAD_REQUEST, "搜索关键词不能为空");
    }
    if keyword.chars().count() > SEARCH_KEYWORD_MAX {
        return error_json(StatusCode::BAD_REQUEST, "搜索关键词过长");
    }
    let parent_id = query
        .get("parentId")
        .map(|value| value.trim())
        .filter(|value| !value.is_empty());
    if parent_id.is_some_and(|value| value.chars().count() > SEARCH_PARENT_MAX) {
        return error_json(StatusCode::BAD_REQUEST, "请求格式无效: 父目录 ID 过长");
    }
    let page = match query_u32_param(&query, "page", 0) {
        Ok(page) => page,
        Err(message) => return error_json(StatusCode::BAD_REQUEST, &message),
    };
    let page_size = match query_u32_param(&query, "pageSize", SEARCH_PAGE_SIZE_MAX) {
        Ok(size) if (1..=SEARCH_PAGE_SIZE_MAX).contains(&size) => size,
        Ok(_) => {
            return error_json(
                StatusCode::BAD_REQUEST,
                "请求格式无效: 参数 pageSize 必须在 1-100 之间",
            );
        }
        Err(message) => return error_json(StatusCode::BAD_REQUEST, &message),
    };
    let file_types = match parse_search_file_types(query.get("fileTypes")) {
        Ok(types) => types,
        Err(message) => return error_json(StatusCode::BAD_REQUEST, &message),
    };
    let client = match cloud_client(&state) {
        Ok(client) => client,
        Err(_) => return error_json(StatusCode::INTERNAL_SERVER_ERROR, "云端客户端不可用"),
    };
    match client
        .search_files(keyword, parent_id, page, page_size, file_types.as_deref())
        .await
    {
        Ok(data) => json_response(StatusCode::OK, build_search_response(keyword, &data), None),
        Err(guangyapan_hash::cloud::CloudError::Unauthorized) => json_response(
            StatusCode::UNAUTHORIZED,
            json!({"error": "登录状态已失效，请重新登录", "code": 401}),
            None,
        ),
        Err(err) => error_json(StatusCode::INTERNAL_SERVER_ERROR, &err.to_string()),
    }
}

async fn get_files(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if let Some(response) = unauthorized(&state, &headers, &query) {
        return response;
    }
    let parent = query.get("parentId").map(String::as_str).unwrap_or("");
    let client = match cloud_client(&state) {
        Ok(client) => client,
        Err(err) => return error_json(StatusCode::INTERNAL_SERVER_ERROR, &err.to_string()),
    };
    match client.list_all_files(parent).await {
        Ok(items) => json_response(
            StatusCode::OK,
            json!({"list": items, "total": items.len()}),
            None,
        ),
        Err(err) => error_json(StatusCode::INTERNAL_SERVER_ERROR, &err.to_string()),
    }
}

fn parse_query_i64(query: &HashMap<String, String>, key: &str, default: i64) -> i64 {
    query
        .get(key)
        .and_then(|value| value.trim().parse::<i64>().ok())
        .unwrap_or(default)
}

async fn get_trash(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if let Some(response) = unauthorized(&state, &headers, &query) {
        return response;
    }
    let page = parse_query_i64(&query, "page", 0).max(0) as u32;
    let page_size = parse_query_i64(&query, "pageSize", 100).max(0) as u32;
    let client = match cloud_client(&state) {
        Ok(client) => client,
        Err(err) => {
            return json_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                json!({"error": err.to_string(), "list": [], "total": 0}),
                None,
            );
        }
    };
    match client.get_trash_list(page, page_size).await {
        Ok(data) => json_response(StatusCode::OK, data, None),
        Err(err) => json_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({"error": err.to_string(), "list": [], "total": 0}),
            None,
        ),
    }
}

/// Only cloud/CDN HTTPS origins (or a loopback fixture port over HTTP) are
/// acceptable download targets. Credentials, IP literals, internal/reserved
/// hostnames and official-domain spoof shapes never pass through, so a
/// malformed cloud response cannot turn the client into an SSRF primitive.
///
/// Signed URLs are returned by the authenticated cloud API over verified TLS,
/// so the official provider/Guangyapan domains pass directly and other public
/// HTTPS hosts returned dynamically by the cloud (mirroring the official
/// Skill, which trusts the cloud reply and forbids redirects) are accepted only
/// when they are structurally safe public DNS names.
pub(super) fn trusted_download_url(raw: &str) -> bool {
    if raw.chars().any(char::is_control) {
        return false;
    }
    let Ok(url) = reqwest::Url::parse(raw.trim()) else {
        return false;
    };
    if !url.username().is_empty() || url.password().is_some() {
        return false;
    }
    let Some(host) = url.host_str() else {
        return false;
    };
    if url.scheme() == "http" {
        return is_loopback_host(host) && url.port().is_some();
    }
    if url.scheme() != "https" {
        return false;
    }
    if is_loopback_host(host) {
        return true;
    }
    if host.parse::<IpAddr>().is_ok() {
        return false;
    }
    // Non-default ports are not used by cloud signed URLs.
    if url.port().is_some() {
        return false;
    }
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    // Official cloud provider families (Aliyun OSS, Tencent COS, Huawei OBS,
    // Volcengine TOS) plus Guangyapan CDN origins, matching the official upload
    // SDK endpoint table.
    use guangyapan_hash::cloud::RESOURCE_DOMAINS as OFFICIAL;
    if OFFICIAL.iter().any(|domain| host_matches(&host, domain)) {
        return true;
    }
    // A host that embeds an official domain but is not a proper member of it
    // (e.g. `myqcloud.com.evil.example`, `evilmyqcloud.com`) is a spoof.
    if OFFICIAL.iter().any(|domain| host.contains(domain)) {
        return false;
    }
    dynamic_public_host(&host)
}

fn host_matches(host: &str, domain: &str) -> bool {
    host == domain || host.ends_with(&format!(".{domain}"))
}

fn dynamic_public_host(host: &str) -> bool {
    if host.is_empty() || host.len() > 253 || host.starts_with('.') {
        return false;
    }
    let labels: Vec<&str> = host.split('.').collect();
    if labels.len() < 2 {
        return false;
    }
    let valid_labels = labels.iter().all(|label| {
        !label.is_empty()
            && label.len() <= 63
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    });
    if !valid_labels {
        return false;
    }
    let tld = labels[labels.len() - 1];
    if tld.len() < 2 || tld.bytes().all(|byte| byte.is_ascii_digit()) {
        return false;
    }
    // RFC 2606 reserved/special-use names and common intranet suffixes.
    const INTERNAL_TLDS: [&str; 9] = [
        "local",
        "localhost",
        "internal",
        "lan",
        "home",
        "arpa",
        "test",
        "invalid",
        "example",
    ];
    !INTERNAL_TLDS
        .iter()
        .any(|reserved| tld.eq_ignore_ascii_case(reserved))
}

fn is_loopback_host(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost")
        || host
            .trim_matches(['[', ']'])
            .parse::<IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

fn download_url_payload(data: Value) -> std::result::Result<Value, &'static str> {
    if let Some(url) = data["signedURL"].as_str().filter(|url| !url.is_empty())
        && !trusted_download_url(url)
    {
        return Err("下载地址未通过来源校验");
    }
    Ok(data)
}

#[derive(serde::Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum TextRequest {
    Single { remote_id: String },
    Batch { remote_ids: Vec<String> },
}

async fn post_file_text(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    use guangyapan_hash::cloud::text_preview::{PreviewError, batch_response};
    if !is_authenticated(&state, &headers, None) {
        return unauthorized_response();
    }
    let (ids, single) = match body.ok().and_then(|b| serde_json::from_slice(&b).ok()) {
        Some(TextRequest::Single { remote_id }) => (vec![remote_id], true),
        Some(TextRequest::Batch { remote_ids }) => (remote_ids, false),
        None => {
            return json_response(
                StatusCode::BAD_REQUEST,
                json!({"code":"INVALID_REQUEST", "error":"请提供 remote_id 或 remote_ids"}),
                None,
            );
        }
    };
    let Ok(client) = cloud_client(&state) else {
        return error_json(StatusCode::INTERNAL_SERVER_ERROR, "无法初始化云端连接");
    };
    let failure = |err: PreviewError| {
        json_response(
            StatusCode::from_u16(err.status).unwrap_or(StatusCode::BAD_GATEWAY),
            json!({"code":err.code,"error":err.message}),
            None,
        )
    };
    let result = client.return_text(&ids).await;
    if !is_authenticated(&state, &headers, None) {
        return unauthorized_response();
    }
    match result {
        Err(err) => failure(err),
        Ok(mut items) if single => match items.remove(0) {
            Ok(value) => json_response(StatusCode::OK, value, None),
            Err(err) => failure(err),
        },
        Ok(items) => json_response(StatusCode::OK, batch_response(items), None),
    }
}

async fn get_download_url(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if let Some(response) = unauthorized(&state, &headers, &query) {
        return response;
    }
    let file_id = query.get("fileId").map(String::as_str).unwrap_or("");
    let client = match cloud_client(&state) {
        Ok(client) => client,
        Err(err) => return error_json(StatusCode::INTERNAL_SERVER_ERROR, &err.to_string()),
    };
    match client.get_download_url(file_id).await {
        Ok(data) => match download_url_payload(data) {
            Ok(data) => json_response(StatusCode::OK, data, None),
            Err(message) => error_json(StatusCode::BAD_GATEWAY, message),
        },
        Err(err) => error_json(StatusCode::INTERNAL_SERVER_ERROR, &err.to_string()),
    }
}

async fn get_cloud_tasks(
    State(state): State<Arc<AppState>>,
    Extension(runtime): Extension<Arc<super::strm_routes::StrmRuntime>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if let Some(response) = unauthorized(&state, &headers, &query) {
        return response;
    }
    let client = match cloud_client(&state) {
        Ok(client) => client,
        Err(err) => return error_json(StatusCode::INTERNAL_SERVER_ERROR, &err.to_string()),
    };
    match client.list_cloud_tasks(0, 100, 0).await {
        Ok(data) => {
            // `list_cloud_tasks` always normalizes `list` to an array (the
            // cloud omits it for an empty account); never invent tasks from
            // `statusCounts`.
            let tasks = guangyapan_hash::cloud::tasks::list_of(&data);
            super::strm_routes::on_manual_cloud_tasks(&state, &runtime, &tasks);
            json_response(StatusCode::OK, data, None)
        }
        Err(err) => error_json(StatusCode::INTERNAL_SERVER_ERROR, &err.to_string()),
    }
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

struct MultipartPart {
    name: String,
    filename: Option<String>,
    body: Vec<u8>,
}

fn multipart_boundary(content_type: &str) -> Option<String> {
    for part in content_type.split(';').skip(1) {
        let part = part.trim();
        if let Some(value) = part.strip_prefix("boundary=") {
            let value = value.trim().trim_matches('"');
            if !value.is_empty() {
                return Some(value.to_owned());
            }
        }
    }
    None
}

fn header_param(headers: &str, key: &str) -> Option<String> {
    let marker = format!("{key}=\"");
    let start = headers.find(&marker)? + marker.len();
    let rest = &headers[start..];
    let end = rest.find('"')?;
    Some(rest[..end].to_owned())
}

fn parse_multipart(body: &[u8], boundary: &str) -> Vec<MultipartPart> {
    let delim = format!("--{boundary}").into_bytes();
    let mut parts = Vec::new();
    let mut cursor = 0usize;
    while let Some(found) = find_bytes(&body[cursor..], &delim) {
        let start = cursor + found + delim.len();
        if start > body.len() {
            break;
        }
        let Some(next_rel) = find_bytes(&body[start..], &delim) else {
            break;
        };
        let next = start + next_rel;
        let mut chunk = &body[start..next];
        if chunk.starts_with(b"--") {
            break;
        }
        if chunk.starts_with(b"\r\n") {
            chunk = &chunk[2..];
        }
        if chunk.ends_with(b"\r\n") {
            chunk = &chunk[..chunk.len() - 2];
        }
        if let Some(header_end) = find_bytes(chunk, b"\r\n\r\n") {
            let headers = String::from_utf8_lossy(&chunk[..header_end]).to_string();
            let mut content = &chunk[header_end + 4..];
            if content.ends_with(b"\r\n") {
                content = &content[..content.len() - 2];
            }
            for line in headers.lines() {
                if line
                    .to_ascii_lowercase()
                    .starts_with("content-disposition:")
                {
                    let name = header_param(line, "name").unwrap_or_default();
                    let filename = header_param(line, "filename");
                    parts.push(MultipartPart {
                        name,
                        filename,
                        body: content.to_vec(),
                    });
                    break;
                }
            }
        }
        cursor = next;
    }
    parts
}

fn format_size(value: f64) -> String {
    if !value.is_finite() || value <= 0.0 {
        return "--".to_owned();
    }
    if value >= 1024.0 * 1024.0 * 1024.0 {
        format!("{:.2} GB", value / (1024.0 * 1024.0 * 1024.0))
    } else if value >= 1024.0 * 1024.0 {
        format!("{:.1} MB", value / (1024.0 * 1024.0))
    } else if value >= 1024.0 {
        format!("{:.1} KB", value / 1024.0)
    } else {
        format!("{} B", value as i64)
    }
}

fn value_number(value: &Value) -> Option<f64> {
    value.as_f64().or_else(|| {
        value
            .as_str()
            .and_then(|text| text.trim().parse::<f64>().ok())
    })
}

fn value_i64(value: &Value) -> i64 {
    value_number(value).map(|number| number as i64).unwrap_or(0)
}

fn nonempty_text(value: Option<&Value>) -> Option<&str> {
    value
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
}

pub(crate) fn bt_payload(bt: &Value, url: &str, fallback_title: &str) -> Value {
    let subfiles = bt["subfiles"].as_array().cloned().unwrap_or_default();
    let exclude: HashSet<i64> = bt["excludeIndices"]
        .as_array()
        .map(|items| items.iter().map(value_i64).collect())
        .unwrap_or_default();
    let mut files = Vec::with_capacity(subfiles.len());
    let mut summed = 0f64;
    for sub in &subfiles {
        let index = value_i64(&sub["fileIndex"]);
        let size = value_number(&sub["fileSize"]).unwrap_or(0.0);
        summed += size;
        let name = nonempty_text(sub.get("fileName"))
            .or_else(|| nonempty_text(sub.get("path")))
            .map(str::to_owned)
            .unwrap_or_else(|| format!("file_{index}"));
        let selected = if subfiles.is_empty() {
            true
        } else {
            !exclude.contains(&index)
        };
        files.push(json!({
            "fileIndex": index,
            "fileName": name,
            "fileSize": size as i64,
            "formattedSize": format_size(size),
            "selected": selected
        }));
    }
    let title = nonempty_text(bt.get("fileName"))
        .or_else(|| nonempty_text(bt.get("title")))
        .unwrap_or(fallback_title)
        .to_owned();
    let total = match bt.get("fileSize") {
        Some(value) if !value.is_null() => value_number(value).unwrap_or(0.0),
        _ => summed,
    };
    json!({
        "success": true,
        "type": "bt",
        "title": title,
        "totalSize": total as i64,
        "formattedTotalSize": format_size(total),
        "url": url,
        "hasSubfiles": !subfiles.is_empty(),
        "files": files
    })
}

pub(crate) fn json_url_payload(resolved: &Value, url: &str) -> Value {
    let bt_info = resolved
        .get("btResInfo")
        .filter(|value| value.as_object().is_some_and(|map| !map.is_empty()));
    if let Some(bt) = bt_info {
        return bt_payload(bt, url, "离线下载任务");
    }
    let url_info = resolved
        .get("urlResInfo")
        .filter(|value| value.as_object().is_some_and(|map| !map.is_empty()));
    let leaf = url.rsplit('/').next().unwrap_or("");
    if let Some(info) = url_info {
        let title = nonempty_text(info.get("fileName")).unwrap_or({
            if leaf.is_empty() {
                "直链下载"
            } else {
                leaf
            }
        });
        let size = value_number(&info["fileSize"]).unwrap_or(0.0);
        return json!({
            "success": true,
            "type": "url",
            "title": title,
            "totalSize": size as i64,
            "formattedTotalSize": format_size(size),
            "url": url,
            "hasSubfiles": false,
            "files": [{
                "fileIndex": 0,
                "fileName": title,
                "fileSize": size as i64,
                "formattedSize": format_size(size),
                "selected": true
            }]
        });
    }
    json!({
        "success": true,
        "type": "generic",
        "title": if leaf.is_empty() { "离线下载" } else { leaf },
        "totalSize": 0,
        "formattedTotalSize": "未知大小",
        "url": url,
        "hasSubfiles": false,
        "files": []
    })
}

fn string_field(body: &Map<String, Value>, key: &str) -> String {
    body.get(key)
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_owned()
}

async fn wrap_folder(
    client: &CloudClient,
    body_name: Option<&str>,
    parent: &mut String,
    logs: &LogStore,
) -> String {
    let raw = body_name.unwrap_or("").trim();
    if raw.is_empty() {
        return String::new();
    }
    let name = sanitize_cloud_folder_name(raw);
    match client.get_or_create_folder(&name, parent).await {
        Ok(id) if !id.is_empty() => {
            *parent = id;
            logging::cloud(
                logs,
                "INFO",
                &format!("📁 云添加已创建/复用同名文件夹: {name}"),
                "",
            );
            name
        }
        Ok(_) => String::new(),
        Err(err) => {
            logging::cloud(
                logs,
                "WARN",
                "⚠️ 创建云添加同名文件夹失败，将直接保存到当前目录",
                &format!("错误: {}", logging::error_details(&err.to_string())),
            );
            String::new()
        }
    }
}

fn parse_indexes(value: Option<&Value>) -> Option<Vec<u32>> {
    let items = value?.as_array()?;
    Some(
        items
            .iter()
            .filter_map(|item| value_number(item).map(|number| number.max(0.0) as u32))
            .collect(),
    )
}

async fn post_resolve(
    State(state): State<Arc<AppState>>,
    Extension(logs): Extension<LogStore>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    if let Some(response) = unauthorized(&state, &headers, &query) {
        return response;
    }
    let bytes = match take_resolve_body(body, &headers) {
        Ok(bytes) => bytes,
        Err(response) => return response,
    };
    let client = match cloud_client(&state) {
        Ok(client) => client,
        Err(err) => return error_json(StatusCode::INTERNAL_SERVER_ERROR, &err.to_string()),
    };
    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("");
    if content_type
        .to_ascii_lowercase()
        .contains("multipart/form-data")
    {
        if bytes.len() > TORRENT_LIMIT {
            return error_json(StatusCode::BAD_REQUEST, "种子文件大小超出上限 (50MB)");
        }
        let Some(boundary) = multipart_boundary(content_type) else {
            return error_json(StatusCode::BAD_REQUEST, "Invalid multipart boundary");
        };
        let parts = parse_multipart(&bytes, &boundary);
        let mut torrent: Option<(Vec<u8>, String)> = None;
        for part in parts {
            if part.name == "torrent" {
                let filename = part.filename.unwrap_or_else(|| "task.torrent".to_owned());
                torrent = Some((part.body, filename));
                break;
            }
        }
        let Some((data, filename)) = torrent.filter(|(data, _)| !data.is_empty()) else {
            return error_json(StatusCode::BAD_REQUEST, "未找到 .torrent 种子文件");
        };
        return match client.resolve_torrent(&data, &filename).await {
            Ok(resolved) => {
                let bt = resolved
                    .get("btResInfo")
                    .filter(|value| value.is_object())
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                let hash = bt["infoHash"].as_str().unwrap_or("");
                let magnet = if hash.is_empty() {
                    String::new()
                } else {
                    format!("magnet:?xt=urn:btih:{hash}")
                };
                let payload = bt_payload(&bt, &magnet, &filename);
                let title = payload["title"].as_str().unwrap_or("");
                logging::cloud(&logs, "INFO", &format!("🔍 解析种子文件成功: {title}"), "");
                json_response(StatusCode::OK, payload, None)
            }
            Err(err) => {
                logging::cloud(
                    &logs,
                    "ERROR",
                    "❌ 解析种子文件失败",
                    &format!("错误: {}", logging::error_details(&err.to_string())),
                );
                error_json(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    &format!("解析种子失败: {err}"),
                )
            }
        };
    }
    let declared = declared_length(&headers).unwrap_or(bytes.len() as u64);
    if bytes.len() > JSON_BODY_LIMIT {
        return json_too_large(declared);
    }
    let Some(body) = parse_body(&bytes) else {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({"error": "请求格式无效"}),
            None,
        );
    };
    let url = string_field(&body, "url");
    if url.is_empty() {
        return error_json(StatusCode::BAD_REQUEST, "URL 不能为空");
    }
    match client.resolve_res(&url).await {
        Ok(resolved) => {
            let payload = json_url_payload(&resolved, &url);
            let title = payload["title"].as_str().unwrap_or("");
            let kind = payload["type"].as_str().unwrap_or("");
            logging::cloud(
                &logs,
                "INFO",
                &format!("🔍 解析离线资源成功: {title}"),
                &format!("类型: {kind}"),
            );
            json_response(StatusCode::OK, payload, None)
        }
        Err(err) => {
            logging::cloud(
                &logs,
                "ERROR",
                "❌ 解析离线资源失败",
                &format!("错误: {}", logging::error_details(&err.to_string())),
            );
            error_json(
                StatusCode::INTERNAL_SERVER_ERROR,
                &format!("解析资源失败: {err}"),
            )
        }
    }
}

async fn post_magnet(
    State(state): State<Arc<AppState>>,
    Extension(runtime): Extension<Arc<super::strm_routes::StrmRuntime>>,
    Extension(logs): Extension<LogStore>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    if let Some(response) = unauthorized(&state, &headers, &query) {
        return response;
    }
    let bytes = match take_json_body(body, &headers) {
        Ok(bytes) => bytes,
        Err(response) => return response,
    };
    let Some(body) = parse_body(&bytes) else {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({"error": "请求格式无效"}),
            None,
        );
    };
    let client = match cloud_client(&state) {
        Ok(client) => client,
        Err(err) => return error_json(StatusCode::INTERNAL_SERVER_ERROR, &err.to_string()),
    };
    let url = string_field(&body, "url");
    let mut parent = string_field(&body, "parentId");
    let new_name = body
        .get("newName")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    let indexes = parse_indexes(body.get("fileIndexes"));
    let wrap_name = wrap_folder(
        &client,
        body.get("wrapFolderName").and_then(Value::as_str),
        &mut parent,
        &logs,
    )
    .await;
    let label = new_name.clone().unwrap_or_else(|| "磁力链接".to_owned());
    match client
        .cloud_add_magnet(&url, &parent, indexes.as_deref(), new_name.as_deref())
        .await
    {
        Ok(mut reply) => {
            if !wrap_name.is_empty()
                && let Some(object) = reply.as_object_mut()
            {
                object.insert("wrapFolderName".to_owned(), json!(wrap_name));
            }
            // Keep 64-bit task ids lossless for the browser (JS numbers lose
            // digits past 2^53, e.g. 1985040382926712915).
            guangyapan_hash::cloud::tasks::stringify_ids(&mut reply);
            let task_id = reply
                .pointer("/data/taskId")
                .filter(|value| python_truthy(value))
                .map(|value| match value {
                    Value::String(text) => text.clone(),
                    other => other.to_string(),
                });
            if let Some(task_id) = &task_id {
                super::strm_routes::note_offline_submit(&runtime);
                logging::cloud(
                    &logs,
                    "SUCCESS",
                    &format!("⚡ 提交磁力离线任务成功: {label}"),
                    &format!("任务ID: {task_id}"),
                );
            } else {
                let detail = reply
                    .get("msg")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                    .unwrap_or_else(|| reply.to_string());
                logging::cloud(
                    &logs,
                    "WARN",
                    &format!("⚠️ 提交磁力离线任务未返回有效任务ID: {label}"),
                    &format!("返回: {}", logging::error_details(&detail)),
                );
            }
            json_response(StatusCode::OK, reply, None)
        }
        Err(err) => {
            logging::cloud(
                &logs,
                "ERROR",
                &format!("❌ 提交磁力离线任务失败: {label}"),
                &format!("错误: {}", logging::error_details(&err.to_string())),
            );
            error_json(StatusCode::INTERNAL_SERVER_ERROR, &err.to_string())
        }
    }
}

async fn post_torrent(
    State(state): State<Arc<AppState>>,
    Extension(runtime): Extension<Arc<super::strm_routes::StrmRuntime>>,
    Extension(logs): Extension<LogStore>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    if let Some(response) = unauthorized(&state, &headers, &query) {
        return response;
    }
    let bytes = match take_torrent_body(body) {
        Ok(bytes) => bytes,
        Err(response) => return response,
    };
    if bytes.len() > TORRENT_LIMIT {
        return error_json(StatusCode::BAD_REQUEST, "种子文件大小超出上限 (50MB)");
    }
    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("");
    let Some(boundary) = multipart_boundary(content_type) else {
        return error_json(StatusCode::BAD_REQUEST, "Invalid multipart boundary");
    };
    let parts = parse_multipart(&bytes, &boundary);
    let mut torrent: Option<(Vec<u8>, String)> = None;
    let mut parent = String::new();
    let mut indexes: Option<Vec<u32>> = None;
    let mut new_name: Option<String> = None;
    let mut wrap_name = String::new();
    for part in parts {
        match part.name.as_str() {
            "torrent" => {
                let filename = part.filename.unwrap_or_else(|| "task.torrent".to_owned());
                torrent = Some((part.body, filename));
            }
            "parentId" => parent = String::from_utf8_lossy(&part.body).trim().to_owned(),
            "fileIndexes" => {
                if let Ok(Value::Array(items)) = serde_json::from_slice::<Value>(&part.body) {
                    indexes = Some(
                        items
                            .iter()
                            .filter_map(|item| value_number(item).map(|n| n.max(0.0) as u32))
                            .collect(),
                    );
                }
            }
            "newName" => {
                let text = String::from_utf8_lossy(&part.body).trim().to_owned();
                if !text.is_empty() {
                    new_name = Some(text);
                }
            }
            "wrapFolderName" => {
                wrap_name = String::from_utf8_lossy(&part.body).trim().to_owned();
            }
            _ => (),
        }
    }
    let Some((data, filename)) = torrent.filter(|(data, _)| !data.is_empty()) else {
        return error_json(StatusCode::BAD_REQUEST, "No torrent file found");
    };
    let client = match cloud_client(&state) {
        Ok(client) => client,
        Err(err) => return error_json(StatusCode::INTERNAL_SERVER_ERROR, &err.to_string()),
    };
    let wrap = wrap_folder(
        &client,
        if wrap_name.is_empty() {
            None
        } else {
            Some(&wrap_name)
        },
        &mut parent,
        &logs,
    )
    .await;
    let label = new_name.clone().unwrap_or_else(|| filename.clone());
    match client
        .cloud_add_torrent(
            &data,
            &filename,
            &parent,
            indexes.as_deref(),
            new_name.as_deref(),
        )
        .await
    {
        Ok(mut reply) => {
            if !wrap.is_empty()
                && let Some(object) = reply.as_object_mut()
            {
                object.insert("wrapFolderName".to_owned(), json!(wrap));
            }
            guangyapan_hash::cloud::tasks::stringify_ids(&mut reply);
            super::strm_routes::note_offline_submit(&runtime);
            logging::cloud(
                &logs,
                "SUCCESS",
                &format!("⚡ 提交种子离线任务成功: {label}"),
                "",
            );
            json_response(StatusCode::OK, reply, None)
        }
        Err(err) => {
            logging::cloud(
                &logs,
                "ERROR",
                &format!("❌ 提交种子离线任务失败: {label}"),
                &format!("错误: {}", logging::error_details(&err.to_string())),
            );
            error_json(StatusCode::INTERNAL_SERVER_ERROR, &err.to_string())
        }
    }
}

async fn post_clear_finished(
    State(state): State<Arc<AppState>>,
    Extension(logs): Extension<LogStore>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if let Some(response) = unauthorized(&state, &headers, &query) {
        return response;
    }
    let client = match cloud_client(&state) {
        Ok(client) => client,
        Err(err) => return error_json(StatusCode::INTERNAL_SERVER_ERROR, &err.to_string()),
    };
    match client.clear_cloud_task_records().await {
        Ok(reply) => {
            let cleared = reply["cleared"].as_u64().unwrap_or(0);
            let total = reply["total"].as_u64().unwrap_or(0);
            let failed = reply["failed"].as_u64().unwrap_or(0);
            logging::cloud(
                &logs,
                "INFO",
                &format!("🧹 清理云添加任务记录: {cleared} 条"),
                &format!("总数: {total} | 失败: {failed}"),
            );
            json_response(StatusCode::OK, reply, None)
        }
        Err(err) => {
            logging::cloud(
                &logs,
                "ERROR",
                "❌ 清理云添加任务记录失败",
                &format!("错误: {}", logging::error_details(&err.to_string())),
            );
            error_json(StatusCode::INTERNAL_SERVER_ERROR, &err.to_string())
        }
    }
}

async fn post_cloud_delete(
    State(state): State<Arc<AppState>>,
    Extension(logs): Extension<LogStore>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    if let Some(response) = unauthorized(&state, &headers, &query) {
        return response;
    }
    let bytes = match take_json_body(body, &headers) {
        Ok(bytes) => bytes,
        Err(response) => return response,
    };
    let Some(body) = parse_body(&bytes) else {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({"error": "请求格式无效"}),
            None,
        );
    };
    let task_id = body.get("taskId").map(value_to_text).unwrap_or_default();
    // G-21: legacy passed `deleteFile` raw and the client applied Python
    // truthiness (`bool(value)`), so `"false"`/non-empty values are true while
    // `""`/`0`/`[]`/`{}`/null/false are false.
    let delete_file = body.get("deleteFile").map(python_truthy).unwrap_or(false);
    let client = match cloud_client(&state) {
        Ok(client) => client,
        Err(err) => return error_json(StatusCode::INTERNAL_SERVER_ERROR, &err.to_string()),
    };
    let task_id = task_id.trim();
    match client.delete_cloud_task(task_id, delete_file).await {
        Ok(reply) => {
            let suffix = if delete_file {
                " (同步删除网盘文件)"
            } else {
                ""
            };
            logging::cloud(
                &logs,
                "INFO",
                &format!("🗑️ 移除云端离线任务 (ID: {task_id}){suffix}"),
                "",
            );
            json_response(StatusCode::OK, reply, None)
        }
        Err(err) => {
            logging::cloud(
                &logs,
                "ERROR",
                &format!("❌ 移除云端离线任务失败 (ID: {task_id})"),
                &format!("错误: {}", logging::error_details(&err.to_string())),
            );
            error_json(StatusCode::INTERNAL_SERVER_ERROR, &err.to_string())
        }
    }
}

async fn post_cloud_retry(
    State(state): State<Arc<AppState>>,
    Extension(runtime): Extension<Arc<super::strm_routes::StrmRuntime>>,
    Extension(logs): Extension<LogStore>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    if let Some(response) = unauthorized(&state, &headers, &query) {
        return response;
    }
    let bytes = match take_json_body(body, &headers) {
        Ok(bytes) => bytes,
        Err(response) => return response,
    };
    let Some(body) = parse_body(&bytes) else {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({"error": "请求格式无效"}),
            None,
        );
    };
    let task_id = body.get("taskId").map(value_to_text).unwrap_or_default();
    let client = match cloud_client(&state) {
        Ok(client) => client,
        Err(err) => return error_json(StatusCode::INTERNAL_SERVER_ERROR, &err.to_string()),
    };
    let task_id = task_id.trim();
    match client.retry_cloud_task(task_id).await {
        Ok(reply) => {
            super::strm_routes::note_offline_submit(&runtime);
            logging::cloud(
                &logs,
                "INFO",
                &format!("🔄 重试云端离线任务 (ID: {task_id})"),
                "",
            );
            json_response(StatusCode::OK, reply, None)
        }
        Err(err) => {
            logging::cloud(
                &logs,
                "ERROR",
                &format!("❌ 重试云端离线任务失败 (ID: {task_id})"),
                &format!("错误: {}", logging::error_details(&err.to_string())),
            );
            error_json(StatusCode::INTERNAL_SERVER_ERROR, &err.to_string())
        }
    }
}

async fn post_cloud_pause(
    State(state): State<Arc<AppState>>,
    Extension(logs): Extension<LogStore>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    if let Some(response) = unauthorized(&state, &headers, &query) {
        return response;
    }
    let bytes = match take_json_body(body, &headers) {
        Ok(bytes) => bytes,
        Err(response) => return response,
    };
    let Some(body) = parse_body(&bytes) else {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({"error": "请求格式无效"}),
            None,
        );
    };
    let task_id = body.get("taskId").map(value_to_text).unwrap_or_default();
    let client = match cloud_client(&state) {
        Ok(client) => client,
        Err(err) => return error_json(StatusCode::INTERNAL_SERVER_ERROR, &err.to_string()),
    };
    let task_id = task_id.trim();
    match client.pause_cloud_task(task_id).await {
        Ok(reply) => {
            logging::cloud(
                &logs,
                "INFO",
                &format!("⏸️ 暂停云端离线任务 (ID: {task_id})"),
                "",
            );
            json_response(StatusCode::OK, reply, None)
        }
        Err(err) => {
            logging::cloud(
                &logs,
                "ERROR",
                &format!("❌ 暂停云端离线任务失败 (ID: {task_id})"),
                &format!("错误: {}", logging::error_details(&err.to_string())),
            );
            error_json(StatusCode::INTERNAL_SERVER_ERROR, &err.to_string())
        }
    }
}

fn create_folder_ok(reply: &Value) -> bool {
    reply["msg"].as_str() == Some("success") || reply["code"].as_f64() == Some(0.0)
}

async fn post_create_folder(
    State(state): State<Arc<AppState>>,
    Extension(logs): Extension<LogStore>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    if let Some(response) = unauthorized(&state, &headers, &query) {
        return response;
    }
    let bytes = match take_json_body(body, &headers) {
        Ok(bytes) => bytes,
        Err(response) => return response,
    };
    let Some(body) = parse_body(&bytes) else {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({"error": "请求格式无效"}),
            None,
        );
    };
    let mut name = string_field(&body, "name");
    if name.is_empty() {
        name = string_field(&body, "dirName");
    }
    let parent = string_field(&body, "parentId");
    if name.is_empty() {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({
                "code": 400,
                "msg": "文件夹名称不能为空",
                "error": "文件夹名称不能为空"
            }),
            None,
        );
    }
    let client = match cloud_client(&state) {
        Ok(client) => client,
        Err(err) => return error_json(StatusCode::INTERNAL_SERVER_ERROR, &err.to_string()),
    };
    match client.create_folder(&name, &parent).await {
        Ok(reply) => {
            if create_folder_ok(&reply) {
                logging::system(
                    &logs,
                    "SUCCESS",
                    &format!("📁 创建网盘新文件夹成功: {name}"),
                    "",
                );
            } else {
                let msg = reply["msg"].as_str().unwrap_or("success");
                logging::system(
                    &logs,
                    "WARN",
                    &format!("⚠️ 创建网盘新文件夹未成功: {name} ({msg})"),
                    "",
                );
            }
            json_response(StatusCode::OK, reply, None)
        }
        Err(err) => {
            logging::system(
                &logs,
                "ERROR",
                &format!("❌ 创建网盘新文件夹异常: {name}"),
                &format!("错误: {}", logging::error_details(&err.to_string())),
            );
            json_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                json!({"code": 500, "error": err.to_string(), "msg": err.to_string()}),
                None,
            )
        }
    }
}

async fn post_organize(
    State(state): State<Arc<AppState>>,
    Extension(logs): Extension<LogStore>,
    Extension(action): Extension<FileAction>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    if let Some(response) = unauthorized(&state, &headers, &query) {
        return response;
    }
    // Do not accept cross-origin simple form or text/plain writes.
    if !headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("application/json"))
    {
        return error_json(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "请使用 application/json",
        );
    }
    let bytes = match take_json_body(body, &headers) {
        Ok(bytes) => bytes,
        Err(response) => return response,
    };
    let Some(body) = parse_body(&bytes) else {
        return error_json(StatusCode::BAD_REQUEST, "请求格式无效");
    };
    let Ok(client) = cloud_client(&state) else {
        return error_json(StatusCode::INTERNAL_SERVER_ERROR, "无法初始化云端连接");
    };
    if !client.has_credentials() {
        return error_json(StatusCode::FORBIDDEN, "请先登录光鸭网盘");
    }
    let result = match client.organize(action, &Value::Object(body)).await {
        Ok(result) => result,
        Err(error) => return error_json(StatusCode::BAD_REQUEST, error),
    };
    // Log only counts: no names, IDs, raw service messages or metadata.
    if let Some(rows) = result["results"].as_array() {
        let count = |state: &str| rows.iter().filter(|row| row["state"] == state).count();
        if action != FileAction::CopyStatus || count("pending") + count("running") == 0 {
            logging::system(
                &logs,
                if result["success"] == true {
                    "INFO"
                } else {
                    "ERROR"
                },
                &format!(
                    "{}：已提交 {}，完成 {}，失败 {}，未确认 {}",
                    action.label(),
                    count("submitted"),
                    count("completed"),
                    count("failed"),
                    count("unknown")
                ),
                "",
            );
        }
    }
    json_response(StatusCode::OK, result, None)
}

fn move_file_ids(body: &Map<String, Value>) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    match body.get("fileIds") {
        Some(Value::Array(items)) => {
            for item in items {
                let text = value_to_text(item);
                let text = text.trim();
                if !text.is_empty() {
                    ids.push(text.to_owned());
                }
            }
        }
        // G-23 intentionally keeps Rust's safer behaviour: a string `fileIds`
        // is one id, unlike legacy which split it into characters.
        Some(Value::String(text)) if !text.trim().is_empty() => {
            ids.push(text.trim().to_owned());
        }
        _ => (),
    }
    if ids.is_empty()
        && let Some(single) = body.get("fileId")
    {
        let text = value_to_text(single);
        let text = text.trim();
        if !text.is_empty() {
            ids.push(text.to_owned());
        }
    }
    ids
}

async fn post_move(
    State(state): State<Arc<AppState>>,
    Extension(logs): Extension<LogStore>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    if let Some(response) = unauthorized(&state, &headers, &query) {
        return response;
    }
    let bytes = match take_json_body(body, &headers) {
        Ok(bytes) => bytes,
        Err(response) => return response,
    };
    let Some(body) = parse_body(&bytes) else {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({"error": "请求格式无效"}),
            None,
        );
    };
    let ids = move_file_ids(&body);
    if ids.is_empty() {
        return error_json(StatusCode::BAD_REQUEST, "请选择要移动的文件");
    }
    let target = string_field(&body, "targetParentId");
    let client = match cloud_client(&state) {
        Ok(client) => client,
        Err(err) => return error_json(StatusCode::INTERNAL_SERVER_ERROR, &err.to_string()),
    };
    match client.move_files(&ids, &target).await {
        Ok(reply) => {
            // G-23: keep Rust's authoritative `success`/`moved` fields (cloud
            // reply keys cannot overwrite them), documented in D45 report.
            let mut object = reply.as_object().cloned().unwrap_or_default();
            object.insert("success".to_owned(), json!(true));
            object.insert("moved".to_owned(), json!(ids.len()));
            logging::system(
                &logs,
                "INFO",
                &format!(
                    "📦 移动网盘文件 {} 项至目录 ID '{}'",
                    ids.len(),
                    if target.is_empty() {
                        "根目录"
                    } else {
                        &target
                    }
                ),
                "",
            );
            json_response(StatusCode::OK, Value::Object(object), None)
        }
        Err(err) => {
            logging::system(
                &logs,
                "ERROR",
                "❌ 移动网盘文件失败",
                &format!("错误: {}", logging::error_details(&err.to_string())),
            );
            error_json(StatusCode::INTERNAL_SERVER_ERROR, &err.to_string())
        }
    }
}

fn delete_file_ids(body: &Map<String, Value>) -> Vec<String> {
    fn push(ids: &mut Vec<String>, value: &Value) {
        let text = value_to_text(value);
        let text = text.trim();
        if !text.is_empty() && !ids.iter().any(|existing| existing == text) {
            ids.push(text.to_owned());
        }
    }
    let mut ids: Vec<String> = Vec::new();
    match body.get("fileId") {
        Some(Value::Array(items)) => {
            for item in items {
                push(&mut ids, item);
            }
        }
        Some(value) => push(&mut ids, value),
        None => (),
    }
    if ids.is_empty() {
        match body.get("fileIds") {
            Some(Value::Array(items)) => {
                for item in items {
                    push(&mut ids, item);
                }
            }
            Some(value) => push(&mut ids, value),
            None => (),
        }
    }
    ids
}

fn delete_success_payload(reply: &Value) -> Value {
    // Legacy spreads `**res` after `{status, msg}` so cloud reply keys win.
    let mut object = Map::new();
    object.insert("status".to_owned(), json!("success"));
    object.insert("msg".to_owned(), json!("删除成功"));
    if let Some(reply_object) = reply.as_object() {
        for (key, value) in reply_object {
            object.insert(key.clone(), value.clone());
        }
    }
    Value::Object(object)
}

async fn post_delete_file(
    State(state): State<Arc<AppState>>,
    Extension(logs): Extension<LogStore>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    if let Some(response) = unauthorized(&state, &headers, &query) {
        return response;
    }
    let bytes = match take_json_body(body, &headers) {
        Ok(bytes) => bytes,
        Err(response) => return response,
    };
    let Some(body) = parse_body(&bytes) else {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({"error": "请求格式无效"}),
            None,
        );
    };
    // D44 P1: accept `fileId` as a string or array, and the `fileIds` alias.
    let ids = delete_file_ids(&body);
    if ids.is_empty() {
        return error_json(StatusCode::BAD_REQUEST, "请提供 fileId");
    }
    let client = match cloud_client(&state) {
        Ok(client) => client,
        Err(err) => return error_json(StatusCode::INTERNAL_SERVER_ERROR, &err.to_string()),
    };
    match client.delete_file_batch(&ids).await {
        Ok(reply) => {
            logging::system(
                &logs,
                "INFO",
                &format!("🗑️ 网盘文件移入回收站 (ID: {})", ids.join(", ")),
                "",
            );
            json_response(StatusCode::OK, delete_success_payload(&reply), None)
        }
        Err(DeleteFileError::Business(message)) => {
            logging::system(
                &logs,
                "ERROR",
                "❌ 删除网盘文件失败",
                &format!("错误: {}", logging::error_details(&message)),
            );
            error_json(StatusCode::BAD_REQUEST, &message)
        }
        Err(DeleteFileError::Other(err)) => {
            logging::system(
                &logs,
                "ERROR",
                "❌ 删除网盘文件失败",
                &format!("错误: {}", logging::error_details(&err.to_string())),
            );
            error_json(StatusCode::INTERNAL_SERVER_ERROR, &err.to_string())
        }
    }
}

fn id_list(body: &Map<String, Value>) -> Vec<String> {
    let mut ids = Vec::new();
    match body.get("fileIds") {
        Some(Value::Array(items)) => {
            for item in items {
                let text = value_to_text(item);
                let text = text.trim();
                if !text.is_empty() {
                    ids.push(text.to_owned());
                }
            }
        }
        Some(Value::String(text)) if !text.trim().is_empty() => {
            ids.push(text.trim().to_owned());
        }
        _ => (),
    }
    ids
}

async fn post_trash_restore(
    State(state): State<Arc<AppState>>,
    Extension(logs): Extension<LogStore>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    if let Some(response) = unauthorized(&state, &headers, &query) {
        return response;
    }
    let bytes = match take_json_body(body, &headers) {
        Ok(bytes) => bytes,
        Err(response) => return response,
    };
    let Some(body) = parse_body(&bytes) else {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({"error": "请求格式无效"}),
            None,
        );
    };
    let ids = id_list(&body);
    if ids.is_empty() {
        return error_json(StatusCode::BAD_REQUEST, "请提供要还原的文件 ID (fileIds)");
    }
    let client = match cloud_client(&state) {
        Ok(client) => client,
        Err(err) => return error_json(StatusCode::INTERNAL_SERVER_ERROR, &err.to_string()),
    };
    match client.restore_trash_files(&ids).await {
        Ok(result) => {
            logging::system(
                &logs,
                "SUCCESS",
                &format!("♻️ 从回收站还原了 {} 个文件/文件夹", ids.len()),
                "",
            );
            json_response(
                StatusCode::OK,
                json!({"status": "success", "result": result}),
                None,
            )
        }
        Err(err) => error_json(StatusCode::INTERNAL_SERVER_ERROR, &err.to_string()),
    }
}

async fn post_trash_delete(
    State(state): State<Arc<AppState>>,
    Extension(logs): Extension<LogStore>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    if let Some(response) = unauthorized(&state, &headers, &query) {
        return response;
    }
    let bytes = match take_json_body(body, &headers) {
        Ok(bytes) => bytes,
        Err(response) => return response,
    };
    let Some(body) = parse_body(&bytes) else {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({"error": "请求格式无效"}),
            None,
        );
    };
    let ids = id_list(&body);
    if ids.is_empty() {
        return error_json(
            StatusCode::BAD_REQUEST,
            "请提供要彻底删除的文件 ID (fileIds)",
        );
    }
    let client = match cloud_client(&state) {
        Ok(client) => client,
        Err(err) => return error_json(StatusCode::INTERNAL_SERVER_ERROR, &err.to_string()),
    };
    match client.delete_files(&ids).await {
        Ok(result) => {
            logging::system(
                &logs,
                "INFO",
                &format!("🗑️ 从回收站彻底永久删除了 {} 个文件/文件夹", ids.len()),
                "",
            );
            json_response(
                StatusCode::OK,
                json!({"status": "success", "result": result}),
                None,
            )
        }
        Err(err) => error_json(StatusCode::INTERNAL_SERVER_ERROR, &err.to_string()),
    }
}

async fn post_trash_clear(
    State(state): State<Arc<AppState>>,
    Extension(logs): Extension<LogStore>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if let Some(response) = unauthorized(&state, &headers, &query) {
        return response;
    }
    let client = match cloud_client(&state) {
        Ok(client) => client,
        Err(err) => return error_json(StatusCode::INTERNAL_SERVER_ERROR, &err.to_string()),
    };
    match client.clear_recycle_bin().await {
        Ok(result) => {
            logging::system(&logs, "WARN", "🧹 一键清空了云端回收站", "");
            json_response(
                StatusCode::OK,
                json!({"status": "success", "result": result}),
                None,
            )
        }
        Err(err) => error_json(StatusCode::INTERNAL_SERVER_ERROR, &err.to_string()),
    }
}

struct UploadGate {
    max: Arc<dyn Fn() -> usize + Send + Sync>,
    active: Mutex<usize>,
    waiting: tokio::sync::Semaphore,
    turn: tokio::sync::Mutex<()>,
    notify: tokio::sync::Notify,
    settings_events: bool,
}

struct UploadSlot {
    gate: Arc<UploadGate>,
}

impl Drop for UploadSlot {
    fn drop(&mut self) {
        if let Ok(mut active) = self.gate.active.lock() {
            *active = active.saturating_sub(1);
        }
        self.gate.notify.notify_one();
    }
}

impl UploadGate {
    fn new(max: Arc<dyn Fn() -> usize + Send + Sync>) -> Self {
        Self {
            max,
            active: Mutex::new(0),
            waiting: tokio::sync::Semaphore::new(1024),
            turn: tokio::sync::Mutex::new(()),
            notify: tokio::sync::Notify::new(),
            settings_events: false,
        }
    }

    async fn acquire(self: &Arc<Self>, cancel: &CancelToken) -> Option<UploadSlot> {
        let _reservation = self.waiting.try_acquire().ok()?;
        // Tokio's FIFO mutex gives exactly one head the right to check
        // capacity. Dropping an acquire future removes its queue position.
        let _turn = tokio::select! {
            biased;
            _ = cancel.cancelled() => return None,
            turn = self.turn.lock() => turn,
        };
        loop {
            if cancel.is_cancelled() {
                return None;
            }
            let limit = (self.max)().clamp(1, 8);
            {
                let mut active = self.active.lock().unwrap_or_else(|err| err.into_inner());
                if *active < limit {
                    *active += 1;
                    return Some(UploadSlot { gate: self.clone() });
                }
            }
            tokio::select! {
                _ = cancel.cancelled() => return None,
                _ = self.notify.notified() => {}
                // Standalone callback providers may have no change event.
                _ = tokio::time::sleep(Duration::from_millis(100)), if !self.settings_events => {}
            }
        }
    }
}

pub(super) struct UploadRuntime {
    badge_cache: Mutex<Option<(std::time::Instant, Value)>>,
    body_budget: Arc<tokio::sync::Semaphore>,
    file_tasks: Mutex<HashMap<String, Value>>,
    folder_tasks: Mutex<HashMap<String, Value>>,
    cancels: Mutex<HashMap<String, CancelToken>>,
    seq: AtomicU64,
    gate: Arc<UploadGate>,
    limiter: Arc<dyn upload::oss::RateLimiter>,
}

impl UploadRuntime {
    #[cfg(test)]
    fn new() -> Self {
        Self::with_gate_and_limiter(
            Arc::new(UploadGate::new(Arc::new(|| 2))),
            upload::wiring::shared_rate_limiter(Arc::new(|| 0)),
        )
    }

    pub(super) fn settings_changed(&self) {
        self.gate.notify.notify_one();
    }

    pub(super) fn with_config(config: Arc<Mutex<crate::config::ConfigStore>>) -> Self {
        let gate_config = config.clone();
        let mut gate = UploadGate::new(Arc::new(move || {
            let store = gate_config.lock().unwrap_or_else(|err| err.into_inner());
            super::clamp_setting(store.data(), "max_concurrent_uploads", 1, 8, 2) as usize
        }));
        gate.settings_events = true;
        let gate = Arc::new(gate);
        let rate_config = config;
        let limiter = upload::wiring::shared_rate_limiter(Arc::new(move || {
            let store = rate_config.lock().unwrap_or_else(|err| err.into_inner());
            upload::wiring::upload_rate_bps_from_config(store.data()).unwrap_or(0)
        }));
        Self::with_gate_and_limiter(gate, limiter)
    }

    fn with_gate_and_limiter(
        gate: Arc<UploadGate>,
        limiter: Arc<dyn upload::oss::RateLimiter>,
    ) -> Self {
        Self {
            badge_cache: Mutex::new(None),
            body_budget: Arc::new(tokio::sync::Semaphore::new(BROWSER_BUDGET)),
            file_tasks: Mutex::new(HashMap::new()),
            folder_tasks: Mutex::new(HashMap::new()),
            cancels: Mutex::new(HashMap::new()),
            seq: AtomicU64::new(0),
            gate,
            limiter,
        }
    }

    fn physical(&self, state: &AppState) -> upload::oss::Physical {
        let store = lock_config(state);
        upload::wiring::physical_from_config_with_limiter(store.data(), Some(self.limiter.clone()))
    }

    fn new_id(&self, prefix: &str) -> String {
        let millis = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_millis() as u64)
            .unwrap_or(0);
        let seq = self.seq.fetch_add(1, Ordering::Relaxed);
        let bytes = crate::crypto::random_bytes::<3>();
        format!(
            "{prefix}_{millis}_{seq}_{}",
            crate::crypto::hex_encode(&bytes)
        )
    }

    fn insert_file(&self, id: &str, task: Value, cancel: CancelToken) {
        self.cancels
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .insert(id.to_owned(), cancel);
        self.file_tasks
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .insert(id.to_owned(), task);
    }

    fn insert_folder(&self, id: &str, task: Value, cancel: CancelToken) {
        self.cancels
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .insert(id.to_owned(), cancel);
        self.folder_tasks
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .insert(id.to_owned(), task);
    }

    fn update_file(&self, id: &str, update: impl FnOnce(&mut Value)) {
        if let Some(task) = self
            .file_tasks
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .get_mut(id)
        {
            update(task);
        }
    }

    fn update_folder(&self, id: &str, update: impl FnOnce(&mut Value)) {
        if let Some(task) = self
            .folder_tasks
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .get_mut(id)
        {
            update(task);
        }
    }

    fn is_folder_task(&self, id: &str) -> bool {
        self.folder_tasks
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .contains_key(id)
    }

    fn snapshot_task(&self, id: &str) -> Option<Value> {
        if let Some(task) = self
            .file_tasks
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .get(id)
        {
            return Some(filter_internal(task));
        }
        self.folder_tasks
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .get(id)
            .map(filter_internal)
    }

    /// Unfiltered clones for the summary aggregator (internal speed-check keys
    /// are ignored by the field reads and never serialized).
    fn badge_summary(&self, state: &AppState) -> Value {
        let mut cache = self.badge_cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((at, value)) = cache.as_ref()
            && at.elapsed() < Duration::from_millis(400)
        {
            return value.clone();
        }
        let active = |tasks: &Mutex<HashMap<String, Value>>| -> Map<String, Value> {
            tasks
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
                .filter(|(_, t)| {
                    matches!(
                        t["status"].as_str(),
                        Some("running" | "pending" | "scanning" | "uploading")
                    )
                })
                .map(|(id, t)| {
                    let fields = [
                        "status",
                        "speedBytes",
                        "fileSize",
                        "totalBytes",
                        "uploadedBytes",
                        "finishedBytes",
                        "currentFileUploaded",
                    ];
                    (
                        id.clone(),
                        Value::Object(
                            fields
                                .into_iter()
                                .map(|key| (key.to_owned(), t[key].clone()))
                                .collect(),
                        ),
                    )
                })
                .collect()
        };
        let value = state.transfers.badge_summary(
            &active(&self.file_tasks),
            &active(&self.folder_tasks),
            now_secs(),
        );
        *cache = Some((std::time::Instant::now(), value.clone()));
        value
    }

    fn summary_tasks(&self) -> (Map<String, Value>, Map<String, Value>) {
        let files = self
            .file_tasks
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .clone();
        let folders = self
            .folder_tasks
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .clone();
        (files.into_iter().collect(), folders.into_iter().collect())
    }

    fn all_tasks(&self) -> Value {
        let mut result = Map::new();
        for (id, task) in self
            .file_tasks
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .iter()
        {
            let mut item = filter_internal(task);
            if let Some(object) = item.as_object_mut() {
                object.insert("taskType".to_owned(), json!("file"));
            }
            result.insert(id.clone(), item);
        }
        for (id, task) in self
            .folder_tasks
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .iter()
        {
            let mut item = filter_internal(task);
            if let Some(object) = item.as_object_mut() {
                object.insert("taskType".to_owned(), json!("folder"));
            }
            result.insert(id.clone(), item);
        }
        Value::Object(result)
    }

    fn cancel(&self, id: &str) -> bool {
        let token = self
            .cancels
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .get(id)
            .cloned();
        let mut found = false;
        let mut folder = self
            .folder_tasks
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        if let Some(task) = folder.get_mut(id) {
            if let Some(token) = &token {
                token.cancel();
            }
            task["status"] = json!("cancelled");
            task["stage"] = json!("cancelled");
            task["stageText"] = json!("任务已被用户取消");
            task["finishTime"] = json!(now_secs());
            reset_task_speed(task, "0 KB/s");
            found = true;
        }
        drop(folder);
        let mut files = self
            .file_tasks
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        if let Some(task) = files.get_mut(id) {
            if let Some(token) = &token {
                token.cancel();
            }
            task["status"] = json!("cancelled");
            task["stage"] = json!("cancelled");
            task["stageText"] = json!("上传已取消");
            task["finishTime"] = json!(now_secs());
            reset_task_speed(task, "0 KB/s");
            found = true;
        }
        found
    }

    fn clear_completed(&self) -> usize {
        let mut removed: Vec<String> = Vec::new();
        {
            let mut files = self
                .file_tasks
                .lock()
                .unwrap_or_else(|err| err.into_inner());
            files.retain(|id, task| {
                let done = matches!(
                    task["status"].as_str(),
                    Some("completed" | "failed" | "cancelled")
                );
                if done {
                    removed.push(id.clone());
                }
                !done
            });
        }
        {
            let mut folders = self
                .folder_tasks
                .lock()
                .unwrap_or_else(|err| err.into_inner());
            folders.retain(|id, task| {
                let done = matches!(
                    task["status"].as_str(),
                    Some("completed" | "partially_failed" | "cancelled" | "failed")
                );
                if done {
                    removed.push(id.clone());
                }
                !done
            });
        }
        if !removed.is_empty() {
            let mut cancels = self.cancels.lock().unwrap_or_else(|err| err.into_inner());
            for id in &removed {
                cancels.remove(id);
            }
        }
        removed.len()
    }
}

fn filter_internal(task: &Value) -> Value {
    match task {
        Value::Object(map) => Value::Object(
            map.iter()
                .filter(|(key, _)| !key.starts_with('_'))
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect(),
        ),
        other => other.clone(),
    }
}

fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs_f64())
        .unwrap_or(0.0)
}

/// Internal rolling sample buffer kept on upload tasks (stripped by
/// `filter_internal`). Entries are `[timestamp_secs, cumulative_bytes]`.
const UPLOAD_SPEED_SAMPLES_KEY: &str = "_speed_samples";

fn task_speed_samples(task: &Value) -> Vec<(f64, f64)> {
    task.get(UPLOAD_SPEED_SAMPLES_KEY)
        .and_then(Value::as_array)
        .map(|rows| {
            rows.iter()
                .filter_map(|row| {
                    let pair = row.as_array()?;
                    Some((pair.first()?.as_f64()?, pair.get(1)?.as_f64()?))
                })
                .collect()
        })
        .unwrap_or_default()
}

fn last_speed_sample(task: &Value) -> Option<(f64, f64)> {
    let rows = task.get(UPLOAD_SPEED_SAMPLES_KEY)?.as_array()?;
    let pair = rows.last()?.as_array()?;
    Some((pair.first()?.as_f64()?, pair.get(1)?.as_f64()?))
}

fn store_speed_samples(task: &mut Value, sampler: &crate::speed::SpeedSampler) {
    let rows: Vec<Value> = sampler
        .points()
        .map(|(timestamp, bytes)| json!([timestamp, bytes]))
        .collect();
    task[UPLOAD_SPEED_SAMPLES_KEY] = Value::Array(rows);
}

/// Stop a finished/paused/cancelled upload from contributing speed and clear
/// its sample history so a later attempt starts a fresh window.
fn reset_task_speed(task: &mut Value, speed_text: &str) {
    task["speedBytes"] = json!(0.0);
    task["speed"] = json!(speed_text);
    if let Some(object) = task.as_object_mut() {
        object.remove(UPLOAD_SPEED_SAMPLES_KEY);
    }
}

/// Smoothed upload speed: same bounded 5 s sliding window as download task
/// cards and the top summary. Samples are gated by `min_dt` (0.8-1.0 s); the
/// displayed value is window bytes / elapsed window, never a single delta.
fn update_progress_speed(task: &mut Value, done_bytes: f64, min_dt: f64, now: f64) {
    if let Some((last_ts, last_bytes)) = last_speed_sample(task)
        && now - last_ts + 1e-9 < min_dt.max(0.0)
        && done_bytes >= last_bytes
    {
        return;
    }
    let mut sampler = crate::speed::SpeedSampler::from_points(
        task_speed_samples(task),
        crate::speed::SPEED_WINDOW_SECS,
    );
    let speed = sampler.observe(now, done_bytes, min_dt);
    store_speed_samples(task, &sampler);
    if let Some(speed) = speed {
        task["speedBytes"] = json!(speed);
        task["speed"] = json!(crate::transfers::format_speed(speed));
    }
}

fn start_file_upload(
    runtime: &Arc<UploadRuntime>,
    state: &Arc<AppState>,
    logs: &LogStore,
    path: std::path::PathBuf,
    parent: String,
    file_name: String,
    spool: Option<(tempfile::TempPath, BodyPermit)>,
) -> String {
    let file_size = fs::metadata(&path).map(|meta| meta.len()).unwrap_or(0);
    let id = runtime.new_id("up");
    let cancel = CancelToken::new();
    let task = json!({
        "id": id,
        "fileName": file_name,
        "fileSize": file_size,
        "parentId": parent,
        "status": "pending",
        "stage": "queued",
        "stageText": "排队等待上传槽位...",
        "percent": 0,
        "uploadedBytes": 0,
        "totalBytes": file_size,
        "isInstant": false,
        "result": null,
        "error": null,
        "startTime": now_secs(),
        "finishTime": null
    });
    runtime.insert_file(&id, task, cancel.clone());
    let runtime = runtime.clone();
    let state = state.clone();
    let logs = logs.clone();
    let worker_id = id.clone();
    let worker_cancel = cancel;
    tokio::spawn(async move {
        run_file_upload(
            runtime,
            state,
            logs,
            worker_id,
            path,
            parent,
            file_name,
            file_size,
            worker_cancel,
        )
        .await;
        drop(spool);
    });
    id
}

#[allow(clippy::too_many_arguments)]
async fn run_file_upload(
    runtime: Arc<UploadRuntime>,
    state: Arc<AppState>,
    logs: LogStore,
    id: String,
    path: std::path::PathBuf,
    parent: String,
    file_name: String,
    file_size: u64,
    cancel: CancelToken,
) {
    let Some(_slot) = runtime.gate.acquire(&cancel).await else {
        runtime.update_file(&id, |task| {
            let stopped = cancel.is_cancelled();
            let status = if stopped { "cancelled" } else { "failed" };
            task["status"] = json!(status);
            task["stage"] = json!(status);
            task["stageText"] = if stopped {
                json!("上传任务已取消")
            } else {
                json!("上传队列已满，请稍后重试")
            };
            if !stopped {
                task["error"] = task["stageText"].clone();
            }
            task["finishTime"] = json!(now_secs());
            reset_task_speed(task, "0 KB/s");
        });
        runtime
            .cancels
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .remove(&id);
        return;
    };
    runtime.update_file(&id, |task| {
        if task["status"] != "cancelled" {
            task["status"] = json!("running");
            task["stage"] = json!("hashing");
            task["stageText"] = json!("正在计算特征哈希 (MD5 / GCID / CID)...");
        }
    });
    let client = match cloud_client(&state) {
        Ok(client) => client,
        Err(err) => {
            if !cancel.is_cancelled() {
                logging::system(
                    &logs,
                    "ERROR",
                    &format!("❌ 上传文件至网盘失败: {file_name}"),
                    &format!("错误: {}", logging::error_details(&err.to_string())),
                );
            }
            finish_file_failure(
                &runtime,
                &id,
                &err.to_string(),
                "云服务客户端不可用，请检查网盘登录状态后重试",
                &cancel,
            );
            runtime
                .cancels
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&id);
            return;
        }
    };
    let progress_runtime = runtime.clone();
    let progress_id = id.clone();
    let progress_name = file_name.clone();
    let progress_cancel = cancel.clone();
    let callback = move |event: Progress| {
        let progress_runtime = &progress_runtime;
        let progress_id = &progress_id;
        let progress_name = &progress_name;
        progress_runtime.update_file(progress_id, |task| {
            if task["status"] == "cancelled" || progress_cancel.is_cancelled() {
                return;
            }
            let _ = progress_name;
            match event {
                Progress::Hashing { percent, .. } => {
                    let percent = i64::from(percent).clamp(0, 15);
                    task["stage"] = json!("hashing");
                    task["percent"] = json!(percent);
                    task["stageText"] = json!(format!("正在单遍流式计算特征哈希: {percent}%"));
                }
                Progress::HashReady => {
                    task["stage"] = json!("flash_checking");
                    task["stageText"] = json!("哈希就绪，正在检查秒传...");
                    task["percent"] = json!(15);
                }
                Progress::Uploading {
                    uploaded,
                    total,
                    percent,
                } => {
                    let mapped = (15 + (percent as i64 * 8) / 10).clamp(15, 95);
                    task["stage"] = json!("uploading");
                    task["percent"] = json!(mapped);
                    task["uploadedBytes"] = json!(uploaded);
                    task["totalBytes"] = json!(total);
                    task["stageText"] = json!(format!("正在上传至阿里云 OSS: {percent}%"));
                    update_progress_speed(task, uploaded as f64, 0.8, now_secs());
                }
                Progress::Verifying => {
                    task["stage"] = json!("verifying");
                    task["stageText"] = json!("数据推送完成，云端校验建档中...");
                    task["percent"] = json!(98);
                }
                Progress::FlashHit => {
                    task["stage"] = json!("completed");
                    task["stageText"] = json!("⚡ 秒传成功，文件已直接入库！");
                    task["percent"] = json!(100);
                    task["isInstant"] = json!(true);
                }
            }
        });
    };
    let physical = runtime.physical(&state);
    let target_label = if parent.is_empty() {
        "根目录".to_owned()
    } else {
        parent.clone()
    };
    logging::system(
        &logs,
        "INFO",
        &format!(
            "⬆️ 开始上传文件至网盘: {file_name} (大小: {}, 目标父目录ID: '{target_label}')",
            format_size(file_size as f64)
        ),
        "",
    );
    let result = upload::upload_file(
        &client,
        &path,
        &parent,
        Some(&file_name),
        &cancel,
        Some(physical),
        callback,
    )
    .await;
    match result {
        Ok(value) => {
            let mut completed = false;
            runtime.update_file(&id, |task| {
                if task["status"] == "cancelled" || cancel.is_cancelled() {
                    return;
                }
                completed = true;
                task["status"] = json!("completed");
                task["percent"] = json!(100);
                task["uploadedBytes"] = json!(file_size);
                reset_task_speed(task, "完成");
                task["finishTime"] = json!(now_secs());
                task["result"] = value;
                if task["isInstant"] != true {
                    task["stage"] = json!("completed");
                    task["stageText"] = json!("✅ 实体文件上传成功！");
                }
            });
            if completed {
                logging::system(
                    &logs,
                    "SUCCESS",
                    &format!("⬆️ 成功上传文件至网盘: {file_name}"),
                    "",
                );
            }
        }
        Err(upload::UploadError::Cancelled) => {
            runtime.update_file(&id, |task| {
                task["status"] = json!("cancelled");
                task["stage"] = json!("cancelled");
                task["stageText"] = json!("⏹️ 上传任务已取消");
                task["finishTime"] = json!(now_secs());
                reset_task_speed(task, "0 KB/s");
            });
        }
        Err(err) => {
            if !cancel.is_cancelled() {
                logging::system(
                    &logs,
                    "ERROR",
                    &format!("❌ 上传文件至网盘失败: {file_name}"),
                    &format!("错误: {}", logging::error_details(&err.to_string())),
                );
            }
            finish_file_failure(
                &runtime,
                &id,
                &err.to_string(),
                &user_upload_error(&err),
                &cancel,
            );
        }
    }
    runtime
        .cancels
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .remove(&id);
}

/// D83 F-11: user-facing Chinese upload error; raw upstream English/codes
/// stay in server logs only.
fn user_upload_error(err: &upload::UploadError) -> String {
    use upload::UploadError as E;
    match err {
        E::Local(_) => "本地文件读取失败，请检查文件是否存在或可读",
        E::Cancelled => "上传任务已取消",
        E::Worker => "上传任务异常中断，请重试",
        E::Request("token") => "获取上传凭证失败，请检查网盘登录状态或稍后重试",
        E::Request(_) => "上传请求失败，请稍后重试",
        E::Invalid(_) => "云端返回数据格式异常，请稍后重试",
        E::PhysicalUnsupported => "当前环境不支持实体上传",
        E::Config(_) => "存储服务配置不可用，请检查配置后重试",
        E::Provider(_) => "暂不支持该存储服务商",
        E::Storage(_) => "文件上传到云存储失败，请稍后重试",
        E::Integrity => "上传文件校验失败，请重试",
        E::Token(_, _) => "获取上传凭证失败，请检查网盘登录状态或稍后重试",
        E::Verification(_, _) => "云端文件校验未通过，请稍后重试",
        E::Timeout(_) => "等待云端确认超时，请稍后重试",
        E::ResultUnknown(_) => "上传结果未知，请核对网盘文件后再决定是否重新上传",
        E::Conflict(_) => "目标目录已存在同名文件或目录",
        E::SizeMismatch => "上传文件大小与源文件不一致，请重试",
    }
    .to_owned()
}

fn finish_file_failure(
    runtime: &Arc<UploadRuntime>,
    id: &str,
    raw_message: &str,
    display_message: &str,
    cancel: &CancelToken,
) {
    runtime.update_file(id, |task| {
        if cancel.is_cancelled() || task["status"] == "cancelled" {
            task["status"] = json!("cancelled");
            task["stage"] = json!("cancelled");
            task["stageText"] = json!("⏹️ 上传任务已取消");
        } else {
            task["status"] = json!("failed");
            task["stage"] = json!("failed");
            // Keep the stable machine/parity error field; the user-facing card
            // renders stageText (localized) and never shows raw upstream text.
            task["error"] = json!(raw_message);
            task["stageText"] = json!(format!("❌ 上传失败: {display_message}"));
        }
        task["finishTime"] = json!(now_secs());
        reset_task_speed(task, "0 KB/s");
    });
}

const IGNORED_NAMES: [&str; 10] = [
    "@eaDir",
    ".DS_Store",
    "Thumbs.db",
    "desktop.ini",
    ".git",
    ".svn",
    ".hg",
    "__MACOSX",
    ".upload_tmp_",
    ".stversions",
];

fn ignored_entry(name: &str) -> bool {
    let clean = name.trim();
    let mut ignored = IGNORED_NAMES.contains(&clean);
    if clean == ".debris" || clean.starts_with("._") || clean.starts_with(".upload_tmp_") {
        ignored = true;
    }
    ignored
}

struct FolderFile {
    rel_path: String,
    abs_path: std::path::PathBuf,
    size: u64,
    rel_dir: String,
    name: String,
}

fn walk_folder(
    current: &Path,
    rel_dir: &str,
    dirs: &mut HashSet<String>,
    files: &mut Vec<FolderFile>,
    total: &mut u64,
) -> std::io::Result<()> {
    for entry in fs::read_dir(current)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().to_string();
        if ignored_entry(&name) {
            continue;
        }
        let file_type = entry.file_type()?;
        let path = entry.path();
        let rel = if rel_dir.is_empty() {
            name.clone()
        } else {
            format!("{rel_dir}/{name}")
        };
        if file_type.is_dir() {
            dirs.insert(rel.clone());
            walk_folder(&path, &rel, dirs, files, total)?;
        } else if file_type.is_file() {
            let size = entry.metadata().map(|meta| meta.len()).unwrap_or(0);
            files.push(FolderFile {
                rel_path: rel,
                abs_path: path,
                size,
                rel_dir: rel_dir.to_owned(),
                name,
            });
            *total += size;
        }
    }
    Ok(())
}

fn start_folder_upload(
    runtime: &Arc<UploadRuntime>,
    state: &Arc<AppState>,
    logs: &LogStore,
    root: std::path::PathBuf,
    target_parent: String,
) -> String {
    let folder_name = root
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .unwrap_or("新建文件夹")
        .to_owned();
    let root_display = root.to_string_lossy().replace('\\', "/");
    logging::system(
        logs,
        "INFO",
        &format!(
            "📁 开始扫描 NAS 文件夹准备上传: {folder_name} (路径: {root_display}, 目标父目录ID: '{}')",
            if target_parent.is_empty() {
                "根目录"
            } else {
                &target_parent
            }
        ),
        "",
    );
    let id = runtime.new_id("fup");
    let cancel = CancelToken::new();
    let task = json!({
        "id": id,
        "type": "folder",
        "source": "nas",
        "name": folder_name,
        "rootPath": root.to_string_lossy().replace('\\', "/"),
        "targetParentId": target_parent,
        "status": "pending",
        "stage": "queued",
        "stageText": "排队等待上传槽位...",
        "totalFiles": 0,
        "finishedFiles": 0,
        "skippedFiles": 0,
        "failedFiles": 0,
        "totalBytes": 0,
        "finishedBytes": 0,
        "currentFile": "",
        "currentFilePercent": 0,
        "overallPercent": 0,
        "speed": "0 KB/s",
        "speedBytes": 0,
        "startTime": now_secs(),
        "finishTime": null,
        "errors": []
    });
    runtime.insert_folder(&id, task, cancel.clone());
    let runtime = runtime.clone();
    let state = state.clone();
    let logs = logs.clone();
    let worker_id = id.clone();
    tokio::spawn(async move {
        run_folder_upload(runtime, state, logs, worker_id, root, folder_name, cancel).await;
    });
    id
}

#[allow(clippy::too_many_arguments)]
async fn run_folder_upload(
    runtime: Arc<UploadRuntime>,
    state: Arc<AppState>,
    logs: LogStore,
    id: String,
    root: std::path::PathBuf,
    folder_name: String,
    cancel: CancelToken,
) {
    let Some(scan_slot) = runtime.gate.acquire(&cancel).await else {
        if !cancel.is_cancelled() {
            return finish_folder_failure(
                &runtime,
                &id,
                &logs,
                &folder_name,
                "上传队列已满，请稍后重试",
            );
        }
        runtime.update_folder(&id, |task| {
            task["status"] = json!("cancelled");
            task["stage"] = json!("cancelled");
            task["stageText"] = json!("文件夹上传已取消");
            task["finishTime"] = json!(now_secs());
            reset_task_speed(task, "0 KB/s");
        });
        runtime
            .cancels
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .remove(&id);
        return;
    };
    runtime.update_folder(&id, |task| {
        task["status"] = json!("scanning");
        task["stage"] = json!("scanning");
        task["stageText"] = json!("正在扫描目录结构与统计文件...");
    });
    let scan_root = root.clone();
    let scan = tokio::task::spawn_blocking(move || {
        let mut dirs = HashSet::new();
        let mut files = Vec::new();
        let mut total = 0u64;
        walk_folder(&scan_root, "", &mut dirs, &mut files, &mut total).map(|_| (dirs, files, total))
    })
    .await;
    let (dirs, files, total_bytes) = match scan {
        Ok(Ok(result)) => result,
        Ok(Err(err)) => {
            finish_folder_failure(
                &runtime,
                &id,
                &logs,
                &folder_name,
                &format!("目录扫描失败: {err}"),
            );
            return;
        }
        Err(_) => {
            finish_folder_failure(&runtime, &id, &logs, &folder_name, "目录扫描失败");
            return;
        }
    };
    let total_files = files.len();
    runtime.update_folder(&id, |task| {
        task["totalFiles"] = json!(total_files);
        task["totalBytes"] = json!(total_bytes);
        task["stage"] = json!("creating_tree");
        task["stageText"] = json!(format!(
            "目录扫描完成，共 {total_files} 个文件 ({})，正在同步网盘文件夹...",
            format_size(total_bytes as f64)
        ));
    });
    logging::system(
        &logs,
        "INFO",
        &format!(
            "📁 扫描完成: {folder_name}，共计 {total_files} 个文件，总大小 {}，开始同步云端目录树",
            format_size(total_bytes as f64)
        ),
        "",
    );
    let client = match cloud_client(&state) {
        Ok(client) => client,
        Err(_) => {
            finish_folder_failure(
                &runtime,
                &id,
                &logs,
                &folder_name,
                "云服务客户端或云端目录暂不可用，请检查网盘登录状态后重试",
            );
            return;
        }
    };
    let physical = runtime.physical(&state);
    let target_parent = runtime
        .snapshot_task(&id)
        .and_then(|task| task["targetParentId"].as_str().map(str::to_owned))
        .unwrap_or_default();
    let root_id = match client
        .get_or_create_folder(&folder_name, &target_parent)
        .await
    {
        Ok(id) => id,
        Err(_) => {
            finish_folder_failure(
                &runtime,
                &id,
                &logs,
                &folder_name,
                "云服务客户端或云端目录暂不可用，请检查网盘登录状态后重试",
            );
            return;
        }
    };
    let mut dir_map: HashMap<String, String> = HashMap::new();
    dir_map.insert(String::new(), root_id.clone());
    let mut sorted_dirs: Vec<String> = dirs.into_iter().collect();
    sorted_dirs.sort_by(|a, b| {
        a.matches('/')
            .count()
            .cmp(&b.matches('/').count())
            .then_with(|| a.cmp(b))
    });
    for rel_dir in &sorted_dirs {
        if cancel.is_cancelled() {
            break;
        }
        let mut accumulated = String::new();
        for part in rel_dir.split('/').filter(|part| !part.is_empty()) {
            let parent_key = accumulated.clone();
            accumulated = if accumulated.is_empty() {
                part.to_owned()
            } else {
                format!("{accumulated}/{part}")
            };
            if dir_map.contains_key(&accumulated) {
                continue;
            }
            let parent_id = dir_map
                .get(&parent_key)
                .cloned()
                .unwrap_or_else(|| root_id.clone());
            match client.get_or_create_folder(part, &parent_id).await {
                Ok(child) => {
                    dir_map.insert(accumulated.clone(), child);
                }
                Err(_) => {
                    finish_folder_failure(
                        &runtime,
                        &id,
                        &logs,
                        &folder_name,
                        "云服务客户端或云端目录暂不可用，请检查网盘登录状态后重试",
                    );
                    return;
                }
            }
        }
    }
    if cancel.is_cancelled() {
        runtime.update_folder(&id, |task| {
            task["status"] = json!("cancelled");
            task["stageText"] = json!("任务已被用户取消");
            task["finishTime"] = json!(now_secs());
            reset_task_speed(task, "0 KB/s");
        });
        logging::system(
            &logs,
            "WARN",
            &format!("⏹️ NAS 文件夹上传已取消: {folder_name}"),
            "",
        );
        runtime
            .cancels
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&id);
        return;
    }
    runtime.update_folder(&id, |task| {
        task["status"] = json!("running");
        task["stage"] = json!("uploading");
        task["stageText"] = json!("文件夹层级同步就绪，正在传输文件...");
    });
    let mut finished_files = 0usize;
    let mut finished_bytes = 0u64;
    let mut failed_files = 0usize;
    let mut errors: Vec<Value> = Vec::new();
    drop(scan_slot);
    for file in &files {
        let Some(_file_slot) = runtime.gate.acquire(&cancel).await else {
            if cancel.is_cancelled() {
                break;
            }
            return finish_folder_failure(
                &runtime,
                &id,
                &logs,
                &folder_name,
                "上传队列已满，请稍后重试",
            );
        };
        let target_id = dir_map
            .get(&file.rel_dir)
            .cloned()
            .unwrap_or_else(|| root_id.clone());
        runtime.update_folder(&id, |task| {
            task["currentFile"] = json!(file.rel_path);
            task["currentFilePercent"] = json!(0);
        });
        let progress_runtime = runtime.clone();
        let progress_id = id.clone();
        let progress_cancel = cancel.clone();
        let progress_file = file.rel_path.clone();
        let callback = move |event: Progress| {
            progress_runtime.update_folder(&progress_id, |task| {
                if task["status"] == "cancelled" || progress_cancel.is_cancelled() {
                    return;
                }
                match event {
                    Progress::Uploading {
                        uploaded,
                        total,
                        percent,
                    } => {
                        task["currentFile"] = json!(progress_file);
                        task["currentFilePercent"] = json!(percent);
                        task["currentFileUploaded"] = json!(uploaded);
                        task["currentFileSize"] = json!(total);
                        let finished = task["finishedBytes"].as_f64().unwrap_or(0.0);
                        update_progress_speed(task, finished + uploaded as f64, 1.0, now_secs());
                    }
                    Progress::Hashing { percent, .. } => {
                        task["currentFilePercent"] = json!(percent);
                    }
                    Progress::FlashHit => {
                        task["currentFilePercent"] = json!(100);
                    }
                    Progress::HashReady | Progress::Verifying => (),
                }
            });
        };
        let result = upload::upload_file(
            &client,
            &file.abs_path,
            &target_id,
            Some(&file.name),
            &cancel,
            Some(physical.clone()),
            callback,
        )
        .await;
        match result {
            Ok(_) => {
                finished_files += 1;
                finished_bytes += file.size;
                runtime.update_folder(&id, |task| {
                    task["finishedFiles"] = json!(finished_files);
                    task["finishedBytes"] = json!(finished_bytes);
                    task["currentFileUploaded"] = json!(0);
                    let total = task["totalBytes"].as_f64().unwrap_or(0.0);
                    let percent = if total > 0.0 {
                        ((finished_bytes as f64 / total) * 100.0).min(100.0) as i64
                    } else {
                        0
                    };
                    task["overallPercent"] = json!(percent);
                    task["stageText"] = json!(format!(
                        "正在传输: {finished_files}/{total_files} (成功: {}, 跳过: 0, 失败: {failed_files})",
                        finished_files.saturating_sub(0)
                    ));
                });
            }
            Err(upload::UploadError::Cancelled) => {
                break;
            }
            Err(err) => {
                failed_files += 1;
                errors.push(json!({"file": file.rel_path, "error": user_upload_error(&err)}));
                runtime.update_folder(&id, |task| {
                    task["failedFiles"] = json!(failed_files);
                    task["errors"] = Value::Array(errors.clone());
                    task["stageText"] = json!(format!(
                        "正在传输: {finished_files}/{total_files} (成功: {finished_files}, 跳过: 0, 失败: {failed_files})"
                    ));
                });
            }
        }
    }
    let final_status = {
        let mut status = "completed";
        runtime.update_folder(&id, |task| {
            task["finishTime"] = json!(now_secs());
            reset_task_speed(task, "0 KB/s");
            if cancel.is_cancelled() {
                task["status"] = json!("cancelled");
                task["stageText"] = json!("任务已被用户取消");
                status = "cancelled";
            } else if failed_files > 0 {
                task["status"] = json!("partially_failed");
                task["stageText"] = json!(format!(
                    "上传完成，共 {finished_files} 个完成（跳过 0 个），{failed_files} 个失败"
                ));
                status = "partially_failed";
            } else {
                task["status"] = json!("completed");
                task["overallPercent"] = json!(100);
                task["stageText"] = json!(format!(
                    "✅ 文件夹全部上传成功（共 {finished_files} 个文件，跳过 0 个）"
                ));
            }
        });
        status
    };
    match final_status {
        "cancelled" => logging::system(
            &logs,
            "WARN",
            &format!("⏹️ NAS 文件夹上传已取消: {folder_name}"),
            "",
        ),
        "partially_failed" => logging::system(
            &logs,
            "WARN",
            &format!("⚠️ NAS 文件夹上传部分失败: {folder_name} (失败 {failed_files} 个文件)"),
            "",
        ),
        _ => logging::system(
            &logs,
            "SUCCESS",
            &format!("✅ NAS 文件夹上传成功: {folder_name} (共计 {finished_files} 个文件)"),
            "",
        ),
    }
    runtime
        .cancels
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&id);
}

fn finish_folder_failure(
    runtime: &Arc<UploadRuntime>,
    id: &str,
    logs: &LogStore,
    folder_name: &str,
    message: &str,
) {
    runtime.update_folder(id, |task| {
        task["status"] = json!("failed");
        task["finishTime"] = json!(now_secs());
        task["stageText"] = json!(format!("❌ 文件夹上传异常: {message}"));
        reset_task_speed(task, "0 KB/s");
        let mut errors = task["errors"].as_array().cloned().unwrap_or_default();
        errors.push(json!({"file": "ROOT", "error": message}));
        task["errors"] = Value::Array(errors);
    });
    logging::system(
        logs,
        "ERROR",
        &format!("❌ NAS 文件夹上传异常: {folder_name}"),
        &format!("错误: {}", logging::error_details(message)),
    );
    runtime
        .cancels
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(id);
}

async fn get_upload_status(
    State(state): State<Arc<AppState>>,
    Extension(runtime): Extension<Arc<UploadRuntime>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if let Some(response) = unauthorized(&state, &headers, &query) {
        return response;
    }
    let upload_id = query
        .get("uploadId")
        .map(|value| value.trim())
        .unwrap_or("");
    match runtime.snapshot_task(upload_id) {
        Some(task) => json_response(StatusCode::OK, task, None),
        None => error_json(StatusCode::NOT_FOUND, "Upload task not found"),
    }
}

async fn get_upload_tasks(
    State(state): State<Arc<AppState>>,
    Extension(runtime): Extension<Arc<UploadRuntime>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if let Some(response) = unauthorized(&state, &headers, &query) {
        return response;
    }
    json_response(StatusCode::OK, runtime.all_tasks(), None)
}

async fn get_transfers_summary(
    State(state): State<Arc<AppState>>,
    Extension(runtime): Extension<Arc<UploadRuntime>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if let Some(response) = unauthorized(&state, &headers, &query) {
        return response;
    }
    let downloads = query.get("downloads").is_some_and(|flag| flag == "1");
    if !downloads && query.get("badge").is_some_and(|flag| flag == "1") {
        return json_response(StatusCode::OK, runtime.badge_summary(&state), None);
    }
    let (upload_tasks, folder_tasks) = runtime.summary_tasks();
    let summary = if downloads {
        state
            .transfers
            .download_snapshot(&upload_tasks, &folder_tasks, now_secs())
    } else {
        state
            .transfers
            .transfer_summary(&upload_tasks, &folder_tasks, now_secs())
    };
    json_response(StatusCode::OK, summary, None)
}

async fn post_upload_cancel(
    State(state): State<Arc<AppState>>,
    Extension(runtime): Extension<Arc<UploadRuntime>>,
    Extension(logs): Extension<LogStore>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    if let Some(response) = unauthorized(&state, &headers, &query) {
        return response;
    }
    let bytes = match take_json_body(body, &headers) {
        Ok(bytes) => bytes,
        Err(response) => return response,
    };
    let Some(body) = parse_body(&bytes) else {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({"error": "请求格式无效"}),
            None,
        );
    };
    let upload_id = string_field(&body, "uploadId");
    let snapshot = runtime.snapshot_task(&upload_id);
    let is_folder = runtime.is_folder_task(&upload_id);
    let ok = runtime.cancel(&upload_id);
    if ok {
        if is_folder {
            let name = snapshot
                .as_ref()
                .and_then(|task| task["name"].as_str())
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| upload_id.clone());
            logging::system(&logs, "WARN", &format!("⏹️ 取消了上传任务: {name}"), "");
        } else {
            let name = snapshot
                .as_ref()
                .and_then(|task| task["fileName"].as_str())
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| upload_id.clone());
            logging::system(
                &logs,
                "WARN",
                &format!("⏹️ 取消了单文件上传任务: {name}"),
                "",
            );
        }
    }
    json_response(StatusCode::OK, json!({"ok": ok}), None)
}

async fn post_upload_clear(
    State(state): State<Arc<AppState>>,
    Extension(runtime): Extension<Arc<UploadRuntime>>,
    Extension(logs): Extension<LogStore>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if let Some(response) = unauthorized(&state, &headers, &query) {
        return response;
    }
    let cleared = runtime.clear_completed();
    logging::system(
        &logs,
        "INFO",
        &format!("🧹 清理已结束上传任务: 共 {cleared} 项"),
        "",
    );
    json_response(StatusCode::OK, json!({"cleared": cleared}), None)
}

fn content_type(headers: &HeaderMap) -> String {
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .to_owned()
}

async fn post_upload(
    State(state): State<Arc<AppState>>,
    Extension(runtime): Extension<Arc<UploadRuntime>>,
    Extension(logs): Extension<LogStore>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body: axum::body::Body,
) -> Response {
    if let Some(response) = unauthorized(&state, &headers, &query) {
        return response;
    }
    let (bytes, permit) = match take_multipart_body(body, &headers, &runtime.body_budget).await {
        Ok(bytes) => bytes,
        Err(response) => return response,
    };
    let raw_kind = content_type(&headers);
    let kind = raw_kind.to_ascii_lowercase();
    if kind.contains("application/json") {
        let declared = declared_length(&headers).unwrap_or(bytes.len() as u64);
        if bytes.len() > JSON_BODY_LIMIT {
            return json_too_large(declared);
        }
        let Some(body) = parse_body(&bytes) else {
            return json_response(
                StatusCode::BAD_REQUEST,
                json!({"error": "请求格式无效"}),
                None,
            );
        };
        let nas_path = string_field(&body, "nasPath");
        let mut paths: Vec<String> = Vec::new();
        if let Some(items) = body.get("nasPaths").and_then(Value::as_array) {
            for item in items {
                if let Some(text) = item.as_str() {
                    let text = text.trim();
                    if !text.is_empty() {
                        paths.push(text.to_owned());
                    }
                }
            }
        }
        if paths.is_empty() && !nas_path.is_empty() {
            paths.push(nas_path);
        }
        if paths.is_empty() {
            return error_json(
                StatusCode::BAD_REQUEST,
                "请提供 NAS 文件路径 (nasPath 或 nasPaths)",
            );
        }
        let parent = string_field(&body, "parentId");
        let custom = body
            .get("customName")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned);
        let single = paths.len() == 1;
        let mut upload_ids = Vec::new();
        let mut errors = Vec::new();
        for path_text in &paths {
            match fs::metadata(path_text) {
                Err(_) => errors.push(format!("NAS 文件不存在: {path_text}")),
                Ok(meta) if meta.is_dir() => {
                    errors.push(format!("所选路径为文件夹，请选择具体文件: {path_text}"));
                }
                Ok(_) => {
                    let path = std::path::PathBuf::from(path_text);
                    let name = if single {
                        custom
                            .clone()
                            .or_else(|| {
                                path.file_name()
                                    .and_then(|value| value.to_str())
                                    .map(str::to_owned)
                            })
                            .unwrap_or_else(|| "file".to_owned())
                    } else {
                        path.file_name()
                            .and_then(|value| value.to_str())
                            .map(str::to_owned)
                            .unwrap_or_else(|| "file".to_owned())
                    };
                    let id = start_file_upload(
                        &runtime,
                        &state,
                        &logs,
                        path,
                        parent.clone(),
                        name,
                        None,
                    );
                    upload_ids.push(id);
                }
            }
        }
        if upload_ids.is_empty() && !errors.is_empty() {
            return error_json(StatusCode::BAD_REQUEST, &errors.join("; "));
        }
        let mut response = Map::new();
        response.insert("status".to_owned(), json!("started"));
        response.insert("count".to_owned(), json!(upload_ids.len()));
        if let Some(first) = upload_ids.first() {
            response.insert("uploadId".to_owned(), json!(first));
        }
        response.insert("uploadIds".to_owned(), json!(upload_ids));
        if !errors.is_empty() {
            response.insert("warnings".to_owned(), json!(errors));
        }
        return json_response(StatusCode::OK, Value::Object(response), None);
    }
    if kind.contains("multipart/form-data") {
        let Some(boundary) = multipart_boundary(&raw_kind) else {
            return error_json(StatusCode::BAD_REQUEST, "Invalid multipart boundary");
        };
        let parts = parse_multipart(&bytes, &boundary);
        let mut fields: HashMap<String, String> = HashMap::new();
        let mut file: Option<(String, Vec<u8>)> = None;
        for part in parts {
            if let Some(filename) = part.filename.clone().filter(|value| !value.is_empty()) {
                if file.is_none() {
                    file = Some((filename, part.body));
                }
            } else {
                fields.insert(
                    part.name,
                    String::from_utf8_lossy(&part.body).trim().to_owned(),
                );
            }
        }
        let Some((filename, data)) = file else {
            return error_json(StatusCode::BAD_REQUEST, "未接收到有效文件数据");
        };
        let dest_dir = {
            let store = lock_config(&state);
            effective_download_dir(store.data())
        };
        if let Err(err) = fs::create_dir_all(&dest_dir) {
            logging::system(
                &logs,
                "ERROR",
                "❌ 接收上传文件流失败",
                &format!("错误: {}", logging::error_details(&err.to_string())),
            );
            return error_json(
                StatusCode::INTERNAL_SERVER_ERROR,
                &format!("创建临时目录失败: {err}"),
            );
        }
        let temp_path = match spool_upload(&dest_dir, &data) {
            Ok(path) => path,
            Err(err) => {
                logging::system(
                    &logs,
                    "ERROR",
                    "❌ 接收上传文件流失败",
                    &format!("错误: {}", logging::error_details(&err.to_string())),
                );
                return error_json(StatusCode::INTERNAL_SERVER_ERROR, &err.to_string());
            }
        };
        logging::system(
            &logs,
            "INFO",
            &format!(
                "📥 接收本机文件流完成: {filename} (暂存至 NAS: {dest_dir}, 大小: {})",
                format_size(data.len() as f64)
            ),
            "",
        );
        let parent = fields.get("parentId").cloned().unwrap_or_default();
        let id = start_file_upload(
            &runtime,
            &state,
            &logs,
            temp_path.to_path_buf(),
            parent,
            filename.clone(),
            Some((temp_path, permit)),
        );
        return json_response(
            StatusCode::OK,
            json!({"status": "started", "uploadId": id, "fileName": filename}),
            None,
        );
    }
    error_json(StatusCode::BAD_REQUEST, "Unsupported Content-Type")
}

async fn post_upload_folder(
    State(state): State<Arc<AppState>>,
    Extension(runtime): Extension<Arc<UploadRuntime>>,
    Extension(logs): Extension<LogStore>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    if let Some(response) = unauthorized(&state, &headers, &query) {
        return response;
    }
    let bytes = match take_json_body(body, &headers) {
        Ok(bytes) => bytes,
        Err(response) => return response,
    };
    let Some(body) = parse_body(&bytes) else {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({"error": "请求格式无效"}),
            None,
        );
    };
    let nas_path = string_field(&body, "nasPath");
    if nas_path.is_empty() {
        return error_json(StatusCode::BAD_REQUEST, "请提供 NAS 文件夹路径 (nasPath)");
    }
    match fs::metadata(&nas_path) {
        Err(_) => {
            return error_json(
                StatusCode::BAD_REQUEST,
                &format!("NAS 路径不存在: {nas_path}"),
            );
        }
        Ok(meta) if !meta.is_dir() => {
            return error_json(
                StatusCode::BAD_REQUEST,
                &format!("所选路径不是文件夹: {nas_path}"),
            );
        }
        Ok(_) => (),
    }
    let parent = string_field(&body, "parentId");
    let id = start_folder_upload(
        &runtime,
        &state,
        &logs,
        std::path::PathBuf::from(&nas_path),
        parent,
    );
    json_response(
        StatusCode::OK,
        json!({"status": "started", "uploadId": id}),
        None,
    )
}

/// G-16: legacy `int(body.get("totalFiles", 0))` defaulted to 0 even when
/// `files` was non-empty, and rejected non-integer values. Approved contract:
/// missing -> default 0; bool/number/integer-string accepted (truncated for
/// numbers); null/array/object/non-numeric string -> HTTP 400.
fn parse_int_body_field(body: &Map<String, Value>, key: &str, default: u64) -> Result<u64, String> {
    let error = || format!("请求格式无效: 字段 {key} 必须是整数");
    match body.get(key) {
        None => Ok(default),
        Some(Value::Bool(flag)) => Ok(u64::from(*flag)),
        Some(Value::Number(number)) => number
            .as_f64()
            .filter(|value| value.is_finite())
            .map(|value| value.max(0.0).trunc() as u64)
            .ok_or_else(error),
        Some(Value::String(text)) => {
            let trimmed = text.trim();
            trimmed
                .parse::<i64>()
                .map(|value| value.max(0) as u64)
                .map_err(|_| error())
        }
        Some(_) => Err(error()),
    }
}

async fn post_upload_browser_init(
    State(state): State<Arc<AppState>>,
    Extension(runtime): Extension<Arc<UploadRuntime>>,
    Extension(logs): Extension<LogStore>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    if let Some(response) = unauthorized(&state, &headers, &query) {
        return response;
    }
    let bytes = match take_json_body(body, &headers) {
        Ok(bytes) => bytes,
        Err(response) => return response,
    };
    let Some(body) = parse_body(&bytes) else {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({"error": "请求格式无效"}),
            None,
        );
    };
    let folder_name = string_field(&body, "folderName");
    let folder_name = if folder_name.is_empty() {
        "新建文件夹".to_owned()
    } else {
        folder_name
    };
    let target_parent = string_field(&body, "parentId");
    let files_meta = body
        .get("files")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let total_files = match parse_int_body_field(&body, "totalFiles", 0) {
        Ok(value) => value,
        Err(message) => return error_json(StatusCode::BAD_REQUEST, &message),
    };
    let total_bytes = match parse_int_body_field(&body, "totalBytes", 0) {
        Ok(value) => value,
        Err(message) => return error_json(StatusCode::BAD_REQUEST, &message),
    };
    let mut directories: Vec<String> = body
        .get("directories")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    for file in &files_meta {
        if let Some(dir) = file.get("dir").and_then(Value::as_str) {
            let dir = dir.replace('\\', "/").trim_matches('/').to_owned();
            if !dir.is_empty() {
                directories.push(dir);
            }
        }
    }
    let client = match cloud_client(&state) {
        Ok(client) => client,
        Err(err) => return error_json(StatusCode::INTERNAL_SERVER_ERROR, &err.to_string()),
    };
    let root_id = match client
        .get_or_create_folder(&folder_name, &target_parent)
        .await
    {
        Ok(id) => id,
        Err(err) => return error_json(StatusCode::INTERNAL_SERVER_ERROR, &err.to_string()),
    };
    let mut dir_map: HashMap<String, String> = HashMap::new();
    dir_map.insert(String::new(), root_id.clone());
    directories.sort_by(|a, b| {
        a.matches('/')
            .count()
            .cmp(&b.matches('/').count())
            .then_with(|| a.cmp(b))
    });
    for raw_dir in &directories {
        let mut accumulated = String::new();
        for part in raw_dir
            .replace('\\', "/")
            .trim_matches('/')
            .split('/')
            .filter(|part| !part.is_empty())
        {
            let parent_key = accumulated.clone();
            accumulated = if accumulated.is_empty() {
                part.to_owned()
            } else {
                format!("{accumulated}/{part}")
            };
            if dir_map.contains_key(&accumulated) {
                continue;
            }
            let parent_id = dir_map
                .get(&parent_key)
                .cloned()
                .unwrap_or_else(|| root_id.clone());
            match client.get_or_create_folder(part, &parent_id).await {
                Ok(child) => {
                    dir_map.insert(accumulated.clone(), child);
                }
                Err(err) => {
                    return error_json(StatusCode::INTERNAL_SERVER_ERROR, &err.to_string());
                }
            }
        }
    }
    let mut children_cache: HashMap<String, FolderChildren> = HashMap::new();
    let mut skip_list: Vec<String> = Vec::new();
    let mut skipped_bytes = 0u64;
    for item in &files_meta {
        let rel_path = item
            .get("relPath")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_owned();
        if rel_path.is_empty() {
            continue;
        }
        let dir_key = item
            .get("dir")
            .and_then(Value::as_str)
            .unwrap_or("")
            .replace('\\', "/")
            .trim_matches('/')
            .to_owned();
        let file_name = item
            .get("name")
            .and_then(Value::as_str)
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| rel_path.rsplit('/').next().unwrap_or("").to_owned());
        let size = item
            .get("size")
            .and_then(value_number)
            .map(|value| value.max(0.0) as u64)
            .unwrap_or(0);
        let target_id = dir_map
            .get(&dir_key)
            .cloned()
            .unwrap_or_else(|| root_id.clone());
        if !children_cache.contains_key(&target_id) {
            let (folders, files) = folder_children(&client, &target_id).await;
            children_cache.insert(target_id.clone(), (folders, files));
        }
        let exists = children_cache
            .get(&target_id)
            .is_some_and(|(_, files)| files.get(&file_name) == Some(&size));
        if exists {
            skip_list.push(rel_path);
            skipped_bytes = skipped_bytes.saturating_add(size);
        }
    }
    let id = runtime.new_id("fup");
    let cancel = CancelToken::new();
    let finished_files = skip_list.len() as u64;
    let overall = if total_bytes > 0 {
        ((skipped_bytes as f64 / total_bytes as f64) * 100.0).min(100.0) as i64
    } else {
        0
    };
    let task = json!({
        "id": id,
        "type": "folder",
        "source": "browser",
        "name": folder_name,
        "rootPath": folder_name,
        "targetParentId": target_parent,
        "status": "running",
        "stage": "uploading",
        "stageText": "正在从本机浏览器流水线接收文件...",
        "totalFiles": total_files,
        "finishedFiles": finished_files,
        "skippedFiles": skip_list.len(),
        "failedFiles": 0,
        "totalBytes": total_bytes,
        "finishedBytes": skipped_bytes,
        "currentFile": "",
        "currentFilePercent": 0,
        "overallPercent": overall,
        "speed": "0 KB/s",
        "speedBytes": 0,
        "startTime": now_secs(),
        "finishTime": null,
        "errors": [],
        "_dir_map": dir_map.clone()
    });
    runtime.insert_folder(&id, task, cancel);
    logging::system(
        &logs,
        "INFO",
        &format!(
            "💻 初始化本机文件夹上传任务: {folder_name} (共 {total_files} 个文件，跳过已有文件 {} 个)",
            skip_list.len()
        ),
        "",
    );
    json_response(
        StatusCode::OK,
        json!({"uploadId": id, "dirMap": dir_map, "skipList": skip_list}),
        None,
    )
}

type FolderChildren = (HashMap<String, String>, HashMap<String, u64>);

async fn folder_children(client: &CloudClient, parent: &str) -> FolderChildren {
    let mut folders = HashMap::new();
    let mut files = HashMap::new();
    if let Ok(items) = client.list_all_files(parent).await {
        for item in items {
            let name = item
                .get("name")
                .and_then(Value::as_str)
                .filter(|value| !value.trim().is_empty())
                .or_else(|| item.get("fileName").and_then(Value::as_str))
                .unwrap_or("")
                .trim();
            if name.is_empty() {
                continue;
            }
            let is_dir = item["resType"] == 2
                || item["isDir"].as_bool().unwrap_or(false)
                || item["isDir"].as_f64().is_some_and(|value| value != 0.0);
            if is_dir {
                if let Some(id) = item.get("fileId").and_then(Value::as_str)
                    && !id.is_empty()
                {
                    folders.insert(name.to_owned(), id.to_owned());
                }
            } else {
                let size = item
                    .get("size")
                    .or_else(|| item.get("fileSize"))
                    .and_then(value_number)
                    .map(|value| value.max(0.0) as u64)
                    .unwrap_or(0);
                files.insert(name.to_owned(), size);
            }
        }
    }
    (folders, files)
}

// Upload moves this callback into each blocking hash/send worker. A dropped
// HTTP request cannot release the byte and concurrency budgets out from under
// a worker that still has the file open. Drop the spool before the permits.
fn browser_progress(
    temp: tempfile::TempPath,
    permit: BodyPermit,
    slot: UploadSlot,
    mut callback: impl FnMut(Progress) + Send + 'static,
) -> impl FnMut(Progress) + Send + 'static {
    let lease = (temp, permit, slot);
    move |event| {
        let _keep_alive = &lease;
        callback(event);
    }
}

async fn post_upload_browser_file(
    State(state): State<Arc<AppState>>,
    Extension(runtime): Extension<Arc<UploadRuntime>>,
    Extension(logs): Extension<LogStore>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body: axum::body::Body,
) -> Response {
    if let Some(response) = unauthorized(&state, &headers, &query) {
        return response;
    }
    let (bytes, _permit) = match take_multipart_body(body, &headers, &runtime.body_budget).await {
        Ok(bytes) => bytes,
        Err(response) => return response,
    };
    let raw_kind = content_type(&headers);
    if !raw_kind
        .to_ascii_lowercase()
        .contains("multipart/form-data")
    {
        return error_json(StatusCode::BAD_REQUEST, "Expected multipart/form-data");
    }
    let Some(boundary) = multipart_boundary(&raw_kind) else {
        return error_json(StatusCode::BAD_REQUEST, "Invalid multipart boundary");
    };
    let mut fields: HashMap<String, String> = HashMap::new();
    let mut file: Option<(String, Vec<u8>)> = None;
    for part in parse_multipart(&bytes, &boundary) {
        if let Some(filename) = part.filename.clone().filter(|value| !value.is_empty()) {
            if file.is_none() {
                file = Some((filename, part.body));
            }
        } else {
            fields.insert(
                part.name,
                String::from_utf8_lossy(&part.body).trim().to_owned(),
            );
        }
    }
    let Some((filename, data)) = file else {
        return error_json(StatusCode::BAD_REQUEST, "未找到有效文件字段");
    };
    let upload_id = fields.get("uploadId").cloned().unwrap_or_default();
    // G-26 (documented): legacy callers always send both fields; Rust keeps
    // robust fallbacks (`relPath` defaults to the filename and an empty
    // `parentId` is derived from the task `_dir_map` via the relative path).
    let rel_path = fields
        .get("relPath")
        .cloned()
        .unwrap_or_else(|| filename.clone());
    let Some(task_snapshot) = runtime.snapshot_task(&upload_id) else {
        return error_json(StatusCode::NOT_FOUND, "Upload task expired or not found");
    };
    if task_snapshot["source"] != "browser" {
        return error_json(StatusCode::NOT_FOUND, "Upload task expired or not found");
    }
    let cancel = runtime
        .cancels
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .get(&upload_id)
        .cloned()
        .unwrap_or_else(CancelToken::new);
    if cancel.is_cancelled() || task_snapshot["status"] == "cancelled" {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({"error": "Upload task cancelled", "cancelled": true}),
            None,
        );
    }
    let Some(_upload_slot) = runtime.gate.acquire(&cancel).await else {
        if !cancel.is_cancelled() {
            return error_json(StatusCode::TOO_MANY_REQUESTS, "上传队列已满，请稍后重试");
        }
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({"error": "Upload task cancelled", "cancelled": true}),
            None,
        );
    };
    let mut parent = fields.get("parentId").cloned().unwrap_or_default();
    if parent.is_empty() {
        let dir_key = rel_path
            .rsplit_once('/')
            .map(|(dir, _)| dir)
            .unwrap_or("")
            .replace('\\', "/")
            .trim_matches('/')
            .to_owned();
        let dir_map = runtime
            .folder_tasks
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .get(&upload_id)
            .and_then(|task| task.get("_dir_map"))
            .and_then(Value::as_object)
            .cloned();
        if let Some(map) = dir_map {
            parent = map
                .get(&dir_key)
                .or_else(|| map.get(""))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
        }
    }
    let dest_dir = {
        let store = lock_config(&state);
        effective_download_dir(store.data())
    };
    if let Err(err) = fs::create_dir_all(&dest_dir) {
        return error_json(
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("创建临时目录失败: {err}"),
        );
    }
    let temp_path = match spool_upload(&dest_dir, &data) {
        Ok(path) => path,
        Err(err) => return error_json(StatusCode::INTERNAL_SERVER_ERROR, &err.to_string()),
    };
    let file_size = data.len() as u64;
    drop(data);
    drop(bytes);
    let client = match cloud_client(&state) {
        Ok(client) => client,
        Err(err) => {
            return error_json(StatusCode::INTERNAL_SERVER_ERROR, &err.to_string());
        }
    };
    let physical = runtime.physical(&state);
    let progress_runtime = runtime.clone();
    let progress_id = upload_id.clone();
    let progress_file = rel_path.clone();
    let progress_cancel = cancel.clone();
    let callback = move |event: Progress| {
        progress_runtime.update_folder(&progress_id, |task| {
            if task["status"] == "cancelled" || progress_cancel.is_cancelled() {
                return;
            }
            match event {
                Progress::Uploading {
                    uploaded,
                    total,
                    percent,
                } => {
                    task["currentFile"] = json!(progress_file);
                    task["currentFilePercent"] = json!(percent);
                    task["currentFileUploaded"] = json!(uploaded);
                    task["currentFileSize"] = json!(total);
                    let finished = task["finishedBytes"].as_f64().unwrap_or(0.0);
                    update_progress_speed(task, finished + uploaded as f64, 0.8, now_secs());
                }
                Progress::Hashing { percent, .. } => {
                    task["currentFilePercent"] = json!(percent);
                }
                Progress::FlashHit => {
                    task["currentFilePercent"] = json!(100);
                }
                Progress::HashReady | Progress::Verifying => (),
            }
        });
    };
    let source = temp_path.to_path_buf();
    let result = upload::upload_file(
        &client,
        &source,
        &parent,
        Some(&filename),
        &cancel,
        Some(physical),
        browser_progress(temp_path, _permit, _upload_slot, callback),
    )
    .await;
    match result {
        Ok(_) => {
            runtime.update_folder(&upload_id, |task| {
                let finished = task["finishedFiles"].as_u64().unwrap_or(0) + 1;
                let finished_bytes = task["finishedBytes"].as_u64().unwrap_or(0) + file_size;
                task["finishedFiles"] = json!(finished);
                task["finishedBytes"] = json!(finished_bytes);
                task["currentFileUploaded"] = json!(0);
                task["currentFile"] = json!(rel_path);
                let total = task["totalBytes"].as_f64().unwrap_or(0.0);
                let percent = if total > 0.0 {
                    ((finished_bytes as f64 / total) * 100.0).min(100.0) as i64
                } else {
                    0
                };
                task["overallPercent"] = json!(percent);
                task["stageText"] = json!(format!(
                    "正在传输: {finished}/{} (已完成: {}/{})",
                    task["totalFiles"].as_u64().unwrap_or(0),
                    format_size(finished_bytes as f64),
                    format_size(total)
                ));
                let now = now_secs();
                update_progress_speed(task, finished_bytes as f64, 0.8, now);
            });
            logging::system(
                &logs,
                "INFO",
                &format!("⬆️ 本机浏览器文件上传完成: {rel_path}"),
                "",
            );
            json_response(
                StatusCode::OK,
                json!({"ok": true, "fileName": filename, "relPath": rel_path}),
                None,
            )
        }
        Err(upload::UploadError::Cancelled) => {
            runtime.update_folder(&upload_id, |task| {
                task["status"] = json!("cancelled");
                task["stage"] = json!("cancelled");
                task["stageText"] = json!("任务已被用户取消");
                reset_task_speed(task, "0 KB/s");
            });
            logging::system(
                &logs,
                "WARN",
                &format!("⏹️ 取消了上传任务: {upload_id}"),
                "",
            );
            json_response(
                StatusCode::BAD_REQUEST,
                json!({"ok": false, "cancelled": true, "error": "Upload task cancelled"}),
                None,
            )
        }
        Err(err) => {
            let message = user_upload_error(&err);
            if !cancel.is_cancelled() {
                runtime.update_folder(&upload_id, |task| {
                    let failed = task["failedFiles"].as_u64().unwrap_or(0) + 1;
                    task["failedFiles"] = json!(failed);
                    let mut errors = task["errors"].as_array().cloned().unwrap_or_default();
                    errors.push(json!({"file": rel_path, "error": message}));
                    task["errors"] = Value::Array(errors);
                });
                logging::system(
                    &logs,
                    "ERROR",
                    &format!("❌ 本机浏览器文件上传失败: {rel_path}"),
                    &format!("错误: {}", logging::error_details(&err.to_string())),
                );
            }
            json_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                json!({"ok": false, "error": message}),
                None,
            )
        }
    }
}

async fn post_upload_browser_finish(
    State(state): State<Arc<AppState>>,
    Extension(runtime): Extension<Arc<UploadRuntime>>,
    Extension(logs): Extension<LogStore>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    if let Some(response) = unauthorized(&state, &headers, &query) {
        return response;
    }
    let bytes = match take_json_body(body, &headers) {
        Ok(bytes) => bytes,
        Err(response) => return response,
    };
    let Some(body) = parse_body(&bytes) else {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({"error": "请求格式无效"}),
            None,
        );
    };
    let upload_id = string_field(&body, "uploadId");
    let cancel = runtime
        .cancels
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .get(&upload_id)
        .cloned();
    let mut status = None;
    let mut task_name = String::new();
    runtime.update_folder(&upload_id, |task| {
        if task["source"] != "browser" {
            return;
        }
        task_name = task["name"].as_str().unwrap_or("").to_owned();
        task["finishTime"] = json!(now_secs());
        reset_task_speed(task, "0 KB/s");
        let cancelled = cancel.as_ref().is_some_and(|token| token.is_cancelled());
        let failed = task["failedFiles"].as_u64().unwrap_or(0);
        if cancelled {
            task["status"] = json!("cancelled");
            task["stageText"] = json!("任务已被用户取消");
        } else if failed > 0 {
            task["status"] = json!("partially_failed");
            task["stageText"] = json!(format!(
                "上传完成，共 {} 个完成（跳过 {} 个），{failed} 个失败",
                task["finishedFiles"].as_u64().unwrap_or(0),
                task["skippedFiles"].as_u64().unwrap_or(0)
            ));
        } else {
            task["status"] = json!("completed");
            task["overallPercent"] = json!(100);
            task["stageText"] = json!(format!(
                "✅ 本机文件夹全部上传成功（共 {} 个文件，跳过 {} 个）",
                task["finishedFiles"].as_u64().unwrap_or(0),
                task["skippedFiles"].as_u64().unwrap_or(0)
            ));
        }
        status = task["status"].as_str().map(str::to_owned);
    });
    match status {
        Some(status) => {
            logging::system(
                &logs,
                "SUCCESS",
                &format!("✅ 本机文件夹上传完成: {task_name}"),
                "",
            );
            json_response(StatusCode::OK, json!({"ok": true, "status": status}), None)
        }
        None => error_json(StatusCode::NOT_FOUND, "Task not found"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn download_url_validation_allows_cloud_https_and_loopback_fixtures_only() {
        assert!(trusted_download_url(
            "https://api.guangyapan.com/file?sig=1"
        ));
        assert!(trusted_download_url("https://cdn.guangyapan.com/a"));
        assert!(trusted_download_url(
            "https://bucket.oss-cn-beijing.aliyuncs.com/a"
        ));
        for provider_url in [
            "https://bucket.cos.ap-shanghai.myqcloud.com/a?q-signature=1",
            "https://bucket.obs.cn-north-4.myhuaweicloud.com/a?x=1",
            "https://bucket.tos-cn-beijing.volces.com/a?x=1",
            "https://hw.guangyapan.com/a?x=1",
            // Dynamic host returned by the trusted cloud API that is not one of
            // the static vendor domains (previously mapped to 502).
            "https://cdn.gy-pan-cdn.net/d/empty.txt?sign=1",
        ] {
            assert!(trusted_download_url(provider_url), "{provider_url}");
        }
        assert!(trusted_download_url("http://127.0.0.1:18080/download/f1"));
        for bad in [
            "http://example.com/a",
            "http://127.0.0.1/a",
            "https://evil.example/a",
            "https://169.254.169.254/latest/meta-data",
            "https://10.0.0.8/a",
            "https://user:pass@api.guangyapan.com/a",
            "https://bucket.cos.ap-shanghai.myqcloud.com.evil.example/a",
            "https://evilmyqcloud.com/a",
            "https://intranet/a",
            "https://printer.local/a",
            "https://cdn.guangyapan.com:8443/a",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "https://api.guangyapan.com.evil.example/a",
        ] {
            assert!(!trusted_download_url(bad), "{bad}");
        }
    }

    #[test]
    fn zero_byte_download_payload_never_maps_missing_url_or_provider_host_to_502() {
        // Empty 0-byte file: cloud may return no signedURL; legacy route returns {}.
        assert_eq!(download_url_payload(json!({})).unwrap(), json!({}));
        assert_eq!(
            download_url_payload(json!({"signedURL": ""})).unwrap(),
            json!({"signedURL": ""})
        );
        // Provider signed URL from a non-Aliyun official provider must pass.
        let provider = json!({
            "signedURL": "https://bucket.cos.ap-shanghai.myqcloud.com/empty.txt?q-signature=1",
            "urlDuration": 1800
        });
        assert_eq!(download_url_payload(provider.clone()).unwrap(), provider);
        // Credentials, IP literals and arbitrary hosts still fail closed as 502.
        for bad in [
            "https://user:pass@api.guangyapan.com/a",
            "https://169.254.169.254/a",
            "https://evil.example/a",
        ] {
            let err = download_url_payload(json!({"signedURL": bad})).unwrap_err();
            assert_eq!(err, "下载地址未通过来源校验");
        }
    }

    #[tokio::test]
    #[ignore = "isolated upload memory and spool measurement"]
    async fn measure_browser_spool_budget() {
        let dir = tempfile::tempdir().unwrap();
        let runtime = UploadRuntime::new();
        let mut headers = HeaderMap::new();
        headers.insert(header::CONTENT_LENGTH, "52428800".parse().unwrap());
        let mut payload =
            b"--test\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.bin\"\r\n\r\n"
                .to_vec();
        payload.resize((50 << 20) - 12, 7);
        payload.extend_from_slice(b"\r\n--test--\r\n");
        let payload = Bytes::from(payload);
        for count in [2, 8, 20] {
            let mut held = Vec::new();
            for _ in 0..count {
                match take_multipart_body(
                    axum::body::Body::from(payload.clone()),
                    &headers,
                    &runtime.body_budget,
                )
                .await
                {
                    Ok((bytes, permit)) => {
                        let parts = parse_multipart(&bytes, "test");
                        assert_eq!(parts.len(), 1);
                        let path =
                            spool_upload(dir.path().to_str().unwrap(), &parts[0].body).unwrap();
                        held.push((path, permit));
                    }
                    Err(response) => assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS),
                }
            }
            let reserved = BROWSER_BUDGET - runtime.body_budget.available_permits();
            eprintln!(
                "requests={count} admitted={} rejected={} reserved={reserved}",
                held.len(),
                count - held.len()
            );
            assert_eq!(held.len(), 2);
            assert_eq!(reserved, 100 << 20);
            drop(held);
            assert_eq!(runtime.body_budget.available_permits(), BROWSER_BUDGET);
            assert_eq!(dir.path().read_dir().unwrap().count(), 0);
        }
    }

    #[test]
    fn multipart_parser_maps_fields_and_file_bytes() {
        let boundary = "----BoundaryX";
        let body = b"------BoundaryX\r\nContent-Disposition: form-data; name=\"parentId\"\r\n\r\np1\r\n------BoundaryX\r\nContent-Disposition: form-data; name=\"torrent\"; filename=\"a.torrent\"\r\nContent-Type: application/x-bittorrent\r\n\r\nBYTES\r\n------BoundaryX--\r\n";
        let parts = parse_multipart(body, boundary);
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0].name, "parentId");
        assert_eq!(parts[0].body, b"p1");
        assert_eq!(parts[1].filename.as_deref(), Some("a.torrent"));
        assert_eq!(parts[1].body, b"BYTES");
    }

    #[test]
    fn folder_name_is_sanitized_like_legacy() {
        assert_eq!(sanitize_cloud_folder_name(" a/b:c*?\"<>|\r\n "), "a_b_c_");
        assert_eq!(sanitize_cloud_folder_name("...  "), "云添加任务");
        assert_eq!(
            sanitize_cloud_folder_name(&"x".repeat(200)).chars().count(),
            120
        );
    }

    #[test]
    fn byte_sizes_match_legacy_formatting() {
        assert_eq!(format_size(100.0), "100 B");
        assert_eq!(format_size(2048.0), "2.0 KB");
        assert_eq!(format_size(0.0), "--");
    }

    #[test]
    fn resolve_payload_maps_bt_url_and_generic_shapes() {
        let bt = json!({"btResInfo":{"fileName":"Title","fileSize":100,"subfilesNum":2,"subfiles":[{"fileIndex":0,"fileName":"a.mp4","fileSize":60},{"fileIndex":1,"fileName":"b.srt","fileSize":40}],"excludeIndices":[1]}});
        let payload = json_url_payload(&bt, "magnet:?xt=urn:btih:X");
        assert_eq!(payload["type"], "bt");
        assert_eq!(payload["title"], "Title");
        assert_eq!(payload["files"][1]["selected"], false);
        let url = json_url_payload(
            &json!({"urlResInfo":{"fileName":"direct.bin","fileSize":2048}}),
            "http://example.invalid/direct.bin",
        );
        assert_eq!(url["type"], "url");
        assert_eq!(url["formattedTotalSize"], "2.0 KB");
        let generic = json_url_payload(&json!({}), "http://example.invalid/plain");
        assert_eq!(generic["type"], "generic");
        assert_eq!(generic["formattedTotalSize"], "未知大小");
    }

    #[test]
    fn upload_progress_speed_uses_sliding_window_instead_of_single_delta() {
        let mut task = json!({"speed": "0 KB/s", "speedBytes": 0});
        // First progress only seeds the baseline.
        update_progress_speed(&mut task, 100.0, 0.8, 1000.0);
        assert_eq!(task["speedBytes"], json!(0));
        // Faster than the 0.8 s cadence does not emit or record.
        update_progress_speed(&mut task, 150.0, 0.8, 1000.5);
        assert_eq!(task["speedBytes"], json!(0));

        update_progress_speed(&mut task, 200.0, 0.8, 1001.0);
        assert_eq!(task["speedBytes"], json!(100.0));
        assert_eq!(task["speed"], json!("100 B/s"));

        update_progress_speed(&mut task, 400.0, 0.8, 1002.0);
        // Window covers the whole 2 s task: 300 B / 2 s = 150 B/s.
        assert_eq!(task["speedBytes"], json!(150.0));
        assert_eq!(task["speed"], json!("150 B/s"));

        // A stall must not drop the displayed speed to zero or a single
        // spike: the smoothed average eases from 100 B/s to 75 B/s.
        update_progress_speed(&mut task, 400.0, 0.8, 1003.0);
        assert_eq!(task["speedBytes"], json!(100.0));
        assert_eq!(task["speed"], json!("100 B/s"));
        update_progress_speed(&mut task, 400.0, 0.8, 1004.0);
        assert_eq!(task["speedBytes"], json!(75.0));
        assert_eq!(task["speed"], json!("75 B/s"));

        // A zero-byte HTTP 200 reset restarts the window instead of producing
        // a negative/absurd average.
        update_progress_speed(&mut task, 0.0, 0.8, 1005.0);
        assert_eq!(task["speedBytes"], json!(0.0));
        assert_eq!(task["speed"], json!("0 KB/s"));

        // Completed/cancelled jobs clear both display speed and history.
        reset_task_speed(&mut task, "完成");
        assert_eq!(task["speedBytes"], json!(0.0));
        assert_eq!(task["speed"], json!("完成"));
        assert!(task.get(UPLOAD_SPEED_SAMPLES_KEY).is_none());
    }

    #[test]
    fn summary_snapshot_exposes_upload_and_folder_tasks_without_internal_keys() {
        let runtime = UploadRuntime::new();
        runtime.insert_file(
            "u1",
            json!({"status": "running", "speedBytes": 50.0, "_private": true}),
            CancelToken::new(),
        );
        runtime.insert_folder(
            "f1",
            json!({"status": "running", "speedBytes": 100.0, "_speed_samples": [[1.0, 2.0]]}),
            CancelToken::new(),
        );
        let (files, folders) = runtime.summary_tasks();
        assert_eq!(files["u1"]["speedBytes"], json!(50.0));
        assert_eq!(folders["f1"]["speedBytes"], json!(100.0));
        let all = runtime.all_tasks();
        assert!(all["u1"].get("_private").is_none());
        assert!(all["f1"].get("_speed_samples").is_none());
    }
}

#[cfg(test)]
mod d45_tests {
    use super::*;

    #[test]
    fn delete_file_ids_accepts_string_array_and_file_ids_alias() {
        let body: Map<String, Value> = serde_json::from_value(json!({"fileId": "f1"})).unwrap();
        assert_eq!(delete_file_ids(&body), vec!["f1"]);
        let body: Map<String, Value> =
            serde_json::from_value(json!({"fileId": ["a", "b", "a", " "]})).unwrap();
        assert_eq!(delete_file_ids(&body), vec!["a", "b"]);
        let body: Map<String, Value> =
            serde_json::from_value(json!({"fileIds": ["x", "y"]})).unwrap();
        assert_eq!(delete_file_ids(&body), vec!["x", "y"]);
        let body: Map<String, Value> = serde_json::from_value(json!({"fileId": []})).unwrap();
        assert!(delete_file_ids(&body).is_empty());
        let body: Map<String, Value> = serde_json::from_value(json!({})).unwrap();
        assert!(delete_file_ids(&body).is_empty());
    }

    #[test]
    fn delete_success_payload_spreads_reply_last_like_legacy() {
        let payload = delete_success_payload(&json!({"code": 0, "data": {"taskId": "t"}}));
        assert_eq!(payload["status"], json!("success"));
        assert_eq!(payload["msg"], json!("删除成功"));
        assert_eq!(payload["data"]["taskId"], json!("t"));
        let overridden =
            delete_success_payload(&json!({"code": 0, "status": "cloud", "msg": "cloud-msg"}));
        assert_eq!(overridden["status"], json!("cloud"));
        assert_eq!(overridden["msg"], json!("cloud-msg"));
    }

    #[test]
    fn delete_file_truthiness_matches_python_for_g21() {
        for truthy in [
            json!(true),
            json!("true"),
            json!("false"),
            json!(1),
            json!([1]),
            json!({"a": 1}),
        ] {
            assert!(python_truthy(&truthy), "{truthy} must be truthy");
        }
        for falsy in [
            json!(false),
            json!(null),
            json!(0),
            json!(""),
            json!([]),
            json!({}),
        ] {
            assert!(!python_truthy(&falsy), "{falsy} must be falsy");
        }
    }

    #[test]
    fn init_browser_int_fields_default_to_zero_and_reject_bad_types() {
        let body: Map<String, Value> = serde_json::from_value(json!({})).unwrap();
        assert_eq!(parse_int_body_field(&body, "totalFiles", 0), Ok(0));
        let body: Map<String, Value> = serde_json::from_value(json!({"totalFiles": "12"})).unwrap();
        assert_eq!(parse_int_body_field(&body, "totalFiles", 0), Ok(12));
        let body: Map<String, Value> = serde_json::from_value(json!({"totalFiles": 3.9})).unwrap();
        assert_eq!(parse_int_body_field(&body, "totalFiles", 0), Ok(3));
        let body: Map<String, Value> = serde_json::from_value(json!({"totalFiles": -2})).unwrap();
        assert_eq!(parse_int_body_field(&body, "totalFiles", 0), Ok(0));
        for bad in [json!("x"), json!(null), json!([1]), json!({"a": 1})] {
            let body: Map<String, Value> =
                serde_json::from_value(json!({"totalFiles": bad})).unwrap();
            assert!(
                parse_int_body_field(&body, "totalFiles", 0).is_err(),
                "{bad} should be rejected"
            );
        }
    }

    #[test]
    fn create_folder_success_checks_code_or_success_msg() {
        assert!(create_folder_ok(&json!({"code": 0})));
        assert!(create_folder_ok(&json!({"msg": "success"})));
        assert!(!create_folder_ok(&json!({"code": 1, "msg": "exists"})));
    }

    #[test]
    fn move_string_file_ids_is_single_id_and_reply_cannot_override_counts() {
        let body: Map<String, Value> = serde_json::from_value(json!({"fileIds": "abc"})).unwrap();
        assert_eq!(move_file_ids(&body), vec!["abc"]);
        let body: Map<String, Value> = serde_json::from_value(json!({"fileId": "single"})).unwrap();
        assert_eq!(move_file_ids(&body), vec!["single"]);
    }
}

#[cfg(test)]
mod d69_tests {
    use super::*;

    #[test]
    fn d69_search_file_types_are_validated_and_deduplicated() {
        assert_eq!(
            parse_search_file_types(Some(&"2, 2, 3".to_owned())).unwrap(),
            Some(vec![2, 3])
        );
        assert_eq!(
            parse_search_file_types(Some(&"   ".to_owned())).unwrap(),
            None
        );
        assert_eq!(parse_search_file_types(None).unwrap(), None);
        for invalid in ["0", "12", "x", "2,0", "2,-1"] {
            assert!(
                parse_search_file_types(Some(&invalid.to_owned())).is_err(),
                "{invalid} must be rejected"
            );
        }
    }

    #[test]
    fn d69_search_query_params_reject_negative_and_non_numeric_values() {
        let mut query = HashMap::new();
        assert_eq!(query_u32_param(&query, "page", 0).unwrap(), 0);
        query.insert("page".into(), "2".into());
        assert_eq!(query_u32_param(&query, "page", 0).unwrap(), 2);
        for bad in ["-1", "abc", "1.5", "999999999999999999999"] {
            query.insert("page".into(), bad.into());
            assert!(query_u32_param(&query, "page", 0).is_err(), "{bad}");
        }
    }

    #[test]
    fn d69_search_response_maps_ui_fields_and_preserves_pagination() {
        let data = json!({
            "items": [
                {"id": "f-1", "name": "Movie.mp4", "type": "file", "size": 512, "parent_id": "p-1"},
                {"id": "d-1", "name": "Movies", "type": "directory", "size": 0, "parent_id": ""}
            ],
            "page": 1,
            "page_size": 50,
            "total": null,
            "has_more": true
        });
        let response = build_search_response("movie", &data);
        assert_eq!(response["keyword"], json!("movie"));
        assert_eq!(response["page"], json!(1));
        assert_eq!(response["page_size"], json!(50));
        assert_eq!(response["pageSize"], json!(50));
        assert_eq!(response["total"], Value::Null);
        assert_eq!(response["has_more"], json!(true));
        assert_eq!(response["hasMore"], json!(true));
        let items = response["items"].as_array().expect("items");
        assert_eq!(items.len(), 2);
        assert_eq!(
            items[0],
            json!({
                "id": "f-1", "name": "Movie.mp4", "type": "file", "size": 512, "parent_id": "p-1",
                "fileId": "f-1", "fileName": "Movie.mp4", "resType": 1, "fileSize": 512, "parentId": "p-1"
            })
        );
        assert_eq!(items[1]["resType"], json!(2));
        assert_eq!(items[1]["fileName"], json!("Movies"));
        assert_eq!(items[1]["parentId"], json!(""));
    }

    #[test]
    fn d69_rights_unavailable_payload_never_fabricates_values() {
        let payload = rights_unavailable_payload("not_logged_in", "未登录光鸭网盘账号");
        assert_eq!(payload["status"], json!("not_logged_in"));
        assert_eq!(payload["reported"], json!(false));
        for key in [
            "space",
            "upload_traffic",
            "high_speed_download_traffic",
            "membership",
            "capabilities",
        ] {
            assert_eq!(payload[key], Value::Null, "{key}");
        }
    }
    #[tokio::test]
    async fn disconnected_browser_keeps_resources_until_blocking_sender_exits() {
        let dir = tempfile::tempdir().unwrap();
        let temp = spool_upload(dir.path().to_str().unwrap(), b"file").unwrap();
        let path = temp.to_path_buf();
        let budget = Arc::new(tokio::sync::Semaphore::new(4));
        let permit = budget.clone().try_acquire_many_owned(4).unwrap();
        let gate = Arc::new(UploadGate::new(Arc::new(|| 1)));
        let slot = gate.acquire(&CancelToken::new()).await.unwrap();
        let callback = browser_progress(temp, permit, slot, |_| {});
        let (release, done) = std::sync::mpsc::channel();
        let worker = tokio::task::spawn_blocking(move || {
            done.recv_timeout(Duration::from_secs(5)).unwrap();
            drop(callback);
        });
        drop(worker);
        assert_eq!(budget.available_permits(), 0);
        assert!(path.exists());
        assert_eq!(*gate.active.lock().unwrap(), 1);
        release.send(()).unwrap();
        let _next = gate.acquire(&CancelToken::new()).await.unwrap();
        assert_eq!(budget.available_permits(), 4);
        assert!(!path.exists());
    }

    #[tokio::test]
    async fn two_folder_rotations_do_not_starve_a_single_upload() {
        let gate = Arc::new(UploadGate::new(Arc::new(|| 1)));
        let scan = gate.acquire(&CancelToken::new()).await.unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        for (task, files) in [(0, 3), (1, 3), (2, 1)] {
            let gate = gate.clone();
            let tx = tx.clone();
            tokio::spawn(async move {
                for _ in 0..files {
                    let _slot = gate.acquire(&CancelToken::new()).await.unwrap();
                    tx.send(task).unwrap();
                }
            });
            tokio::task::yield_now().await;
        }
        drop(tx);
        drop(scan);
        let mut order = Vec::new();
        while let Some(id) = rx.recv().await {
            order.push(id);
        }
        assert_eq!(order, [0, 1, 2, 0, 1, 0, 1]);
        assert_eq!(*gate.active.lock().unwrap(), 0);
    }

    #[tokio::test]
    async fn upload_gate_fifo_cancellation_and_bounded_config_reads() {
        let reads = Arc::new(AtomicU64::new(0));
        let calls = reads.clone();
        let gate = Arc::new(UploadGate::new(Arc::new(move || {
            calls.fetch_add(1, Ordering::Relaxed);
            1
        })));
        let busy = gate.acquire(&CancelToken::new()).await.unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut cancels = Vec::new();
        let start = std::time::Instant::now();
        for i in 0..1000 {
            let token = CancelToken::new();
            cancels.push(token.clone());
            let gate = gate.clone();
            let tx = tx.clone();
            tokio::spawn(async move {
                if let Some(_slot) = gate.acquire(&token).await {
                    tx.send((i, start.elapsed())).unwrap();
                }
            });
            tokio::task::yield_now().await;
        }
        drop(tx);
        for token in cancels.iter().step_by(10) {
            token.cancel();
        }
        tokio::time::sleep(Duration::from_millis(120)).await;
        assert!(
            reads.load(Ordering::Relaxed) < 20,
            "each waiter polled configuration"
        );
        drop(busy);
        let mut times = Vec::new();
        for expected in (0..1000).filter(|i| i % 10 != 0) {
            let (actual, time) = tokio::time::timeout(Duration::from_secs(2), rx.recv())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(expected, actual);
            times.push(time);
        }
        assert!(rx.recv().await.is_none());
        eprintln!("900 waiters p99={:?}", times[890]);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn d80_upload_gate_enforces_max_concurrency_and_dynamic_raise() {
        let max = Arc::new(std::sync::atomic::AtomicUsize::new(2));
        let max_read = max.clone();
        let gate = Arc::new(UploadGate::new(Arc::new(move || {
            max_read.load(std::sync::atomic::Ordering::SeqCst)
        })));
        let running = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let peak = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mut handles = Vec::new();
        for _ in 0..5 {
            let gate = gate.clone();
            let running = running.clone();
            let peak = peak.clone();
            let cancel = CancelToken::new();
            handles.push(tokio::spawn(async move {
                let Some(_slot) = gate.acquire(&cancel).await else {
                    return;
                };
                let now = running.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
                peak.fetch_max(now, std::sync::atomic::Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(250)).await;
                running.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
            }));
        }
        tokio::time::sleep(Duration::from_millis(80)).await;
        assert_eq!(
            peak.load(std::sync::atomic::Ordering::SeqCst),
            2,
            "gate must start at most max uploads"
        );
        // Raising the live setting lets another waiter start within its poll slice.
        max.store(3, std::sync::atomic::Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(140)).await;
        assert!(
            peak.load(std::sync::atomic::Ordering::SeqCst) >= 3,
            "raising max_concurrent_uploads did not release a waiter"
        );
        assert!(peak.load(std::sync::atomic::Ordering::SeqCst) <= 3);
        for handle in handles {
            handle.await.unwrap();
        }
        // Cancelled waiter returns without occupying a slot.
        let cancel = CancelToken::new();
        cancel.cancel();
        assert!(gate.acquire(&cancel).await.is_none());
    }
    #[test]
    fn d83_upload_errors_are_localized_and_hide_raw_cloud_text() {
        use guangyapan_hash::upload::UploadError as E;
        let token = user_upload_error(&E::Token("1".into(), "request rejected"));
        assert_eq!(token, "获取上传凭证失败，请检查网盘登录状态或稍后重试");
        assert!(!token.contains("request rejected"));
        let request = user_upload_error(&E::Request("token"));
        assert!(request.contains("获取上传凭证失败"));
        let conflict = user_upload_error(&E::Conflict("remote name conflict"));
        assert_eq!(conflict, "目标目录已存在同名文件或目录");
        let storage = user_upload_error(&E::Storage("put"));
        assert!(!storage.contains("put"));
        assert!(storage.contains("云存储失败"));
        let unknown = user_upload_error(&E::ResultUnknown("raw backend detail"));
        assert!(!unknown.contains("raw backend detail"));
        assert!(unknown.contains("上传结果未知"));
    }
}
