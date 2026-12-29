//! STRM configuration, sync, gateway and cleanup Web routes.
//!
//! Wired onto the existing `guangyapan_hash::strm` pure helpers (D2), the
//! shared `CloudClient` transport and the local admin `LogStore`. Legacy
//! `/api/strm/*` and `/strm/*` contracts are preserved for valid requests,
//! while the path-traversal, signed-URL-origin and symlink-target gaps of the
//! legacy implementation are rejected instead of copied.
use super::*;
use axum::Extension;
use axum::Router;
use axum::extract::{DefaultBodyLimit, Query, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use guangyapan_hash::host_env;
use guangyapan_hash::local_admin::LogStore;
use guangyapan_hash::strm::{self, PlannedStrm, StrmEntryKind, StrmPathPlanner};
use reqwest::Proxy;
use reqwest::redirect::Policy;
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const MAX_BODY_BYTES: usize = 1024 * 1024;
const MAX_AUX_BYTES: usize = 30 * 1024 * 1024;
const DISABLED_MESSAGE: &str = "STRM 影视库与 302 网关已关闭";
const DISABLED_SYNC_ERROR: &str = "STRM 影视库与 302 网关已关闭，请先在 STRM 页面打开开关";
const RUNNING_SYNC_ERROR: &str = "当前已有 STRM 同步任务正在运行中";
const MISSING_SIGNED_URL: &str = "未能获取到光鸭网盘播放直链 (请检查账号登录状态或文件是否已删除)";
const CORS_HEADER: &str = "access-control-allow-origin";
const SCHEDULER_TICK_SECS: u64 = 30;
const OFFLINE_POLL_RECENT_WINDOW_SECS: f64 = 1200.0;
const OFFLINE_POLL_GAP_RECENT_SECS: f64 = 30.0;
const OFFLINE_POLL_GAP_IDLE_SECS: f64 = 90.0;
const OFFLINE_POLL_PAGE_SIZE: u32 = 50;
const OFFLINE_SYNC_REASON_PREFIX: &str = "离线下载完成联动";
const SCHEDULED_SYNC_REASON_PREFIX: &str = "定时自动同步";

struct CacheEntry {
    url: String,
    expires_at: f64,
    #[allow(dead_code)]
    cached_at: f64,
    #[allow(dead_code)]
    hits: u64,
}

type Clock = Arc<dyn Fn() -> f64 + Send + Sync>;
type IpProbe = Arc<dyn Fn() -> String + Send + Sync>;

pub struct StrmRuntime {
    logs: LogStore,
    cache: Mutex<HashMap<String, CacheEntry>>,
    total_hits: AtomicU64,
    status: Mutex<Value>,
    cancelled: AtomicBool,
    clock: Clock,
    /// D46/G-02: injectable local-IP probe; production uses the cached UDP /
    /// hostname detection, tests inject a deterministic address.
    detect_ip: IpProbe,
    scheduler: Mutex<SchedulerState>,
}

impl StrmRuntime {
    pub fn new(logs: LogStore) -> Self {
        Self::with_probes(
            logs,
            Arc::new(now_secs),
            Arc::new(host_env::cached_local_ip),
        )
    }

    #[cfg(test)]
    fn with_clock(logs: LogStore, clock: Clock) -> Self {
        Self::with_probes(logs, clock, Arc::new(host_env::cached_local_ip))
    }

    /// Deterministic probe injection for tests (clock + local IP).
    #[cfg(test)]
    fn with_ip_probe(logs: LogStore, detect_ip: IpProbe) -> Self {
        Self::with_probes(logs, Arc::new(now_secs), detect_ip)
    }

    fn with_probes(logs: LogStore, clock: Clock, detect_ip: IpProbe) -> Self {
        let now = clock();
        Self {
            logs,
            cache: Mutex::new(HashMap::new()),
            total_hits: AtomicU64::new(0),
            status: Mutex::new(initial_status()),
            cancelled: AtomicBool::new(false),
            clock,
            detect_ip,
            scheduler: Mutex::new(SchedulerState::new(now)),
        }
    }

    fn detected_ip(&self) -> String {
        (self.detect_ip)()
    }

    fn now(&self) -> f64 {
        (self.clock)()
    }

    fn record_offline_submit(&self) {
        let now = self.now();
        self.scheduler
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .record_offline_submit(now);
    }

    fn note_sync_finished(&self) {
        let now = self.now();
        self.scheduler
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .note_sync_finished(now);
    }

    fn log(&self, level: &str, message: &str, details: &str) {
        self.logs.log(level, "strm", message, details);
    }

    fn add_strm_log(&self, message: &str) {
        let level =
            if message.contains('❌') || message.contains("失败") || message.contains("错误") {
                "ERROR"
            } else if message.contains('⚠') {
                "WARN"
            } else if message.contains('✅') || message.contains('🎉') || message.contains('🚀')
            {
                "SUCCESS"
            } else {
                "INFO"
            };
        self.log(level, message, "");
        let stamp = time_hms();
        let mut status = self.status.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(map) = status.as_object_mut() {
            let mut logs = map
                .get("logs")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            logs.push(json!(format!("[{stamp}] {message}")));
            if logs.len() > 120 {
                let overflow = logs.len() - 120;
                logs.drain(0..overflow);
            }
            map.insert("logs".into(), Value::Array(logs));
        }
    }
}

fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs_f64())
        .unwrap_or(0.0)
}

fn time_hms() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0);
    // D46/G-12: status-log stamps follow local time like legacy
    // `time.strftime("%H:%M:%S")`.
    let formatted = guangyapan_hash::local_admin::logs::format_time(secs);
    formatted
        .split_once(' ')
        .map(|(_, hms)| hms.to_string())
        .unwrap_or(formatted)
}

fn initial_status() -> Value {
    json!({
        "running": false,
        "taskId": "",
        "status": "idle",
        "reason": "",
        "currentDir": "",
        "currentFile": "",
        "scannedDirs": 0,
        "scannedFiles": 0,
        "createdStrm": 0,
        "updatedStrm": 0,
        "skippedStrm": 0,
        "downloadedSubs": 0,
        "cleanedFiles": 0,
        "failedCount": 0,
        "startTime": null,
        "finishTime": null,
        "error": null,
        "recentFiles": [],
        "logs": [],
    })
}

fn strm_enabled(value: Option<&Value>) -> bool {
    matches!(value, Some(Value::Bool(true)))
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().is_some_and(|v| v != 0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(map) => !map.is_empty(),
    }
}

fn or_empty(value: Option<&Value>) -> String {
    match value {
        Some(Value::Null) | None => String::new(),
        Some(Value::Bool(false)) => String::new(),
        Some(Value::Number(number)) if number.as_f64() == Some(0.0) => String::new(),
        Some(Value::String(text)) if text.is_empty() => String::new(),
        Some(other) => value_to_text(other),
    }
}

fn or_default_text(value: Option<&Value>, fallback: &str) -> String {
    match value {
        Some(v) if truthy(v) => value_to_text(v),
        _ => fallback.to_string(),
    }
}

fn resolved_config(state: &AppState) -> Map<String, Value> {
    let ip = host_env::cached_local_ip();
    resolved_config_with_ip(state, &ip)
}

/// D46/G-02: default `base_url` uses the real detected LAN IP and the port the
/// host actually listens on (`host_env::runtime_port()`, 8999 in the FPK), not
/// the legacy hard-coded `127.0.0.1:8998`.
fn resolved_config_with_ip(state: &AppState, ip: &str) -> Map<String, Value> {
    let (data, download_dir) = {
        let store = lock_config(state);
        (store.data().clone(), effective_download_dir(store.data()))
    };
    let empty = Map::new();
    let saved = data
        .get("strm_config")
        .and_then(Value::as_object)
        .unwrap_or(&empty);
    let enabled = strm_enabled(saved.get("enabled"));
    let base_saved = saved.get("base_url").and_then(Value::as_str).unwrap_or("");
    let base_url = if base_saved.is_empty() {
        strm::normalize_base_url(&strm::default_base_url_for_port(
            ip,
            host_env::runtime_port(),
        ))
    } else {
        strm::normalize_base_url(base_saved)
    };
    let out_saved = saved
        .get("output_dir")
        .and_then(Value::as_str)
        .unwrap_or("");
    let output_dir = if out_saved.is_empty() {
        strm::default_output_dir(&download_dir)
    } else {
        strm::slashify(out_saved)
    };
    let cloud_parent_id = or_empty(saved.get("cloud_parent_id"));
    let cloud_folder_path = or_default_text(
        saved.get("cloud_folder_path"),
        strm::DEFAULT_CLOUD_FOLDER_PATH,
    );
    let schedule_interval_min = saved
        .get("schedule_interval_min")
        .and_then(parse_int_value)
        .unwrap_or(0);
    let mut config = Map::new();
    config.insert("enabled".into(), json!(enabled));
    config.insert("base_url".into(), json!(base_url));
    config.insert("output_dir".into(), json!(output_dir));
    config.insert("cloud_parent_id".into(), json!(cloud_parent_id));
    config.insert("cloud_folder_path".into(), json!(cloud_folder_path));
    for (key, default) in [
        ("download_subtitles", true),
        ("download_metadata", false),
        ("overwrite", true),
        ("clean_orphans", false),
        ("auto_sync_offline", true),
    ] {
        let value = saved.get(key).map(truthy).unwrap_or(default);
        config.insert(key.into(), json!(value));
    }
    config.insert(
        "schedule_interval_min".into(),
        json!(schedule_interval_min.max(0)),
    );
    let use_proxy = saved.get("use_proxy").map(truthy).unwrap_or(false);
    config.insert("use_proxy".into(), json!(use_proxy));
    config
}

pub(super) fn routes(runtime: Arc<StrmRuntime>) -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/strm/config", get(get_config).post(post_config))
        .route("/api/strm/status", get(get_config))
        .route("/api/strm/sync", post(post_sync))
        .route("/api/strm/cancel", post(post_cancel))
        .route("/api/strm/clear-cache", post(post_clear_cache))
        .route("/api/strm/clear-files", post(post_clear_files))
        .route(
            "/strm/",
            get(gateway).head(gateway).options(gateway_options),
        )
        .route(
            "/strm/{*rest}",
            get(gateway).head(gateway).options(gateway_options),
        )
        .route(
            "/api/strm/stream",
            get(gateway).head(gateway).options(gateway_options),
        )
        .layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
        .layer(Extension(runtime))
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

fn json_cors(status: StatusCode, body: Value) -> Response {
    let mut response = json_response(status, body, None);
    response
        .headers_mut()
        .insert(CORS_HEADER, HeaderValue::from_static("*"));
    response
}

