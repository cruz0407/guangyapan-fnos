//! D3: remaining non-cloud local Web administration endpoints.
//!
//! Implements the legacy routes that need neither a cloud login nor outbound
//! cloud requests, and that are not yet present in `web.rs`:
//!
//! - `GET  /api/logs`
//! - `GET  /api/logs/export`
//! - `POST /api/logs/clear`
//! - `POST /api/logs/report`
//! - `GET  /api/fs/browse`
//! - `GET  /api/fs/check-file`
//! - `POST /api/fs/mkdir`
//!
//! See `README.md` for the legacy contract, remaining (contract-only) routes and
//! host wiring instructions. Authentication is delegated to the host through
//! `AdminAuth` so the existing `web.rs` session implementation stays untouched.

pub mod fs;
pub mod logs;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::sync::Arc;

use axum::body::{Body, Bytes};
use axum::extract::rejection::BytesRejection;
use axum::extract::{DefaultBodyLimit, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{Map, Value, json};

pub use fs::{FsRoots, FsState, sanitize_fs_name};
pub use logs::LogStore;

/// Host-provided web session check. The host supplies the exact predicate used
/// by the rest of the management API (`web.rs::is_authenticated`), including
/// `X-Web-Session`, `gyp_web_session` cookie and `?web_session=` extraction, and
/// returns `true` unconditionally when the web password is disabled.
pub type AuthPredicate = dyn Fn(&HeaderMap, Option<&HashMap<String, String>>) -> bool + Send + Sync;

pub struct AdminAuth {
    check: Arc<AuthPredicate>,
}

impl AdminAuth {
    pub fn new<F>(check: F) -> Self
    where
        F: Fn(&HeaderMap, Option<&HashMap<String, String>>) -> bool + Send + Sync + 'static,
    {
        Self {
            check: Arc::new(check),
        }
    }
}

pub struct LocalAdmin {
    pub auth: AdminAuth,
    pub logs: LogStore,
    pub fs: FsState,
}

impl LocalAdmin {
    pub fn new(auth: AdminAuth, logs: LogStore, fs: FsState) -> Self {
        Self { auth, logs, fs }
    }
}

pub fn routes(state: Arc<LocalAdmin>) -> Router {
    routes_with_body_limit(state, MAX_BODY_BYTES)
}

/// Maximum request body accepted by the local admin routes. Mirrors the legacy
/// `_read_json_body(max_bytes=10 * 1024 * 1024)` cap and keeps a hard bound on
/// buffered memory (axum's default ~2 MiB would reject valid legacy payloads).
pub const MAX_BODY_BYTES: usize = 10 * 1024 * 1024;

pub(crate) fn routes_with_body_limit(state: Arc<LocalAdmin>, limit: usize) -> Router {
    Router::<Arc<LocalAdmin>>::new()
        .route("/api/logs", get(logs_get))
        .route("/api/logs/export", get(logs_export))
        .route("/api/logs/clear", post(logs_clear))
        .route("/api/logs/report", post(logs_report))
        .route("/api/fs/browse", get(fs_browse))
        .route("/api/fs/check-file", get(fs_check_file))
        .route("/api/fs/mkdir", post(fs_mkdir))
        .layer(DefaultBodyLimit::max(limit))
        .with_state(state)
}

fn authorized(state: &LocalAdmin, headers: &HeaderMap, query: &HashMap<String, String>) -> bool {
    (state.auth.check)(headers, Some(query))
}

fn json_response(status: StatusCode, body: Value) -> Response {
    let mut response = Json(body).into_response();
    *response.status_mut() = status;
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

fn unauthorized_response() -> Response {
    json_response(
        StatusCode::UNAUTHORIZED,
        json!({"error": "需要验证 Web 访问密码", "web_auth_required": true}),
    )
}

/// Unwrap the buffered request body or return a bounded JSON error.
///
/// The router applies `DefaultBodyLimit::max(MAX_BODY_BYTES)` (legacy 10 MiB
/// cap); exceeding it becomes `413 {"error":"JSON 请求体超出限制"}` instead of
/// axum's plain-text default, while other buffering failures stay `400`.
fn body_bytes(body: Result<Bytes, BytesRejection>) -> Result<Bytes, Response> {
    body.map_err(|rejection| {
        let status = rejection.status();
        let error = if status == StatusCode::PAYLOAD_TOO_LARGE {
            "JSON 请求体超出限制".to_string()
        } else {
            format!("请求格式无效: {}", rejection.body_text())
        };
        json_response(status, json!({"error": error}))
    })
}

fn status_code(code: u16) -> StatusCode {
    StatusCode::from_u16(code).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR)
}

fn parse_int_param(query: &HashMap<String, String>, key: &str, default: i64) -> i64 {
    query
        .get(key)
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
        .and_then(|value| value.parse::<i64>().ok())
        .unwrap_or(default)
}

fn parse_json_object(bytes: &Bytes) -> Result<Map<String, Value>, Value> {
    if bytes.is_empty() {
        return Ok(Map::new());
    }
    match serde_json::from_slice::<Value>(bytes) {
        Ok(Value::Object(map)) => Ok(map),
        Ok(_) => Err(json!({"error": "请求格式无效: JSON 请求体必须是对象"})),
        Err(err) => Err(json!({"error": format!("请求格式无效: {err}")})),
    }
}

fn optional_string(body: &Map<String, Value>, key: &str) -> Result<Option<String>, Value> {
    match body.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.clone())),
        Some(_) => Err(json!({"error": format!("请求格式无效: 字段 {key} 必须是字符串")})),
    }
}