fn empty_cors(status: StatusCode) -> Response {
    Response::builder()
        .status(status)
        .header(CORS_HEADER, "*")
        .body(Body::empty())
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

fn status_payload(state: &AppState, runtime: &StrmRuntime) -> Value {
    let now = now_secs();
    let cache_count = {
        let cache = runtime.cache.lock().unwrap_or_else(|e| e.into_inner());
        cache
            .values()
            .filter(|entry| now < entry.expires_at && !entry.url.is_empty())
            .count()
    };
    let total_hits = runtime.total_hits.load(Ordering::SeqCst);
    let status = runtime
        .status
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let detected_ip = runtime.detected_ip();
    json!({
        "config": Value::Object(resolved_config_with_ip(state, &detected_ip)),
        "detected_ip": detected_ip,
        "cache_count": cache_count,
        "total_hits": total_hits,
        "status": status,
    })
}

async fn get_config(
    State(state): State<Arc<AppState>>,
    Extension(runtime): Extension<Arc<StrmRuntime>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if let Some(response) = unauthorized(&state, &headers, &query) {
        return response;
    }
    json_response(StatusCode::OK, status_payload(&state, &runtime), None)
}

async fn post_config(
    State(state): State<Arc<AppState>>,
    Extension(runtime): Extension<Arc<StrmRuntime>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body: Bytes,
) -> Response {
    if let Some(response) = unauthorized(&state, &headers, &query) {
        return response;
    }
    let Some(body) = parse_body(&body) else {
        return error_json(StatusCode::BAD_REQUEST, "请求格式无效");
    };
    let mut config = resolved_config_with_ip(&state, &runtime.detected_ip());
    if let Some(value) = body.get("enabled") {
        let enabled = strm_enabled(Some(value));
        config.insert("enabled".into(), json!(enabled));
        if !enabled {
            runtime.cancelled.store(true, Ordering::SeqCst);
            let mut status = runtime.status.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(map) = status.as_object_mut()
                && map.get("running").and_then(Value::as_bool) == Some(true)
            {
                map.insert("status".into(), json!("cancelled"));
            }
        }
    }
    if let Some(value) = body.get("base_url")
        && truthy(value)
    {
        let raw = value_to_text(value);
        let normalized = strm::normalize_base_url(strm::python_strip(&raw));
        config.insert("base_url".into(), json!(normalized));
    }
    if let Some(value) = body.get("output_dir")
        && truthy(value)
    {
        let raw = value_to_text(value);
        let normalized = strm::normalize_output_dir(&raw);
        if !normalized.is_empty() {
            let _ = fs::create_dir_all(&normalized);
            // D46/G-05: legacy `save_strm_config` calls `fix_permissions(output_dir)`.
            host_env::fix_permissions(&normalized);
        }
        config.insert("output_dir".into(), json!(normalized));
    }
    if body.contains_key("cloud_parent_id") {
        config.insert(
            "cloud_parent_id".into(),
            json!(or_empty(body.get("cloud_parent_id"))),
        );
    }
    if body.contains_key("cloud_folder_path") {
        config.insert(
            "cloud_folder_path".into(),
            json!(or_default_text(
                body.get("cloud_folder_path"),
                strm::DEFAULT_CLOUD_FOLDER_PATH
            )),
        );
    }
    for key in [
        "download_subtitles",
        "download_metadata",
        "overwrite",
        "clean_orphans",
        "auto_sync_offline",
        "use_proxy",
    ] {
        if let Some(value) = body.get(key) {
            config.insert(key.into(), json!(truthy(value)));
        }
    }
    if let Some(value) = body.get("schedule_interval_min")
        && let Some(parsed) = parse_int_value(value)
    {
        config.insert("schedule_interval_min".into(), json!(parsed.max(0)));
    }
    {
        let mut updates = Map::new();
        updates.insert("strm_config".into(), Value::Object(config.clone()));
        let mut store = lock_config(&state);
        if let Err(err) = store.update(updates) {
            return error_json(StatusCode::INTERNAL_SERVER_ERROR, &err.to_string());
        }
    }
    json_response(
        StatusCode::OK,
        json!({"success": true, "config": Value::Object(config)}),
        None,
    )
}

async fn post_cancel(
    State(state): State<Arc<AppState>>,
    Extension(runtime): Extension<Arc<StrmRuntime>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if let Some(response) = unauthorized(&state, &headers, &query) {
        return response;
    }
    runtime.cancelled.store(true, Ordering::SeqCst);
    let mut status = runtime.status.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(map) = status.as_object_mut()
        && map.get("running").and_then(Value::as_bool) == Some(true)
    {
        map.insert("status".into(), json!("cancelled"));
    }
    json_response(StatusCode::OK, json!({"success": true}), None)
}

async fn post_clear_cache(
    State(state): State<Arc<AppState>>,
    Extension(runtime): Extension<Arc<StrmRuntime>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if let Some(response) = unauthorized(&state, &headers, &query) {
        return response;
    }
    let cleared = {
        let mut cache = runtime.cache.lock().unwrap_or_else(|e| e.into_inner());
        let count = cache.len();
        cache.clear();
        count
    };
    json_response(
        StatusCode::OK,
        json!({"success": true, "cleared": cleared}),
        None,
    )
}

async fn post_clear_files(
    State(state): State<Arc<AppState>>,
    Extension(runtime): Extension<Arc<StrmRuntime>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if let Some(response) = unauthorized(&state, &headers, &query) {
        return response;
    }
    let output_dir = resolved_config(&state)
        .get("output_dir")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let abs_dir = match strm::validate_strm_output_dir(&output_dir) {
        Ok(dir) => dir,
        Err(err) => {
            return json_response(
                StatusCode::BAD_REQUEST,
                json!({"ok": false, "error": err.to_string()}),
                None,
            );
        }
    };
    if !Path::new(&abs_dir).is_dir() {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({"ok": false, "error": format!("输出目录不存在: {abs_dir}")}),
            None,
        );
    }
    let mut deleted = 0u64;
    let mut errors: Vec<String> = Vec::new();
    let mut dirs = vec![std::path::PathBuf::from(&abs_dir)];
    while let Some(dir) = dirs.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if file_type.is_dir() {
                dirs.push(entry.path());
                continue;
            }
            if !file_type.is_file() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            if !strm::is_strm_file_name(&name) {
                continue;
            }
            let display = entry.path().to_string_lossy().replace('\\', "/");
            match fs::remove_file(entry.path()) {
                Ok(()) => deleted += 1,
                Err(err) => errors.push(format!("{display}: {err}")),
            }
        }
    }
    {
        let mut status = runtime.status.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(map) = status.as_object_mut() {
            map.insert("recentFiles".into(), json!([]));
        }
    }
    let details = if errors.is_empty() {
        format!("目录: {abs_dir}")
    } else {
        format!("目录: {abs_dir} | 失败: {}", errors.len())
    };
    runtime.log(
        "INFO",
        &format!("🧹 已清除生成的 STRM 文件: {deleted} 个"),
        &details,
    );
    errors.truncate(20);
    json_response(
        StatusCode::OK,
        json!({
            "ok": true,
            "deleted": deleted,
            "errors": errors,
            "output_dir": abs_dir,
        }),
        None,
    )
}

// ---------------------------------------------------------------------------
// Gateway: 302 redirect or Range-capable proxy
// ---------------------------------------------------------------------------

async fn gateway_options() -> Response {
    Response::builder()
        .status(StatusCode::OK)
        .header("Access-Control-Allow-Methods", "GET, POST, HEAD, OPTIONS")
        .header(
            "Access-Control-Allow-Headers",
            "Content-Type, Range, X-Web-Session",
        )
        .header(CORS_HEADER, "*")
        .body(Body::empty())
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

async fn gateway(
    State(state): State<Arc<AppState>>,
    Extension(runtime): Extension<Arc<StrmRuntime>>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let is_head = method == Method::HEAD;
    let config = resolved_config(&state);
    let enabled = strm_enabled(config.get("enabled"));
    if !enabled {
        if is_head {
            return empty_cors(StatusCode::FORBIDDEN);
        }
        return json_cors(StatusCode::FORBIDDEN, json!({"error": DISABLED_MESSAGE}));
    }
    let file_id = match strm::file_id_from_strm_request(
        uri.path(),
        query.get("fileId").map(String::as_str),
    ) {
        Ok(id) => id,
        Err(err) => {
            if is_head {
                return empty_cors(StatusCode::BAD_REQUEST);
            }
            return json_cors(StatusCode::BAD_REQUEST, json!({"error": err.to_string()}));
        }
    };
    if file_id.chars().any(char::is_control) {
        if is_head {
            return empty_cors(StatusCode::BAD_REQUEST);
        }
        return json_cors(StatusCode::BAD_REQUEST, json!({"error": "fileId 非法"}));
    }
    // D80 L-5: never write raw path-decoded ids (newlines/control chars) to
    // logs/export; bound and strip control characters for log fields.
    let log_file_id: String = file_id
        .chars()
        .filter(|c| !c.is_control())
        .take(128)
        .collect();
    let config_use_proxy = config.get("use_proxy").map(truthy).unwrap_or(false);
    let use_proxy =
        strm::resolve_use_proxy(query.get("proxy").map(String::as_str), config_use_proxy);
    match resolve_signed_url(&state, &runtime, &file_id).await {
        Ok(signed_url) => {
            runtime.log(
                "INFO",
                &format!("🎬 STRM 媒体播放请求: FileID={log_file_id}"),
                &format!(
                    "来源IP: unknown | 模式: {}",
                    if use_proxy {
                        "Proxy代理"
                    } else {
                        "302重定向"
                    }
                ),
            );
            if use_proxy {
                proxy_stream(&headers, &signed_url, is_head).await
            } else {
                redirect_response(&signed_url)
            }
        }
        Err(message) => {
            runtime.log(
                "ERROR",
                &format!("❌ STRM 获取直链失败: FileID={log_file_id}"),
                &format!("错误: {message}"),
            );
            if is_head {
                return empty_cors(StatusCode::BAD_GATEWAY);
            }
            json_cors(
                StatusCode::BAD_GATEWAY,
                json!({"error": format!("Failed to resolve Guangyapan signed URL: {message}")}),
            )
        }
    }
}

fn redirect_response(signed_url: &str) -> Response {
    Response::builder()
        .status(StatusCode::FOUND)
        .header(header::LOCATION, signed_url)
        .header(header::CACHE_CONTROL, "no-cache")
        .header(CORS_HEADER, "*")
        .body(Body::empty())
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

async fn resolve_signed_url(
    state: &Arc<AppState>,
    runtime: &StrmRuntime,
    file_id: &str,
) -> Result<String, String> {
    let now = now_secs();
    {
        let mut cache = runtime.cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = cache.get_mut(file_id)
            && now < entry.expires_at
            && !entry.url.is_empty()
        {
            entry.hits += 1;
            runtime.total_hits.fetch_add(1, Ordering::SeqCst);
            return Ok(entry.url.clone());
        }
    }
    let client = cloud_routes::cloud_client(state).map_err(|err| err.to_string())?;
    let data = client
        .get_download_url(file_id)
        .await
        .map_err(|err| err.to_string())?;
    let Some(signed_url) = data["signedURL"]
        .as_str()
        .filter(|url| !url.is_empty())
        .map(str::to_owned)
    else {
        return Err(MISSING_SIGNED_URL.to_string());
    };
    if !cloud_routes::trusted_download_url(&signed_url) {
        return Err("下载地址未通过来源校验".to_string());
    }
    let duration = data["urlDuration"]
        .as_i64()
        .or_else(|| {
            data["urlDuration"]
                .as_str()
                .and_then(|text| text.trim().parse::<i64>().ok())
        })
        .unwrap_or(1800);
    let ttl = (duration - 180).clamp(60, 1800) as f64;
    let now = now_secs();
    {
        let mut cache = runtime.cache.lock().unwrap_or_else(|e| e.into_inner());
        if cache.len() > 600 {
            cache.retain(|_, entry| now < entry.expires_at);
        }
        cache.insert(
            file_id.to_string(),
            CacheEntry {
                url: signed_url.clone(),
                expires_at: now + ttl,
                cached_at: now,
                hits: 1,
            },
        );
    }
    Ok(signed_url)
}

fn isolated_http_client(user_agent: &str, timeout: Duration) -> Result<reqwest::Client, String> {
    let mut builder = reqwest::Client::builder()
        .redirect(Policy::none())
        .retry(reqwest::retry::never())
        .connect_timeout(timeout)
        .timeout(timeout)
        .user_agent(user_agent);
    let mut proxied = false;
    if let Ok(raw) = std::env::var("HTTPS_PROXY")
        && let Ok(url) = reqwest::Url::parse(raw.trim())
        && url.scheme() == "http"
        && url.host_str().is_some()
        && url.username().is_empty()
        && url.password().is_none()
        && let Ok(proxy) = Proxy::https(url.as_str())
    {
        builder = builder.no_proxy().proxy(proxy);
        proxied = true;
    }
    if !proxied {
        builder = builder.no_proxy();
    }
    if let Some(path) = std::env::var_os("SSL_CERT_FILE")
        && let Ok(pem) = fs::read(path)
        && let Ok(ca) = reqwest::Certificate::from_pem(&pem)
    {
        builder = builder.tls_certs_only([ca]);
    }
    builder.build().map_err(|_| "下载客户端不可用".to_string())
}

async fn proxy_stream(incoming_headers: &HeaderMap, signed_url: &str, is_head: bool) -> Response {
    if !cloud_routes::trusted_download_url(signed_url) {
        return json_cors(
            StatusCode::BAD_GATEWAY,
            json!({"error": "下载地址未通过来源校验"}),
        );
    }
    let client =
        match isolated_http_client(guangyapan_hash::cloud::USER_AGENT, Duration::from_secs(20)) {
            Ok(client) => client,
            Err(message) => {
                return json_cors(
                    StatusCode::BAD_GATEWAY,
                    json!({"error": format!("STRM Proxy Error: {message}")}),
                );
            }
        };
    let method = if is_head {
        reqwest::Method::HEAD
    } else {
        reqwest::Method::GET
    };
    let mut request = client.request(method, signed_url);
    if let Some(range) = incoming_headers
        .get(header::RANGE)
        .and_then(|value| value.to_str().ok())
    {
        request = request.header("Range", range);
    }
    let upstream = match request.send().await {
        Ok(response) => response,
        Err(_) => {
            return json_cors(
                StatusCode::BAD_GATEWAY,
                json!({"error": "STRM Proxy Error: 上游请求失败"}),
            );
        }
    };
    let status =
        StatusCode::from_u16(upstream.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
    let mut builder = Response::builder().status(status);
    let mut has_content_length = false;
    for name in [
        "content-type",
        "content-length",
        "content-range",
        "accept-ranges",
        "etag",
        "last-modified",
    ] {
        if let Some(value) = upstream
            .headers()
            .get(name)
            .and_then(|value| value.to_str().ok())
        {
            if name == "content-length" {
                has_content_length = true;
            }
            builder = builder.header(name, value);
        }
    }
    builder = builder.header(CORS_HEADER, "*");
    if !status.is_success() {
        return builder
            .body(Body::empty())
            .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
    }
    if is_head {
        if !has_content_length {
            builder = builder.header(header::CONTENT_LENGTH, "0");
        }
        return builder
            .body(Body::empty())
            .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
    }
    builder
        .body(Body::from_stream(upstream.bytes_stream()))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

// ---------------------------------------------------------------------------
// Sync worker
// ---------------------------------------------------------------------------

struct SyncParams {
    parent_id: String,
    cloud_folder_path: String,
    output_dir: String,
    single_file: Option<(String, String)>,
    keep_root_folder: bool,
    download_subtitles: bool,
    download_metadata: bool,
    overwrite: bool,
    clean_orphans: bool,
    base_url: String,
    use_proxy: bool,
    reason: String,
}

fn update_status(runtime: &StrmRuntime, update: impl FnOnce(&mut Map<String, Value>)) {
    let mut status = runtime.status.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(map) = status.as_object_mut() {
        update(map);
    }
}

fn set_field(runtime: &StrmRuntime, key: &str, value: Value) {
    update_status(runtime, |map| {
        map.insert(key.to_string(), value);
    });
}

fn increment(runtime: &StrmRuntime, key: &str) {
    update_status(runtime, |map| {
        let current = map.get(key).and_then(Value::as_i64).unwrap_or(0);
        map.insert(key.to_string(), json!(current + 1));
    });
}

fn field_i64(runtime: &StrmRuntime, key: &str) -> i64 {
    let status = runtime.status.lock().unwrap_or_else(|e| e.into_inner());
    status.get(key).and_then(Value::as_i64).unwrap_or(0)
}

enum SyncStart {
    Started { task_id: String, status: Value },
    Disabled(Value),
    AlreadyRunning(Value),
}

fn sync_params_from(
    config: &Map<String, Value>,
    overrides: Option<&Map<String, Value>>,
    reason: String,
    detected_ip: &str,
    runtime_port: u16,
) -> SyncParams {
    let cfg_string = |key: &str| -> String {
        config
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    };
    let cfg_bool =
        |key: &str, default: bool| -> bool { config.get(key).map(truthy).unwrap_or(default) };
    let parent_id = match overrides.and_then(|body| body.get("cloudParentId")) {
        Some(value) if !value.is_null() => value_to_text(value),
        _ => cfg_string("cloud_parent_id"),
    };
    let cloud_folder_path = match overrides.and_then(|body| body.get("cloudFolderPath")) {
        Some(value) if !value.is_null() => value_to_text(value),
        _ => cfg_string("cloud_folder_path"),
    };
    let output_raw = match overrides.and_then(|body| body.get("outputDir")) {
        Some(value) if truthy(value) => value_to_text(value),
        _ => cfg_string("output_dir"),
    };
    let output_dir = strm::normalize_task_output_dir(&output_raw);
    // D46/G-25: legacy evaluates `if single_file:` (truthy) for the single-file
    // branch, so `{}` falls through to the full directory scan, while
    // `clean_orphans` uses `single_file is None` so `{}` (and any non-null
    // value) disables orphan cleanup.
    let raw_single = overrides.and_then(|body| body.get("singleFile"));
    let single_file_requested = matches!(raw_single, Some(value) if !value.is_null());
    let single_file = raw_single
        .and_then(Value::as_object)
        .filter(|map| !map.is_empty())
        .map(|map| {
            (
                map.get("fileId").map(value_to_text).unwrap_or_default(),
                map.get("fileName").map(value_to_text).unwrap_or_default(),
            )
        });
    let keep_root_folder = overrides
        .and_then(|body| body.get("keepRootFolder"))
        .map(truthy)
        .unwrap_or(false);
    let download_subtitles = match overrides.and_then(|body| body.get("downloadSubtitles")) {
        Some(value) if !value.is_null() => truthy(value),
        _ => cfg_bool("download_subtitles", true),
    };
    let clean_orphans =
        cfg_bool("clean_orphans", false) && !single_file_requested && !keep_root_folder;
    SyncParams {
        parent_id,
        cloud_folder_path,
        output_dir,
        single_file,
        keep_root_folder,
        download_subtitles,
        download_metadata: cfg_bool("download_metadata", false),
        overwrite: cfg_bool("overwrite", true),
        clean_orphans,
        base_url: strm::resolve_base_url_for_port(
            config.get("base_url").and_then(Value::as_str),
            detected_ip,
            runtime_port,
        ),
        use_proxy: cfg_bool("use_proxy", false),
        reason,
    }
}

fn try_start_sync(
    state: &Arc<AppState>,
    runtime: &Arc<StrmRuntime>,
    config: &Map<String, Value>,
    overrides: Option<&Map<String, Value>>,
    reason: String,
) -> SyncStart {
    let enabled = strm_enabled(config.get("enabled"));
    if !enabled {
        let status = runtime
            .status
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        return SyncStart::Disabled(status);
    }
    let task_id;
    let response_status;
    {
        let mut status = runtime.status.lock().unwrap_or_else(|e| e.into_inner());
        let map = status
            .as_object_mut()
            .expect("strm status is always an object");
        if map.get("running").and_then(Value::as_bool) == Some(true) {
            return SyncStart::AlreadyRunning(Value::Object(map.clone()));
        }
        runtime.cancelled.store(false, Ordering::SeqCst);
        task_id = (now_secs() * 1000.0) as u64;
        map.insert("running".into(), json!(true));
        map.insert("taskId".into(), json!(task_id.to_string()));
        map.insert("status".into(), json!("running"));
        map.insert("reason".into(), json!(reason));
        map.insert("currentDir".into(), json!(""));
        map.insert("currentFile".into(), json!(""));
        for key in [
            "scannedDirs",
            "scannedFiles",
            "createdStrm",
            "updatedStrm",
            "skippedStrm",
            "downloadedSubs",
            "cleanedFiles",
            "failedCount",
        ] {
            map.insert(key.into(), json!(0));
        }
        map.insert("startTime".into(), json!(now_secs()));
        map.insert("finishTime".into(), Value::Null);
        map.insert("error".into(), Value::Null);
        map.insert("logs".into(), json!([]));
        response_status = Value::Object(map.clone());
    }
    let params = sync_params_from(
        config,
        overrides,
        reason,
        &runtime.detected_ip(),
        host_env::runtime_port(),
    );
    let task_state = state.clone();
    let task_runtime = runtime.clone();
    tokio::spawn(async move {
        run_sync(task_state, task_runtime, params).await;
    });
    SyncStart::Started {
        task_id: task_id.to_string(),
        status: response_status,
    }
}

async fn post_sync(
    State(state): State<Arc<AppState>>,
    Extension(runtime): Extension<Arc<StrmRuntime>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body: Bytes,
) -> Response {
    if let Some(response) = unauthorized(&state, &headers, &query) {
        return response;
    }
    let Some(body) = parse_body(&body) else {
        return error_json(StatusCode::BAD_REQUEST, "请求格式无效");
    };
    let config = resolved_config_with_ip(&state, &runtime.detected_ip());
    let reason = body
        .get("reason")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .unwrap_or("手动触发")
        .to_string();
    match try_start_sync(&state, &runtime, &config, Some(&body), reason) {
        SyncStart::Started { task_id, status } => json_response(
            StatusCode::OK,
            json!({"started": true, "taskId": task_id, "status": status}),
            None,
        ),
        SyncStart::Disabled(status) => json_response(
            StatusCode::OK,
            json!({"started": false, "error": DISABLED_SYNC_ERROR, "status": status}),
            None,
        ),
        SyncStart::AlreadyRunning(status) => json_response(
            StatusCode::OK,
            json!({"started": false, "error": RUNNING_SYNC_ERROR, "status": status}),
            None,
        ),
    }
}

async fn run_sync(state: Arc<AppState>, runtime: Arc<StrmRuntime>, params: SyncParams) {
    let outcome = run_sync_inner(&state, &runtime, &params).await;
    if let Err(message) = outcome {
        set_field(&runtime, "status", json!("failed"));
        set_field(&runtime, "error", json!(message));
        runtime.add_strm_log(&format!("❌ 同步异常中断: {message}"));
    }
    set_field(&runtime, "running", json!(false));
    set_field(&runtime, "finishTime", json!(now_secs()));
    runtime.note_sync_finished();
}

fn ensure_dir_inside(root: &Path, dir: &str) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|err| err.to_string())?;
    // D46/G-05: legacy `scan_folder` calls `fix_permissions(local_dir)`.
    host_env::fix_permissions(dir);
    let canonical = fs::canonicalize(dir).map_err(|err| err.to_string())?;
    if !canonical.starts_with(root) {
        return Err("路径越出 STRM 输出目录".to_string());
    }
    Ok(())
}

async fn run_sync_inner(
    state: &Arc<AppState>,
    runtime: &Arc<StrmRuntime>,
    params: &SyncParams,
) -> Result<(), String> {
    let root_path = Path::new(&params.output_dir);
    fs::create_dir_all(root_path).map_err(|err| err.to_string())?;
    // D46/G-05: legacy `os.makedirs(base_out_dir); fix_permissions(base_out_dir)`.
    host_env::fix_permissions(&params.output_dir);
    let canonical_root = fs::canonicalize(root_path).unwrap_or_else(|_| root_path.to_path_buf());
    runtime.add_strm_log(&format!(
        "🚀 开始 STRM 任务 ({}) -> 目标: {}",
        params.reason, params.output_dir
    ));
    let client = cloud_routes::cloud_client(state).map_err(|err| err.to_string())?;
    let mut planner = StrmPathPlanner::new();
    let mut scan_had_errors = false;
    if let Some((file_id, file_name)) = &params.single_file {
        set_field(runtime, "scannedFiles", json!(1));
        set_field(runtime, "currentFile", json!(file_name));
        if let Err(err) = write_strm_file(
            runtime,
            &mut planner,
            &canonical_root,
            &params.output_dir,
            file_id,
            file_name,
            params,
        ) {
            increment(runtime, "failedCount");
            runtime.add_strm_log(&format!("❌ 处理失败 ({file_name}): {err}"));
        }
    } else {
        let start_local_dir = strm::checked_start_local_dir(
            &params.output_dir,
            params.keep_root_folder,
            &params.cloud_folder_path,
        )
        .map_err(|err| err.to_string())?;
        let rel_root = strm::initial_rel_display(Some(&params.cloud_folder_path));
        let mut stack: Vec<(String, String, String)> =
            vec![(params.parent_id.clone(), rel_root, start_local_dir.clone())];
        while let Some((pid, rel_display, local_dir)) = stack.pop() {
            if runtime.cancelled.load(Ordering::SeqCst) {
                break;
            }
            increment(runtime, "scannedDirs");
            set_field(runtime, "currentDir", json!(rel_display));
            runtime.add_strm_log(&format!("📂 扫描目录: {rel_display}"));
            let items = match client.list_all_files(&pid).await {
                Ok(items) => items,
                Err(err) => {
                    scan_had_errors = true;
                    increment(runtime, "failedCount");
                    runtime.add_strm_log(&format!("❌ 目录读取失败 ({rel_display}): {err}"));
                    continue;
                }
            };
            for item in items {
                if runtime.cancelled.load(Ordering::SeqCst) {
                    break;
                }
                let raw_name = item.get("fileName").map(value_to_text).unwrap_or_default();
                let fname = strm::python_strip(&raw_name).to_string();
                let fid = value_to_text(&item["fileId"]);
                if fname.is_empty() || fid.is_empty() {
                    continue;
                }
                let res_type = item.get("resType").and_then(parse_int_value).unwrap_or(0);
                if strm::is_folder_res_type(res_type) {
                    if strm::is_skipped_cloud_folder(&fname) {
                        continue;
                    }
                    let next_rel = strm::next_rel_display(&rel_display, &fname);
                    let next_local =
                        match strm::checked_child_dir(&params.output_dir, &local_dir, &fname) {
                            Ok(path) => path,
                            Err(err) => {
                                increment(runtime, "failedCount");
                                runtime.add_strm_log(&format!("❌ 处理失败 ({fname}): {err}"));
                                continue;
                            }
                        };
                    stack.push((fid, next_rel, next_local));
                    continue;
                }
                increment(runtime, "scannedFiles");
                set_field(runtime, "currentFile", json!(fname));
                let file_size = item.get("fileSize").and_then(parse_int_value).unwrap_or(0);
                match strm::classify_strm_entry(
                    &fname,
                    file_size,
                    params.download_subtitles,
                    params.download_metadata,
                ) {
                    StrmEntryKind::Video => {
                        if let Err(err) = write_strm_file(
                            runtime,
                            &mut planner,
                            &canonical_root,
                            &local_dir,
                            &fid,
                            &fname,
                            params,
                        ) {
                            increment(runtime, "failedCount");
                            runtime.add_strm_log(&format!("❌ 处理失败 ({fname}): {err}"));
                        }
                    }
                    StrmEntryKind::Subtitle | StrmEntryKind::Metadata => {
                        if runtime.cancelled.load(Ordering::SeqCst) {
                            break;
                        }
                        if let Err(err) = download_aux(
                            runtime,
                            &client,
                            &canonical_root,
                            &local_dir,
                            &fid,
                            &fname,
                        )
                        .await
                        {
                            runtime.add_strm_log(&format!("⚠️ 附属文件下载跳过 ({fname}): {err}"));
                        }
                    }
                    StrmEntryKind::Ignore => {}
                }
            }
        }
        if params.clean_orphans
            && !runtime.cancelled.load(Ordering::SeqCst)
            && Path::new(&start_local_dir).exists()
        {
            if scan_had_errors {
                runtime.add_strm_log(
                    "⚠️ 本次扫描存在云端目录读取失败，为保护本地影视库已跳过孤儿 STRM 清理",
                );
            } else {
                clean_orphans(runtime, &planner, &start_local_dir);
            }
        }
    }
    if runtime.cancelled.load(Ordering::SeqCst) {
        set_field(runtime, "status", json!("cancelled"));
        runtime.add_strm_log("⏹️ 同步任务已手动停止");
        return Ok(());
    }
    let created = field_i64(runtime, "createdStrm");
    let updated = field_i64(runtime, "updatedStrm");
    let skipped = field_i64(runtime, "skippedStrm");
    let subs = field_i64(runtime, "downloadedSubs");
    let scanned_dirs = field_i64(runtime, "scannedDirs");
    if scan_had_errors
        && scanned_dirs > 0
        && created == 0
        && updated == 0
        && skipped == 0
        && subs == 0
        && field_i64(runtime, "scannedFiles") == 0
    {
        return Err("云端目录读取失败".to_string());
    }
    set_field(runtime, "status", json!("completed"));
    runtime.add_strm_log(&format!(
        "🎉 同步完成！新增 {created} 个，更新 {updated} 个，跳过 {skipped} 个，字幕 {subs} 个"
    ));
    Ok(())
}

fn write_strm_file(
    runtime: &StrmRuntime,
    planner: &mut StrmPathPlanner,
    canonical_root: &Path,
    local_dir: &str,
    file_id: &str,
    file_name: &str,
    params: &SyncParams,
) -> Result<(), String> {
    ensure_dir_inside(canonical_root, local_dir)?;
    let planned: PlannedStrm = planner.plan(
        local_dir,
        file_name,
        file_id,
        &params.base_url,
        params.use_proxy,
    );
    strm::checked_local_join(local_dir, &planned.strm_name).map_err(|err| err.to_string())?;
    let path = Path::new(&planned.strm_path);
    if let Ok(meta) = fs::symlink_metadata(path)
        && meta.file_type().is_symlink()
    {
        return Err("拒绝写入符号链接目标".to_string());
    }
    let existing = if path.exists() {
        Some(fs::read_to_string(path).unwrap_or_default())
    } else {
        None
    };
    let action =
        strm::decide_strm_write(existing.as_deref(), &planned.stream_url, params.overwrite);
    let (action_name, count_key, log_message) = match action {
        strm::StrmWriteAction::Created => {
            fs::write(path, strm::strm_content(&planned.stream_url))
                .map_err(|err| err.to_string())?;
            (
                "created",
                "createdStrm",
                Some(format!("✅ 生成: {}", planned.strm_name)),
            )
        }
        strm::StrmWriteAction::Updated => {
            fs::write(path, strm::strm_content(&planned.stream_url))
                .map_err(|err| err.to_string())?;
            (
                "updated",
                "updatedStrm",
                Some(format!("🔄 更新: {}", planned.strm_name)),
            )
        }
        strm::StrmWriteAction::Skipped => ("skipped", "skippedStrm", None),
    };
    increment(runtime, count_key);
    if action_name != "skipped" {
        // D46/G-05: legacy calls `fix_permissions(strm_path)` after writing.
        host_env::fix_permissions(&planned.strm_path);
    }
    if let Some(message) = log_message {
        runtime.add_strm_log(&message);
    }
    update_status(runtime, |map| {
        let mut recent = map
            .get("recentFiles")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        recent.retain(|entry| {
            entry.get("strmPath").and_then(Value::as_str) != Some(planned.strm_path.as_str())
        });
        recent.insert(
            0,
            json!({
                "fileId": file_id,
                "fileName": file_name,
                "strmName": planned.strm_name,
                "strmPath": planned.strm_path,
                "streamUrl": planned.stream_url,
                "action": action_name,
                "time": now_secs() as i64,
            }),
        );
        recent.truncate(60);
        map.insert("recentFiles".into(), Value::Array(recent));
    });
    Ok(())
}

async fn download_aux(
    runtime: &StrmRuntime,
    client: &guangyapan_hash::cloud::CloudClient,
    canonical_root: &Path,
    local_dir: &str,
    file_id: &str,
    file_name: &str,
) -> Result<(), String> {
    let safe_name = strm::sanitize_fs_name(file_name);
    strm::checked_local_join(local_dir, &safe_name).map_err(|err| err.to_string())?;
    ensure_dir_inside(canonical_root, local_dir)?;
    let aux_path_text = strm::join_local_path(local_dir, &safe_name);
    let aux_path = Path::new(&aux_path_text);
    if let Ok(meta) = fs::symlink_metadata(aux_path)
        && meta.file_type().is_symlink()
    {
        return Err("拒绝写入符号链接目标".to_string());
    }
    if aux_path.exists()
        && fs::metadata(aux_path)
            .map(|meta| meta.len() > 0)
            .unwrap_or(false)
    {
        return Ok(());
    }
    let data = client
        .get_download_url(file_id)
        .await
        .map_err(|err| err.to_string())?;
    let Some(signed_url) = data["signedURL"].as_str().filter(|url| !url.is_empty()) else {
        return Ok(());
    };
    if !cloud_routes::trusted_download_url(signed_url) {
        return Err("下载地址未通过来源校验".to_string());
    }
    let http = isolated_http_client(guangyapan_hash::cloud::USER_AGENT, Duration::from_secs(15))?;
    let mut response = http
        .get(signed_url)
        .send()
        .await
        .map_err(|_| "下载请求失败".to_string())?;
    if response.status().as_u16() != 200 {
        return Err(format!("HTTP {}", response.status().as_u16()));
    }
    let mut bytes: Vec<u8> = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| "下载响应读取失败".to_string())?
    {
        if bytes.len() + chunk.len() > MAX_AUX_BYTES {
            return Err("附属文件超出大小限制".to_string());
        }
        bytes.extend_from_slice(&chunk);
    }
    fs::write(aux_path, &bytes).map_err(|err| err.to_string())?;
    increment(runtime, "downloadedSubs");
    runtime.add_strm_log(&format!("📝 同步字幕/元数据: {safe_name}"));
    Ok(())
}

fn clean_orphans(runtime: &StrmRuntime, planner: &StrmPathPlanner, start_local_dir: &str) {
    let mut dirs = vec![std::path::PathBuf::from(start_local_dir)];
    while let Some(dir) = dirs.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if file_type.is_dir() {
                dirs.push(entry.path());
                continue;
            }
            if !file_type.is_file() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            if !strm::is_strm_file_name(&name) {
                continue;
            }
            let full = entry.path().to_string_lossy().replace('\\', "/");
            if planner.is_expected(&full) {
                continue;
            }
            if fs::remove_file(entry.path()).is_ok() {
                increment(runtime, "cleanedFiles");
                runtime.add_strm_log(&format!("🗑️ 清理失效 STRM: {name}"));
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Background scheduler (legacy `_strm_background_scheduler` + offline linkage)
// ---------------------------------------------------------------------------

struct SchedulerState {
    last_scheduled_sync_at: f64,
    last_offline_poll_at: f64,
    recent_offline_submit_at: f64,
    seen_completed_offline_ids: Option<HashSet<String>>,
    last_offline_poll_error: Option<String>,
}

impl SchedulerState {
    fn new(now: f64) -> Self {
        Self {
            last_scheduled_sync_at: now,
            last_offline_poll_at: 0.0,
            recent_offline_submit_at: 0.0,
            seen_completed_offline_ids: None,
            last_offline_poll_error: None,
        }
    }

    fn record_offline_submit(&mut self, now: f64) {
        self.recent_offline_submit_at = now;
    }

    fn note_offline_poll(&mut self, now: f64) {
        self.last_offline_poll_at = now;
    }

    fn note_sync_finished(&mut self, now: f64) {
        self.last_scheduled_sync_at = now;
    }

    fn plan_tick(&mut self, now: f64, settings: &SchedulerSettings, running: bool) -> TickPlan {
        let mut plan = TickPlan::default();
        if !settings.enabled {
            return plan;
        }
        if settings.has_account && settings.auto_sync_offline {
            let gap = if now - self.recent_offline_submit_at < OFFLINE_POLL_RECENT_WINDOW_SECS {
                OFFLINE_POLL_GAP_RECENT_SECS
            } else {
                OFFLINE_POLL_GAP_IDLE_SECS
            };
            if now - self.last_offline_poll_at >= gap {
                self.last_offline_poll_at = now;
                plan.poll_offline = true;
            }
        }
        if settings.interval_min > 0 && settings.has_account && !running {
            let interval_secs = settings.interval_min as f64 * 60.0;
            if now - self.last_scheduled_sync_at >= interval_secs {
                self.last_scheduled_sync_at = now;
                plan.scheduled_reason = Some(format!(
                    "{SCHEDULED_SYNC_REASON_PREFIX} (每 {} 分钟)",
                    settings.interval_min
                ));
            }
        }
        plan
    }

    fn observe_offline_tasks(&mut self, tasks: &[Value]) -> Vec<String> {
        let mut completed_ids = HashSet::new();
        let mut newly_done = Vec::new();
        for task in tasks {
            let task_id = value_to_text(&task["taskId"]);
            if task_id.is_empty() {
                continue;
            }
            // Official status is authoritative: a running task may already
            // carry a placeholder fileId (observed on SNOS-334), so fileId
            // alone only counts when the server omits status.
            let completed = guangyapan_hash::cloud::tasks::completed(task);
            if !completed {
                continue;
            }
            completed_ids.insert(task_id.clone());
            let is_new = self
                .seen_completed_offline_ids
                .as_ref()
                .is_some_and(|seen| !seen.contains(&task_id));
            if is_new {
                let name = task
                    .get("fileName")
                    .map(value_to_text)
                    .filter(|text| !text.is_empty())
                    .unwrap_or_else(|| task_id.clone());
                newly_done.push(name);
            }
        }
        match &mut self.seen_completed_offline_ids {
            None => self.seen_completed_offline_ids = Some(completed_ids),
            Some(seen) => seen.extend(completed_ids),
        }
        newly_done
    }
}

#[derive(Debug, Clone, Copy)]
struct SchedulerSettings {
    enabled: bool,
    auto_sync_offline: bool,
    interval_min: i64,
    has_account: bool,
}

#[derive(Debug, Default, PartialEq, Eq)]
struct TickPlan {
    poll_offline: bool,
    scheduled_reason: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
enum SyncStartResult {
    Started,
    Disabled,
    AlreadyRunning,
}

#[derive(Debug, Default)]
struct TickReport {
    polled: bool,
    poll_error: Option<String>,
    offline_reason: Option<String>,
    scheduled_reason: Option<String>,
    start: Option<SyncStartResult>,
}

fn is_running(runtime: &StrmRuntime) -> bool {
    let status = runtime.status.lock().unwrap_or_else(|e| e.into_inner());
    status.get("running").and_then(Value::as_bool) == Some(true)
}

fn scheduler_settings(state: &Arc<AppState>) -> (Map<String, Value>, SchedulerSettings) {
    let config = resolved_config(state);
    let settings = SchedulerSettings {
        enabled: strm_enabled(config.get("enabled")),
        auto_sync_offline: config.get("auto_sync_offline").map(truthy).unwrap_or(true),
        interval_min: config
            .get("schedule_interval_min")
            .and_then(parse_int_value)
            .unwrap_or(0)
            .max(0),
        has_account: cloud_routes::has_account(state),
    };
    (config, settings)
}

async fn poll_offline_tasks(
    state: &Arc<AppState>,
    runtime: &Arc<StrmRuntime>,
) -> Result<Vec<String>, String> {
    let client = cloud_routes::cloud_client(state).map_err(|err| err.to_string())?;
    let data = client
        .list_cloud_tasks(0, OFFLINE_POLL_PAGE_SIZE, 0)
        .await
        .map_err(|err| err.to_string())?;
    let tasks = guangyapan_hash::cloud::tasks::list_of(&data);
    let mut scheduler = runtime.scheduler.lock().unwrap_or_else(|e| e.into_inner());
    Ok(scheduler.observe_offline_tasks(&tasks))
}

async fn scheduler_tick(state: &Arc<AppState>, runtime: &Arc<StrmRuntime>) -> TickReport {
    let (config, settings) = scheduler_settings(state);
    let mut report = TickReport::default();
    if !settings.enabled {
        return report;
    }
    let now = runtime.now();
    let running = is_running(runtime);
    let plan = {
        let mut scheduler = runtime.scheduler.lock().unwrap_or_else(|e| e.into_inner());
        scheduler.plan_tick(now, &settings, running)
    };
    let mut start_reason: Option<String> = None;
    if plan.poll_offline {
        report.polled = true;
        match poll_offline_tasks(state, runtime).await {
            Ok(newly_done) => {
                {
                    let mut scheduler = runtime.scheduler.lock().unwrap_or_else(|e| e.into_inner());
                    scheduler.last_offline_poll_error = None;
                }
                if !newly_done.is_empty() && settings.auto_sync_offline && settings.has_account {
                    let reason = format!("{OFFLINE_SYNC_REASON_PREFIX} ({})", newly_done[0]);
                    report.offline_reason = Some(reason.clone());
                    start_reason = Some(reason);
                }
            }
            Err(err) => {
                report.poll_error = Some(err.clone());
                let mut scheduler = runtime.scheduler.lock().unwrap_or_else(|e| e.into_inner());
                if scheduler.last_offline_poll_error.as_deref() != Some(err.as_str()) {
                    scheduler.last_offline_poll_error = Some(err.clone());
                    drop(scheduler);
                    runtime.log("WARN", &format!("⚠️ 离线任务轮询失败: {err}"), "");
                }
            }
        }
    }
    if start_reason.is_none()
        && let Some(reason) = plan.scheduled_reason
    {
        report.scheduled_reason = Some(reason.clone());
        start_reason = Some(reason);
    }
    if let Some(reason) = start_reason {
        report.start = Some(
            match try_start_sync(state, runtime, &config, None, reason) {
                SyncStart::Started { .. } => SyncStartResult::Started,
                SyncStart::Disabled(_) => SyncStartResult::Disabled,
                SyncStart::AlreadyRunning(_) => SyncStartResult::AlreadyRunning,
            },
        );
    }
    report
}

/// Legacy `/api/cloud-add/tasks` records the poll time and checks completed
/// offline tasks for STRM linkage on the same response.
pub(super) fn on_manual_cloud_tasks(
    state: &Arc<AppState>,
    runtime: &Arc<StrmRuntime>,
    tasks: &[Value],
) {
    let now = runtime.now();
    {
        let mut scheduler = runtime.scheduler.lock().unwrap_or_else(|e| e.into_inner());
        scheduler.note_offline_poll(now);
    }
    let (config, settings) = scheduler_settings(state);
    if !settings.enabled {
        return;
    }
    let newly_done = {
        let mut scheduler = runtime.scheduler.lock().unwrap_or_else(|e| e.into_inner());
        scheduler.observe_offline_tasks(tasks)
    };
    if newly_done.is_empty() || !settings.auto_sync_offline || !settings.has_account {
        return;
    }
    let reason = format!("{OFFLINE_SYNC_REASON_PREFIX} ({})", newly_done[0]);
    let _ = try_start_sync(state, runtime, &config, None, reason);
}

/// Legacy magnet/torrent submit and retry handlers shorten the next offline
/// task poll to 30 seconds for 20 minutes.
pub(super) fn note_offline_submit(runtime: &StrmRuntime) {
    runtime.record_offline_submit();
}

pub(super) fn spawn_scheduler(state: &Arc<AppState>, runtime: &Arc<StrmRuntime>) {
    if tokio::runtime::Handle::try_current().is_err() {
        return;
    }
    // D46/G-05: legacy startup calls `os.makedirs(strm output_dir)` +
    // `fix_permissions(output_dir)` when the STRM output directory is configured.
    let config = resolved_config(state);
    if let Some(output_dir) = config
        .get("output_dir")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|dir| !dir.is_empty())
    {
        let _ = fs::create_dir_all(output_dir);
        host_env::fix_permissions(output_dir);
    }
    let weak_state = Arc::downgrade(state);
    let weak_runtime = Arc::downgrade(runtime);
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(SCHEDULER_TICK_SECS)).await;
            let (Some(state), Some(runtime)) = (weak_state.upgrade(), weak_runtime.upgrade())
            else {
                break;
            };
            scheduler_tick(&state, &runtime).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::web::{AppState, AuthRuntime, IntegrationRuntime};
    use std::collections::HashSet;
    use std::net::SocketAddr;
    use std::sync::atomic::AtomicU64;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    static SEQ: AtomicU64 = AtomicU64::new(0);

    struct Reply {
        status: u16,
        headers: HashMap<String, String>,
        body: Vec<u8>,
    }

    impl Reply {
        fn json(&self) -> Value {
            serde_json::from_slice(&self.body).unwrap_or(Value::Null)
        }
    }

    fn temp_store(name: &str) -> (std::path::PathBuf, crate::config::ConfigStore) {
        temp_store_with(name, |_| {})
    }

    fn temp_store_with(
        name: &str,
        mutate: impl FnOnce(&mut Value),
    ) -> (std::path::PathBuf, crate::config::ConfigStore) {
        let dir = std::env::temp_dir().join(format!(
            "gyp-d19-{}-{}-{}",
            name,
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let download = dir.join("downloads");
        fs::create_dir_all(&download).unwrap();
        let mut cfg = json!({
            "download_dir": download.to_string_lossy().replace('\\', "/"),
            "strm_config": {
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
        });
        mutate(&mut cfg);
        let path = dir.join("config.json");
        fs::write(&path, serde_json::to_string_pretty(&cfg).unwrap()).unwrap();
        let store = crate::config::ConfigStore::initialize(path).unwrap();
        (dir, store)
    }

    fn temp_store_raw(
        name: &str,
        raw: Option<&Value>,
    ) -> (std::path::PathBuf, crate::config::ConfigStore) {
        let dir = std::env::temp_dir().join(format!(
            "gyp-d19-{}-{}-{}",
            name,
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");
        if let Some(value) = raw {
            fs::write(&path, serde_json::to_string_pretty(value).unwrap()).unwrap();
        }
        let store = crate::config::ConfigStore::initialize(path).unwrap();
        (dir, store)
    }

    fn state(store: crate::config::ConfigStore) -> Arc<AppState> {
        let logs = match store.path().parent() {
            Some(dir) => LogStore::with_log_dir(dir),
            None => LogStore::new(),
        };
        let config = Arc::new(Mutex::new(store));
        let transfers = crate::transfer_host::scheduler(config.clone()).with_logs(logs.clone());
        Arc::new(AppState {
            config,
            auth: Mutex::new(AuthRuntime::new()),
            integration: IntegrationRuntime::new(),
            transfers,
            cloud: None,
            update_gate: tokio::sync::Mutex::new(()),
            logs,
        })
    }

    async fn spawn(state: Arc<AppState>) -> SocketAddr {
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, crate::web::routes(state)).await;
        });
        addr
    }

    async fn send(addr: SocketAddr, method: &str, path: &str, body: Option<&str>) -> Reply {
        let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
        let payload = body.unwrap_or("");
        let mut raw = format!("{method} {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n");
        if body.is_some() {
            raw.push_str(&format!(
                "Content-Type: application/json\r\nContent-Length: {}\r\n",
                payload.len()
            ));
        }
        raw.push_str("\r\n");
        raw.push_str(payload);
        stream.write_all(raw.as_bytes()).await.unwrap();
        let mut response = Vec::new();
        stream.read_to_end(&mut response).await.unwrap();
        let split = response
            .windows(4)
            .position(|window| window == b"\r\n\r\n")
            .unwrap();
        let head = String::from_utf8_lossy(&response[..split]).to_string();
        let mut lines = head.split("\r\n");
        let status = lines
            .next()
            .unwrap_or("")
            .split_whitespace()
            .nth(1)
            .and_then(|code| code.parse::<u16>().ok())
            .unwrap_or(0);
        let mut headers = HashMap::new();
        for line in lines {
            if let Some((name, value)) = line.split_once(':') {
                headers.insert(name.trim().to_lowercase(), value.trim().to_string());
            }
        }
        Reply {
            status,
            headers,
            body: response[split + 4..].to_vec(),
        }
    }

    #[tokio::test]
    async fn strm_config_routes_defaults_merge_disable_and_volume_guard() {
        let (dir, store) = temp_store("config");
        let addr = spawn(state(store)).await;
        let root = dir.to_string_lossy().replace('\\', "/");

        let initial = send(addr, "GET", "/api/strm/config", None).await;
        assert_eq!(initial.status, 200);
        let payload = initial.json();
        let keys: HashSet<&str> = payload["config"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        let expected: HashSet<&str> = [
            "enabled",
            "base_url",
            "output_dir",
            "cloud_parent_id",
            "cloud_folder_path",
            "download_subtitles",
            "download_metadata",
            "overwrite",
            "clean_orphans",
            "auto_sync_offline",
            "schedule_interval_min",
            "use_proxy",
        ]
        .into_iter()
        .collect();
        assert_eq!(keys, expected);
        assert_eq!(payload["config"]["enabled"], json!(false));
        assert_eq!(payload["config"]["cloud_folder_path"], json!("全部文件"));
        assert_eq!(payload["status"]["status"], json!("idle"));

        let new_out = format!("{root}/out");
        let body = json!({
            "base_url": "http://nas.test:8998/",
            "output_dir": format!("{new_out}/"),
            "cloud_parent_id": "croot",
            "cloud_folder_path": "",
            "schedule_interval_min": -5,
            "use_proxy": true
        })
        .to_string();
        let saved = send(addr, "POST", "/api/strm/config", Some(&body)).await;
        assert_eq!(saved.status, 200);
        let conf = saved.json()["config"].clone();
        assert_eq!(conf["base_url"], json!("http://nas.test:8998"));
        assert_eq!(conf["output_dir"], json!(new_out));
        assert_eq!(conf["cloud_folder_path"], json!("全部文件"));
        assert_eq!(conf["schedule_interval_min"], json!(0));
        assert_eq!(conf["use_proxy"], json!(true));
        assert!(Path::new(&new_out).is_dir());
        let persisted: Value =
            serde_json::from_str(&fs::read_to_string(dir.join("config.json")).unwrap()).unwrap();
        assert_eq!(
            persisted["strm_config"]["base_url"],
            json!("http://nas.test:8998")
        );

        let disabled = send(
            addr,
            "POST",
            "/api/strm/config",
            Some(r#"{"enabled":false}"#),
        )
        .await;
        assert_eq!(disabled.status, 200);
        assert_eq!(disabled.json()["config"]["enabled"], json!(false));

        let blocked = send(addr, "POST", "/api/strm/sync", Some("{}")).await;
        assert_eq!(blocked.status, 200);
        assert_eq!(blocked.json()["started"], json!(false));
        assert!(blocked.json()["error"].as_str().unwrap().contains("已关闭"));

        let gateway = send(addr, "GET", "/strm/f1/Movie.mp4", None).await;
        assert_eq!(gateway.status, 403);
        assert_eq!(
            gateway.json(),
            json!({"error": "STRM 影视库与 302 网关已关闭"})
        );
        assert_eq!(
            gateway
                .headers
                .get("access-control-allow-origin")
                .map(String::as_str),
            Some("*")
        );
        let head = send(addr, "HEAD", "/strm/f1/Movie.mp4", None).await;
        assert_eq!(head.status, 403);
        assert!(head.body.is_empty());
        assert_eq!(
            head.headers
                .get("access-control-allow-origin")
                .map(String::as_str),
            Some("*")
        );

        let cleared = send(addr, "POST", "/api/strm/clear-cache", None).await;
        assert_eq!(cleared.status, 200);
        assert_eq!(cleared.json(), json!({"success": true, "cleared": 0}));

        let keep = Path::new(&new_out).join("Movie.strm");
        fs::write(&keep, "http://127.0.0.1:8998/strm/f1/Movie.mp4\n").unwrap();
        let refused = send(addr, "POST", "/api/strm/clear-files", None).await;
        assert_eq!(refused.status, 400);
        assert_eq!(refused.json()["ok"], json!(false));
        assert!(
            refused.json()["error"]
                .as_str()
                .unwrap()
                .contains("不在 NAS 存储卷内")
        );
        assert!(keep.is_file());
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn strm_default_disabled_for_fresh_empty_and_missing_strm_config() {
        let raw_empty = json!({});
        let raw_legacy = json!({
            "download_dir": "",
            "web_session_secret": "s".repeat(64),
            "integration": {"enabled": false}
        });
        let raw_no_enabled = json!({
            "strm_config": {
                "base_url": "",
                "output_dir": "",
                "cloud_folder_path": "全部文件"
            }
        });
        let cases: [(&str, Option<&Value>, bool); 4] = [
            ("fresh", None, true),
            ("empty", Some(&raw_empty), false),
            ("legacy", Some(&raw_legacy), false),
            ("no-enabled", Some(&raw_no_enabled), false),
        ];
        for (name, raw, persisted_default) in cases {
            let (dir, store) = temp_store_raw(name, raw);
            if persisted_default {
                let persisted: Value =
                    serde_json::from_str(&fs::read_to_string(dir.join("config.json")).unwrap())
                        .unwrap();
                assert_eq!(
                    persisted["strm_config"]["enabled"],
                    json!(false),
                    "fresh config must persist enabled=false"
                );
            }
            let addr = spawn(state(store)).await;
            let initial = send(addr, "GET", "/api/strm/config", None).await;
            assert_eq!(initial.status, 200, "{name}");
            assert_eq!(
                initial.json()["config"]["enabled"],
                json!(false),
                "{name}: missing/non-true enabled must report false"
            );
            let gateway = send(addr, "GET", "/strm/f1/Movie.mp4", None).await;
            assert_eq!(gateway.status, 403, "{name}: default-off gateway GET");
            assert_eq!(
                gateway.json(),
                json!({"error": "STRM 影视库与 302 网关已关闭"}),
                "{name}"
            );
            let head = send(addr, "HEAD", "/strm/f1/Movie.mp4", None).await;
            assert_eq!(head.status, 403, "{name}: default-off gateway HEAD");
            assert!(head.body.is_empty(), "{name}");
            let sync = send(addr, "POST", "/api/strm/sync", Some("{}")).await;
            assert_eq!(sync.status, 200, "{name}");
            assert_eq!(sync.json()["started"], json!(false), "{name}");
            assert!(
                sync.json()["error"].as_str().unwrap().contains("已关闭"),
                "{name}"
            );
            let _ = fs::remove_dir_all(&dir);
        }
    }

    #[tokio::test]
    async fn strm_explicit_enable_persists_across_restart_and_disable_closes_gate() {
        let (dir, store) = temp_store("enabled-persist");
        let addr = spawn(state(store)).await;

        let before = send(addr, "GET", "/api/strm/config", None).await;
        assert_eq!(before.json()["config"]["enabled"], json!(false));

        let enabled = send(
            addr,
            "POST",
            "/api/strm/config",
            Some(r#"{"enabled":true}"#),
        )
        .await;
        assert_eq!(enabled.status, 200);
        assert_eq!(enabled.json()["config"]["enabled"], json!(true));
        let persisted: Value =
            serde_json::from_str(&fs::read_to_string(dir.join("config.json")).unwrap()).unwrap();
        assert_eq!(persisted["strm_config"]["enabled"], json!(true));

        // Saving unrelated fields without `enabled` must keep the explicit true.
        let saved = send(
            addr,
            "POST",
            "/api/strm/config",
            Some(r#"{"base_url":"http://nas.test:8998/"}"#),
        )
        .await;
        assert_eq!(saved.status, 200);
        assert_eq!(saved.json()["config"]["enabled"], json!(true));
        assert_eq!(
            saved.json()["config"]["base_url"],
            json!("http://nas.test:8998")
        );

        // Enabled gateway reaches the normal request validation (missing fileId 400).
        let open = send(addr, "GET", "/strm/", None).await;
        assert_eq!(open.status, 400);
        assert_eq!(
            open.json(),
            json!({"error": "Missing fileId for STRM stream"})
        );

        // Restart with the same config file keeps enabled=true.
        let restarted_store =
            crate::config::ConfigStore::initialize(dir.join("config.json")).unwrap();
        let restarted = spawn(state(restarted_store)).await;
        let after_restart = send(restarted, "GET", "/api/strm/config", None).await;
        assert_eq!(after_restart.json()["config"]["enabled"], json!(true));
        let open_restart = send(restarted, "GET", "/strm/", None).await;
        assert_eq!(open_restart.status, 400);

        let disabled = send(
            restarted,
            "POST",
            "/api/strm/config",
            Some(r#"{"enabled":false}"#),
        )
        .await;
        assert_eq!(disabled.json()["config"]["enabled"], json!(false));
        let closed = send(restarted, "GET", "/strm/f1/Movie.mp4", None).await;
        assert_eq!(closed.status, 403);

        // Non-boolean truthy values are not an explicit enable.
        let loosened = send(
            restarted,
            "POST",
            "/api/strm/config",
            Some(r#"{"enabled":"true"}"#),
        )
        .await;
        assert_eq!(loosened.status, 200);
        assert_eq!(loosened.json()["config"]["enabled"], json!(false));
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn strm_disable_cancels_running_sync_and_preserves_existing_strm() {
        let (dir, store) = temp_store_with("disable-preserve", |cfg| {
            cfg["strm_config"]["enabled"] = json!(true);
        });
        let out_dir = dir.join("downloads").join("STRM影视库");
        fs::create_dir_all(&out_dir).unwrap();
        let existing = out_dir.join("Existing.strm");
        fs::write(&existing, "http://nas.test:8998/strm/f1/Existing.mp4\n").unwrap();

        let st = state(store);
        let (_cell, clock) = fake_clock(SCHED_BASE);
        let runtime = Arc::new(StrmRuntime::with_clock(LogStore::new(), clock));
        set_field(&runtime, "running", json!(true));
        set_field(&runtime, "status", json!("running"));

        let response = post_config(
            State(st.clone()),
            Extension(runtime.clone()),
            HeaderMap::new(),
            Query(HashMap::new()),
            Bytes::from_static(br#"{"enabled":false}"#),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        assert!(runtime.cancelled.load(Ordering::SeqCst));
        assert_eq!(runtime.status.lock().unwrap()["status"], json!("cancelled"));
        assert_eq!(resolved_config(&st)["enabled"], json!(false));
        let persisted: Value =
            serde_json::from_str(&fs::read_to_string(dir.join("config.json")).unwrap()).unwrap();
        assert_eq!(persisted["strm_config"]["enabled"], json!(false));
        assert!(
            existing.is_file(),
            "disabling must keep generated .strm files"
        );
        assert_eq!(
            fs::read_to_string(&existing).unwrap(),
            "http://nas.test:8998/strm/f1/Existing.mp4\n"
        );

        let uri: Uri = "/strm/f1/Existing.mp4".parse().unwrap();
        let gateway_response = gateway(
            State(st.clone()),
            Extension(runtime.clone()),
            Method::GET,
            uri,
            HeaderMap::new(),
            Query(HashMap::new()),
        )
        .await;
        assert_eq!(gateway_response.status(), StatusCode::FORBIDDEN);
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn strm_default_disabled_blocks_scheduler_and_offline_linkage() {
        let token = test_token();
        let (dir, store) = temp_store_with("default-off-linkage", |cfg| {
            account_config(cfg, &token);
            cfg["strm_config"]["schedule_interval_min"] = json!(5);
            cfg["strm_config"]["auto_sync_offline"] = json!(true);
        });
        let st = state(store);
        let (cell, clock) = fake_clock(SCHED_BASE);
        let runtime = Arc::new(StrmRuntime::with_clock(LogStore::new(), clock));
        set_clock(&cell, SCHED_BASE + 3000.0);

        let tick = scheduler_tick(&st, &runtime).await;
        assert!(!tick.polled, "default-off must not poll offline tasks");
        assert_eq!(tick.scheduled_reason, None);
        assert_eq!(tick.start, None);
        assert_eq!(runtime.status.lock().unwrap()["status"], json!("idle"));
        assert_eq!(runtime.status.lock().unwrap()["running"], json!(false));

        let done = json!({"taskId": "t1", "status": 2, "fileName": "Old.mkv"});
        let newly = json!({"taskId": "t2", "status": 2, "fileName": "New.mkv"});
        on_manual_cloud_tasks(&st, &runtime, std::slice::from_ref(&done));
        on_manual_cloud_tasks(&st, &runtime, &[done, newly]);
        assert_eq!(runtime.status.lock().unwrap()["status"], json!("idle"));
        assert_eq!(runtime.status.lock().unwrap()["running"], json!(false));
        {
            let scheduler = runtime.scheduler.lock().unwrap_or_else(|e| e.into_inner());
            assert!(
                scheduler.seen_completed_offline_ids.is_none(),
                "disabled linkage must not baseline or trigger offline sync"
            );
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn strm_gateway_missing_file_id_and_helpers_guard_escape() {
        let (dir, store) = temp_store_with("gateway", |cfg| {
            cfg["strm_config"]["enabled"] = json!(true);
        });
        let addr = spawn(state(store)).await;
        let missing = send(addr, "GET", "/strm/", None).await;
        assert_eq!(missing.status, 400);
        assert_eq!(
            missing.json(),
            json!({"error": "Missing fileId for STRM stream"})
        );
        assert_eq!(
            missing
                .headers
                .get("access-control-allow-origin")
                .map(String::as_str),
            Some("*")
        );
        let control = send(addr, "GET", "/strm/bad%0Aid/movie.mp4", None).await;
        assert_eq!(
            control.status, 400,
            "control characters in fileId must be rejected"
        );
        let root = dir.join("root");
        let outside = dir.join("outside");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&outside).unwrap();
        let canonical_root = fs::canonicalize(&root).unwrap();
        assert!(ensure_dir_inside(&canonical_root, &outside.to_string_lossy()).is_err());
        assert!(
            strm::checked_child_dir(&root.to_string_lossy(), &root.to_string_lossy(), "..")
                .is_err()
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn strm_helpers_map_write_actions_and_reject_symlink_aux_target() {
        assert_eq!(
            strm::decide_strm_write(
                Some("http://a/strm/f/x.mp4\n"),
                "http://a/strm/f/x.mp4",
                false
            ),
            strm::StrmWriteAction::Skipped
        );
        assert_eq!(
            strm::decide_strm_write(Some(""), "http://a/strm/f/x.mp4", true),
            strm::StrmWriteAction::Updated
        );
        assert_eq!(
            strm::decide_strm_write(None, "http://a/strm/f/x.mp4", false),
            strm::StrmWriteAction::Created
        );
    }

    const SCHED_BASE: f64 = 1_700_000_000.0;

    fn fake_clock(start: f64) -> (Arc<Mutex<f64>>, Clock) {
        let cell = Arc::new(Mutex::new(start));
        let reader = cell.clone();
        let clock: Clock = Arc::new(move || *reader.lock().unwrap_or_else(|e| e.into_inner()));
        (cell, clock)
    }

    fn set_clock(cell: &Arc<Mutex<f64>>, value: f64) {
        *cell.lock().unwrap_or_else(|e| e.into_inner()) = value;
    }

    async fn wait_for_sync_settle(runtime: &StrmRuntime) -> Value {
        for _ in 0..600 {
            let snapshot = runtime
                .status
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            if snapshot["running"] == json!(false) {
                return snapshot;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("STRM sync did not settle");
    }

    fn test_token() -> String {
        format!(
            "test-access-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        )
    }

    fn account_config(cfg: &mut Value, token: &str) {
        // D26: production CloudClient would attempt real HTTPS requests to the
        // official API. These scheduler tests only need an immediate, honest
        // sync/poll failure without any network; a control character in the
        // bearer token makes Session::new reject it before an HTTP request.
        cfg["access_token"] = json!(format!("{token}\n-test-only-invalid-header"));
        cfg["refresh_token"] = json!(format!("{token}-refresh"));
        cfg["expires_at"] = json!(4_102_444_800_i64);
    }

    #[test]
    fn strm_scheduler_plan_matches_legacy_interval_poll_gap_and_disabled() {
        let settings = SchedulerSettings {
            enabled: true,
            auto_sync_offline: true,
            interval_min: 5,
            has_account: true,
        };
        let mut scheduler = SchedulerState::new(SCHED_BASE);
        let first = scheduler.plan_tick(SCHED_BASE, &settings, false);
        assert!(first.poll_offline);
        assert_eq!(first.scheduled_reason, None);
        assert_eq!(scheduler.last_offline_poll_at, SCHED_BASE);

        let early = scheduler.plan_tick(SCHED_BASE + 30.0, &settings, false);
        assert!(!early.poll_offline);
        assert_eq!(early.scheduled_reason, None);

        let idle_poll = scheduler.plan_tick(SCHED_BASE + 90.0, &settings, false);
        assert!(idle_poll.poll_offline);
        assert_eq!(idle_poll.scheduled_reason, None);

        let due = scheduler.plan_tick(SCHED_BASE + 300.0, &settings, false);
        assert!(due.poll_offline);
        assert_eq!(
            due.scheduled_reason.as_deref(),
            Some("定时自动同步 (每 5 分钟)")
        );
        assert_eq!(scheduler.last_scheduled_sync_at, SCHED_BASE + 300.0);

        // A running sync blocks the scheduled slot without consuming its timer.
        let mut blocked_state = SchedulerState::new(SCHED_BASE);
        let blocked = blocked_state.plan_tick(SCHED_BASE + 300.0, &settings, true);
        assert!(blocked.poll_offline);
        assert_eq!(blocked.scheduled_reason, None);
        assert_eq!(blocked_state.last_scheduled_sync_at, SCHED_BASE);
        let reopened = blocked_state.plan_tick(SCHED_BASE + 301.0, &settings, false);
        assert_eq!(
            reopened.scheduled_reason.as_deref(),
            Some("定时自动同步 (每 5 分钟)")
        );

        // Recent offline submissions shorten the poll gap from 90s to 30s.
        let mut recent = SchedulerState::new(SCHED_BASE);
        let _ = recent.plan_tick(SCHED_BASE, &settings, false);
        recent.record_offline_submit(SCHED_BASE + 1.0);
        assert!(
            !recent
                .plan_tick(SCHED_BASE + 20.0, &settings, false)
                .poll_offline
        );
        assert!(
            recent
                .plan_tick(SCHED_BASE + 30.0, &settings, false)
                .poll_offline
        );

        // Disabled STRM updates nothing; no account never polls or schedules.
        let mut disabled = SchedulerState::new(SCHED_BASE);
        let off = SchedulerSettings {
            enabled: false,
            ..settings
        };
        assert_eq!(
            disabled.plan_tick(SCHED_BASE + 1000.0, &off, false),
            TickPlan::default()
        );
        assert_eq!(disabled.last_offline_poll_at, 0.0);
        assert_eq!(disabled.last_scheduled_sync_at, SCHED_BASE);
        let mut no_account = SchedulerState::new(SCHED_BASE);
        let anonymous = SchedulerSettings {
            has_account: false,
            ..settings
        };
        assert_eq!(
            no_account.plan_tick(SCHED_BASE + 1000.0, &anonymous, false),
            TickPlan::default()
        );
    }

    #[test]
    fn strm_scheduler_offline_completion_baseline_dedup_and_restart() {
        let mut scheduler = SchedulerState::new(SCHED_BASE);
        let done = json!({"taskId": "t1", "status": 2, "fileName": "Movie.mkv"});
        let running = json!({"taskId": "t2", "status": 1});
        // Running cloud tasks may already carry a placeholder fileId (observed
        // on SNOS-334); only the terminal status 2 counts as completed.
        let running_placeholder =
            json!({"taskId": "t3", "status": 1, "fileId": "f3", "fileName": "Show.mkv"});
        // Legacy payloads without any status keep the fileId fallback, and an
        // error string "0" is not a failure.
        let legacy_with_file =
            json!({"taskId": "t5", "fileId": "f5", "fileName": "Legacy.mkv", "errCode": "0"});
        let no_id = json!({"status": 2, "fileName": "x"});

        // First observation establishes the baseline only.
        assert!(
            scheduler
                .observe_offline_tasks(std::slice::from_ref(&done))
                .is_empty()
        );
        assert!(
            scheduler
                .observe_offline_tasks(std::slice::from_ref(&done))
                .is_empty()
        );
        assert_eq!(
            scheduler.observe_offline_tasks(&[
                done.clone(),
                json!({"taskId": "t4", "status": 2, "fileName": "New.mkv"})
            ]),
            vec!["New.mkv".to_string()]
        );
        assert!(
            scheduler
                .observe_offline_tasks(std::slice::from_ref(&running_placeholder))
                .is_empty(),
            "a placeholder fileId on a running task must not trigger STRM linkage"
        );
        assert_eq!(
            scheduler.observe_offline_tasks(std::slice::from_ref(&legacy_with_file)),
            vec!["Legacy.mkv".to_string()]
        );
        assert!(
            scheduler
                .observe_offline_tasks(&[
                    running_placeholder,
                    legacy_with_file,
                    done.clone(),
                    running,
                    no_id,
                ])
                .is_empty()
        );
        assert_eq!(
            scheduler.observe_offline_tasks(&[json!({"taskId": "t9", "status": 2})]),
            vec!["t9".to_string()]
        );

        // Restart waits a full interval and re-baselines completed offline ids.
        let settings = SchedulerSettings {
            enabled: true,
            auto_sync_offline: true,
            interval_min: 2,
            has_account: true,
        };
        let restarted_at = SCHED_BASE + 500.0;
        let mut restarted = SchedulerState::new(restarted_at);
        assert_eq!(restarted.last_scheduled_sync_at, restarted_at);
        assert!(
            restarted
                .observe_offline_tasks(std::slice::from_ref(&done))
                .is_empty()
        );
        assert!(restarted.observe_offline_tasks(&[done]).is_empty());
        let soon = restarted.plan_tick(restarted_at + 119.0, &settings, false);
        assert_eq!(soon.scheduled_reason, None);
        let due = restarted.plan_tick(restarted_at + 120.0, &settings, false);
        assert_eq!(
            due.scheduled_reason.as_deref(),
            Some("定时自动同步 (每 2 分钟)")
        );
    }

    #[tokio::test]
    async fn strm_scheduler_tick_is_inert_without_account_and_fails_honestly_when_due() {
        let (dir, store) = temp_store_with("sched-inert", |cfg| {
            cfg["strm_config"]["enabled"] = json!(true);
            cfg["strm_config"]["schedule_interval_min"] = json!(5);
        });
        let st = state(store);
        let (cell, clock) = fake_clock(SCHED_BASE);
        let runtime = Arc::new(StrmRuntime::with_clock(LogStore::new(), clock));
        set_clock(&cell, SCHED_BASE + 300.0);
        let inert = scheduler_tick(&st, &runtime).await;
        assert!(!inert.polled);
        assert_eq!(inert.start, None);
        assert_eq!(inert.scheduled_reason, None);
        assert_eq!(runtime.status.lock().unwrap()["status"], json!("idle"));
        assert_eq!(runtime.status.lock().unwrap()["running"], json!(false));
        let _ = fs::remove_dir_all(&dir);

        let token = test_token();
        let (dir, store) = temp_store_with("sched-due", |cfg| {
            account_config(cfg, &token);
            cfg["strm_config"]["enabled"] = json!(true);
            cfg["strm_config"]["schedule_interval_min"] = json!(5);
            cfg["strm_config"]["auto_sync_offline"] = json!(false);
        });
        let st = state(store);
        let (cell, clock) = fake_clock(SCHED_BASE);
        let runtime = Arc::new(StrmRuntime::with_clock(LogStore::new(), clock));
        let not_due = scheduler_tick(&st, &runtime).await;
        assert_eq!(not_due.start, None);
        assert_eq!(not_due.scheduled_reason, None);
        set_clock(&cell, SCHED_BASE + 299.0);
        assert_eq!(scheduler_tick(&st, &runtime).await.start, None);
        set_clock(&cell, SCHED_BASE + 300.0);
        let due = scheduler_tick(&st, &runtime).await;
        assert_eq!(
            due.scheduled_reason.as_deref(),
            Some("定时自动同步 (每 5 分钟)")
        );
        assert_eq!(due.start, Some(SyncStartResult::Started));
        let finished = wait_for_sync_settle(&runtime).await;
        assert_eq!(finished["status"], json!("failed"));
        assert!(finished["error"].as_str().is_some_and(|e| !e.is_empty()));
        assert_eq!(finished["reason"], json!("定时自动同步 (每 5 分钟)"));
        let again = scheduler_tick(&st, &runtime).await;
        assert_eq!(again.start, None);
        assert_eq!(again.scheduled_reason, None);
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn strm_scheduler_manual_and_timed_starts_share_one_mutex_slot() {
        let token = test_token();
        let (dir, store) = temp_store_with("sched-mutex", |cfg| {
            account_config(cfg, &token);
            cfg["strm_config"]["enabled"] = json!(true);
            cfg["strm_config"]["schedule_interval_min"] = json!(1);
            cfg["strm_config"]["auto_sync_offline"] = json!(false);
        });
        let st = state(store);
        let (cell, clock) = fake_clock(SCHED_BASE);
        let runtime = Arc::new(StrmRuntime::with_clock(LogStore::new(), clock));

        set_field(&runtime, "running", json!(true));
        set_field(&runtime, "status", json!("running"));
        set_clock(&cell, SCHED_BASE + 60.0);
        let blocked = scheduler_tick(&st, &runtime).await;
        assert!(!blocked.polled);
        assert_eq!(blocked.scheduled_reason, None);
        assert_eq!(blocked.start, None);
        assert_eq!(runtime.status.lock().unwrap()["running"], json!(true));

        set_field(&runtime, "running", json!(false));
        set_field(&runtime, "status", json!("idle"));
        let due = scheduler_tick(&st, &runtime).await;
        assert_eq!(
            due.scheduled_reason.as_deref(),
            Some("定时自动同步 (每 1 分钟)")
        );
        assert_eq!(due.start, Some(SyncStartResult::Started));
        assert_eq!(
            runtime.status.lock().unwrap()["reason"],
            json!("定时自动同步 (每 1 分钟)")
        );

        // While the spawned sync is still marked running a manual start is rejected.
        let config = resolved_config(&st);
        let again = try_start_sync(&st, &runtime, &config, None, "手动触发".to_string());
        assert!(matches!(again, SyncStart::AlreadyRunning(_)));
        let finished = wait_for_sync_settle(&runtime).await;
        assert_eq!(finished["status"], json!("failed"));
        assert!(finished["error"].as_str().is_some_and(|e| !e.is_empty()));

        // A cancellation flag never blocks the next accepted start.
        runtime.cancelled.store(true, Ordering::SeqCst);
        let manual = try_start_sync(&st, &runtime, &config, None, "手动触发".to_string());
        assert!(matches!(manual, SyncStart::Started { .. }));
        assert!(!runtime.cancelled.load(Ordering::SeqCst));
        assert_eq!(runtime.status.lock().unwrap()["reason"], json!("手动触发"));
        let _ = wait_for_sync_settle(&runtime).await;
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn strm_scheduler_cancel_route_blocks_tick_and_waits_next_interval() {
        let token = test_token();
        let (dir, store) = temp_store_with("sched-cancel", |cfg| {
            account_config(cfg, &token);
            cfg["strm_config"]["enabled"] = json!(true);
            cfg["strm_config"]["schedule_interval_min"] = json!(1);
            cfg["strm_config"]["auto_sync_offline"] = json!(false);
        });
        let st = state(store);
        let (cell, clock) = fake_clock(SCHED_BASE);
        let runtime = Arc::new(StrmRuntime::with_clock(LogStore::new(), clock));
        set_field(&runtime, "running", json!(true));
        set_field(&runtime, "status", json!("running"));
        set_clock(&cell, SCHED_BASE + 60.0);

        let cancelled = post_cancel(
            State(st.clone()),
            Extension(runtime.clone()),
            HeaderMap::new(),
            Query(HashMap::new()),
        )
        .await;
        assert_eq!(cancelled.status(), StatusCode::OK);
        assert!(runtime.cancelled.load(Ordering::SeqCst));
        assert_eq!(runtime.status.lock().unwrap()["status"], json!("cancelled"));

        let blocked = scheduler_tick(&st, &runtime).await;
        assert_eq!(blocked.start, None);
        assert_eq!(blocked.scheduled_reason, None);

        // Once the cancelled worker finishes, the next slot waits a full interval.
        set_field(&runtime, "running", json!(false));
        runtime.note_sync_finished();
        let after_cancel = scheduler_tick(&st, &runtime).await;
        assert_eq!(after_cancel.start, None);
        set_clock(&cell, SCHED_BASE + 120.0);
        let next = scheduler_tick(&st, &runtime).await;
        assert_eq!(
            next.scheduled_reason.as_deref(),
            Some("定时自动同步 (每 1 分钟)")
        );
        assert_eq!(next.start, Some(SyncStartResult::Started));
        assert!(!runtime.cancelled.load(Ordering::SeqCst));
        let _ = wait_for_sync_settle(&runtime).await;
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn strm_scheduler_offline_poll_failure_is_reported_without_fake_completion() {
        let token = test_token();
        let (dir, store) = temp_store_with("sched-poll-fail", |cfg| {
            account_config(cfg, &token);
            cfg["strm_config"]["enabled"] = json!(true);
            cfg["strm_config"]["auto_sync_offline"] = json!(true);
            cfg["strm_config"]["schedule_interval_min"] = json!(0);
        });
        let st = state(store);
        let (cell, clock) = fake_clock(SCHED_BASE);
        let runtime = Arc::new(StrmRuntime::with_clock(LogStore::new(), clock));
        let failed = scheduler_tick(&st, &runtime).await;
        assert!(failed.polled);
        assert!(failed.poll_error.as_deref().is_some_and(|e| !e.is_empty()));
        assert_eq!(failed.start, None);
        assert_eq!(runtime.status.lock().unwrap()["status"], json!("idle"));
        {
            let scheduler = runtime.scheduler.lock().unwrap_or_else(|e| e.into_inner());
            assert!(scheduler.seen_completed_offline_ids.is_none());
            assert!(scheduler.last_offline_poll_error.is_some());
            assert_eq!(scheduler.last_offline_poll_at, SCHED_BASE);
        }
        set_clock(&cell, SCHED_BASE + 30.0);
        let skipped = scheduler_tick(&st, &runtime).await;
        assert!(!skipped.polled);
        assert_eq!(skipped.poll_error, None);
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn strm_scheduler_manual_cloud_tasks_hook_baselines_then_triggers_linkage() {
        let token = test_token();
        let (dir, store) = temp_store_with("sched-manual-hook", |cfg| {
            account_config(cfg, &token);
            cfg["strm_config"]["enabled"] = json!(true);
            cfg["strm_config"]["auto_sync_offline"] = json!(true);
            cfg["strm_config"]["schedule_interval_min"] = json!(0);
        });
        let st = state(store);
        let (cell, clock) = fake_clock(SCHED_BASE);
        let runtime = Arc::new(StrmRuntime::with_clock(LogStore::new(), clock));
        let done = json!({"taskId": "t1", "status": 2, "fileName": "Old.mkv"});
        on_manual_cloud_tasks(&st, &runtime, std::slice::from_ref(&done));
        {
            let scheduler = runtime.scheduler.lock().unwrap_or_else(|e| e.into_inner());
            assert_eq!(scheduler.last_offline_poll_at, SCHED_BASE);
        }
        assert_eq!(runtime.status.lock().unwrap()["status"], json!("idle"));
        set_clock(&cell, SCHED_BASE + 100.0);
        let newly = json!({"taskId": "t2", "status": 2, "fileName": "New.mkv"});
        on_manual_cloud_tasks(&st, &runtime, &[done.clone(), newly.clone()]);
        assert_eq!(runtime.status.lock().unwrap()["running"], json!(true));
        assert_eq!(
            runtime.status.lock().unwrap()["reason"],
            json!("离线下载完成联动 (New.mkv)")
        );
        let finished = wait_for_sync_settle(&runtime).await;
        assert_eq!(finished["status"], json!("failed"));
        let task_id = finished["taskId"].clone();
        on_manual_cloud_tasks(&st, &runtime, &[done, newly]);
        assert_eq!(runtime.status.lock().unwrap()["taskId"], task_id);
        assert_eq!(runtime.status.lock().unwrap()["status"], json!("failed"));
        let _ = fs::remove_dir_all(&dir);

        let token = test_token();
        let (dir, store) = temp_store_with("sched-manual-hook-off", |cfg| {
            account_config(cfg, &token);
            cfg["strm_config"]["enabled"] = json!(true);
            cfg["strm_config"]["auto_sync_offline"] = json!(false);
            cfg["strm_config"]["schedule_interval_min"] = json!(0);
        });
        let st = state(store);
        let (_cell, clock) = fake_clock(SCHED_BASE);
        let runtime = Arc::new(StrmRuntime::with_clock(LogStore::new(), clock));
        on_manual_cloud_tasks(
            &st,
            &runtime,
            &[json!({"taskId": "a", "status": 2, "fileName": "A.mkv"})],
        );
        on_manual_cloud_tasks(
            &st,
            &runtime,
            &[json!({"taskId": "b", "status": 2, "fileName": "B.mkv"})],
        );
        assert_eq!(runtime.status.lock().unwrap()["running"], json!(false));
        assert_eq!(runtime.status.lock().unwrap()["status"], json!("idle"));
        let _ = fs::remove_dir_all(&dir);
    }
    #[test]
    fn d46_status_uses_detected_ip_and_runtime_port_for_default_base_url() {
        let (dir, store) = temp_store("d46-ip");
        let st = state(store);
        let runtime =
            StrmRuntime::with_ip_probe(LogStore::new(), Arc::new(|| "192.168.31.88".to_string()));
        let payload = status_payload(&st, &runtime);
        assert_eq!(payload["detected_ip"], json!("192.168.31.88"));
        let base = payload["config"]["base_url"].as_str().unwrap();
        let expected = format!("http://192.168.31.88:{}", host_env::runtime_port());
        assert_eq!(base, expected);
        assert!(!base.contains("127.0.0.1"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn d46_sync_params_single_file_empty_object_and_base_url() {
        let (dir, store) = temp_store_with("d46-single", |cfg| {
            cfg["strm_config"]["base_url"] = json!("");
            cfg["strm_config"]["clean_orphans"] = json!(true);
        });
        let st = state(store);
        let mut cfg = resolved_config_with_ip(&st, "10.0.0.5");
        // Force the fallback path so the explicit detected IP + port are used.
        cfg.insert("base_url".into(), json!(""));
        let empty_obj = json!({"singleFile": {}});
        let params = sync_params_from(&cfg, empty_obj.as_object(), "t".into(), "10.0.0.5", 8999);
        assert!(
            params.single_file.is_none(),
            "{{}} is falsy in legacy, full scan"
        );
        assert!(
            !params.clean_orphans,
            "singleFile is not None so orphan cleanup disabled"
        );
        assert_eq!(params.base_url, "http://10.0.0.5:8999");
        let absent = json!({"reason":"manual"});
        let full = sync_params_from(&cfg, absent.as_object(), "t".into(), "10.0.0.5", 8999);
        assert!(full.single_file.is_none());
        assert!(full.clean_orphans);
        let single = json!({"singleFile":{"fileId":"f1","fileName":"Movie.mkv"}});
        let one = sync_params_from(&cfg, single.as_object(), "t".into(), "10.0.0.5", 8999);
        assert_eq!(
            one.single_file,
            Some(("f1".to_string(), "Movie.mkv".to_string()))
        );
        assert!(!one.clean_orphans);
        let url = strm::build_stream_url(&one.base_url, "f1", "Movie.mkv", false);
        assert_eq!(url, "http://10.0.0.5:8999/strm/f1/Movie.mkv");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn d46_configured_base_url_still_wins_over_detected_default() {
        let (dir, store) = temp_store_with("d46-base-saved", |cfg| {
            cfg["strm_config"]["base_url"] = json!("http://nas.test:8998/");
        });
        let st = state(store);
        let cfg = resolved_config_with_ip(&st, "10.0.0.5");
        assert_eq!(cfg["base_url"], json!("http://nas.test:8998"));
        let _ = fs::remove_dir_all(&dir);
    }
}