async fn logs_get(
    State(state): State<Arc<LocalAdmin>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if !authorized(&state, &headers, &query) {
        return unauthorized_response();
    }
    let category = query.get("category").map(String::as_str).unwrap_or("all");
    let level = query.get("level").map(String::as_str).unwrap_or("ALL");
    let keyword = query.get("keyword").map(String::as_str).unwrap_or("");
    let limit = parse_int_param(&query, "limit", 300);
    let since_id = parse_int_param(&query, "since_id", 0);
    let payload = state
        .logs
        .get_logs(Some(category), Some(level), Some(keyword), limit, since_id);
    json_response(StatusCode::OK, payload)
}

async fn logs_export(
    State(state): State<Arc<LocalAdmin>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if !authorized(&state, &headers, &query) {
        return unauthorized_response();
    }
    let text = state.logs.export_text();
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0);
    let filename = format!("guangyapan_logs_{}.txt", logs::format_compact(secs));
    let mut response = Response::new(Body::from(text));
    *response.status_mut() = StatusCode::OK;
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    if let Ok(value) = HeaderValue::from_str(&format!("attachment; filename=\"{filename}\"")) {
        headers.insert(header::CONTENT_DISPOSITION, value);
    }
    response
}

async fn logs_clear(
    State(state): State<Arc<LocalAdmin>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    if !authorized(&state, &headers, &query) {
        return unauthorized_response();
    }
    if let Err(response) = body_bytes(body) {
        return response;
    }
    state.logs.clear();
    json_response(StatusCode::OK, json!({"success": true}))
}

async fn logs_report(
    State(state): State<Arc<LocalAdmin>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    if !authorized(&state, &headers, &query) {
        return unauthorized_response();
    }
    let body = match body_bytes(body) {
        Ok(body) => body,
        Err(response) => return response,
    };
    let body = match parse_json_object(&body) {
        Ok(body) => body,
        Err(error) => return json_response(StatusCode::BAD_REQUEST, error),
    };
    let category = match optional_string(&body, "category") {
        Ok(value) => value.unwrap_or_else(|| "system".to_string()),
        Err(error) => return json_response(StatusCode::BAD_REQUEST, error),
    };
    let level = match optional_string(&body, "level") {
        Ok(value) => value.unwrap_or_else(|| "ERROR".to_string()),
        Err(error) => return json_response(StatusCode::BAD_REQUEST, error),
    };
    let message = match optional_string(&body, "message") {
        Ok(value) => value.unwrap_or_else(|| "前端运行异常".to_string()),
        Err(error) => return json_response(StatusCode::BAD_REQUEST, error),
    };
    let details = match optional_string(&body, "details") {
        Ok(value) => value.unwrap_or_default(),
        Err(error) => return json_response(StatusCode::BAD_REQUEST, error),
    };
    state.logs.log(
        &level,
        &category,
        &format!("🌐 [Web 前端] {message}"),
        &details,
    );
    json_response(StatusCode::OK, json!({"ok": true}))
}

async fn fs_browse(
    State(state): State<Arc<LocalAdmin>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if !authorized(&state, &headers, &query) {
        return unauthorized_response();
    }
    let target_path = query
        .get("path")
        .map(|value| value.trim().to_string())
        .unwrap_or_default();
    if target_path.is_empty() {
        return json_response(StatusCode::OK, fs::browse_roots(&state.fs.roots));
    }
    let include_files = query
        .get("includeFiles")
        .map(|value| matches!(value.trim().to_lowercase().as_str(), "1" | "true" | "yes"))
        .unwrap_or(false);
    match fs::browse_path(&target_path, include_files) {
        Ok(payload) => json_response(StatusCode::OK, payload),
        Err((code, payload)) => json_response(status_code(code), payload),
    }
}

async fn fs_check_file(
    State(state): State<Arc<LocalAdmin>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if !authorized(&state, &headers, &query) {
        return unauthorized_response();
    }
    let target_dir = query
        .get("targetDir")
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| state.fs.default_download_dir.clone());
    if target_dir.contains('\0') {
        return json_response(StatusCode::BAD_REQUEST, json!({"error": "Invalid path"}));
    }
    let file_name = query
        .get("fileName")
        .map(|value| value.trim().to_string())
        .unwrap_or_default();
    json_response(StatusCode::OK, fs::check_file(&target_dir, &file_name))
}

async fn fs_mkdir(
    State(state): State<Arc<LocalAdmin>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    if !authorized(&state, &headers, &query) {
        return unauthorized_response();
    }
    let body = match body_bytes(body) {
        Ok(body) => body,
        Err(response) => return response,
    };
    let body = match parse_json_object(&body) {
        Ok(body) => body,
        Err(error) => return json_response(StatusCode::BAD_REQUEST, error),
    };
    let raw_path = match optional_string(&body, "path") {
        Ok(Some(value)) => value,
        Ok(None) => String::new(),
        Err(_) => {
            return json_response(StatusCode::BAD_REQUEST, json!({"error": "Invalid path"}));
        }
    };
    match fs::mkdir(&raw_path) {
        Ok(path) => json_response(StatusCode::OK, json!({"success": true, "path": path})),
        Err((code, payload)) => json_response(status_code(code), payload),
    }
}
