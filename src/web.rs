use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::body::{Body, Bytes};
use axum::extract::{ConnectInfo, Query, Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{Map, Value, json};

use crate::auth;
use crate::config::ConfigStore;
use crate::integration::{AuthClient, JobStore, PairFailure, PairManager};
use crate::transfers::exec::Scheduler;
use guangyapan_hash::host_env;
use guangyapan_hash::local_admin;
use guangyapan_hash::local_admin::LogStore;
#[path = "cloud/auth_routes.rs"]
mod auth_routes;
#[path = "cloud/routes.rs"]
pub(crate) mod cloud_routes;
#[path = "strm_routes.rs"]
mod strm_routes;
#[path = "transfer_routes.rs"]
mod transfer_routes;
#[path = "update_routes.rs"]
mod update_routes;
#[path = "version_routes.rs"]
pub(crate) mod version_routes;

#[path = "integration_http.rs"]
mod integration_http;
use crate::crypto::{Sha256, hex_encode, random_bytes};
use crate::static_assets;

pub const APP_VERSION: &str = "1.2.19";
pub const GITHUB_REPO_URL: &str = "https://github.com/cruz0407/guangyapan-fnos";

/// D47: the Rust FPK package publishes the version in `packaging/rust/manifest`
/// (currently `1.3.2`) and packaging builds inject it through the
/// `GYP_RUNTIME_VERSION` compile-time environment variable. Build injection is
/// preferred; when absent, a runtime `GYP_RUNTIME_VERSION` value is read once
/// and cached. Without either injection the frozen legacy contract value
/// (`1.2.19`) remains the default.
const COMPILED_PROFILE_VERSION: Option<&str> = option_env!("GYP_RUNTIME_VERSION");

fn cleaned_version(value: &str) -> Option<&str> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

fn resolve_profile_version(compiled: Option<&str>, runtime: Option<&str>) -> String {
    if let Some(version) = compiled.and_then(cleaned_version) {
        return version.to_owned();
    }
    if let Some(version) = runtime.and_then(cleaned_version) {
        return version.to_owned();
    }
    APP_VERSION.to_owned()
}

pub fn runtime_profile_version() -> &'static str {
    static RESOLVED: OnceLock<String> = OnceLock::new();
    RESOLVED
        .get_or_init(|| {
            let runtime = std::env::var("GYP_RUNTIME_VERSION").ok();
            resolve_profile_version(COMPILED_PROFILE_VERSION, runtime.as_deref())
        })
        .as_str()
}

/// D66: expose the same semver/tuple comparison used by update checking to
/// the updater module (rejects downgrade / equal-version packages).
pub fn version_is_newer(candidate: &str, current: &str) -> bool {
    version_routes::is_newer(candidate, current)
}

fn init_log_message(profile_version: &str) -> String {
    format!("🚀 光鸭网盘客户端核心引擎初始化 (版本: {profile_version})")
}
const SESSION_COOKIE: &str = "gyp_web_session";

pub struct AuthRuntime {
    failures: HashMap<String, Vec<f64>>,
    /// D80 M1: nonce -> token expiry (Unix seconds). Persisted so logout
    /// survives restarts; expired entries are pruned, never bulk-cleared.
    revoked: HashMap<String, i64>,
    revocations_path: Option<PathBuf>,
}

impl AuthRuntime {
    pub fn new() -> Self {
        Self {
            failures: HashMap::new(),
            revoked: HashMap::new(),
            revocations_path: None,
        }
    }

    pub fn with_store(path: Option<PathBuf>) -> Self {
        let mut store = Self::new();
        store.revocations_path = path;
        if let Some(path) = &store.revocations_path
            && let Ok(bytes) = fs::read(path)
            && let Ok(Value::Object(map)) = serde_json::from_slice::<Value>(&bytes)
        {
            let now = auth::now_secs();
            for (nonce, exp) in map {
                if !nonce.is_empty()
                    && let Some(exp) = exp.as_i64()
                    && exp > now
                {
                    store.revoked.insert(nonce, exp);
                }
            }
        }
        store
    }

    fn persist_revocations(&self) {
        if let Some(path) = &self.revocations_path {
            let _ = crate::config::write_json_atomic(path, &json!(self.revoked));
        }
    }
}

fn prune_revoked(runtime: &mut AuthRuntime, now: i64) -> bool {
    let before = runtime.revoked.len();
    runtime.revoked.retain(|_, exp| *exp > now);
    runtime.revoked.len() != before
}

pub struct OpenedIntegration {
    pairing: Arc<PairManager>,
    store: JobStore,
}

pub struct IntegrationRuntime {
    store: Mutex<Option<JobStore>>,
    pairing: Mutex<Option<Arc<PairManager>>>,
    open_error: Mutex<Option<String>>,
    initialized: AtomicBool,
    timer_started: AtomicBool,
    interval_ms: AtomicU64,
    /// D74: serializes startup initialization and live enable/disable switches.
    switch_lock: tokio::sync::Mutex<()>,
}

impl IntegrationRuntime {
    pub fn new() -> Self {
        Self {
            store: Mutex::new(None),
            pairing: Mutex::new(None),
            open_error: Mutex::new(None),
            initialized: AtomicBool::new(false),
            timer_started: AtomicBool::new(false),
            interval_ms: AtomicU64::new(5_000),
            switch_lock: tokio::sync::Mutex::new(()),
        }
    }

    fn pairing(&self) -> Option<Arc<PairManager>> {
        self.pairing
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    fn has_store(&self) -> bool {
        self.store
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .is_some()
    }

    fn is_ready(&self) -> bool {
        self.pairing().is_some() && self.has_store()
    }

    fn update_interval(&self, integration: &Value) {
        let interval = reconcile_interval(integration);
        self.interval_ms
            .store((interval * 1000.0).round() as u64, Ordering::Relaxed);
    }

    fn reconcile_interval_duration(&self) -> Duration {
        Duration::from_millis(self.interval_ms.load(Ordering::Relaxed).max(1_000))
    }

    fn install_enabled(&self, opened: OpenedIntegration, integration: &Value) {
        self.update_interval(integration);
        {
            let mut pairing = self
                .pairing
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            *pairing = Some(opened.pairing);
        }
        {
            let mut store = self
                .store
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            *store = Some(opened.store);
        }
        let mut error = self
            .open_error
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *error = None;
    }

    fn install_disabled(&self, integration: &Value) {
        self.update_interval(integration);
        let previous = {
            let mut pairing = self
                .pairing
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            pairing.take()
        };
        if let Some(pairing) = previous {
            // Pending requests live only in memory; clear them before dropping
            // the manager. Persisted clients/jobs files stay on disk.
            pairing.clear_pending();
        }
        {
            let mut store = self
                .store
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            *store = None;
        }
        let mut error = self
            .open_error
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *error = None;
    }

    fn install_error(&self, integration: &Value, message: String) {
        self.install_disabled(integration);
        let mut error = self
            .open_error
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *error = Some(message);
    }

    fn refresh_roots(&self) {
        let dirs = self
            .pairing
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_ref()
            .map(|pairing| pairing.all_client_dirs())
            .unwrap_or_default();
        let mut store = self
            .store
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(store) = store.as_mut() {
            store.update_client_roots(&dirs);
        }
    }

    fn get_job(&self, id: &str, client_id: &str) -> io::Result<Option<Value>> {
        crate::integration::refresh_for_client(&self.store, id, client_id)?;
        let mut store = self
            .store
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(store) = store.as_mut() {
            return store.get_job_for_client(id, client_id);
        }
        let error = self
            .open_error
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if error.is_some() {
            return Err(io::Error::other("jobs store unavailable"));
        }
        Ok(None)
    }

    fn reconcile_once(&self) {
        crate::integration::refresh_live(&self.store);
        let mut store = self
            .store
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(store) = store.as_mut() {
            let _ = store.reconcile_all();
        }
    }
}

fn sanitize_store_error(_err: &io::Error) -> String {
    "联动作业存储不可用".to_string()
}

fn reconcile_interval(integration: &Value) -> f64 {
    let value = match integration.get("reconcile_interval_seconds") {
        Some(Value::Number(number)) => number.as_f64(),
        Some(Value::String(text)) => text.trim().parse::<f64>().ok(),
        _ => None,
    }
    .filter(|value| value.is_finite())
    .unwrap_or(5.0);
    value.max(1.0)
}

async fn open_integration_resources(
    state: &Arc<AppState>,
    config_path: &std::path::Path,
    integration: &Value,
) -> io::Result<OpenedIntegration> {
    let pair_config_path = config_path.to_path_buf();
    let pair_integration = integration.clone();
    let pairing = match tokio::task::spawn_blocking(move || {
        PairManager::open(&pair_config_path, &pair_integration)
    })
    .await
    {
        Ok(Ok(pairing)) => Arc::new(pairing),
        Ok(Err(err)) => return Err(err),
        Err(err) => return Err(io::Error::other(err.to_string())),
    };
    let approved_roots = pairing.all_client_dirs();
    let revoked_clients = pairing.revoked_client_ids();
    let job_config_path = config_path.to_path_buf();
    let job_integration = integration.clone();
    let transfers = state.transfers.clone();
    let mut store = match tokio::task::spawn_blocking(move || {
        JobStore::open_with_queue(
            &job_config_path,
            &job_integration,
            &approved_roots,
            &revoked_clients,
            Some(transfers),
        )
    })
    .await
    {
        Ok(Ok(Some(store))) => store,
        Ok(Ok(None)) => return Err(io::Error::other("jobs store disabled")),
        Ok(Err(err)) => return Err(err),
        Err(err) => return Err(io::Error::other(err.to_string())),
    };
    store.enforce_revoked_clients()?;
    Ok(OpenedIntegration { pairing, store })
}

fn ensure_reconcile_timer(state: &Arc<AppState>) {
    if state.integration.timer_started.swap(true, Ordering::SeqCst) {
        return;
    }
    let weak = Arc::downgrade(state);
    tokio::spawn(async move {
        loop {
            let Some(current) = weak.upgrade() else {
                break;
            };
            let interval = current.integration.reconcile_interval_duration();
            drop(current);
            tokio::time::sleep(interval).await;
            let Some(current) = weak.upgrade() else {
                break;
            };
            if !current.integration.has_store() {
                continue;
            }
            let _ = tokio::task::spawn_blocking(move || current.integration.reconcile_once()).await;
        }
    });
}

pub async fn initialize_integration(state: Arc<AppState>) {
    if state.integration.initialized.swap(true, Ordering::SeqCst) {
        return;
    }
    let (config_path, integration) = {
        let store = lock_config(&state);
        (
            store.path().to_path_buf(),
            store
                .data()
                .get("integration")
                .cloned()
                .unwrap_or(Value::Null),
        )
    };
    let _guard = state.integration.switch_lock.lock().await;
    if integration.get("enabled") != Some(&Value::Bool(true)) {
        // Disabled integration has neither a paired client store nor jobs.
        state.integration.install_disabled(&integration);
        return;
    }
    match open_integration_resources(&state, &config_path, &integration).await {
        Ok(opened) => {
            state.integration.install_enabled(opened, &integration);
            ensure_reconcile_timer(&state);
        }
        Err(err) => {
            state
                .integration
                .install_error(&integration, sanitize_store_error(&err));
        }
    }
}

pub struct AppState {
    pub config: Arc<Mutex<ConfigStore>>,
    pub auth: Mutex<AuthRuntime>,
    pub integration: IntegrationRuntime,
    pub transfers: Scheduler,
    /// D80 H1: one process-wide cloud client/session shared by Web auth,
    /// cloud routes, STRM, uploads, downloads and paired integration. Login,
    /// logout and token rotation update this shared session in place.
    pub cloud: Option<guangyapan_hash::cloud::CloudClient>,
    /// D80 L-2: serializes update start/confirm check-then-spawn so concurrent
    /// HTTP requests cannot overwrite state or mark an active worker failed.
    pub update_gate: tokio::sync::Mutex<()>,
    /// D44 P2 / D45: one `LogStore` shared by every subsystem so `/api/logs`
    /// and `/api/logs/export` cover download/transfer/STRM/settings/web-auth
    /// and cloud events. Never records credentials or tokens.
    pub logs: LogStore,
}

pub fn routes(state: Arc<AppState>) -> Router {
    let admin = local_admin_state(&state);
    let strm_runtime = Arc::new(strm_routes::StrmRuntime::new(admin.logs.clone()));
    strm_routes::spawn_scheduler(&state, &strm_runtime);
    let shared_logs = admin.logs.clone();
    let uploads = Arc::new(cloud_routes::UploadRuntime::with_config(
        state.config.clone(),
    ));
    let mut assets = Router::<Arc<AppState>>::new();
    for &(path, mime, bytes) in crate::static_assets_next::ASSETS {
        assets = assets.route(
            path,
            get(move || async move {
                let mut response =
                    static_response(bytes, mime, "public, max-age=31536000, immutable");
                response.headers_mut().insert(
                    header::X_CONTENT_TYPE_OPTIONS,
                    HeaderValue::from_static("nosniff"),
                );
                response
            }),
        );
    }
    let router = assets
        .route("/next/", get(next_index))
        .route("/next/index.html", get(next_index))
        .route("/", get(next_index).head(next_index_head))
        .route("/index.html", get(next_index).head(next_index_head))
        .route("/legacy/", get(legacy_index).head(legacy_index_head))
        .route(
            "/legacy/index.html",
            get(legacy_index).head(legacy_index_head),
        )
        .route("/qrcode.min.js", get(qrcode_js))
        .route("/empty.png", get(empty_png))
        .route("/brand_guangya_txt.svg", get(brand_svg))
        .route("/brand_logo_text.png", get(brand_png))
        .route("/icon.png", get(icon_png))
        .route("/icon-256.png", get(icon_png))
        .route("/favicon.ico", get(favicon_ico))
        .route(
            "/api/integration/{*rest}",
            get(integration_get)
                .post(integration_post)
                .delete(integration_delete),
        )
        .route(
            "/api/integration-config",
            get(get_integration_config).post(post_integration_config),
        )
        .route("/api/account/identity-generation", get(identity_generation))
        .route("/api/web-auth/status", get(web_auth_status))
        .route("/api/web-auth/login", post(web_auth_login))
        .route("/api/web-auth/logout", post(web_auth_logout))
        .route("/api/web-auth/password", post(web_auth_password))
        .route(
            "/api/settings",
            get(get_settings)
                .post(post_settings)
                .layer(axum::Extension(uploads.clone())),
        )
        .merge(transfer_routes::routes())
        .merge(strm_routes::routes(strm_runtime.clone()))
        .merge(version_routes::routes())
        .merge(update_routes::routes())
        .merge(cloud_routes::routes(strm_runtime, uploads))
        .merge(auth_routes::routes())
        .route("/api/transfers", get(get_transfers))
        .route("/api/download-task", post(post_download_task))
        .fallback(not_found)
        .with_state(state)
        .merge(local_admin::routes(admin))
        // D45: shared LogStore for cloud-side routes (Extension<LogStore>).
        .layer(axum::Extension(shared_logs));
    // Mount the router as a fallback service so the protocol middleware runs
    // outside axum's MethodRouter (which would otherwise append an `Allow`
    // header to the intercepted OPTIONS response).
    Router::new()
        .fallback_service(router)
        .layer(middleware::from_fn(protocol_compat))
}

/// Legacy protocol-level HEAD/OPTIONS behaviour (a422a06 do_HEAD/do_OPTIONS).
///
/// - OPTIONS answers 200 with an empty body and the legacy Allow-Methods/Headers
///   lists; only STRM paths advertise `Access-Control-Allow-Origin: *`.
/// - HEAD keeps the real Content-Length for `/`, `/index.html` and the fixed
///   `/legacy/` fallback (both HTML entries serve their own real length), delegates
///   STRM paths to the gateway, and returns an empty 200 with `Content-Length: 0`
///   for every other path (including `/next/` aliases).
async fn protocol_compat(request: Request, next: Next) -> Response {
    let method = request.method().clone();
    let path = request.uri().path().to_string();
    if method == Method::OPTIONS {
        let mut builder = Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_LENGTH, "0")
            .header("Access-Control-Allow-Methods", "GET, POST, HEAD, OPTIONS")
            .header(
                "Access-Control-Allow-Headers",
                "Content-Type, Range, X-Web-Session",
            );
        if path.starts_with("/strm/") || path == "/api/strm/stream" {
            builder = builder.header("Access-Control-Allow-Origin", "*");
        }
        return builder
            .body(Body::empty())
            .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
    }
    if method == Method::HEAD
        && path != "/"
        && path != "/index.html"
        && path != "/legacy/"
        && path != "/legacy/index.html"
        && !path.starts_with("/strm/")
        && path != "/api/strm/stream"
    {
        return Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_LENGTH, "0")
            .body(Body::empty())
            .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
    }
    next.run(request).await
}

fn local_admin_state(state: &Arc<AppState>) -> Arc<local_admin::LocalAdmin> {
    let (download_dir, config_path) = {
        let store = lock_config(state);
        let download_dir = effective_download_dir(store.data());
        (download_dir, store.path().display().to_string())
    };
    let logs = state.logs.clone();
    // Host startup lines mirror the legacy AppLogger initialization. D47:
    // the Rust package reports its manifest/build-injected profile version as
    // the single visible runtime version (no legacy 1.2.19 alongside it).
    let init_message = init_log_message(runtime_profile_version());
    logs.log("INFO", "system", &init_message, "");
    logs.log(
        "INFO",
        "system",
        &format!("⚙️ 配置文件持久化保护生效: {config_path}"),
        "",
    );
    let fs = local_admin::FsState::new(local_admin::FsRoots::discover(), &download_dir);
    let auth_state = state.clone();
    let admin_auth = local_admin::AdminAuth::new(move |headers, query| {
        is_authenticated(&auth_state, headers, query)
    });
    Arc::new(local_admin::LocalAdmin::new(admin_auth, logs, fs))
}

fn lock_config(state: &AppState) -> MutexGuard<'_, ConfigStore> {
    state
        .config
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn lock_auth(state: &AppState) -> MutexGuard<'_, AuthRuntime> {
    state
        .auth
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn json_response(status: StatusCode, body: Value, set_cookie: Option<&str>) -> Response {
    let mut response = Json(body).into_response();
    *response.status_mut() = status;
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json; charset=utf-8"),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    if let Some(cookie) = set_cookie
        && let Ok(value) = HeaderValue::from_str(cookie)
    {
        headers.insert(header::SET_COOKIE, value);
    }
    response
}

fn error_json(status: StatusCode, message: &str) -> Response {
    json_response(status, json!({"error": message}), None)
}

fn unauthorized_response() -> Response {
    json_response(
        StatusCode::UNAUTHORIZED,
        json!({"error": "需要验证 Web 访问密码", "web_auth_required": true}),
        None,
    )
}

fn cookie_header(token: &str, max_age: i64) -> String {
    format!("{SESSION_COOKIE}={token}; Path=/; Max-Age={max_age}; HttpOnly; SameSite=Lax")
}

fn parse_body(bytes: &Bytes) -> Option<Map<String, Value>> {
    if bytes.is_empty() {
        return Some(Map::new());
    }
    let value: Value = serde_json::from_slice(bytes).ok()?;
    value.as_object().cloned()
}

fn config_string(data: &Map<String, Value>, key: &str) -> String {
    data.get(key)
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string()
}

fn auth_snapshot(state: &AppState) -> (bool, String, String) {
    let store = lock_config(state);
    let hash = config_string(store.data(), "web_password_hash");
    let secret = config_string(store.data(), "web_session_secret");
    let enabled = !hash.is_empty();
    (enabled, hash, secret)
}

fn extract_token(headers: &HeaderMap, query: Option<&HashMap<String, String>>) -> String {
    if let Some(value) = headers.get("x-web-session")
        && let Ok(text) = value.to_str()
    {
        let token = text.trim();
        if !token.is_empty() {
            return token.to_string();
        }
    }
    if let Some(cookies) = headers.get(header::COOKIE)
        && let Ok(text) = cookies.to_str()
    {
        for part in text.split(';') {
            let part = part.trim();
            if let Some((name, value)) = part.split_once('=')
                && name.trim() == SESSION_COOKIE
            {
                let token = value.trim().trim_matches('"').trim();
                if !token.is_empty() {
                    return token.to_string();
                }
            }
        }
    }
    if let Some(query) = query
        && let Some(token) = query.get("web_session")
    {
        let token = token.trim();
        if !token.is_empty() {
            return token.to_string();
        }
    }
    String::new()
}

fn verify_web_token(state: &AppState, token: &str) -> bool {
    let (enabled, hash, secret) = auth_snapshot(state);
    if !enabled {
        return true;
    }
    if token.trim().is_empty() {
        return false;
    }
    let now = auth::now_secs();
    let mut runtime = lock_auth(state);
    let pruned = prune_revoked(&mut runtime, now);
    let ok = auth::verify_session_token(token, &secret, &hash, &runtime.revoked, now);
    if pruned {
        runtime.persist_revocations();
    }
    ok
}

pub(crate) fn is_authenticated(
    state: &AppState,
    headers: &HeaderMap,
    query: Option<&HashMap<String, String>>,
) -> bool {
    let (enabled, _, _) = auth_snapshot(state);
    if !enabled {
        return true;
    }
    let token = extract_token(headers, query);
    if token.is_empty() {
        return false;
    }
    verify_web_token(state, &token)
}

/// D80 M1: only signature-verified, unexpired tokens enter the persistent
/// revocation map; forged logout requests cannot grow or clear it.
fn revoke_token(state: &AppState, token: &str) {
    let (enabled, hash, secret) = auth_snapshot(state);
    if !enabled {
        return;
    }
    let now = auth::now_secs();
    let Some((nonce, exp)) = auth::verify_token_for_revocation(token, &secret, &hash, now) else {
        return;
    };
    let mut runtime = lock_auth(state);
    prune_revoked(&mut runtime, now);
    runtime.revoked.insert(nonce, exp);
    runtime.persist_revocations();
}

fn clear_revocations(state: &AppState) {
    let mut runtime = lock_auth(state);
    runtime.revoked.clear();
    runtime.persist_revocations();
}

const INTEGRATION_BODY_LIMIT: usize = 10 * 1024 * 1024;

fn integration_enabled(state: &AppState) -> bool {
    let store = lock_config(state);
    store.integration_enabled()
}

fn integration_disabled_response() -> Response {
    json_response(
        StatusCode::NOT_FOUND,
        json!({"error": "联动接口未启用", "code": "disabled"}),
        None,
    )
}

fn integration_not_found_response() -> Response {
    json_response(
        StatusCode::NOT_FOUND,
        json!({"error": "接口不存在", "code": "not_found"}),
        None,
    )
}

fn integration_unauthorized_response() -> Response {
    json_response(
        StatusCode::UNAUTHORIZED,
        json!({"error": "未授权", "code": "unauthorized"}),
        None,
    )
}

fn pair_failure_response(failure: PairFailure) -> Response {
    json_response(
        StatusCode::from_u16(failure.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
        failure.body(),
        None,
    )
}

fn integration_storage_error() -> Response {
    json_response(
        StatusCode::INTERNAL_SERVER_ERROR,
        json!({"error": "联动授权存储不可用", "code": "internal"}),
        None,
    )
}

fn parse_integration_json(body: &Bytes) -> Result<Value, Response> {
    if body.is_empty() {
        return Ok(json!({}));
    }
    match serde_json::from_slice::<Value>(body) {
        Ok(Value::Object(map)) => Ok(Value::Object(map)),
        Ok(_) => Ok(json!({})),
        Err(err) => Err(json_response(
            StatusCode::BAD_REQUEST,
            json!({"error": format!("请求格式无效: {err}"), "code": "bad_request"}),
            None,
        )),
    }
}

fn integration_allowed_roots(state: &AppState) -> Vec<std::path::PathBuf> {
    let mut roots: Vec<std::path::PathBuf> = Vec::new();
    {
        let store = lock_config(state);
        let data = store.data();
        if let Some(dir) = data
            .get("download_dir")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            roots.push(std::path::PathBuf::from(dir));
        }
        let effective = effective_download_dir(data);
        if !effective.trim().is_empty() {
            roots.push(std::path::PathBuf::from(effective));
        }
        if let Some(dir) = data
            .get("strm_config")
            .and_then(|value| value.get("output_dir"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            roots.push(std::path::PathBuf::from(dir));
        }
    }
    let discovered = local_admin::FsRoots::discover();
    for item in discovered.volumes.iter().chain(discovered.shares.iter()) {
        if let Some(path) = item.get("path").and_then(Value::as_str) {
            let path = path.trim();
            if !path.is_empty() {
                roots.push(std::path::PathBuf::from(path));
            }
        }
    }
    roots
}

async fn run_pairing<T, F>(f: F) -> Result<T, Response>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, PairFailure> + Send + 'static,
{
    match tokio::task::spawn_blocking(f).await {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(failure)) => Err(pair_failure_response(failure)),
        Err(_) => Err(StatusCode::INTERNAL_SERVER_ERROR.into_response()),
    }
}

async fn integration_dispatch(
    state: Arc<AppState>,
    method: &'static str,
    request: Request,
) -> Response {
    let (parts, body_stream) = request.into_parts();
    let headers = parts.headers;
    let uri = parts.uri;
    let peer = parts
        .extensions
        .get::<ConnectInfo<std::net::SocketAddr>>()
        .map(|info| info.0.ip());
    let client_ip = resolve_client_ip(peer, &headers);
    let query = Query::<HashMap<String, String>>::try_from_uri(&uri)
        .map(|Query(query)| query)
        .unwrap_or_default();
    let body = match axum::body::to_bytes(body_stream, INTEGRATION_BODY_LIMIT).await {
        Ok(bytes) => bytes,
        Err(_) => {
            return json_response(
                StatusCode::BAD_REQUEST,
                json!({"error": "请求格式无效", "code": "bad_request"}),
                None,
            );
        }
    };
    if !integration_enabled(&state) {
        return integration_disabled_response();
    }
    let endpoint = integration_http::classify(method, uri.path());
    if endpoint == integration_http::Endpoint::NotFound {
        return integration_not_found_response();
    }
    if endpoint.requires_admin() {
        if !is_authenticated(&state, &headers, Some(&query)) {
            return unauthorized_response();
        }
        return integration_admin(state, endpoint, body).await;
    }
    if endpoint.requires_credential() {
        let token = headers
            .get("x-integration-token")
            .and_then(|value| value.to_str().ok())
            .unwrap_or("")
            .to_string();
        let Some(pairing) = state.integration.pairing() else {
            return integration_unauthorized_response();
        };
        let auth_result = tokio::task::spawn_blocking(move || pairing.authenticate(&token)).await;
        let client = match auth_result {
            Ok(Ok(Some(client))) => client,
            Ok(Ok(None)) => return integration_unauthorized_response(),
            Ok(Err(failure)) => return pair_failure_response(failure),
            Err(_) => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
        };
        return integration_client_api(state, endpoint, body, query, client).await;
    }
    match endpoint {
        integration_http::Endpoint::PairCreate => {
            integration_pair_create(state, body, client_ip).await
        }
        integration_http::Endpoint::PairPoll(request_id) => {
            let pair_token = headers
                .get("x-pair-token")
                .and_then(|value| value.to_str().ok())
                .unwrap_or("")
                .to_string();
            integration_pair_poll(state, request_id, pair_token).await
        }
        _ => integration_not_found_response(),
    }
}

async fn integration_pair_create(state: Arc<AppState>, body: Bytes, client_ip: String) -> Response {
    let parsed = match parse_integration_json(&body) {
        Ok(value) => value,
        Err(response) => return response,
    };
    let client_name = parsed
        .get("client_name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let client_version = parsed
        .get("client_version")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let proposed_dir = parsed
        .get("proposed_dir")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let Some(pairing) = state.integration.pairing() else {
        return integration_storage_error();
    };
    match run_pairing(move || {
        pairing.create_request(&client_name, &client_version, &proposed_dir, &client_ip)
    })
    .await
    {
        Ok(payload) => json_response(StatusCode::OK, payload, None),
        Err(response) => response,
    }
}

async fn integration_pair_poll(
    state: Arc<AppState>,
    request_id: String,
    pair_token: String,
) -> Response {
    let Some(pairing) = state.integration.pairing() else {
        return integration_storage_error();
    };
    match run_pairing(move || pairing.poll(&request_id, &pair_token)).await {
        Ok(payload) => {
            if payload.get("status").and_then(Value::as_str) == Some("approved") {
                state.integration.refresh_roots();
            }
            json_response(StatusCode::OK, payload, None)
        }
        Err(response) => response,
    }
}

async fn integration_admin(
    state: Arc<AppState>,
    endpoint: integration_http::Endpoint,
    body: Bytes,
) -> Response {
    let Some(pairing) = state.integration.pairing() else {
        return integration_storage_error();
    };
    match endpoint {
        integration_http::Endpoint::AdminPairList => {
            match run_pairing(move || pairing.list_pending()).await {
                Ok(payload) => json_response(StatusCode::OK, payload, None),
                Err(response) => response,
            }
        }
        integration_http::Endpoint::AdminClientsList => {
            match run_pairing(move || pairing.list_clients()).await {
                Ok(payload) => json_response(StatusCode::OK, payload, None),
                Err(response) => response,
            }
        }
        integration_http::Endpoint::AdminApprove(request_id) => {
            let parsed = match parse_integration_json(&body) {
                Ok(value) => value,
                Err(response) => return response,
            };
            let requested_dir = parsed
                .get("approved_dir")
                .or_else(|| parsed.get("target_dir"))
                .and_then(Value::as_str)
                .map(str::to_string);
            let allowed_roots = integration_allowed_roots(&state);
            match run_pairing(move || {
                pairing.approve(&request_id, requested_dir.as_deref(), &allowed_roots)
            })
            .await
            {
                Ok(payload) => {
                    state.integration.refresh_roots();
                    json_response(StatusCode::OK, payload, None)
                }
                Err(response) => response,
            }
        }
        integration_http::Endpoint::AdminReject(request_id) => {
            match run_pairing(move || pairing.reject(&request_id)).await {
                Ok(payload) => json_response(StatusCode::OK, payload, None),
                Err(response) => response,
            }
        }
        integration_http::Endpoint::AdminClientRevoke(client_id) => {
            let revoked_id = client_id.clone();
            match run_pairing(move || pairing.revoke(&client_id)).await {
                Ok(payload) => {
                    if let Err(err) = crate::integration::revoke_client_jobs(
                        &state.integration.store,
                        &revoked_id,
                    ) {
                        state.logs.log(
                            "ERROR",
                            "system",
                            &format!("❌ 停止已吊销客户端联动作业失败: {revoked_id}"),
                            &err.to_string(),
                        );
                    }
                    state.integration.refresh_roots();
                    json_response(StatusCode::OK, payload, None)
                }
                Err(response) => response,
            }
        }
        _ => integration_not_found_response(),
    }
}

async fn integration_client_api(
    state: Arc<AppState>,
    endpoint: integration_http::Endpoint,
    body: Bytes,
    query: HashMap<String, String>,
    client: AuthClient,
) -> Response {
    match endpoint {
        integration_http::Endpoint::Health => {
            let count = state
                .integration
                .pairing()
                .map(|pairing| pairing.active_client_count())
                .unwrap_or(0);
            json_response(
                StatusCode::OK,
                integration_http::health_payload(runtime_profile_version(), count),
                None,
            )
        }
        integration_http::Endpoint::Resolve => {
            let parsed = match parse_integration_json(&body) {
                Ok(value) => value,
                Err(response) => return response,
            };
            run_job_action(
                state,
                crate::integration::Action::Resolve,
                parsed,
                query,
                client,
            )
            .await
        }
        integration_http::Endpoint::JobsList => {
            run_job_action(
                state,
                crate::integration::Action::List,
                json!({}),
                query,
                client,
            )
            .await
        }
        integration_http::Endpoint::JobsCreate => {
            let parsed = match parse_integration_json(&body) {
                Ok(value) => value,
                Err(response) => return response,
            };
            run_job_action(
                state,
                crate::integration::Action::Create,
                parsed,
                query,
                client,
            )
            .await
        }
        integration_http::Endpoint::JobRetry(job_id) => {
            let parsed = match parse_integration_json(&body) {
                Ok(value) => value,
                Err(response) => return response,
            };
            run_job_action(
                state,
                crate::integration::Action::Retry(job_id),
                parsed,
                query,
                client,
            )
            .await
        }
        integration_http::Endpoint::JobCancel(job_id) => {
            let parsed = match parse_integration_json(&body) {
                Ok(value) => value,
                Err(response) => return response,
            };
            run_job_action(
                state,
                crate::integration::Action::Cancel(job_id),
                parsed,
                query,
                client,
            )
            .await
        }
        integration_http::Endpoint::ClientSelfRevoke => {
            let Some(pairing) = state.integration.pairing() else {
                return integration_storage_error();
            };
            let client_id = client.client_id;
            let revoke_id = client_id.clone();
            match run_pairing(move || pairing.revoke(&client_id)).await {
                Ok(payload) => {
                    if let Err(err) =
                        crate::integration::revoke_client_jobs(&state.integration.store, &revoke_id)
                    {
                        state.logs.log(
                            "ERROR",
                            "system",
                            &format!("❌ 停止已吊销客户端联动作业失败: {revoke_id}"),
                            &err.to_string(),
                        );
                    }
                    state.integration.refresh_roots();
                    json_response(StatusCode::OK, payload, None)
                }
                Err(response) => response,
            }
        }
        integration_http::Endpoint::JobGet(job_id) => {
            let task_state = state.clone();
            let client_id = client.client_id;
            let result = tokio::task::spawn_blocking(move || {
                task_state.integration.get_job(&job_id, &client_id)
            })
            .await;
            match result {
                Ok(Ok(Some(job))) => json_response(StatusCode::OK, json!({"job": job}), None),
                Ok(Ok(None)) => json_response(
                    StatusCode::NOT_FOUND,
                    json!({"error": "作业不存在", "code": "not_found"}),
                    None,
                ),
                Ok(Err(_)) | Err(_) => json_response(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    json!({"error": "联动作业存储不可用", "code": "internal"}),
                    None,
                ),
            }
        }
        _ => integration_not_found_response(),
    }
}

async fn run_job_action(
    state: Arc<AppState>,
    action: crate::integration::Action,
    body: Value,
    query: HashMap<String, String>,
    client: AuthClient,
) -> Response {
    let result = tokio::task::spawn_blocking(move || {
        crate::integration::execute(&state.integration.store, action, body, query, &client)
    })
    .await;
    match result {
        Ok((code, payload)) => json_response(
            StatusCode::from_u16(code).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
            payload,
            None,
        ),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

async fn integration_get(State(state): State<Arc<AppState>>, request: Request) -> Response {
    integration_dispatch(state, "GET", request).await
}

async fn integration_post(State(state): State<Arc<AppState>>, request: Request) -> Response {
    integration_dispatch(state, "POST", request).await
}

async fn integration_delete(State(state): State<Arc<AppState>>, request: Request) -> Response {
    integration_dispatch(state, "DELETE", request).await
}

fn integration_config_error(status: StatusCode, message: &str, code: &str) -> Response {
    json_response(status, json!({"error": message, "code": code}), None)
}

async fn get_integration_config(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if !is_authenticated(&state, &headers, Some(&query)) {
        return unauthorized_response();
    }
    let enabled = integration_enabled(&state);
    json_response(StatusCode::OK, json!({"enabled": enabled}), None)
}

/// D74: live enable/disable switch for the paired integration API. Lives on a
/// regular Web route (not gated by `integration.enabled`) so a closed switch
/// can always be turned back on. Strictly validates `{"enabled": bool}`.
async fn post_integration_config(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body: Bytes,
) -> Response {
    if !is_authenticated(&state, &headers, Some(&query)) {
        return unauthorized_response();
    }
    let parsed: Value = match serde_json::from_slice(&body) {
        Ok(value @ Value::Object(_)) => value,
        _ => {
            return integration_config_error(
                StatusCode::BAD_REQUEST,
                "请求格式无效：需要 JSON 对象",
                "bad_request",
            );
        }
    };
    let Some(enabled) = parsed.get("enabled").and_then(Value::as_bool) else {
        return integration_config_error(
            StatusCode::BAD_REQUEST,
            "enabled 必须为布尔值 true 或 false",
            "bad_request",
        );
    };
    let _guard = state.integration.switch_lock.lock().await;
    let (config_path, candidate, current_enabled, writable) = {
        let store = lock_config(&state);
        (
            store.path().to_path_buf(),
            store.integration_with_enabled(enabled),
            store.integration_enabled(),
            store.writable(),
        )
    };
    if !writable {
        return integration_config_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "配置文件只读，无法保存联动开关",
            "config_read_only",
        );
    }
    let reuse_existing = enabled && current_enabled && state.integration.is_ready();
    let opened = if enabled && !reuse_existing {
        match open_integration_resources(&state, &config_path, &candidate).await {
            Ok(opened) => Some(opened),
            Err(_) => {
                // Opening failed: keep the persisted switch and live runtime
                // unchanged (no half-enabled state).
                return integration_config_error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "启用联动接口失败：联动授权或作业存储不可用",
                    "integration_open_failed",
                );
            }
        }
    } else {
        None
    };
    {
        let mut store = lock_config(&state);
        if store.set_integration_enabled(enabled).is_err() {
            return integration_config_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "保存联动开关配置失败",
                "config_save_failed",
            );
        }
    }
    if enabled {
        if let Some(opened) = opened {
            state.integration.install_enabled(opened, &candidate);
        } else {
            state.integration.update_interval(&candidate);
        }
        ensure_reconcile_timer(&state);
    } else {
        state.integration.install_disabled(&candidate);
    }
    json_response(
        StatusCode::OK,
        json!({"success": true, "enabled": enabled}),
        None,
    )
}

const NEXT_INDEX_CSP: &str = "default-src 'self'; script-src 'self'; style-src 'self'; connect-src 'self'; img-src 'self' data: blob:; object-src 'none'; base-uri 'none'; form-action 'self'";

/// Single source for `/`, `/index.html`, `/next/` and `/next/index.html` (GET
/// and matching root/index HEAD). Byte length, cache, CSP and referrer headers
/// are identical across every alias.
fn next_index_response(include_body: bool) -> Response {
    let body = if include_body {
        Body::from(crate::static_assets_next::INDEX)
    } else {
        Body::empty()
    };
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/html; charset=utf-8")
        .header(
            header::CONTENT_LENGTH,
            crate::static_assets_next::INDEX.len().to_string(),
        )
        .header(header::CACHE_CONTROL, "no-cache, no-store, must-revalidate")
        .header(header::PRAGMA, "no-cache")
        .header(header::EXPIRES, "0")
        .header(header::REFERRER_POLICY, "no-referrer")
        .header(header::CONTENT_SECURITY_POLICY, NEXT_INDEX_CSP)
        .body(body)
        .expect("valid next index response")
}

async fn next_index() -> Response {
    next_index_response(true)
}

async fn next_index_head() -> Response {
    next_index_response(false)
}

/// Reversible legacy entry at a fixed `/legacy/` path. Serves the exact
/// legacy HTML bytes with the legacy inline-script-compatible headers (no CSP,
/// no-store) so both the current root and this fixed fallback remain usable
/// until the coordinator flips the root switch.
async fn legacy_index() -> Response {
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/html; charset=utf-8")
        .header(
            header::CONTENT_LENGTH,
            static_assets::INDEX_HTML.len().to_string(),
        )
        .header(header::CACHE_CONTROL, "no-cache, no-store, must-revalidate")
        .header(header::PRAGMA, "no-cache")
        .header(header::EXPIRES, "0")
        .body(Body::from(static_assets::INDEX_HTML))
        .expect("valid legacy index response")
}

async fn legacy_index_head() -> Response {
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/html; charset=utf-8")
        .header(
            header::CONTENT_LENGTH,
            static_assets::INDEX_HTML.len().to_string(),
        )
        .body(Body::empty())
        .expect("valid legacy index HEAD response")
}

fn static_response(
    body: &'static [u8],
    content_type: &'static str,
    cache_control: &'static str,
) -> Response {
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, content_type)
        .header(header::CONTENT_LENGTH, body.len().to_string())
        .header(header::CACHE_CONTROL, cache_control)
        .body(Body::from(body))
        .expect("valid static asset response")
}

async fn qrcode_js() -> Response {
    static_response(
        static_assets::QRCODE_JS,
        "application/javascript; charset=utf-8",
        "public, max-age=86400",
    )
}

async fn empty_png() -> Response {
    static_response(
        static_assets::EMPTY_PNG,
        "image/png",
        "public, max-age=86400",
    )
}

async fn brand_svg() -> Response {
    static_response(
        static_assets::BRAND_SVG,
        "image/svg+xml",
        "public, max-age=86400",
    )
}

async fn brand_png() -> Response {
    static_response(
        static_assets::BRAND_PNG,
        "image/png",
        "public, max-age=86400",
    )
}

async fn icon_png() -> Response {
    // D28: the installed legacy FPK serves guangyapan/icon.png's official
    // 256x256 bytes (sha256 e22af...) for both /icon.png and /icon-256.png.
    // Keep the same bytes instead of the source-tree icon-256.png encoding.
    static_response(
        static_assets::ICON_256_PNG,
        "image/png",
        "no-cache, no-store, must-revalidate",
    )
}

async fn favicon_ico() -> Response {
    static_response(
        static_assets::FAVICON_ICO,
        "image/x-icon",
        "no-cache, no-store, must-revalidate",
    )
}

fn identity_generation_salt() -> &'static [u8; 32] {
    static SALT: OnceLock<[u8; 32]> = OnceLock::new();
    SALT.get_or_init(random_bytes::<32>)
}

/// Opaque one-way identity generation derived from the local cloud session
/// epoch, login presence and the private profile `sub`, keyed with a
/// process-local random salt. It never returns or embeds raw `sub`, names,
/// e-mails, tokens or credentials, and performs no cloud upstream request.
fn opaque_identity_generation(epoch: u64, logged_in: bool, sub: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"guangya-identity-generation-v1\0");
    hasher.update(identity_generation_salt());
    hasher.update(&[0]);
    hasher.update(if logged_in { b"1" } else { b"0" });
    hasher.update(&epoch.to_be_bytes());
    hasher.update(&[0]);
    hasher.update(sub.as_bytes());
    hex_encode(&hasher.finalize())
}

/// Read-only local identity generation check for the new Web shell (never
/// contacts the cloud upstream). Web access-password protection uses the same
/// `is_authenticated` gate as every other management API.
async fn identity_generation(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if !is_authenticated(&state, &headers, Some(&query)) {
        return unauthorized_response();
    }
    let shared_epoch = match &state.cloud {
        Some(client) => Some(client.identity_epoch().await),
        None => None,
    };
    let (config_logged_in, sub) = {
        let store = lock_config(&state);
        let data = store.data();
        let logged_in = ["access_token", "refresh_token"].iter().any(|&key| {
            data.get(key)
                .and_then(Value::as_str)
                .map(str::trim)
                .is_some_and(|value| !value.is_empty())
        });
        (logged_in, config_string(data, "sub"))
    };
    let logged_in = match &state.cloud {
        Some(client) => client.has_credentials() || config_logged_in,
        None => config_logged_in,
    };
    let generation = opaque_identity_generation(shared_epoch.unwrap_or_default(), logged_in, &sub);
    json_response(StatusCode::OK, json!({"generation": generation}), None)
}

async fn web_auth_status(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let (enabled, hash, secret) = auth_snapshot(&state);
    let authenticated = if enabled {
        let token = extract_token(&headers, Some(&query));
        if token.is_empty() {
            false
        } else {
            let now = auth::now_secs();
            let mut runtime = lock_auth(&state);
            let pruned = prune_revoked(&mut runtime, now);
            let ok = auth::verify_session_token(&token, &secret, &hash, &runtime.revoked, now);
            if pruned {
                runtime.persist_revocations();
            }
            ok
        }
    } else {
        true
    };
    // Legacy clients also depend on json.dumps' spaces after separators.
    (
        [
            (header::CONTENT_TYPE, "application/json; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        format!(r#"{{"enabled": {enabled}, "authenticated": {authenticated}}}"#),
    )
        .into_response()
}

/// D46/G-13: limit key follows the real client source address. When the peer is
/// loopback (local reverse proxy or test harness) an `X-Forwarded-For` first
/// hop is honoured; otherwise the socket peer wins. Never trusts forwarded
/// headers from non-loopback peers.
pub(crate) fn resolve_client_ip(peer: Option<std::net::IpAddr>, headers: &HeaderMap) -> String {
    if let Some(ip) = peer
        && ip.is_loopback()
        && let Some(raw) = headers.get("x-forwarded-for").and_then(|v| v.to_str().ok())
        && let Some(first) = raw
            .split(',')
            .next()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    {
        return first.to_string();
    }
    peer.map(|ip| ip.to_string())
        .unwrap_or_else(|| "127.0.0.1".to_string())
}

async fn web_auth_login(State(state): State<Arc<AppState>>, request: Request) -> Response {
    let (parts, raw_body) = request.into_parts();
    let headers = parts.headers;
    let body = match axum::body::to_bytes(raw_body, 64 * 1024).await {
        Ok(bytes) => bytes,
        Err(_) => {
            return json_response(
                StatusCode::BAD_REQUEST,
                json!({"success": false, "error": "请求格式无效"}),
                None,
            );
        }
    };
    let Some(body) = parse_body(&body) else {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({"success": false, "error": "请求格式无效"}),
            None,
        );
    };
    let password = match body.get("password") {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    };
    let (enabled, hash, secret) = auth_snapshot(&state);
    if !enabled {
        return json_response(
            StatusCode::OK,
            json!({"success": true, "enabled": false, "session_token": ""}),
            None,
        );
    }
    let peer = parts
        .extensions
        .get::<ConnectInfo<std::net::SocketAddr>>()
        .map(|info| info.0.ip());
    let client_ip = resolve_client_ip(peer, &headers);
    let client_ip = client_ip.as_str();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs_f64())
        .unwrap_or(0.0);
    {
        let mut runtime = lock_auth(&state);
        let recent = runtime
            .failures
            .get_mut(client_ip)
            .map(|list| {
                list.retain(|ts| now - *ts < 60.0);
                list.clone()
            })
            .unwrap_or_default();
        if recent.len() >= 5 {
            let wait_sec = (60.0 - (now - recent[0])).max(1.0) as i64;
            return json_response(
                StatusCode::TOO_MANY_REQUESTS,
                json!({
                    "success": false,
                    "code": 429,
                    "error": format!("密码尝试次数过多，请 {wait_sec} 秒后再试")
                }),
                None,
            );
        }
    }
    if auth::verify_password(&password, &hash) {
        {
            let mut runtime = lock_auth(&state);
            runtime.failures.remove(client_ip);
        }
        let token =
            auth::issue_session_token(&secret, &hash, auth::now_secs(), auth::SESSION_TTL_SECS);
        let cookie = cookie_header(&token, auth::SESSION_TTL_SECS);
        state.logs.log(
            "SUCCESS",
            "system",
            &format!("🔐 Web 访问密码验证通过 (来源 IP: {client_ip})"),
            "",
        );
        return json_response(
            StatusCode::OK,
            json!({"success": true, "enabled": true, "session_token": token}),
            Some(&cookie),
        );
    }
    {
        let mut runtime = lock_auth(&state);
        runtime
            .failures
            .entry(client_ip.to_string())
            .or_default()
            .push(now);
    }
    state.logs.log(
        "WARN",
        "system",
        &format!("🔒 Web 访问密码验证失败 (来源 IP: {client_ip})"),
        "",
    );
    json_response(
        StatusCode::UNAUTHORIZED,
        json!({"success": false, "code": 401, "error": "访问密码错误，请重新输入"}),
        None,
    )
}

async fn web_auth_logout(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let token = extract_token(&headers, Some(&query));
    if !token.is_empty() {
        revoke_token(&state, &token);
    }
    let cookie = cookie_header("", 0);
    json_response(StatusCode::OK, json!({"success": true}), Some(&cookie))
}

async fn web_auth_password(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body: Bytes,
) -> Response {
    if !is_authenticated(&state, &headers, Some(&query)) {
        return unauthorized_response();
    }
    let Some(body) = parse_body(&body) else {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({"success": false, "error": "请求格式无效"}),
            None,
        );
    };
    // D46/G-14: non-string password fields are rejected with 400 instead of
    // being coerced to "" (which used to silently DISABLE the password).
    let new_password = match body.get("new_password") {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(text)) => text.clone(),
        Some(_) => {
            return json_response(
                StatusCode::BAD_REQUEST,
                json!({
                    "success": false,
                    "code": 400,
                    "error": "请求格式无效: 字段 new_password 必须是字符串"
                }),
                None,
            );
        }
    };
    let current_password = match body.get("current_password") {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(text)) => text.clone(),
        Some(_) => {
            return json_response(
                StatusCode::BAD_REQUEST,
                json!({
                    "success": false,
                    "code": 400,
                    "error": "请求格式无效: 字段 current_password 必须是字符串"
                }),
                None,
            );
        }
    };
    let (enabled, hash, _) = auth_snapshot(&state);
    if enabled {
        if current_password.is_empty() {
            return json_response(
                StatusCode::BAD_REQUEST,
                json!({
                    "success": false,
                    "code": 400,
                    "error": "已启用密码保护，修改或关闭密码时必须输入当前密码"
                }),
                None,
            );
        }
        if !auth::verify_password(&current_password, &hash) {
            return json_response(
                StatusCode::FORBIDDEN,
                json!({"success": false, "code": 403, "error": "当前密码输入错误"}),
                None,
            );
        }
    }
    if !new_password.is_empty() && new_password.chars().count() < 4 {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({"success": false, "code": 400, "error": "新密码长度至少为 4 位字符"}),
            None,
        );
    }
    let new_secret = hex_encode(&random_bytes::<32>());
    let new_hash = if new_password.is_empty() {
        String::new()
    } else {
        auth::hash_password(&new_password)
    };
    let mut updates = Map::new();
    updates.insert(
        "web_password_hash".to_string(),
        Value::String(new_hash.clone()),
    );
    updates.insert(
        "web_session_secret".to_string(),
        Value::String(new_secret.clone()),
    );
    {
        let mut store = lock_config(&state);
        if let Err(err) = store.update(updates) {
            return json_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                json!({"success": false, "error": err.to_string()}),
                None,
            );
        }
    }
    clear_revocations(&state);
    if new_hash.is_empty() {
        // D44 P2: password protection state changes are audit-logged.
        state.logs.log(
            "WARN",
            "system",
            "🔓 用户已关闭 Web 管理界面访问密码保护",
            "",
        );
        let cookie = cookie_header("", 0);
        return json_response(
            StatusCode::OK,
            json!({"success": true, "enabled": false, "session_token": ""}),
            Some(&cookie),
        );
    }
    state.logs.log(
        "SUCCESS",
        "system",
        "🔐 Web 管理界面访问密码已更新并立即生效",
        "",
    );
    let token = auth::issue_session_token(
        &new_secret,
        &new_hash,
        auth::now_secs(),
        auth::SESSION_TTL_SECS,
    );
    let cookie = cookie_header(&token, auth::SESSION_TTL_SECS);
    json_response(
        StatusCode::OK,
        json!({"success": true, "enabled": true, "session_token": token}),
        Some(&cookie),
    )
}

fn parse_int_value(value: &Value) -> Option<i64> {
    match value {
        Value::Number(number) => number
            .as_i64()
            .or_else(|| number.as_f64().map(|float| float as i64)),
        Value::String(text) => text.trim().parse::<i64>().ok(),
        Value::Bool(flag) => Some(i64::from(*flag)),
        _ => None,
    }
}

fn clamp_setting(data: &Map<String, Value>, key: &str, min: i64, max: i64, default: i64) -> i64 {
    data.get(key)
        .and_then(parse_int_value)
        .map(|value| value.clamp(min, max))
        .unwrap_or(default)
}

/// D49: read only the clamped `download_limit_kbps` (KB/s, 0 = unlimited).
/// The live transfer limiter calls this per chunk, so it must not build the
/// whole settings payload or probe directories (`settings_payload` runs
/// `detect_default_download_dir`, which would dominate transfer time).
pub(crate) fn download_limit_kbps(data: &Map<String, Value>) -> u64 {
    clamp_setting(data, "download_limit_kbps", 0, 1024 * 1024, 0) as u64
}

/// D50 (Rust-only setting): upper bound for one throttled download batch.
/// Default 512 KiB; valid range 64 KiB..=8 MiB. Missing, `0` ("default/auto"),
/// negative and non-numeric values fall back to the default; other values are
/// clamped into the range. The legacy Python settings payload has no such
/// field.
pub const DOWNLOAD_BUFFER_DEFAULT_KB: u64 = 512;
pub const DOWNLOAD_BUFFER_MIN_KB: u64 = 64;
pub const DOWNLOAD_BUFFER_MAX_KB: u64 = 8192;

fn normalize_download_buffer_kb(value: Option<i64>) -> u64 {
    match value {
        Some(parsed) if parsed > 0 => {
            parsed.clamp(DOWNLOAD_BUFFER_MIN_KB as i64, DOWNLOAD_BUFFER_MAX_KB as i64) as u64
        }
        _ => DOWNLOAD_BUFFER_DEFAULT_KB,
    }
}

/// D50: read only the clamped `download_buffer_kb` (KB). Same hot-path rules as
/// `download_limit_kbps`: one locked config field, no payload/directory probes.
pub(crate) fn download_buffer_kb(data: &Map<String, Value>) -> u64 {
    normalize_download_buffer_kb(data.get("download_buffer_kb").and_then(parse_int_value))
}

/// D53 (Rust-only setting): parallel Range connections for large downloads.
/// `0` = automatic (4 connections), `1` = single stream, `2..=16` = manual.
/// Missing, non-numeric and negative values fall back to `0`; values above 16
/// are clamped to 16. The legacy Python settings payload has no such field.
pub const DOWNLOAD_CONNECTIONS_MAX: u64 = 16;

fn parse_connections_value(value: &Value) -> Option<i64> {
    match value {
        Value::Number(number) => number
            .as_i64()
            .or_else(|| number.as_f64().map(|float| float as i64)),
        Value::String(text) => text.trim().parse::<i64>().ok(),
        _ => None,
    }
}

fn normalize_download_connections(value: Option<i64>) -> u64 {
    match value {
        Some(parsed) if parsed > 0 => parsed.min(DOWNLOAD_CONNECTIONS_MAX as i64) as u64,
        _ => 0,
    }
}

/// D53: read only the normalized `download_connections` value. This runs at
/// task start, so like D49/D50 it reads one config field and never builds the
/// settings payload or probes directories.
pub(crate) fn download_connections(data: &Map<String, Value>) -> u64 {
    normalize_download_connections(
        data.get("download_connections")
            .and_then(parse_connections_value),
    )
}
/// D91 (Rust-only setting): opt-in detailed download diagnostics (d90v1
/// samples and event summaries). Default off; any non-boolean/invalid value
/// falls back to off. Reads only this field on the hot path.
pub const DOWNLOAD_DIAGNOSTICS_DEFAULT: bool = false;

fn normalize_download_diagnostics_enabled(value: Option<&Value>) -> bool {
    match value {
        Some(Value::Bool(flag)) => *flag,
        Some(Value::Number(number)) => number.as_i64() == Some(1),
        Some(Value::String(text)) => match text.trim().to_ascii_lowercase().as_str() {
            "true" | "1" | "on" => true,
            "false" | "0" | "off" | "" => false,
            _ => DOWNLOAD_DIAGNOSTICS_DEFAULT,
        },
        _ => DOWNLOAD_DIAGNOSTICS_DEFAULT,
    }
}

pub(crate) fn download_diagnostics_enabled(data: &Map<String, Value>) -> bool {
    normalize_download_diagnostics_enabled(data.get("download_diagnostics_enabled"))
}

fn parse_limit(value: Option<&Value>) -> i64 {
    let parsed = match value {
        Some(Value::Number(number)) => number.as_f64().map(|float| float as i64),
        Some(Value::String(text)) => text.trim().parse::<f64>().ok().map(|float| float as i64),
        Some(Value::Bool(flag)) => Some(i64::from(*flag)),
        _ => None,
    }
    .unwrap_or(0);
    parsed.clamp(0, 1024 * 1024)
}

pub(crate) fn effective_download_dir(data: &Map<String, Value>) -> String {
    let configured = data
        .get("download_dir")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim_end_matches(['/', '\\'])
        .replace('\\', "/");
    // D46/G-01: legacy three-step probe (`/volN/<uid>=1000>/光鸭网盘` →
    // `/volN/光鸭网盘` → `$HOME/Downloads/光鸭网盘`), configured existing dir
    // wins. Windows hosts fall back to the home directory probe.
    host_env::detect_default_download_dir(&configured)
}

/// D46/G-17: `use_aria2` mirrors the runtime probe (legacy
/// `use_aria2 and shutil.which("aria2c")`), not just the stored config flag.
pub fn settings_payload_with_aria2(store: &ConfigStore, aria2_available: bool) -> Value {
    settings_payload_with_version(store, aria2_available, runtime_profile_version())
}

fn settings_payload_with_version(
    store: &ConfigStore,
    aria2_available: bool,
    version: &str,
) -> Value {
    let data = store.data();
    let web_password_enabled = !config_string(data, "web_password_hash").is_empty();
    // Environment paths are normalized by resolve_config_path; keep explicit -c verbatim.
    let path = store.path().to_string_lossy();
    let configured_aria2 = data
        .get("use_aria2")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    json!({
        "download_dir": effective_download_dir(data),
        "max_concurrent_downloads": clamp_setting(data, "max_concurrent_downloads", 1, 16, 3),
        "max_concurrent_uploads": clamp_setting(data, "max_concurrent_uploads", 1, 8, 2),
        "file_page_size": clamp_setting(data, "file_page_size", 0, 5000, 20),
        "download_limit_kbps": clamp_setting(data, "download_limit_kbps", 0, 1024 * 1024, 0),
        "upload_limit_kbps": clamp_setting(data, "upload_limit_kbps", 0, 1024 * 1024, 0),
        // D50 (Rust-only): adaptive download batch cap in KB, default 512.
        "download_buffer_kb": download_buffer_kb(data),
        // D53 (Rust-only): parallel Range connections (0 auto, 1 single, 2..=16).
        "download_connections": download_connections(data),
        // D91 (Rust-only): opt-in detailed download diagnostics, default off.
        "download_diagnostics_enabled": download_diagnostics_enabled(data),
        "use_aria2": configured_aria2 && aria2_available,
        "web_password_enabled": web_password_enabled,
        "config_path": path,
        "version": version,
        "github_url": GITHUB_REPO_URL,
    })
}

pub fn settings_payload(store: &ConfigStore) -> Value {
    settings_payload_with_aria2(store, host_env::cached_aria2_available())
}

fn apply_settings(store: &mut ConfigStore, body: &Map<String, Value>) -> io::Result<()> {
    let mut updates = Map::new();
    if let Some(value) = body.get("download_dir")
        && let Some(raw) = value.as_str()
        && !raw.trim().is_empty()
    {
        let cleaned = raw.trim().replace('\\', "/");
        let cleaned = cleaned.trim_end_matches('/').to_string();
        if !cleaned.is_empty() {
            let _ = fs::create_dir_all(&cleaned);
            // D46/G-05: legacy `set_download_dir` calls `fix_permissions`.
            host_env::fix_permissions(&cleaned);
            updates.insert("download_dir".to_string(), Value::String(cleaned));
        }
    }
    if let Some(value) = body.get("max_concurrent_downloads") {
        let clamped = parse_int_value(value)
            .map(|parsed| parsed.clamp(1, 16))
            .unwrap_or(3);
        updates.insert("max_concurrent_downloads".to_string(), Value::from(clamped));
    }
    if let Some(value) = body.get("max_concurrent_uploads") {
        let clamped = parse_int_value(value)
            .map(|parsed| parsed.clamp(1, 8))
            .unwrap_or(2);
        updates.insert("max_concurrent_uploads".to_string(), Value::from(clamped));
    }
    if let Some(value) = body.get("file_page_size") {
        let clamped = parse_int_value(value)
            .map(|parsed| parsed.clamp(0, 5000))
            .unwrap_or(20);
        updates.insert("file_page_size".to_string(), Value::from(clamped));
    }
    let has_download_limit = body.contains_key("download_limit_kbps");
    let has_upload_limit = body.contains_key("upload_limit_kbps");
    if has_download_limit || has_upload_limit {
        let current_download = parse_limit(store.data().get("download_limit_kbps"));
        let current_upload = parse_limit(store.data().get("upload_limit_kbps"));
        let download = if has_download_limit {
            parse_limit(body.get("download_limit_kbps"))
        } else {
            current_download
        };
        let upload = if has_upload_limit {
            parse_limit(body.get("upload_limit_kbps"))
        } else {
            current_upload
        };
        updates.insert("download_limit_kbps".to_string(), Value::from(download));
        updates.insert("upload_limit_kbps".to_string(), Value::from(upload));
    }
    // D50 (Rust-only): persist the normalized batch cap so GET and the config
    // file always agree (0/missing/invalid -> default 512, others clamped).
    if let Some(value) = body.get("download_buffer_kb") {
        let normalized = normalize_download_buffer_kb(parse_int_value(value));
        updates.insert(
            "download_buffer_kb".to_string(),
            Value::from(normalized as i64),
        );
    }
    // D53 (Rust-only): persist the normalized connection count (0 auto,
    // 1 single, 2..=16 manual) so GET and the config file agree.
    if let Some(value) = body.get("download_connections") {
        let normalized = normalize_download_connections(parse_connections_value(value));
        updates.insert(
            "download_connections".to_string(),
            Value::from(normalized as i64),
        );
    }
    // D91 (Rust-only): persist the opt-in diagnostics switch as a JSON boolean
    // (missing/invalid values normalize to false, the default).
    if let Some(value) = body.get("download_diagnostics_enabled") {
        let normalized = normalize_download_diagnostics_enabled(Some(value));
        updates.insert(
            "download_diagnostics_enabled".to_string(),
            Value::Bool(normalized),
        );
    }
    if updates.is_empty() {
        return Ok(());
    }
    store.update(updates)
}

async fn get_settings(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if !is_authenticated(&state, &headers, Some(&query)) {
        return unauthorized_response();
    }
    let store = lock_config(&state);
    json_response(StatusCode::OK, settings_payload(&store), None)
}

async fn post_settings(
    State(state): State<Arc<AppState>>,
    axum::Extension(uploads): axum::Extension<Arc<cloud_routes::UploadRuntime>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body: Bytes,
) -> Response {
    if !is_authenticated(&state, &headers, Some(&query)) {
        return unauthorized_response();
    }
    let Some(body) = parse_body(&body) else {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({"success": false, "error": "请求格式无效"}),
            None,
        );
    };
    let (before, after, logs) = {
        let state = &state;
        let mut store = lock_config(state);
        let before = settings_payload_with_aria2(&store, true);
        if let Err(err) = apply_settings(&mut store, &body) {
            return json_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                json!({"success": false, "error": err.to_string()}),
                None,
            );
        }
        let after = settings_payload_with_aria2(&store, true);
        (before, after, state.logs.clone())
    };
    // D44 P2: settings mutations are logged with the legacy system wording.
    if before["download_dir"] != after["download_dir"] {
        logs.log(
            "INFO",
            "system",
            &format!(
                "📁 NAS 本地下载目录已更新为: {}",
                after["download_dir"].as_str().unwrap_or("")
            ),
            "",
        );
    }
    if before["max_concurrent_downloads"] != after["max_concurrent_downloads"] {
        logs.log(
            "INFO",
            "system",
            &format!(
                "⚡ 最大同时下载任务数调整为: {}",
                after["max_concurrent_downloads"]
            ),
            "",
        );
    }
    // D52: a saved concurrency change must reach the live scheduler, not just
    // the config file. `set_max_concurrent` clamps and immediately refills the
    // pending FIFO up to the new limit (lowering never kills active tasks).
    if body.contains_key("max_concurrent_downloads")
        || before["max_concurrent_downloads"] != after["max_concurrent_downloads"]
    {
        state
            .transfers
            .set_max_concurrent(after["max_concurrent_downloads"].as_u64().unwrap_or(3) as usize);
    }
    if before["max_concurrent_uploads"] != after["max_concurrent_uploads"] {
        uploads.settings_changed();
    }
    if before["file_page_size"] != after["file_page_size"] {
        logs.log(
            "INFO",
            "system",
            &format!("📄 文件列表每页显示数量调整为: {}", after["file_page_size"]),
            "",
        );
    }
    if before["download_limit_kbps"] != after["download_limit_kbps"]
        || before["upload_limit_kbps"] != after["upload_limit_kbps"]
    {
        logs.log(
            "INFO",
            "system",
            &format!(
                "🚦 传输限速更新: 下载 {} KB/s / 上传 {} KB/s",
                after["download_limit_kbps"], after["upload_limit_kbps"]
            ),
            "",
        );
    }
    let payload = after;
    json_response(
        StatusCode::OK,
        json!({
            "success": true,
            "download_dir": payload["download_dir"],
            "max_concurrent_downloads": payload["max_concurrent_downloads"],
            "file_page_size": payload["file_page_size"],
            "download_limit_kbps": payload["download_limit_kbps"],
            "upload_limit_kbps": payload["upload_limit_kbps"],
            "download_buffer_kb": payload["download_buffer_kb"],
            "download_connections": payload["download_connections"],
            "download_diagnostics_enabled": payload["download_diagnostics_enabled"],
        }),
        None,
    )
}

async fn get_transfers(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if !is_authenticated(&state, &headers, Some(&query)) {
        return unauthorized_response();
    }
    json_response(StatusCode::OK, state.transfers.snapshot(), None)
}

async fn post_download_task(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body: Bytes,
) -> Response {
    if !is_authenticated(&state, &headers, Some(&query)) {
        return unauthorized_response();
    }
    let Some(body) = parse_body(&body) else {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({"error": "请求格式无效"}),
            None,
        );
    };
    let file_id = body
        .get("fileId")
        .map(value_to_text)
        .unwrap_or_default()
        .trim()
        .to_string();
    let file_name = body
        .get("fileName")
        .map(value_to_text)
        .unwrap_or_default()
        .trim()
        .to_string();
    if file_id.is_empty() || file_name.is_empty() {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({"error": "fileId 与 fileName 不能为空"}),
            None,
        );
    }
    let default_dir = {
        let store = lock_config(&state);
        effective_download_dir(store.data())
    };
    let target_dir = body
        .get("targetDir")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .unwrap_or(default_dir);
    let file_size = body.get("fileSize").and_then(parse_int_value).unwrap_or(0);
    let md5 = body.get("md5").and_then(Value::as_str);
    let task_id =
        state
            .transfers
            .enqueue_with_md5(&file_id, &file_name, &target_dir, file_size, md5);
    if let Err(message) = state.transfers.submission_result(&task_id, md5) {
        return error_json(StatusCode::CONFLICT, message);
    }
    // D44 P2: download submission event (legacy `start_download_task`).
    state.logs.log(
        "INFO",
        "download",
        &format!(
            "📥 添加下载任务: {}",
            crate::transfers::sanitize_fs_name(&file_name)
        ),
        &format!(
            "文件ID: {file_id} | 大小: {}",
            if file_size > 0 {
                crate::transfers::format_size(file_size)
            } else {
                "未知".to_string()
            }
        ),
    );
    json_response(StatusCode::OK, json!({"taskId": task_id}), None)
}

fn value_to_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

async fn not_found() -> Response {
    error_json(StatusCode::NOT_FOUND, "Not Found")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::net::SocketAddr;
    use std::sync::atomic::{AtomicU64, Ordering};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};

    static SEQ: AtomicU64 = AtomicU64::new(0);

    struct HttpResponse {
        status: u16,
        headers: HashMap<String, String>,
        body: Vec<u8>,
    }

    impl HttpResponse {
        fn json(&self) -> Value {
            serde_json::from_slice(&self.body).unwrap_or(Value::Null)
        }

        fn text(&self) -> String {
            String::from_utf8_lossy(&self.body).to_string()
        }
    }

    fn test_state(store: ConfigStore) -> Arc<AppState> {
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

    async fn spawn_routes(state: Arc<AppState>) -> SocketAddr {
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(
                listener,
                routes(state).into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await;
        });
        addr
    }

    async fn request(
        addr: SocketAddr,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: Option<&str>,
    ) -> HttpResponse {
        let mut stream = TcpStream::connect(addr).await.unwrap();
        let payload = body.unwrap_or("");
        let mut raw = format!("{method} {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n");
        for (name, value) in headers {
            raw.push_str(&format!("{name}: {value}\r\n"));
        }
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
            .expect("HTTP response must contain header separator");
        let head = String::from_utf8_lossy(&response[..split]).to_string();
        let mut lines = head.split("\r\n");
        let status = lines
            .next()
            .unwrap_or("")
            .split_whitespace()
            .nth(1)
            .and_then(|code| code.parse::<u16>().ok())
            .unwrap_or(0);
        let mut parsed_headers = HashMap::new();
        for line in lines {
            if let Some((name, value)) = line.split_once(':') {
                parsed_headers.insert(name.trim().to_lowercase(), value.trim().to_string());
            }
        }
        HttpResponse {
            status,
            headers: parsed_headers,
            body: response[split + 4..].to_vec(),
        }
    }

    fn temp_config(name: &str, data: Option<Value>) -> (std::path::PathBuf, ConfigStore) {
        let dir = std::env::temp_dir().join(format!(
            "gyp-c2-{}-{}-{}",
            name,
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");
        if let Some(value) = data {
            fs::write(&path, serde_json::to_string_pretty(&value).unwrap()).unwrap();
        }
        let store = ConfigStore::initialize(path).unwrap();
        (dir, store)
    }

    #[test]
    fn settings_payload_matches_legacy_contract_and_clamps() {
        let (dir, mut store) = temp_config(
            "settings",
            Some(json!({
                "max_concurrent_downloads": 99,
                "max_concurrent_uploads": 0,
                "file_page_size": -3,
                "download_limit_kbps": 99999999,
                "upload_limit_kbps": "2048",
                "use_aria2": false,
                "web_session_secret": "s".repeat(64)
            })),
        );
        let download_dir = dir.join("downloads");
        fs::create_dir_all(&download_dir).unwrap();
        let download_dir_text = download_dir.to_string_lossy().replace('\\', "/");
        let mut updates = Map::new();
        updates.insert("download_dir".into(), json!(download_dir_text));
        store.update(updates).unwrap();
        let payload = settings_payload(&store);
        assert_eq!(payload["download_dir"], json!(download_dir_text));
        assert_eq!(payload["max_concurrent_downloads"], json!(16));
        assert_eq!(payload["max_concurrent_uploads"], json!(1));
        assert_eq!(payload["file_page_size"], json!(0));
        assert_eq!(payload["download_limit_kbps"], json!(1024 * 1024));
        assert_eq!(payload["upload_limit_kbps"], json!(2048));
        // D50 Rust-only setting: default 512 KiB when the config has no value.
        assert_eq!(payload["download_buffer_kb"], json!(512));
        assert_eq!(payload["use_aria2"], json!(false));
        assert_eq!(payload["web_password_enabled"], json!(false));
        assert_eq!(payload["version"], json!(runtime_profile_version()));
        assert_eq!(payload["github_url"], json!(GITHUB_REPO_URL));
        assert_eq!(
            payload["config_path"],
            json!(store.path().to_string_lossy())
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn d50_download_buffer_kb_defaults_and_clamps() {
        for (stored, expected) in [
            (None, 512),
            (Some(json!(0)), 512),
            (Some(json!(-7)), 512),
            (Some(json!("abc")), 512),
            (Some(json!(null)), 512),
            (Some(json!(1)), 64),
            (Some(json!(63)), 64),
            (Some(json!(64)), 64),
            (Some(json!(512)), 512),
            (Some(json!("2048")), 2048),
            (Some(json!(8192)), 8192),
            (Some(json!(99999)), 8192),
        ] {
            let dir = std::env::temp_dir().join(format!(
                "gyp-d50-buffer-{}-{}",
                std::process::id(),
                SEQ.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            let path = dir.join("config.json");
            let mut stored_value = json!({});
            if let Some(value) = stored {
                stored_value["download_buffer_kb"] = value;
            }
            fs::write(&path, serde_json::to_string_pretty(&stored_value).unwrap()).unwrap();
            let store = ConfigStore::initialize(path).unwrap();
            let payload = settings_payload_with_aria2(&store, false);
            assert_eq!(
                payload["download_buffer_kb"],
                json!(expected),
                "stored={stored_value}"
            );
            // The legacy 11 fields stay present and unchanged.
            for key in [
                "download_dir",
                "max_concurrent_downloads",
                "max_concurrent_uploads",
                "file_page_size",
                "download_limit_kbps",
                "upload_limit_kbps",
                "use_aria2",
                "web_password_enabled",
                "config_path",
                "version",
                "github_url",
            ] {
                assert!(payload.get(key).is_some(), "missing legacy field {key}");
            }
            fs::remove_dir_all(&dir).unwrap();
        }
    }

    #[test]
    fn d50_apply_settings_persists_and_normalizes_download_buffer_kb() {
        let (dir, mut store) = temp_config(
            "d50-apply",
            Some(json!({
                "web_session_secret": "s".repeat(64),
                "download_limit_kbps": 100
            })),
        );
        for (sent, expected) in [
            (json!(0), 512),
            (json!(4096), 4096),
            (json!("1024"), 1024),
            (json!(10), 64),
            (json!(99999), 8192),
            (json!("bad"), 512),
        ] {
            let mut body = Map::new();
            body.insert("download_buffer_kb".into(), sent.clone());
            apply_settings(&mut store, &body).unwrap();
            let saved: Value =
                serde_json::from_str(&fs::read_to_string(store.path()).unwrap()).unwrap();
            assert_eq!(
                saved["download_buffer_kb"],
                json!(expected),
                "posted={sent}"
            );
            // Unrelated settings keep their values.
            assert_eq!(saved["download_limit_kbps"], json!(100));
            assert_eq!(
                settings_payload(&store)["download_buffer_kb"],
                json!(expected)
            );
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn browser_upload_rejects_excess_before_body_or_temp_file() {
        for count in [2, 8, 20] {
            let (dir, store) = temp_config("body-budget", None);
            let addr = spawn_routes(test_state(store)).await;
            let mut held = Vec::new();
            for i in 0..count {
                let path = if i % 2 == 0 {
                    "/api/upload"
                } else {
                    "/api/upload/folder/browser-file"
                };
                let mut stream = TcpStream::connect(addr).await.unwrap();
                stream.write_all(format!("POST {path} HTTP/1.1\r\nHost: {addr}\r\nExpect: 100-continue\r\nContent-Type: multipart/form-data; boundary=test\r\nContent-Length: 52428800\r\nConnection: close\r\n\r\n").as_bytes()).await.unwrap();
                let mut head = [0; 12];
                tokio::time::timeout(Duration::from_secs(2), stream.read_exact(&mut head))
                    .await
                    .unwrap()
                    .unwrap();
                if i < 2 {
                    assert_eq!(&head, b"HTTP/1.1 100");
                    held.push(stream);
                } else {
                    assert_eq!(&head, b"HTTP/1.1 429");
                }
            }
            drop(held);
            fs::remove_dir_all(dir).unwrap();
        }
    }

    #[tokio::test]
    async fn d69_search_and_rights_routes_require_web_auth_and_validate_params() {
        let (dir, store) = temp_config(
            "d69-routes",
            Some(json!({
                "web_password_hash": auth::hash_password("d69-pass-123"),
                "web_session_secret": "s".repeat(64)
            })),
        );
        let state = test_state(store);
        let addr = spawn_routes(state).await;

        for path in ["/api/files/search?keyword=a", "/api/account/rights"] {
            let response = request(addr, "GET", path, &[], None).await;
            assert_eq!(response.status, 401, "{path}");
            assert_eq!(
                response.json(),
                json!({"error": "需要验证 Web 访问密码", "web_auth_required": true}),
                "{path}"
            );
        }

        let login = request(
            addr,
            "POST",
            "/api/web-auth/login",
            &[],
            Some(r#"{"password":"d69-pass-123"}"#),
        )
        .await;
        assert_eq!(login.status, 200);
        let token = login.json()["session_token"].as_str().unwrap().to_string();
        let auth = format!("X-Web-Session: {token}");
        let headers = [("X-Web-Session", token.as_str())];

        let long_keyword = "a".repeat(201);
        let invalid_queries = [
            ("/api/files/search", "搜索关键词不能为空"),
            ("/api/files/search?keyword=%20%20", "搜索关键词不能为空"),
            (
                &format!("/api/files/search?keyword={long_keyword}"),
                "搜索关键词过长",
            ),
            ("/api/files/search?keyword=a&page=abc", "page"),
            ("/api/files/search?keyword=a&page=-1", "page"),
            ("/api/files/search?keyword=a&pageSize=0", "pageSize"),
            ("/api/files/search?keyword=a&pageSize=101", "pageSize"),
            ("/api/files/search?keyword=a&fileTypes=0", "fileTypes"),
            ("/api/files/search?keyword=a&fileTypes=12", "fileTypes"),
            ("/api/files/search?keyword=a&fileTypes=x", "fileTypes"),
        ];
        for (path, needle) in invalid_queries {
            let response = request(addr, "GET", path, &headers, None).await;
            assert_eq!(response.status, 400, "{path}");
            let body = response.json();
            let error = body["error"].as_str().unwrap_or("");
            assert!(error.contains(needle), "{path}: {error}");
        }

        let rights = request(addr, "GET", "/api/account/rights", &headers, None).await;
        assert_eq!(rights.status, 200);
        let body = rights.json();
        assert_eq!(body["status"], json!("not_logged_in"));
        assert_eq!(body["reported"], json!(false));
        for key in [
            "space",
            "upload_traffic",
            "high_speed_download_traffic",
            "membership",
            "capabilities",
        ] {
            assert_eq!(body[key], Value::Null, "{key}");
        }
        assert!(body.get("assets").is_none());
        assert!(
            body["error"]
                .as_str()
                .is_some_and(|value| value.contains("未登录")),
            "{body}"
        );
        let _ = auth;
        fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn d50_settings_route_exposes_and_persists_download_buffer_kb() {
        let (dir, store) = temp_config(
            "d50-route",
            Some(json!({"web_session_secret": "s".repeat(64)})),
        );
        let state = test_state(store);
        let addr = spawn_routes(state).await;
        let settings = request(addr, "GET", "/api/settings", &[], None).await;
        assert_eq!(settings.status, 200);
        assert_eq!(settings.json()["download_buffer_kb"], json!(512));
        let saved = request(
            addr,
            "POST",
            "/api/settings",
            &[],
            Some(r#"{"download_buffer_kb": 4096}"#),
        )
        .await;
        assert_eq!(saved.status, 200);
        assert_eq!(saved.json()["download_buffer_kb"], json!(4096));
        let after = request(addr, "GET", "/api/settings", &[], None).await;
        assert_eq!(after.json()["download_buffer_kb"], json!(4096));
        let persisted: Value =
            serde_json::from_str(&fs::read_to_string(dir.join("config.json")).unwrap()).unwrap();
        assert_eq!(persisted["download_buffer_kb"], json!(4096));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn apply_settings_persists_and_preserves_unknown_keys() {
        let (dir, mut store) = temp_config(
            "apply",
            Some(json!({
                "web_session_secret": "s".repeat(64),
                "unknown_key": {"keep": true},
                "download_limit_kbps": 100
            })),
        );
        let new_dir = dir
            .join("new-downloads")
            .to_string_lossy()
            .replace('\\', "/");
        let mut body = Map::new();
        body.insert("download_dir".into(), json!(new_dir));
        body.insert("max_concurrent_downloads".into(), json!(0));
        body.insert("file_page_size".into(), json!("bad"));
        body.insert("upload_limit_kbps".into(), json!(4096));
        apply_settings(&mut store, &body).unwrap();
        let saved: Value =
            serde_json::from_str(&fs::read_to_string(store.path()).unwrap()).unwrap();
        assert_eq!(saved["download_dir"], json!(new_dir.trim_end_matches('/')));
        assert_eq!(saved["max_concurrent_downloads"], json!(1));
        assert_eq!(saved["file_page_size"], json!(20));
        assert_eq!(saved["download_limit_kbps"], json!(100));
        assert_eq!(saved["upload_limit_kbps"], json!(4096));
        assert_eq!(saved["unknown_key"], json!({"keep": true}));
        assert!(std::path::Path::new(&new_dir).is_dir());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn host_wires_local_admin_routes_with_main_auth_and_legacy_errors() {
        let (dir, store) = temp_config(
            "host-local-admin",
            Some(json!({
                "web_password_hash": auth::hash_password("parity-pass-123"),
                "web_session_secret": "s".repeat(64)
            })),
        );
        let root = dir.to_string_lossy().replace('\\', "/");
        let mkdir_path = format!("{root}/denied");
        let state = test_state(store);
        let addr = spawn_routes(state).await;

        let cases: Vec<(&str, String, Option<String>)> = vec![
            ("GET", "/api/logs".to_string(), None),
            ("GET", "/api/logs/export".to_string(), None),
            ("POST", "/api/logs/clear".to_string(), None),
            (
                "POST",
                "/api/logs/report".to_string(),
                Some("{}".to_string()),
            ),
            ("GET", format!("/api/fs/browse?path={root}"), None),
            (
                "GET",
                format!("/api/fs/check-file?targetDir={root}&fileName=x"),
                None,
            ),
            (
                "POST",
                "/api/fs/mkdir".to_string(),
                Some(json!({"path": mkdir_path}).to_string()),
            ),
        ];
        for (method, path, body) in &cases {
            let response = request(addr, method, path, &[], body.as_deref()).await;
            assert_eq!(response.status, 401, "{method} {path}");
            assert_eq!(
                response.headers.get("content-type").map(String::as_str),
                Some("application/json; charset=utf-8")
            );
            assert_eq!(
                response.headers.get("cache-control").map(String::as_str),
                Some("no-store")
            );
            assert_eq!(
                response.json(),
                json!({"error": "需要验证 Web 访问密码", "web_auth_required": true}),
                "{method} {path}"
            );
        }
        assert!(!std::path::Path::new(&mkdir_path).exists());

        let login = request(
            addr,
            "POST",
            "/api/web-auth/login",
            &[],
            Some(r#"{"password":"parity-pass-123"}"#),
        )
        .await;
        assert_eq!(login.status, 200);
        let token = login.json()["session_token"].as_str().unwrap().to_string();
        // All seven local management routes are served by the main host router.
        let report = request(
            addr,
            "POST",
            "/api/logs/report",
            &[("X-Web-Session", &token)],
            Some(r#"{"category":"system","level":"info","message":"host-wired"}"#),
        )
        .await;
        assert_eq!(report.status, 200);
        assert_eq!(report.json(), json!({"ok": true}));

        let logs = request(addr, "GET", "/api/logs", &[("X-Web-Session", &token)], None).await;
        assert_eq!(logs.status, 200);
        // D46: login now writes the legacy `验证通过` audit line.
        assert_eq!(logs.json()["total"], 4);
        assert!(
            logs.json()["logs"][0]["message"]
                .as_str()
                .unwrap()
                .contains("核心引擎初始化")
        );
        assert!(
            logs.json()["logs"][2]["message"]
                .as_str()
                .unwrap()
                .contains("Web 访问密码验证通过")
        );
        assert_eq!(
            logs.json()["logs"][3]["message"],
            "🌐 [Web 前端] host-wired"
        );

        // Reuse the existing session forms: cookie and ?web_session=.
        let cookie = request(
            addr,
            "GET",
            "/api/logs",
            &[("Cookie", &format!("gyp_web_session={token}"))],
            None,
        )
        .await;
        assert_eq!(cookie.status, 200);
        let query = request(
            addr,
            "GET",
            &format!("/api/logs?web_session={token}"),
            &[],
            None,
        )
        .await;
        assert_eq!(query.status, 200);

        let export = request(
            addr,
            "GET",
            "/api/logs/export",
            &[("X-Web-Session", &token)],
            None,
        )
        .await;
        assert_eq!(export.status, 200);
        assert!(
            export
                .headers
                .get("content-disposition")
                .unwrap()
                .starts_with("attachment; filename=\"guangyapan_logs_")
        );
        assert!(export.text().contains("🌐 [Web 前端] host-wired"));

        let checked = request(
            addr,
            "GET",
            &format!("/api/fs/check-file?targetDir={root}&fileName=..%2Fescape.txt"),
            &[("X-Web-Session", &token)],
            None,
        )
        .await;
        assert_eq!(checked.status, 200);
        let checked_path = checked.json()["path"].as_str().unwrap().to_string();
        assert!(checked_path.starts_with(&format!("{root}/")));
        assert!(!checked_path.contains("/../"));

        let browse = request(
            addr,
            "GET",
            &format!("/api/fs/browse?path={root}"),
            &[("X-Web-Session", &token)],
            None,
        )
        .await;
        assert_eq!(browse.status, 200);
        assert_eq!(browse.json()["currentPath"], root);

        let created = format!("{root}/wired-dir");
        let mkdir = request(
            addr,
            "POST",
            "/api/fs/mkdir",
            &[("X-Web-Session", &token)],
            Some(&json!({"path": created}).to_string()),
        )
        .await;
        assert_eq!(mkdir.status, 200);
        assert_eq!(mkdir.json(), json!({"success": true, "path": created}));
        assert!(std::path::Path::new(&created).is_dir());

        let empty = request(
            addr,
            "POST",
            "/api/fs/mkdir",
            &[("X-Web-Session", &token)],
            Some(r#"{"path":"   "}"#),
        )
        .await;
        assert_eq!(empty.status, 400);
        assert_eq!(empty.json(), json!({"error": "Empty path"}));

        let clear = request(
            addr,
            "POST",
            "/api/logs/clear",
            &[("X-Web-Session", &token)],
            None,
        )
        .await;
        assert_eq!(clear.status, 200);
        assert_eq!(clear.json(), json!({"success": true}));
        let after_clear =
            request(addr, "GET", "/api/logs", &[("X-Web-Session", &token)], None).await;
        assert_eq!(after_clear.json()["total"], 1);

        // Existing routes and fallback remain intact.
        let settings = request(
            addr,
            "GET",
            "/api/settings",
            &[("X-Web-Session", &token)],
            None,
        )
        .await;
        assert_eq!(settings.status, 200);
        assert_eq!(settings.json()["version"], json!(runtime_profile_version()));
        let transfers = request(
            addr,
            "GET",
            "/api/transfers",
            &[("X-Web-Session", &token)],
            None,
        )
        .await;
        assert_eq!(transfers.status, 200);
        let missing = request(
            addr,
            "GET",
            "/api/not-a-route",
            &[("X-Web-Session", &token)],
            None,
        )
        .await;
        assert_eq!(missing.status, 404);
        assert_eq!(missing.json(), json!({"error": "Not Found"}));

        fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn next_assets_are_public_exact_and_do_not_replace_legacy() {
        let (dir, store) = temp_config("next-assets", None);
        let addr = spawn_routes(test_state(store)).await;
        let expected_new = crate::static_assets_next::INDEX.len().to_string();
        let new_aliases = [
            request(addr, "GET", "/", &[], None).await,
            request(addr, "GET", "/index.html", &[], None).await,
            request(addr, "GET", "/next/", &[], None).await,
            request(addr, "GET", "/next/index.html", &[], None).await,
        ];
        for response in &new_aliases {
            assert_eq!(response.status, 200);
            assert_eq!(response.body, crate::static_assets_next::INDEX);
            assert_eq!(
                response.headers.get("content-type").map(String::as_str),
                Some("text/html; charset=utf-8")
            );
            assert_eq!(
                response.headers.get("content-length").map(String::as_str),
                Some(expected_new.as_str())
            );
            assert!(
                response
                    .headers
                    .get("cache-control")
                    .is_some_and(|v| v.contains("no-store"))
            );
            assert!(
                response
                    .headers
                    .get("content-security-policy")
                    .is_some_and(|v| v.contains("script-src 'self'"))
            );
            assert_eq!(
                response.headers.get("referrer-policy").map(String::as_str),
                Some("no-referrer")
            );
            assert!(String::from_utf8_lossy(&response.body).contains("/ui-v2/assets/"));
            assert!(
                String::from_utf8_lossy(&response.body).contains("href=\"/legacy/\""),
                "new root shell keeps the inline /legacy/ fallback link"
            );
        }
        for head_path in ["/", "/index.html"] {
            let head = request(addr, "HEAD", head_path, &[], None).await;
            assert_eq!(head.status, 200, "HEAD {head_path}");
            assert!(head.body.is_empty(), "HEAD {head_path}");
            assert_eq!(
                head.headers.get("content-type").map(String::as_str),
                Some("text/html; charset=utf-8")
            );
            assert_eq!(
                head.headers.get("content-length").map(String::as_str),
                Some(expected_new.as_str()),
                "root HEAD must expose the new shell length"
            );
            assert!(
                head.headers
                    .get("cache-control")
                    .is_some_and(|v| v.contains("no-store"))
            );
            assert!(
                head.headers
                    .get("content-security-policy")
                    .is_some_and(|v| v.contains("script-src 'self'"))
            );
            assert_eq!(
                head.headers.get("referrer-policy").map(String::as_str),
                Some("no-referrer")
            );
        }
        for head_path in ["/next/", "/next/index.html"] {
            let head = request(addr, "HEAD", head_path, &[], None).await;
            assert_eq!(head.status, 200, "HEAD {head_path}");
            assert!(head.body.is_empty(), "HEAD {head_path}");
            assert_eq!(
                head.headers.get("content-length").map(String::as_str),
                Some("0"),
                "next alias HEAD keeps the ordinary empty 200/0 protocol"
            );
        }
        let legacy = request(addr, "GET", "/legacy/", &[], None).await;
        assert_eq!(legacy.status, 200);
        assert_eq!(legacy.body, static_assets::INDEX_HTML);
        assert_eq!(
            legacy.headers.get("content-type").map(String::as_str),
            Some("text/html; charset=utf-8")
        );
        assert_eq!(
            legacy.headers.get("content-length").map(String::as_str),
            Some(static_assets::INDEX_HTML.len().to_string().as_str())
        );
        assert!(
            legacy
                .headers
                .get("cache-control")
                .is_some_and(|v| v.contains("no-store"))
        );
        assert!(!legacy.headers.contains_key("content-security-policy"));
        let legacy_head = request(addr, "HEAD", "/legacy/", &[], None).await;
        assert_eq!(legacy_head.status, 200);
        assert!(legacy_head.body.is_empty());
        assert_eq!(
            legacy_head
                .headers
                .get("content-length")
                .map(String::as_str),
            Some(static_assets::INDEX_HTML.len().to_string().as_str())
        );
        let legacy_alias = request(addr, "GET", "/legacy/index.html", &[], None).await;
        assert_eq!(legacy_alias.status, 200);
        assert_eq!(legacy_alias.body, static_assets::INDEX_HTML);
        let legacy_missing = request(addr, "GET", "/legacy/not-real.js", &[], None).await;
        assert_eq!(legacy_missing.status, 404);
        for path in [
            "/next/files",
            "/ui-v2/assets/missing.js",
            "/ui-v2/inventory.json",
        ] {
            assert_eq!(request(addr, "GET", path, &[], None).await.status, 404);
        }
        let inventory: Vec<Value> =
            serde_json::from_str(include_str!("../assets/web-next/inventory.json")).unwrap();
        assert_eq!(inventory.len(), crate::static_assets_next::ASSETS.len() + 1);
        for item in inventory {
            let path = item["path"].as_str().unwrap();
            let asset = request(addr, "GET", path, &[], None).await;
            assert_eq!(asset.status, 200, "{path}");
            assert_eq!(asset.headers["content-type"], item["mime"]);
            assert_eq!(asset.body.len(), item["length"].as_u64().unwrap() as usize);
            assert_eq!(
                asset.headers["content-length"],
                asset.body.len().to_string()
            );
            assert_eq!(
                crate::crypto::hex_encode(&crate::crypto::Sha256::digest(&asset.body)),
                item["sha256"]
            );
            if path != "/next/" {
                assert!(asset.headers["cache-control"].contains("immutable"));
                assert_eq!(asset.headers["x-content-type-options"], "nosniff");
            }
        }
        let head = request(addr, "HEAD", "/next/", &[], None).await;
        assert_eq!(head.headers["content-length"], "0");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn legacy_entry_is_fixed_reversible_fallback_without_replacing_new_entry() {
        let (dir, store) = temp_config("legacy-entry", None);
        let addr = spawn_routes(test_state(store)).await;
        let root = request(addr, "GET", "/", &[], None).await;
        let index = request(addr, "GET", "/index.html", &[], None).await;
        let legacy = request(addr, "GET", "/legacy/", &[], None).await;
        let next = request(addr, "GET", "/next/", &[], None).await;
        let next_alias = request(addr, "GET", "/next/index.html", &[], None).await;
        assert_eq!(root.status, 200);
        assert_eq!(root.body, crate::static_assets_next::INDEX);
        assert_eq!(index.body, root.body);
        assert_eq!(next.body, root.body);
        assert_eq!(next_alias.body, root.body);
        assert_eq!(legacy.status, 200);
        assert_eq!(legacy.body, static_assets::INDEX_HTML);
        assert_ne!(root.body, legacy.body);
        assert_ne!(root.body, static_assets::INDEX_HTML);
        assert_ne!(next.body, static_assets::INDEX_HTML);
        assert!(
            root.headers
                .get("content-security-policy")
                .is_some_and(|v| v.contains("script-src 'self'"))
        );
        assert!(
            next.headers
                .get("content-security-policy")
                .is_some_and(|v| v.contains("script-src 'self'"))
        );
        assert!(!legacy.headers.contains_key("content-security-policy"));
        let root_head = request(addr, "HEAD", "/", &[], None).await;
        assert_eq!(
            root_head.headers.get("content-length").map(String::as_str),
            Some(crate::static_assets_next::INDEX.len().to_string().as_str())
        );
        let index_head = request(addr, "HEAD", "/index.html", &[], None).await;
        assert_eq!(
            index_head.headers.get("content-length").map(String::as_str),
            Some(crate::static_assets_next::INDEX.len().to_string().as_str())
        );
        // Legacy shared assets stay reachable from the fixed fallback path.
        for path in ["/favicon.ico", "/icon.png", "/qrcode.min.js", "/empty.png"] {
            let asset = request(addr, "GET", path, &[], None).await;
            assert_eq!(asset.status, 200, "{path}");
        }
        // HEAD on the fallback matches the legacy root contract (real length).
        let legacy_head = request(addr, "HEAD", "/legacy/", &[], None).await;
        assert_eq!(legacy_head.status, 200);
        assert_eq!(
            legacy_head
                .headers
                .get("content-length")
                .map(String::as_str),
            Some(static_assets::INDEX_HTML.len().to_string().as_str())
        );
        // Missing legacy sub-paths never fall back to the new entry or loop.
        for path in ["/legacy/missing.js", "/legacy/next/"] {
            let missing = request(addr, "GET", path, &[], None).await;
            assert_eq!(missing.status, 404, "{path}");
        }
        // Ordinary HEAD protocol is unchanged for the other routes.
        let next_head = request(addr, "HEAD", "/next/", &[], None).await;
        assert_eq!(
            next_head.headers.get("content-length").map(String::as_str),
            Some("0")
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn identity_generation_is_local_opaque_and_tracks_login_logout_switch() {
        let (dir, store) = temp_config(
            "identity-generation",
            Some(json!({"web_session_secret": "s".repeat(64)})),
        );
        let state = test_state(store);
        let config = state.config.clone();
        let addr = spawn_routes(state).await;
        let update = |map: Map<String, Value>| {
            config.lock().unwrap().update(map).unwrap();
        };

        let initial = request(addr, "GET", "/api/account/identity-generation", &[], None).await;
        assert_eq!(initial.status, 200);
        assert!(initial.headers["cache-control"].contains("no-store"));
        let first = initial.json();
        let first_generation = first["generation"].as_str().unwrap().to_string();
        assert_eq!(first_generation.len(), 64);
        assert_eq!(first.as_object().unwrap().len(), 1);
        assert!(first.get("generation").is_some());
        assert!(!first.to_string().contains("sub"));

        // Repeating while logged out must be stable (no per-request churn).
        let repeated = request(addr, "GET", "/api/account/identity-generation", &[], None).await;
        assert_eq!(repeated.json()["generation"], json!(first_generation));

        // Login (tokens + sub) changes the generation.
        update(Map::from_iter([
            ("access_token".into(), json!("access-secret-A")),
            ("refresh_token".into(), json!("refresh-secret-A")),
            ("sub".into(), json!("identity-sub-A")),
        ]));
        let logged_in = request(addr, "GET", "/api/account/identity-generation", &[], None).await;
        let gen_a = logged_in.json()["generation"].as_str().unwrap().to_string();
        assert_ne!(gen_a, first_generation);
        assert!(!logged_in.text().contains("identity-sub-A"));
        assert!(!logged_in.text().contains("access-secret-A"));

        // Ordinary token rotation (new access token, same sub) must not change it.
        update(Map::from_iter([
            ("access_token".into(), json!("access-secret-A-rotated")),
            ("refresh_token".into(), json!("refresh-secret-A-rotated")),
        ]));
        let rotated = request(addr, "GET", "/api/account/identity-generation", &[], None).await;
        assert_eq!(rotated.json()["generation"], json!(gen_a));

        // Same display name but different sub is a different identity.
        update(Map::from_iter([("sub".into(), json!("identity-sub-B"))]));
        let switched = request(addr, "GET", "/api/account/identity-generation", &[], None).await;
        let gen_b = switched.json()["generation"].as_str().unwrap().to_string();
        assert_ne!(gen_b, gen_a);
        assert!(!gen_b.contains("identity-sub-B"));

        // Logout clears tokens/sub and changes the generation again.
        update(Map::from_iter([
            ("access_token".into(), json!("")),
            ("refresh_token".into(), json!("")),
            ("sub".into(), json!("")),
        ]));
        let logged_out = request(addr, "GET", "/api/account/identity-generation", &[], None).await;
        assert_ne!(logged_out.json()["generation"], json!(gen_b));

        // HEAD keeps the legacy protocol (200/0); OPTIONS stays standard 200/0.
        let head = request(addr, "HEAD", "/api/account/identity-generation", &[], None).await;
        assert_eq!(head.status, 200);
        assert_eq!(head.headers["content-length"], "0");
        let options = request(
            addr,
            "OPTIONS",
            "/api/account/identity-generation",
            &[],
            None,
        )
        .await;
        assert_eq!(options.status, 200);
        assert_eq!(options.headers["content-length"], "0");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn identity_generation_requires_web_auth_when_password_enabled() {
        let (dir, store) = temp_config(
            "identity-generation-auth",
            Some(json!({
                "web_password_hash": auth::hash_password("identity-pass-123"),
                "web_session_secret": "s".repeat(64),
                "access_token": "access-secret",
                "sub": "identity-sub-A"
            })),
        );
        let addr = spawn_routes(test_state(store)).await;
        let denied = request(addr, "GET", "/api/account/identity-generation", &[], None).await;
        assert_eq!(denied.status, 401);
        assert_eq!(
            denied.json(),
            json!({"error": "需要验证 Web 访问密码", "web_auth_required": true})
        );
        let bad = request(
            addr,
            "GET",
            "/api/account/identity-generation",
            &[("X-Web-Session", "forged")],
            None,
        )
        .await;
        assert_eq!(bad.status, 401);

        let login = request(
            addr,
            "POST",
            "/api/web-auth/login",
            &[],
            Some(r#"{"password":"identity-pass-123"}"#),
        )
        .await;
        let token = login.json()["session_token"].as_str().unwrap().to_string();
        let ok = request(
            addr,
            "GET",
            "/api/account/identity-generation",
            &[("X-Web-Session", token.as_str())],
            None,
        )
        .await;
        assert_eq!(ok.status, 200);
        let payload = ok.json();
        assert_eq!(
            payload
                .as_object()
                .unwrap()
                .keys()
                .collect::<Vec<_>>()
                .len(),
            1
        );
        assert!(
            payload["generation"]
                .as_str()
                .is_some_and(|g| g.len() == 64)
        );
        assert!(!ok.text().contains("identity-sub-A"));
        assert!(!ok.text().contains("access-secret"));
        // Web-only status route must remain unaffected and not expose cloud identity.
        let status = request(addr, "GET", "/api/web-auth/status", &[], None).await;
        assert_eq!(status.status, 200);
        assert_eq!(
            status.json(),
            json!({"enabled": true, "authenticated": false})
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn protocol_head_options_and_json_charset_match_legacy() {
        let (dir, store) = temp_config(
            "protocol-compat",
            Some(json!({"web_session_secret": "s".repeat(64)})),
        );
        let state = test_state(store);
        let addr = spawn_routes(state).await;

        let settings = request(addr, "GET", "/api/settings", &[], None).await;
        assert_eq!(settings.status, 200);
        assert_eq!(
            settings.headers.get("content-type").map(String::as_str),
            Some("application/json; charset=utf-8")
        );
        assert_eq!(
            settings.headers.get("cache-control").map(String::as_str),
            Some("no-store")
        );

        let not_found = request(addr, "GET", "/api/definitely-not-a-route", &[], None).await;
        assert_eq!(not_found.status, 404);
        assert_eq!(
            not_found.headers.get("content-type").map(String::as_str),
            Some("application/json; charset=utf-8")
        );

        let root = request(addr, "GET", "/", &[], None).await;
        assert_eq!(root.body, crate::static_assets_next::INDEX);
        assert!(
            root.headers
                .get("content-security-policy")
                .is_some_and(|v| v.contains("script-src 'self'"))
        );
        assert_eq!(
            root.headers.get("referrer-policy").map(String::as_str),
            Some("no-referrer")
        );
        let expected_root_len = root.body.len().to_string();
        for head_path in ["/", "/index.html"] {
            let head_root = request(addr, "HEAD", head_path, &[], None).await;
            assert_eq!(head_root.status, 200, "HEAD {head_path}");
            assert!(head_root.body.is_empty(), "HEAD {head_path}");
            assert_eq!(
                head_root.headers.get("content-length").map(String::as_str),
                Some(expected_root_len.as_str()),
                "HEAD {head_path} must report the new shell length"
            );
            assert_eq!(
                head_root.headers.get("content-type").map(String::as_str),
                Some("text/html; charset=utf-8")
            );
            assert!(
                head_root
                    .headers
                    .get("cache-control")
                    .is_some_and(|v| v.contains("no-store"))
            );
            assert!(
                head_root
                    .headers
                    .get("content-security-policy")
                    .is_some_and(|v| v.contains("script-src 'self'"))
            );
            assert_eq!(
                head_root.headers.get("referrer-policy").map(String::as_str),
                Some("no-referrer")
            );
        }

        for path in [
            "/api/settings",
            "/api/logs",
            "/api/fs/browse",
            "/qrcode.min.js",
            "/api/definitely-not-a-route",
        ] {
            let head = request(addr, "HEAD", path, &[], None).await;
            assert_eq!(head.status, 200, "HEAD {path}");
            assert!(head.body.is_empty(), "HEAD {path}");
            assert_eq!(
                head.headers.get("content-length").map(String::as_str),
                Some("0"),
                "HEAD {path}"
            );
        }

        let options = request(addr, "OPTIONS", "/api/settings", &[], None).await;
        assert_eq!(options.status, 200);
        assert!(options.body.is_empty());
        assert_eq!(
            options
                .headers
                .get("access-control-allow-methods")
                .map(String::as_str),
            Some("GET, POST, HEAD, OPTIONS")
        );
        assert_eq!(
            options
                .headers
                .get("access-control-allow-headers")
                .map(String::as_str),
            Some("Content-Type, Range, X-Web-Session")
        );
        assert_eq!(
            options.headers.get("content-length").map(String::as_str),
            Some("0")
        );
        assert!(!options.headers.contains_key("allow"));
        assert!(!options.headers.contains_key("access-control-allow-origin"));

        let strm_options = request(addr, "OPTIONS", "/strm/f1/movie.mp4", &[], None).await;
        assert_eq!(strm_options.status, 200);
        assert_eq!(
            strm_options
                .headers
                .get("access-control-allow-origin")
                .map(String::as_str),
            Some("*")
        );
        assert_eq!(
            strm_options
                .headers
                .get("access-control-allow-methods")
                .map(String::as_str),
            Some("GET, POST, HEAD, OPTIONS")
        );

        fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn transfers_summary_route_matches_legacy_shape_auth_and_queue_state() {
        let (dir, store) = temp_config(
            "summary-route",
            Some(json!({
                "web_password_hash": auth::hash_password("parity-summary-pass"),
                "web_session_secret": "s".repeat(64)
            })),
        );
        let config = Arc::new(Mutex::new(store));
        let target = dir.to_string_lossy().replace('\\', "/");
        // Pending tasks are counted without scheduling: unavailable scheduler
        // matches a host that has no cloud account yet.
        let queue = Arc::new(crate::transfers::TransferQueue::new());
        let task_id = queue.enqueue("f-summary", "summary.bin", &target, 4096);
        let transfers = Scheduler::unavailable(queue, 1);
        let logs = LogStore::with_log_dir(&dir);
        let state = Arc::new(AppState {
            config,
            auth: Mutex::new(AuthRuntime::new()),
            integration: IntegrationRuntime::new(),
            transfers,
            cloud: None,
            update_gate: tokio::sync::Mutex::new(()),
            logs,
        });
        let addr = spawn_routes(state).await;

        let denied = request(addr, "GET", "/api/transfers/summary", &[], None).await;
        assert_eq!(denied.status, 401);
        assert_eq!(
            denied.headers.get("cache-control").map(String::as_str),
            Some("no-store")
        );
        assert_eq!(
            denied.json(),
            json!({"error": "需要验证 Web 访问密码", "web_auth_required": true})
        );

        let login = request(
            addr,
            "POST",
            "/api/web-auth/login",
            &[],
            Some(r#"{"password":"parity-summary-pass"}"#),
        )
        .await;
        assert_eq!(login.status, 200);
        let token = login.json()["session_token"].as_str().unwrap().to_string();

        let pending = request(
            addr,
            "GET",
            "/api/transfers/summary",
            &[("X-Web-Session", &token)],
            None,
        )
        .await;
        assert_eq!(pending.status, 200);
        assert_eq!(
            pending.headers.get("content-type").map(String::as_str),
            Some("application/json; charset=utf-8")
        );
        assert_eq!(
            pending.headers.get("cache-control").map(String::as_str),
            Some("no-store")
        );
        let body = pending.json();
        assert_eq!(body.as_object().unwrap().len(), 9);
        assert_eq!(body["downloadBytes"], json!(0));
        assert_eq!(body["uploadBytes"], json!(0));
        assert_eq!(body["downloadSpeed"], json!("0 KB/s"));
        assert_eq!(body["uploadSpeed"], json!("0 KB/s"));
        assert_eq!(body["remainingBytes"], json!(4096));
        assert_eq!(body["remainingText"], json!("4.0 KB"));
        assert_eq!(body["etaSeconds"], Value::Null);
        assert_eq!(body["etaText"], json!("剩余 4.0 KB · 预计计算中…"));
        assert_eq!(body["smoothedSpeedBytes"], json!(0));

        let badge_path = "/api/transfers/summary?badge=1";
        assert_eq!(
            request(addr, "GET", badge_path, &[], None).await.status,
            401
        );
        let badge = request(addr, "GET", badge_path, &[("X-Web-Session", &token)], None)
            .await
            .json();
        assert_eq!(badge["activeCount"], 1);
        assert!(badge.get("downloads").is_none());
        assert_eq!(badge["remainingBytes"], body["remainingBytes"]);
        let snapshot_path = "/api/transfers/summary?downloads=1";
        assert_eq!(
            request(addr, "GET", snapshot_path, &[], None).await.status,
            401
        );
        let live = request(
            addr,
            "GET",
            snapshot_path,
            &[("X-Web-Session", &token)],
            None,
        )
        .await;
        assert_eq!(live.status, 200);
        assert_eq!(live.headers["cache-control"], "no-store");
        let mut snapshot = live.json();
        let downloads = snapshot
            .as_object_mut()
            .unwrap()
            .remove("downloads")
            .unwrap();
        assert_eq!(downloads[&task_id]["status"], "pending");
        assert_eq!(downloads[&task_id]["eta"], "--");
        assert_eq!(snapshot, body);

        // Cookie auth works too, and cancelling clears the summary.
        let cancel = request(
            addr,
            "POST",
            "/api/transfers/cancel",
            &[("X-Web-Session", &token)],
            Some(&json!({"taskId": task_id}).to_string()),
        )
        .await;
        assert_eq!(cancel.status, 200);
        assert_eq!(cancel.json(), json!({"success": true}));
        let idle = request(
            addr,
            "GET",
            "/api/transfers/summary",
            &[("X-Web-Session", &token)],
            None,
        )
        .await;
        assert_eq!(idle.status, 200);
        assert_eq!(idle.json()["remainingBytes"], json!(0));
        assert_eq!(idle.json()["remainingText"], json!(""));
        assert_eq!(idle.json()["etaSeconds"], Value::Null);
        assert_eq!(idle.json()["etaText"], json!("当前无进行中的任务"));

        fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn batch_download_route_accepts_mixed_folder_and_file_items() {
        let (dir, store) = temp_config("batch-route", None);
        let target = dir.join("downloads");
        fs::create_dir_all(&target).unwrap();
        let target_text = target.to_string_lossy().replace('\\', "/");
        let config = Arc::new(Mutex::new(store));
        let queue = Arc::new(crate::transfers::TransferQueue::new());
        let transfers = Scheduler::unavailable(queue.clone(), 1).with_folder_lister(|folder_id| {
            let children = match folder_id.as_str() {
                "dir-1" => vec![
                    json!({"fileId":"fa","fileName":"a.bin","resType":1,"fileSize":10}),
                    json!({"fileId":"sub","fileName":"Sub","resType":2,"fileSize":0}),
                    json!({"fileId":"safe","fileName":"保险箱","resType":2,"fileSize":0}),
                ],
                "sub" => vec![json!({"fileId":"fb","fileName":"b.bin","resType":1,"fileSize":20})],
                _ => vec![],
            };
            async move { Ok(children) }
        });
        let state = Arc::new(AppState {
            config,
            auth: Mutex::new(AuthRuntime::new()),
            integration: IntegrationRuntime::new(),
            transfers,
            cloud: None,
            update_gate: tokio::sync::Mutex::new(()),
            logs: LogStore::with_log_dir(&dir),
        });
        let addr = spawn_routes(state).await;
        let body = json!({
            "items": [
                {"fileId":"dir-1","fileName":"Movies","resType":2},
                {"fileId":"direct","fileName":"top.bin","resType":1,"fileSize":5}
            ],
            "targetDir": target_text,
            "conflictPolicy": "overwrite"
        });
        let response = request(
            addr,
            "POST",
            "/api/batch-download-task",
            &[],
            Some(&body.to_string()),
        )
        .await;
        assert_eq!(response.status, 200, "{}", response.text());
        let payload = response.json();
        assert_eq!(payload["success"], json!(true));
        assert_eq!(payload["queuedCount"], json!(3));
        assert_eq!(payload["skippedCount"], json!(0));
        assert_eq!(payload["expandingFolders"], json!(false));
        assert_eq!(payload["taskIds"].as_array().unwrap().len(), 3);
        let snapshot = queue.snapshot();
        let paths: std::collections::HashSet<String> = snapshot
            .as_object()
            .unwrap()
            .values()
            .map(|task| task["path"].as_str().unwrap().to_owned())
            .collect();
        assert!(paths.contains(&format!("{target_text}/Movies/a.bin")));
        assert!(paths.contains(&format!("{target_text}/Movies/Sub/b.bin")));
        assert!(paths.contains(&format!("{target_text}/top.bin")));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn batch_download_route_validates_fields_and_reports_missing_cloud() {
        let (dir, store) = temp_config("batch-route-invalid", None);
        let target = dir.join("downloads");
        fs::create_dir_all(&target).unwrap();
        let target_text = target.to_string_lossy().replace('\\', "/");
        let addr = spawn_routes(test_state(store)).await;

        // D46/G-03R: legacy leniency — an empty item list and invalid single
        // items are skipped silently and answer 200 with zero counts.
        for bad in [
            json!({"items":[{"fileId":"f","fileName":"x","resType":3}],"targetDir":target_text}),
            json!({"items":[{"fileId":"f","resType":1}],"targetDir":target_text}),
            json!({"items":[{"fileId":"","fileName":"x","resType":1}],"targetDir":target_text}),
            json!({"items":[],"targetDir":target_text}),
            json!({"targetDir":target_text}),
        ] {
            let response = request(
                addr,
                "POST",
                "/api/batch-download-task",
                &[],
                Some(&bad.to_string()),
            )
            .await;
            assert_eq!(response.status, 200, "body {bad}");
            assert_eq!(response.json()["success"], json!(true), "body {bad}");
            assert_eq!(response.json()["queuedCount"], json!(0), "body {bad}");
            assert_eq!(response.json()["skippedCount"], json!(0), "body {bad}");
            assert_eq!(response.json()["taskIds"], json!([]), "body {bad}");
            assert_eq!(
                response.json()["expandingFolders"],
                json!(false),
                "body {bad}"
            );
        }

        let folder = json!({
            "items":[{"fileId":"dir-1","fileName":"Movies","resType":2}],
            "targetDir": target_text,
            "conflictPolicy": "skip"
        });
        let response = request(
            addr,
            "POST",
            "/api/batch-download-task",
            &[],
            Some(&folder.to_string()),
        )
        .await;
        assert_eq!(response.status, 400);
        assert_eq!(response.json()["error"], json!("云端客户端不可用"));

        let file = json!({
            "items":[{"fileId":"f","fileName":"one.bin","resType":1,"fileSize":5}],
            "targetDir": target_text
        });
        let response = request(
            addr,
            "POST",
            "/api/batch-download-task",
            &[],
            Some(&file.to_string()),
        )
        .await;
        assert_eq!(response.status, 200, "{}", response.text());
        assert_eq!(response.json()["queuedCount"], json!(1));
        assert_eq!(response.json()["expandingFolders"], json!(false));
        // D46/G-03R: unknown conflictPolicy falls back to overwrite instead of 400.
        let unknown_policy = json!({
            "items":[{"fileId":"f2","fileName":"two.bin","resType":1,"fileSize":5}],
            "targetDir": target_text,
            "conflictPolicy":"bogus"
        });
        let response = request(
            addr,
            "POST",
            "/api/batch-download-task",
            &[],
            Some(&unknown_policy.to_string()),
        )
        .await;
        assert_eq!(response.status, 200, "{}", response.text());
        assert_eq!(response.json()["queuedCount"], json!(1));
        fs::remove_dir_all(&dir).unwrap();
    }
    #[tokio::test]
    async fn d46_web_auth_throttles_per_source_logs_and_rejects_non_string_passwords() {
        let (dir, store) = temp_config(
            "d46-auth",
            Some(json!({
                "web_password_hash": auth::hash_password("pass-1234"),
                "web_session_secret": "s".repeat(64)
            })),
        );
        let state = test_state(store);
        let addr = spawn_routes(state.clone()).await;

        // Source A fails 5 times -> 429 only for A.
        for _ in 0..5 {
            let failed = request(
                addr,
                "POST",
                "/api/web-auth/login",
                &[("X-Forwarded-For", "10.0.0.7")],
                Some(r#"{"password":"wrong"}"#),
            )
            .await;
            assert_eq!(failed.status, 401);
        }
        let blocked = request(
            addr,
            "POST",
            "/api/web-auth/login",
            &[("X-Forwarded-For", "10.0.0.7")],
            Some(r#"{"password":"pass-1234"}"#),
        )
        .await;
        assert_eq!(blocked.status, 429);
        // Source B is unaffected and can log in.
        let other = request(
            addr,
            "POST",
            "/api/web-auth/login",
            &[("X-Forwarded-For", "10.0.0.8")],
            Some(r#"{"password":"wrong"}"#),
        )
        .await;
        assert_eq!(other.status, 401);
        let ok = request(
            addr,
            "POST",
            "/api/web-auth/login",
            &[("X-Forwarded-For", "10.0.0.8")],
            Some(r#"{"password":"pass-1234"}"#),
        )
        .await;
        assert_eq!(ok.status, 200);
        let token = ok.json()["session_token"].as_str().unwrap().to_string();

        // G-14: non-string password fields are 400 and never disable the password.
        let before = lock_config(&state).data()["web_password_hash"].clone();
        for body in [
            json!({"new_password": 1234, "current_password": "pass-1234"}),
            json!({"new_password": false, "current_password": "pass-1234"}),
            json!({"new_password": ["a", "b"], "current_password": "pass-1234"}),
            json!({"new_password": "new-password", "current_password": 1234}),
            json!({"new_password": "new-password", "current_password": true}),
        ] {
            let rejected = request(
                addr,
                "POST",
                "/api/web-auth/password",
                &[("X-Web-Session", &token)],
                Some(&body.to_string()),
            )
            .await;
            assert_eq!(rejected.status, 400, "body {body}");
            assert_eq!(rejected.json()["code"], json!(400), "body {body}");
            assert_eq!(
                lock_config(&state).data()["web_password_hash"],
                before,
                "password hash must stay unchanged for {body}"
            );
        }

        // Logs contain success/failure audit lines with the real source IPs.
        let logs = state
            .logs
            .get_logs(Some("system"), None, Some("来源 IP"), 100, 0);
        let messages: Vec<String> = logs["logs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["message"].as_str().unwrap().to_string())
            .collect();
        assert!(
            messages
                .iter()
                .any(|m| m.contains("验证失败") && m.contains("10.0.0.7")),
            "{messages:?}"
        );
        assert!(
            messages
                .iter()
                .any(|m| m.contains("验证通过") && m.contains("10.0.0.8")),
            "{messages:?}"
        );
        // Never log the password itself.
        assert!(!state.logs.export_text().contains("pass-1234"));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn d46_effective_download_dir_prefers_existing_config_and_use_aria2_probe() {
        let (dir, mut store) = temp_config("d46-dir", None);
        let configured = dir.join("custom-downloads");
        fs::create_dir_all(&configured).unwrap();
        let configured_text = configured.to_string_lossy().replace('\\', "/");
        let mut updates = Map::new();
        updates.insert("download_dir".into(), json!(configured_text.clone()));
        store.update(updates).unwrap();
        let payload = settings_payload_with_aria2(&store, true);
        assert_eq!(payload["download_dir"], json!(configured_text));
        // G-17: runtime probe gates `use_aria2` even when config defaults true.
        assert_eq!(payload["use_aria2"], json!(true));
        assert_eq!(
            settings_payload_with_aria2(&store, false)["use_aria2"],
            json!(false)
        );

        // Missing configured dir falls through to the three-step probe
        // (`~/Downloads/光鸭网盘` on this non-fnOS test host).
        let mut updates = Map::new();
        updates.insert("download_dir".into(), json!("Z:/definitely/missing/d46"));
        store.update(updates).unwrap();
        let fallback = settings_payload_with_aria2(&store, true)["download_dir"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(fallback.ends_with("/光鸭网盘"), "{fallback}");
        assert_ne!(fallback, "Z:/definitely/missing/d46");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn d46_integration_post_rejects_malformed_json_with_bad_request() {
        let (dir, store) = temp_config(
            "d46-integration",
            Some(json!({
                "integration": {"enabled": false}
            })),
        );
        let state = test_state(store);
        let addr = spawn_routes(state).await;
        // Disabled integration answers 404 before body parsing (legacy order).
        let disabled = request(
            addr,
            "POST",
            "/api/integration/jobs",
            &[],
            Some("{not-json"),
        )
        .await;
        assert_eq!(disabled.status, 404);
        assert_eq!(disabled.json()["code"], json!("disabled"));
        fs::remove_dir_all(&dir).unwrap();
    }
    #[test]
    fn d47_profile_version_resolution_prefers_build_injection_and_defaults_to_legacy() {
        assert_eq!(APP_VERSION, "1.2.19");
        assert_eq!(resolve_profile_version(None, None), "1.2.19");
        assert_eq!(resolve_profile_version(Some("  "), None), "1.2.19");
        assert_eq!(resolve_profile_version(None, Some(" 1.3.2 ")), "1.3.2");
        assert_eq!(
            resolve_profile_version(Some("1.3.2"), Some("9.9.9")),
            "1.3.2",
            "compile-time packaging injection wins over a runtime environment value"
        );
        assert_eq!(resolve_profile_version(Some(""), Some("1.3.2")), "1.3.2");
        assert!(!runtime_profile_version().is_empty());
    }

    #[test]
    fn d47_init_log_message_uses_profile_version_without_legacy_dual_display() {
        assert_eq!(
            init_log_message("1.3.2"),
            "🚀 光鸭网盘客户端核心引擎初始化 (版本: 1.3.2)"
        );
        assert!(!init_log_message("1.3.2").contains("1.2.19"));
        assert_eq!(
            init_log_message(APP_VERSION),
            "🚀 光鸭网盘客户端核心引擎初始化 (版本: 1.2.19)",
            "no-injection legacy startup log contract stays intact"
        );
    }

    #[test]
    fn d47_settings_payload_reports_injected_profile_version() {
        let (dir, store) = temp_config("d47-version", None);
        let legacy = settings_payload_with_version(&store, false, APP_VERSION);
        assert_eq!(legacy["version"], json!("1.2.19"));
        let injected = settings_payload_with_version(&store, false, "1.3.2");
        assert_eq!(injected["version"], json!("1.3.2"));
        assert!(!injected.to_string().contains("1.2.19"));
        assert_eq!(
            settings_payload(&store)["version"],
            json!(runtime_profile_version())
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    async fn d52_wait_transfer_counts(
        queue: &crate::transfers::TransferQueue,
        active: usize,
        pending: usize,
    ) {
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            loop {
                let snapshot = queue.snapshot();
                let rows = snapshot.as_object().unwrap();
                let current_active = rows
                    .values()
                    .filter(|t| matches!(t["status"].as_str(), Some("getting_url" | "downloading")))
                    .count();
                let current_pending = rows.values().filter(|t| t["status"] == "pending").count();
                if current_active == active && current_pending == pending {
                    return;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap_or_else(|_| {
            panic!(
                "expected active={active} pending={pending}, snapshot={}",
                queue.snapshot()
            )
        });
    }

    #[tokio::test]
    async fn d52_settings_post_updates_live_scheduler_slots_and_refills_pending() {
        use tokio::sync::Semaphore;
        let (dir, store) = temp_config(
            "d52-settings",
            Some(json!({
                "web_session_secret": "s".repeat(64),
                "max_concurrent_downloads": 2
            })),
        );
        let config = Arc::new(Mutex::new(store));
        let queue = Arc::new(crate::transfers::TransferQueue::new());
        let gate = Arc::new(Semaphore::new(0));
        let resolve_gate = gate.clone();
        let transfers = Scheduler::new(queue.clone(), 2, move |_| {
            let gate = resolve_gate.clone();
            async move {
                let Ok(permit) = gate.acquire_owned().await else {
                    return None;
                };
                permit.forget();
                Some(String::new())
            }
        });
        let logs = LogStore::with_log_dir(&dir);
        let state = Arc::new(AppState {
            config,
            auth: Mutex::new(AuthRuntime::new()),
            integration: IntegrationRuntime::new(),
            transfers,
            cloud: None,
            update_gate: tokio::sync::Mutex::new(()),
            logs,
        });
        let addr = spawn_routes(state.clone()).await;
        let target = dir.join("downloads");
        fs::create_dir_all(&target).unwrap();
        let target_text = target.to_string_lossy().replace('\\', "/");
        for i in 0..5 {
            state
                .transfers
                .enqueue(&format!("f{i}"), &format!("f{i}"), &target_text, 8);
        }
        d52_wait_transfer_counts(&queue, 2, 3).await;
        assert_eq!(state.transfers.max_concurrent(), 2);

        let saved = request(
            addr,
            "POST",
            "/api/settings",
            &[],
            Some(r#"{"max_concurrent_downloads": 4}"#),
        )
        .await;
        assert_eq!(saved.status, 200);
        assert_eq!(saved.json()["max_concurrent_downloads"], json!(4));
        assert_eq!(state.transfers.max_concurrent(), 4);
        d52_wait_transfer_counts(&queue, 4, 1).await;

        let persisted: Value =
            serde_json::from_str(&fs::read_to_string(dir.join("config.json")).unwrap()).unwrap();
        assert_eq!(persisted["max_concurrent_downloads"], json!(4));

        // Lowering through the same HTTP route never kills the 4 active tasks
        // and keeps the last pending task waiting.
        let lowered = request(
            addr,
            "POST",
            "/api/settings",
            &[],
            Some(r#"{"max_concurrent_downloads": 1}"#),
        )
        .await;
        assert_eq!(lowered.status, 200);
        assert_eq!(lowered.json()["max_concurrent_downloads"], json!(1));
        assert_eq!(state.transfers.max_concurrent(), 1);
        d52_wait_transfer_counts(&queue, 4, 1).await;
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn d53_download_connections_defaults_clamps_and_keeps_legacy_fields() {
        let cases: Vec<(Option<Value>, u64)> = vec![
            (None, 0),
            (Some(json!(0)), 0),
            (Some(json!(-5)), 0),
            (Some(json!("")), 0),
            (Some(json!("abc")), 0),
            (Some(json!(null)), 0),
            (Some(json!(true)), 0),
            (Some(json!(1)), 1),
            (Some(json!("2")), 2),
            (Some(json!(4)), 4),
            (Some(json!(16)), 16),
            (Some(json!(17)), 16),
            (Some(json!("99999")), 16),
        ];
        for (stored, expected) in cases {
            let dir = std::env::temp_dir().join(format!(
                "gyp-d53-conn-{}-{}",
                std::process::id(),
                SEQ.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            let path = dir.join("config.json");
            let mut stored_value = json!({});
            if let Some(value) = stored.clone() {
                stored_value["download_connections"] = value;
            }
            fs::write(&path, serde_json::to_string_pretty(&stored_value).unwrap()).unwrap();
            let store = ConfigStore::initialize(path).unwrap();
            let payload = settings_payload_with_aria2(&store, false);
            assert_eq!(
                payload["download_connections"],
                json!(expected),
                "stored={stored_value}"
            );
            // D50 buffer and the legacy 11 fields stay present and unchanged.
            assert_eq!(payload["download_buffer_kb"], json!(512));
            for key in [
                "download_dir",
                "max_concurrent_downloads",
                "max_concurrent_uploads",
                "file_page_size",
                "download_limit_kbps",
                "upload_limit_kbps",
                "use_aria2",
                "web_password_enabled",
                "config_path",
                "version",
                "github_url",
            ] {
                assert!(payload.get(key).is_some(), "missing legacy field {key}");
            }
            fs::remove_dir_all(&dir).unwrap();
        }
    }

    #[test]
    fn d53_apply_settings_persists_and_normalizes_download_connections() {
        let (dir, mut store) = temp_config(
            "d53-apply",
            Some(json!({
                "web_session_secret": "s".repeat(64),
                "download_limit_kbps": 100,
                "download_buffer_kb": 1024
            })),
        );
        for (sent, expected) in [
            (json!(0), 0),
            (json!(1), 1),
            (json!(4), 4),
            (json!("8"), 8),
            (json!(16), 16),
            (json!(99), 16),
            (json!(-2), 0),
            (json!("bad"), 0),
            (json!(true), 0),
        ] {
            let mut body = Map::new();
            body.insert("download_connections".into(), sent.clone());
            apply_settings(&mut store, &body).unwrap();
            let saved: Value =
                serde_json::from_str(&fs::read_to_string(store.path()).unwrap()).unwrap();
            assert_eq!(
                saved["download_connections"],
                json!(expected),
                "posted={sent}"
            );
            assert_eq!(
                settings_payload(&store)["download_connections"],
                json!(expected)
            );
            // Unrelated settings keep their values.
            assert_eq!(saved["download_limit_kbps"], json!(100));
            assert_eq!(saved["download_buffer_kb"], json!(1024));
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn d53_settings_route_exposes_and_persists_download_connections() {
        let (dir, store) = temp_config(
            "d53-route",
            Some(json!({"web_session_secret": "s".repeat(64)})),
        );
        let state = test_state(store);
        let addr = spawn_routes(state).await;
        let settings = request(addr, "GET", "/api/settings", &[], None).await;
        assert_eq!(settings.status, 200);
        assert_eq!(settings.json()["download_connections"], json!(0));
        let saved = request(
            addr,
            "POST",
            "/api/settings",
            &[],
            Some(r#"{"download_connections": 4}"#),
        )
        .await;
        assert_eq!(saved.status, 200);
        assert_eq!(saved.json()["download_connections"], json!(4));
        let after = request(addr, "GET", "/api/settings", &[], None).await;
        assert_eq!(after.json()["download_connections"], json!(4));
        let persisted: Value =
            serde_json::from_str(&fs::read_to_string(dir.join("config.json")).unwrap()).unwrap();
        assert_eq!(persisted["download_connections"], json!(4));
        // Out-of-range values are normalized on the same route.
        let clamped = request(
            addr,
            "POST",
            "/api/settings",
            &[],
            Some(r#"{"download_connections": 99}"#),
        )
        .await;
        assert_eq!(clamped.json()["download_connections"], json!(16));
        let fallback = request(
            addr,
            "POST",
            "/api/settings",
            &[],
            Some(r#"{"download_connections": -3}"#),
        )
        .await;
        assert_eq!(fallback.json()["download_connections"], json!(0));
        fs::remove_dir_all(&dir).unwrap();
    }
    #[tokio::test]
    async fn d58_pause_resume_routes_auth_idempotent_and_summary_excludes_paused() {
        let (dir, store) = temp_config(
            "d58-pause-routes",
            Some(json!({
                "web_password_hash": auth::hash_password("d58-pause-pass"),
                "web_session_secret": "s".repeat(64)
            })),
        );
        let config = Arc::new(Mutex::new(store));
        let target = dir.to_string_lossy().replace('\\', "/");
        let queue = Arc::new(crate::transfers::TransferQueue::new());
        let task_id = queue.enqueue("f-d58-route", "paused.bin", &target, 4096);
        // A resolver that never resolves keeps a resumed task in `getting_url`
        // instead of failing with DOWNLOAD_URL_MISSING.
        let transfers = Scheduler::new(queue.clone(), 1, move |_| async move {
            std::future::pending::<Option<String>>().await
        });
        let logs = LogStore::with_log_dir(&dir);
        let state = Arc::new(AppState {
            config,
            auth: Mutex::new(AuthRuntime::new()),
            integration: IntegrationRuntime::new(),
            transfers,
            cloud: None,
            update_gate: tokio::sync::Mutex::new(()),
            logs,
        });
        let addr = spawn_routes(state).await;

        // Auth and body error shapes follow the existing control routes.
        for path in ["/api/transfers/pause", "/api/transfers/resume"] {
            let denied = request(
                addr,
                "POST",
                path,
                &[],
                Some(&json!({"taskId": task_id}).to_string()),
            )
            .await;
            assert_eq!(denied.status, 401);
            assert_eq!(
                denied.json(),
                json!({"error": "需要验证 Web 访问密码", "web_auth_required": true})
            );
        }
        let login = request(
            addr,
            "POST",
            "/api/web-auth/login",
            &[],
            Some(r#"{"password":"d58-pause-pass"}"#),
        )
        .await;
        assert_eq!(login.status, 200);
        let token = login.json()["session_token"].as_str().unwrap().to_string();
        let invalid = request(
            addr,
            "POST",
            "/api/transfers/pause",
            &[("X-Web-Session", &token)],
            Some("not-json"),
        )
        .await;
        assert_eq!(invalid.status, 400);
        assert_eq!(invalid.json(), json!({"error": "请求格式无效"}));

        // Pause a queued task: idempotent success, paused snapshot fields.
        let paused = request(
            addr,
            "POST",
            "/api/transfers/pause",
            &[("X-Web-Session", &token)],
            Some(&json!({"taskId": task_id}).to_string()),
        )
        .await;
        assert_eq!(paused.status, 200);
        assert_eq!(paused.json(), json!({"success": true}));
        let again = request(
            addr,
            "POST",
            "/api/transfers/pause",
            &[("X-Web-Session", &token)],
            Some(&json!({"taskId": task_id}).to_string()),
        )
        .await;
        assert_eq!(again.json(), json!({"success": true}));
        let listed = request(
            addr,
            "GET",
            "/api/transfers",
            &[("X-Web-Session", &token)],
            None,
        )
        .await;
        assert_eq!(listed.status, 200);
        let task = &listed.json()[task_id.as_str()];
        assert_eq!(task["status"], json!("paused"));
        assert_eq!(task["speed"], json!("已暂停"));
        assert_eq!(task["speedBytes"], json!(0.0));
        assert_eq!(task["eta"], json!("--"));
        assert!(task["error"].is_null());

        // Paused tasks never contribute download speed or remaining bytes.
        let summary = request(
            addr,
            "GET",
            "/api/transfers/summary",
            &[("X-Web-Session", &token)],
            None,
        )
        .await;
        assert_eq!(summary.status, 200);
        assert_eq!(summary.json()["downloadBytes"], json!(0));
        assert_eq!(summary.json()["downloadSpeed"], json!("0 KB/s"));
        assert_eq!(summary.json()["remainingBytes"], json!(0));
        assert_eq!(summary.json()["etaText"], json!("当前无进行中的任务"));

        // Unknown ids answer success:false; resume is idempotent and requeues.
        let missing = request(
            addr,
            "POST",
            "/api/transfers/pause",
            &[("X-Web-Session", &token)],
            Some(r#"{"taskId":"missing-task"}"#),
        )
        .await;
        assert_eq!(missing.json(), json!({"success": false}));
        let resumed = request(
            addr,
            "POST",
            "/api/transfers/resume",
            &[("X-Web-Session", &token)],
            Some(&json!({"taskId": task_id}).to_string()),
        )
        .await;
        assert_eq!(resumed.status, 200);
        assert_eq!(resumed.json(), json!({"success": true}));
        let resumed_again = request(
            addr,
            "POST",
            "/api/transfers/resume",
            &[("X-Web-Session", &token)],
            Some(&json!({"taskId": task_id}).to_string()),
        )
        .await;
        assert_eq!(resumed_again.json(), json!({"success": true}));
        let after = request(
            addr,
            "GET",
            "/api/transfers",
            &[("X-Web-Session", &token)],
            None,
        )
        .await;
        assert_eq!(
            after.json()[task_id.as_str()]["status"],
            json!("getting_url")
        );
        // pause-all / resume-all report how many tasks transitioned.
        let pause_all = request(
            addr,
            "POST",
            "/api/transfers/pause-all",
            &[("X-Web-Session", &token)],
            None,
        )
        .await;
        assert_eq!(pause_all.status, 200);
        assert_eq!(pause_all.json(), json!({"success": true, "paused": 1}));
        let resume_all = request(
            addr,
            "POST",
            "/api/transfers/resume-all",
            &[("X-Web-Session", &token)],
            None,
        )
        .await;
        assert_eq!(resume_all.json(), json!({"success": true, "resumed": 1}));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn pairing_approval_job_credential_revoke_and_legacy_token_flow() {
        let password_hash = auth::hash_password("admin-pass");
        let secret = "s".repeat(64);
        let (dir, mut store) = temp_config(
            "pair-flow",
            Some(json!({
                "web_password_hash": password_hash,
                "web_session_secret": secret,
                "integration": {
                    "enabled": true,
                    "token_hash": "pbkdf2_sha256$aa$bb",
                    "allowed_roots": ["/tmp/legacy-root"],
                    "stability_seconds": 0,
                    "reconcile_interval_seconds": 60
                }
            })),
        );
        let media = dir.join("media");
        let approved = media.join("11");
        fs::create_dir_all(&approved).unwrap();
        let outside = dir.join("outside");
        fs::create_dir_all(&outside).unwrap();
        let approved_text = approved.to_string_lossy().replace('\\', "/");
        let outside_text = outside.to_string_lossy().replace('\\', "/");
        let mut updates = Map::new();
        updates.insert(
            "download_dir".into(),
            json!(media.to_string_lossy().replace('\\', "/")),
        );
        store.update(updates).unwrap();
        let state = test_state(store);
        initialize_integration(state.clone()).await;
        let addr = spawn_routes(state).await;
        let session = auth::issue_session_token(&secret, &password_hash, auth::now_secs(), 3600);

        // Legacy config migration removed token_hash/allowed_roots and the old
        // handwritten token cannot reach any job endpoint.
        let legacy = request(
            addr,
            "POST",
            "/api/integration/jobs",
            &[("X-Integration-Token", "legacy-manual-token")],
            Some(r#"{"magnet":"magnet:?xt=urn:btih:0123456789ABCDEF0123456789ABCDEF01234567"}"#),
        )
        .await;
        assert_eq!(legacy.status, 401);
        assert_eq!(legacy.json()["code"], json!("unauthorized"));

        // Public pairing request creation.
        let created = request(
            addr,
            "POST",
            "/api/integration/pair/requests",
            &[],
            Some(
                &json!({
                    "client_name": "JavSP",
                    "client_version": "2.0.0",
                    "proposed_dir": approved_text,
                })
                .to_string(),
            ),
        )
        .await;
        assert_eq!(created.status, 200);
        let created_json = created.json();
        let request_id = created_json["request_id"].as_str().unwrap().to_string();
        let poll_token = created_json["poll_token"].as_str().unwrap().to_string();
        assert!(request_id.starts_with("pair-"));
        assert_eq!(poll_token.len(), 64);
        assert!(created_json["expires_at"].is_number());

        // Admin endpoints require the Web admin session.
        let no_auth_list = request(addr, "GET", "/api/integration/pair/requests", &[], None).await;
        assert_eq!(no_auth_list.status, 401);
        assert_eq!(no_auth_list.json()["web_auth_required"], json!(true));
        let admin_headers = [("X-Web-Session", session.as_str())];
        let pending = request(
            addr,
            "GET",
            "/api/integration/pair/requests",
            &admin_headers,
            None,
        )
        .await;
        assert_eq!(pending.status, 200);
        let pending_json = pending.json();
        assert_eq!(pending_json["requests"].as_array().unwrap().len(), 1);
        assert_eq!(
            pending_json["requests"][0]["proposed_dir"],
            json!(approved_text)
        );
        assert!(pending.json().to_string().contains("source_ip"));
        assert!(!pending.text().contains(&poll_token));
        assert_eq!(pending_json["requests"][0]["status"], json!("pending"));

        let approve_path = format!("/api/integration/pair/requests/{request_id}/approve");
        let no_auth_approve = request(addr, "POST", &approve_path, &[], None).await;
        assert_eq!(no_auth_approve.status, 401);
        let approved_reply = request(addr, "POST", &approve_path, &admin_headers, None).await;
        assert_eq!(approved_reply.status, 200);
        assert_eq!(approved_reply.json()["approved_dir"], json!(approved_text));

        // Wrong pair token cannot poll the approved request.
        let poll_path = format!("/api/integration/pair/requests/{request_id}");
        let wrong = request(
            addr,
            "GET",
            &poll_path,
            &[("X-Pair-Token", "wrong-token")],
            None,
        )
        .await;
        assert_eq!(wrong.status, 403);
        let polled = request(
            addr,
            "GET",
            &poll_path,
            &[("X-Pair-Token", poll_token.as_str())],
            None,
        )
        .await;
        assert_eq!(polled.status, 200);
        let polled_json = polled.json();
        assert_eq!(polled_json["status"], json!("approved"));
        assert_eq!(polled_json["approved_dir"], json!(approved_text));
        let client_id = polled_json["client_id"].as_str().unwrap().to_string();
        let credential = polled_json["credential"].as_str().unwrap().to_string();
        assert_eq!(credential.len(), 64);
        let again = request(
            addr,
            "GET",
            &poll_path,
            &[("X-Pair-Token", poll_token.as_str())],
            None,
        )
        .await;
        assert_eq!(again.status, 410);
        assert_eq!(again.json()["code"], json!("consumed"));

        // Credential authenticates health/jobs but is never echoed by admin APIs.
        let health = request(
            addr,
            "GET",
            "/api/integration/health",
            &[("X-Integration-Token", credential.as_str())],
            None,
        )
        .await;
        assert_eq!(health.status, 200);
        assert_eq!(health.json()["clients_count"], json!(1));
        assert!(health.json().get("allowed_roots_count").is_none());
        let clients = request(
            addr,
            "GET",
            "/api/integration/clients",
            &admin_headers,
            None,
        )
        .await;
        assert_eq!(clients.status, 200);
        let clients_json = clients.json();
        assert_eq!(clients_json["clients"].as_array().unwrap().len(), 1);
        assert_eq!(clients_json["clients"][0]["client_id"], json!(client_id));
        assert!(!clients.text().contains(&credential));
        assert!(!clients.text().contains("credential_hash"));

        // Out-of-scope target_dir from a paired client is rejected before cloud.
        let denied = request(
            addr,
            "POST",
            "/api/integration/jobs",
            &[("X-Integration-Token", credential.as_str())],
            Some(
                &json!({
                    "magnet": "magnet:?xt=urn:btih:0123456789ABCDEF0123456789ABCDEF01234567",
                    "target_dir": outside_text,
                    "auto_download": false,
                })
                .to_string(),
            ),
        )
        .await;
        assert_eq!(denied.status, 403);
        assert_eq!(denied.json()["code"], json!("forbidden"));

        // Revocation immediately invalidates the credential (401).
        let revoked = request(
            addr,
            "DELETE",
            &format!("/api/integration/clients/{client_id}"),
            &admin_headers,
            None,
        )
        .await;
        assert_eq!(revoked.status, 200);
        let after_revoke = request(
            addr,
            "GET",
            "/api/integration/health",
            &[("X-Integration-Token", credential.as_str())],
            None,
        )
        .await;
        assert_eq!(after_revoke.status, 401);
        let jobs_after_revoke = request(
            addr,
            "GET",
            "/api/integration/jobs",
            &[("X-Integration-Token", credential.as_str())],
            None,
        )
        .await;
        assert_eq!(jobs_after_revoke.status, 401);
        let clients_after = request(
            addr,
            "GET",
            "/api/integration/clients",
            &admin_headers,
            None,
        )
        .await;
        assert_eq!(clients_after.json()["clients"].as_array().unwrap().len(), 0);

        let jobs_file = fs::read_to_string(dir.join("integration_clients.json")).unwrap();
        assert!(!jobs_file.contains(&credential));
        assert!(!jobs_file.contains(&poll_token));
        fs::remove_dir_all(&dir).unwrap();
    }
    #[tokio::test]
    async fn pairing_client_self_revoke_auth_isolation_and_restart() {
        let (dir, mut store) = temp_config(
            "self-revoke",
            Some(json!({
                "integration": {
                    "enabled": true,
                    "stability_seconds": 0,
                    "reconcile_interval_seconds": 60
                }
            })),
        );
        let media = dir.join("media");
        let dir_a = media.join("11");
        let dir_b = media.join("12");
        fs::create_dir_all(&dir_a).unwrap();
        fs::create_dir_all(&dir_b).unwrap();
        let mut updates = Map::new();
        updates.insert(
            "download_dir".into(),
            json!(media.to_string_lossy().replace('\\', "/")),
        );
        store.update(updates).unwrap();
        let state = test_state(store);
        initialize_integration(state.clone()).await;
        let addr = spawn_routes(state).await;

        async fn pair_client(addr: SocketAddr, proposed_dir: &str) -> (String, String) {
            let created = request(
                addr,
                "POST",
                "/api/integration/pair/requests",
                &[],
                Some(
                    &json!({
                        "client_name": "JavSP",
                        "client_version": "2.0.0",
                        "proposed_dir": proposed_dir,
                    })
                    .to_string(),
                ),
            )
            .await;
            assert_eq!(created.status, 200);
            let request_id = created.json()["request_id"].as_str().unwrap().to_string();
            let poll_token = created.json()["poll_token"].as_str().unwrap().to_string();
            let approved = request(
                addr,
                "POST",
                &format!("/api/integration/pair/requests/{request_id}/approve"),
                &[],
                Some("{}"),
            )
            .await;
            assert_eq!(approved.status, 200);
            let polled = request(
                addr,
                "GET",
                &format!("/api/integration/pair/requests/{request_id}"),
                &[("X-Pair-Token", poll_token.as_str())],
                None,
            )
            .await;
            assert_eq!(polled.status, 200);
            (
                polled.json()["client_id"].as_str().unwrap().to_string(),
                polled.json()["credential"].as_str().unwrap().to_string(),
            )
        }

        let dir_a_text = dir_a.to_string_lossy().replace('\\', "/");
        let dir_b_text = dir_b.to_string_lossy().replace('\\', "/");
        let (client_a, credential_a) = pair_client(addr, &dir_a_text).await;
        let (client_b, credential_b) = pair_client(addr, &dir_b_text).await;
        assert_ne!(client_a, client_b);

        // No credential: an admin session header alone is NOT accepted and
        // missing/wrong integration tokens are rejected with 401.
        let session_only = request(
            addr,
            "DELETE",
            "/api/integration/clients/self",
            &[("X-Web-Session", "not-a-real-session")],
            None,
        )
        .await;
        assert_eq!(session_only.status, 401);
        let no_token = request(
            addr,
            "POST",
            "/api/integration/clients/self/revoke",
            &[("X-Web-Session", "not-a-real-session")],
            None,
        )
        .await;
        assert_eq!(no_token.status, 401);
        let wrong_token = request(
            addr,
            "POST",
            "/api/integration/clients/self/revoke",
            &[("X-Integration-Token", "wrong-credential")],
            None,
        )
        .await;
        assert_eq!(wrong_token.status, 401);

        // A's self-revoke cannot revoke B even when a foreign client_id is
        // supplied in the body; it only revokes the authenticated caller.
        let self_revoked = request(
            addr,
            "POST",
            "/api/integration/clients/self/revoke",
            &[("X-Integration-Token", credential_a.as_str())],
            Some(&json!({"client_id": client_b}).to_string()),
        )
        .await;
        assert_eq!(self_revoked.status, 200);
        let revoked_json = self_revoked.json();
        assert_eq!(revoked_json["success"], json!(true));
        assert_eq!(revoked_json["client_id"], json!(client_a));
        assert!(!self_revoked.text().contains(&credential_a));
        assert!(!self_revoked.text().contains(&credential_b));

        for (method, path) in [
            ("GET", "/api/integration/health"),
            ("GET", "/api/integration/jobs"),
            ("POST", "/api/integration/clients/self/revoke"),
        ] {
            let denied = request(
                addr,
                method,
                path,
                &[("X-Integration-Token", credential_a.as_str())],
                None,
            )
            .await;
            assert_eq!(denied.status, 401, "{method} {path} after self revoke");
        }
        let still_b = request(
            addr,
            "GET",
            "/api/integration/health",
            &[("X-Integration-Token", credential_b.as_str())],
            None,
        )
        .await;
        assert_eq!(still_b.status, 200);
        assert_eq!(still_b.json()["clients_count"], json!(1));
        let clients = request(addr, "GET", "/api/integration/clients", &[], None).await;
        assert_eq!(clients.status, 200);
        let clients_json = clients.json();
        assert_eq!(clients_json["clients"].as_array().unwrap().len(), 1);
        assert_eq!(clients_json["clients"][0]["client_id"], json!(client_b));
        assert!(!clients.text().contains(&credential_a));
        assert!(!clients.text().contains(&credential_b));

        // Restart from the same config/client store: revoked A stays rejected,
        // connected B remains valid and listed.
        let store2 = ConfigStore::initialize(dir.join("config.json")).unwrap();
        let state2 = test_state(store2);
        initialize_integration(state2.clone()).await;
        let addr2 = spawn_routes(state2).await;
        let a_after_restart = request(
            addr2,
            "GET",
            "/api/integration/health",
            &[("X-Integration-Token", credential_a.as_str())],
            None,
        )
        .await;
        assert_eq!(a_after_restart.status, 401);
        let b_after_restart = request(
            addr2,
            "GET",
            "/api/integration/health",
            &[("X-Integration-Token", credential_b.as_str())],
            None,
        )
        .await;
        assert_eq!(b_after_restart.status, 200);
        let clients2 = request(addr2, "GET", "/api/integration/clients", &[], None).await;
        assert_eq!(clients2.json()["clients"].as_array().unwrap().len(), 1);
        assert_eq!(clients2.json()["clients"][0]["client_id"], json!(client_b));

        // DELETE /clients/self self-revokes B as well.
        let b_self_revoked = request(
            addr2,
            "DELETE",
            "/api/integration/clients/self",
            &[("X-Integration-Token", credential_b.as_str())],
            None,
        )
        .await;
        assert_eq!(b_self_revoked.status, 200);
        assert_eq!(b_self_revoked.json()["client_id"], json!(client_b));
        let b_after = request(
            addr2,
            "GET",
            "/api/integration/health",
            &[("X-Integration-Token", credential_b.as_str())],
            None,
        )
        .await;
        assert_eq!(b_after.status, 401);
        let clients3 = request(addr2, "GET", "/api/integration/clients", &[], None).await;
        assert_eq!(clients3.json()["clients"].as_array().unwrap().len(), 0);

        let clients_file = fs::read_to_string(dir.join("integration_clients.json")).unwrap();
        assert!(!clients_file.contains(&credential_a));
        assert!(!clients_file.contains(&credential_b));
        assert!(clients_file.contains("revoked_at"));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn d74_integration_config_auth_strict_boolean_and_preservation() {
        let password_hash = auth::hash_password("admin-pass");
        let secret = "s".repeat(64);
        let (dir, store) = temp_config(
            "d74-config-auth",
            Some(json!({
                "web_password_hash": password_hash,
                "web_session_secret": secret,
                "download_dir": "/data/downloads",
                "integration": {
                    "enabled": false,
                    "stability_seconds": 11,
                    "max_attempts": 4,
                    "reconcile_interval_seconds": 60,
                    "jobs_file": "/tmp/d74-custom-jobs.json",
                    "future_field": {"keep": true}
                }
            })),
        );
        let state = test_state(store);
        initialize_integration(state.clone()).await;
        let addr = spawn_routes(state).await;
        let session = auth::issue_session_token(&secret, &password_hash, auth::now_secs(), 3600);
        let auth_header = [("X-Web-Session", session.as_str())];

        let unauth_get = request(addr, "GET", "/api/integration-config", &[], None).await;
        assert_eq!(unauth_get.status, 401);
        let unauth_post = request(
            addr,
            "POST",
            "/api/integration-config",
            &[],
            Some(r#"{"enabled":true}"#),
        )
        .await;
        assert_eq!(unauth_post.status, 401);

        let get = request(addr, "GET", "/api/integration-config", &auth_header, None).await;
        assert_eq!(get.status, 200);
        assert_eq!(get.json(), json!({"enabled": false}));

        for bad in [
            r#"{"enabled":"true"}"#,
            r#"{"enabled":1}"#,
            r#"{"enabled":null}"#,
            r#"{}"#,
            r#"not-json"#,
            r#"[]"#,
        ] {
            let resp = request(
                addr,
                "POST",
                "/api/integration-config",
                &auth_header,
                Some(bad),
            )
            .await;
            assert_eq!(resp.status, 400, "body={bad}");
            let stored: Value =
                serde_json::from_str(&fs::read_to_string(dir.join("config.json")).unwrap())
                    .unwrap();
            assert_eq!(stored["integration"]["enabled"], json!(false), "body={bad}");
        }

        let enable = request(
            addr,
            "POST",
            "/api/integration-config",
            &auth_header,
            Some(r#"{"enabled":true}"#),
        )
        .await;
        assert_eq!(enable.status, 200);
        assert_eq!(enable.json(), json!({"success": true, "enabled": true}));
        let stored: Value =
            serde_json::from_str(&fs::read_to_string(dir.join("config.json")).unwrap()).unwrap();
        let integration = stored["integration"].as_object().unwrap();
        assert_eq!(integration.get("enabled"), Some(&json!(true)));
        assert_eq!(integration.get("stability_seconds"), Some(&json!(11)));
        assert_eq!(integration.get("max_attempts"), Some(&json!(4)));
        assert_eq!(
            integration.get("reconcile_interval_seconds"),
            Some(&json!(60))
        );
        assert_eq!(
            integration.get("jobs_file"),
            Some(&json!("/tmp/d74-custom-jobs.json"))
        );
        assert_eq!(
            integration.get("future_field"),
            Some(&json!({"keep": true}))
        );
        let get2 = request(addr, "GET", "/api/integration-config", &auth_header, None).await;
        assert_eq!(get2.json(), json!({"enabled": true}));

        let disable = request(
            addr,
            "POST",
            "/api/integration-config",
            &auth_header,
            Some(r#"{"enabled":false}"#),
        )
        .await;
        assert_eq!(disable.status, 200);
        assert_eq!(disable.json(), json!({"success": true, "enabled": false}));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn d74_integration_switch_live_pairing_jobs_and_pending_cleanup() {
        let (dir, mut store) = temp_config(
            "d74-live-switch",
            Some(json!({
                "integration": {
                    "enabled": false,
                    "stability_seconds": 0,
                    "max_attempts": 3,
                    "reconcile_interval_seconds": 60
                }
            })),
        );
        let media = dir.join("media");
        let approved = media.join("11");
        fs::create_dir_all(&approved).unwrap();
        let mut updates = Map::new();
        updates.insert(
            "download_dir".into(),
            json!(media.to_string_lossy().replace('\\', "/")),
        );
        store.update(updates).unwrap();
        let approved_text = approved.to_string_lossy().replace('\\', "/");
        let state = test_state(store);
        initialize_integration(state.clone()).await;
        let addr = spawn_routes(state.clone()).await;

        // Disabled by default: all /api/integration/* routes answer 404 disabled.
        let disabled = request(addr, "GET", "/api/integration/pair/requests", &[], None).await;
        assert_eq!(disabled.status, 404);
        assert_eq!(disabled.json()["code"], json!("disabled"));

        let enable = request(
            addr,
            "POST",
            "/api/integration-config",
            &[],
            Some(r#"{"enabled":true}"#),
        )
        .await;
        assert_eq!(enable.status, 200);
        assert_eq!(enable.json()["enabled"], json!(true));

        // Pair and approve one client.
        let created = request(
            addr,
            "POST",
            "/api/integration/pair/requests",
            &[],
            Some(
                &json!({
                    "client_name": "JavSP",
                    "client_version": "2.1.0",
                    "proposed_dir": approved_text,
                })
                .to_string(),
            ),
        )
        .await;
        assert_eq!(created.status, 200);
        let request_id = created.json()["request_id"].as_str().unwrap().to_string();
        let poll_token = created.json()["poll_token"].as_str().unwrap().to_string();
        let approved_resp = request(
            addr,
            "POST",
            &format!("/api/integration/pair/requests/{request_id}/approve"),
            &[],
            Some(&json!({"approved_dir": approved_text}).to_string()),
        )
        .await;
        assert_eq!(approved_resp.status, 200);
        let polled = request(
            addr,
            "GET",
            &format!("/api/integration/pair/requests/{request_id}"),
            &[("X-Pair-Token", poll_token.as_str())],
            None,
        )
        .await;
        assert_eq!(polled.status, 200);
        let client_id = polled.json()["client_id"].as_str().unwrap().to_string();
        let credential = polled.json()["credential"].as_str().unwrap().to_string();

        // Leave a second pending request to verify it is dropped on disable.
        let pending = request(
            addr,
            "POST",
            "/api/integration/pair/requests",
            &[],
            Some(
                &json!({
                    "client_name": "JavSP-Pending",
                    "client_version": "2.1.0",
                    "proposed_dir": approved_text,
                })
                .to_string(),
            ),
        )
        .await;
        assert_eq!(pending.status, 200);
        let list_before = request(addr, "GET", "/api/integration/pair/requests", &[], None).await;
        assert_eq!(list_before.status, 200);
        assert_eq!(list_before.json()["requests"].as_array().unwrap().len(), 1);

        // Seed a persisted job for the paired client; disable must not delete it.
        let landing = approved.join("gy-d74");
        fs::create_dir_all(&landing).unwrap();
        let jobs = json!({
            "version": 1,
            "jobs": [{
                "job_id": "gy-d74",
                "client_id": client_id,
                "name": "D74 Movie",
                "magnet": "magnet:?xt=urn:btih:0123456789ABCDEF0123456789ABCDEF01234567",
                "target_dir": approved_text,
                "base_dir": approved_text,
                "landing_dir": landing.to_string_lossy().replace('\\', "/"),
                "status": "downloading",
                "cloud_done": true,
                "delivered_files": [{
                    "file_id": "f1",
                    "file_name": "movie.mp4",
                    "size": 10
                }],
                "files": [{
                    "file_id": "f1",
                    "file_name": "movie.mp4",
                    "safe_name": "movie.mp4",
                    "size": 10,
                    "state": "pending",
                    "path": null,
                    "verified_size": 0
                }]
            }]
        });
        let jobs_path = dir.join("integration_jobs.json");
        fs::write(&jobs_path, jobs.to_string()).unwrap();

        let disable = request(
            addr,
            "POST",
            "/api/integration-config",
            &[],
            Some(r#"{"enabled":false}"#),
        )
        .await;
        assert_eq!(disable.status, 200);
        let off = request(addr, "GET", "/api/integration-config", &[], None).await;
        assert_eq!(off.json(), json!({"enabled": false}));
        let off_pair = request(addr, "GET", "/api/integration/pair/requests", &[], None).await;
        assert_eq!(off_pair.status, 404);
        assert_eq!(off_pair.json()["code"], json!("disabled"));
        let off_health = request(
            addr,
            "GET",
            "/api/integration/health",
            &[("X-Integration-Token", credential.as_str())],
            None,
        )
        .await;
        assert_eq!(off_health.status, 404);
        assert_eq!(off_health.json()["code"], json!("disabled"));
        let clients_file = fs::read_to_string(dir.join("integration_clients.json")).unwrap();
        assert!(clients_file.contains(&client_id));
        assert!(fs::read_to_string(&jobs_path).unwrap().contains("gy-d74"));
        let stored: Value =
            serde_json::from_str(&fs::read_to_string(dir.join("config.json")).unwrap()).unwrap();
        assert_eq!(stored["integration"]["enabled"], json!(false));
        assert_eq!(stored["integration"]["stability_seconds"], json!(0));
        assert_eq!(stored["integration"]["max_attempts"], json!(3));
        assert_eq!(
            stored["integration"]["reconcile_interval_seconds"],
            json!(60)
        );

        // Re-enable: persisted clients/jobs recover; memory-only pending is gone.
        let enable_again = request(
            addr,
            "POST",
            "/api/integration-config",
            &[],
            Some(r#"{"enabled":true}"#),
        )
        .await;
        assert_eq!(enable_again.status, 200);
        let list_after = request(addr, "GET", "/api/integration/pair/requests", &[], None).await;
        assert_eq!(list_after.status, 200);
        assert_eq!(list_after.json()["requests"].as_array().unwrap().len(), 0);
        let clients = request(addr, "GET", "/api/integration/clients", &[], None).await;
        assert_eq!(clients.status, 200);
        assert_eq!(clients.json()["clients"].as_array().unwrap().len(), 1);
        assert_eq!(clients.json()["clients"][0]["client_id"], json!(client_id));
        let health = request(
            addr,
            "GET",
            "/api/integration/health",
            &[("X-Integration-Token", credential.as_str())],
            None,
        )
        .await;
        assert_eq!(health.status, 200);
        assert_eq!(health.json()["clients_count"], json!(1));
        let jobs_list = request(
            addr,
            "GET",
            "/api/integration/jobs",
            &[("X-Integration-Token", credential.as_str())],
            None,
        )
        .await;
        assert_eq!(jobs_list.status, 200);
        let listed = jobs_list.json();
        let ids: Vec<&str> = listed["jobs"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|job| job["job_id"].as_str())
            .collect();
        assert_eq!(ids, vec!["gy-d74"]);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn d74_integration_enable_failure_rolls_back_and_readonly_is_clear() {
        let (dir, store) = temp_config(
            "d74-rollback",
            Some(json!({"integration": {"enabled": false, "stability_seconds": 0}})),
        );
        let clients_path = dir.join("integration_clients.json");
        fs::write(&clients_path, b"{broken-clients").unwrap();
        let state = test_state(store);
        initialize_integration(state.clone()).await;
        let addr = spawn_routes(state).await;

        let failed = request(
            addr,
            "POST",
            "/api/integration-config",
            &[],
            Some(r#"{"enabled":true}"#),
        )
        .await;
        assert_eq!(failed.status, 500);
        assert_eq!(failed.json()["code"], json!("integration_open_failed"));
        let cfg: Value =
            serde_json::from_str(&fs::read_to_string(dir.join("config.json")).unwrap()).unwrap();
        assert_eq!(cfg["integration"]["enabled"], json!(false));
        let state_after = request(addr, "GET", "/api/integration-config", &[], None).await;
        assert_eq!(state_after.json(), json!({"enabled": false}));
        let still_disabled =
            request(addr, "GET", "/api/integration/pair/requests", &[], None).await;
        assert_eq!(still_disabled.status, 404);
        assert_eq!(still_disabled.json()["code"], json!("disabled"));
        assert_eq!(fs::read(&clients_path).unwrap(), b"{broken-clients");

        // Pair manager opens now, but corrupt jobs store must also roll back.
        fs::remove_file(&clients_path).unwrap();
        let jobs_path = dir.join("integration_jobs.json");
        fs::write(&jobs_path, b"{broken-jobs").unwrap();
        let failed_jobs = request(
            addr,
            "POST",
            "/api/integration-config",
            &[],
            Some(r#"{"enabled":true}"#),
        )
        .await;
        assert_eq!(failed_jobs.status, 500);
        assert_eq!(failed_jobs.json()["code"], json!("integration_open_failed"));
        let cfg: Value =
            serde_json::from_str(&fs::read_to_string(dir.join("config.json")).unwrap()).unwrap();
        assert_eq!(cfg["integration"]["enabled"], json!(false));
        assert_eq!(fs::read(&jobs_path).unwrap(), b"{broken-jobs");
        fs::remove_dir_all(&dir).unwrap();

        // Corrupt config + backup => read-only store: clear error, no overwrite.
        let ro_dir = std::env::temp_dir().join(format!(
            "gyp-d74-readonly-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&ro_dir);
        fs::create_dir_all(&ro_dir).unwrap();
        fs::write(ro_dir.join("config.json"), b"{broken-main").unwrap();
        fs::write(ro_dir.join("config.json.bak"), b"[broken-bak]").unwrap();
        let ro_store = ConfigStore::initialize(ro_dir.join("config.json")).unwrap();
        assert!(!ro_store.writable());
        let ro_state = test_state(ro_store);
        let ro_addr = spawn_routes(ro_state).await;
        let ro_get = request(ro_addr, "GET", "/api/integration-config", &[], None).await;
        assert_eq!(ro_get.status, 200);
        assert_eq!(ro_get.json(), json!({"enabled": false}));
        let ro_post = request(
            ro_addr,
            "POST",
            "/api/integration-config",
            &[],
            Some(r#"{"enabled":true}"#),
        )
        .await;
        assert_eq!(ro_post.status, 500);
        assert_eq!(ro_post.json()["code"], json!("config_read_only"));
        assert!(ro_post.text().contains("只读"));
        assert_eq!(
            fs::read(ro_dir.join("config.json")).unwrap(),
            b"{broken-main"
        );
        assert_eq!(
            fs::read(ro_dir.join("config.json.bak")).unwrap(),
            b"[broken-bak]"
        );
        fs::remove_dir_all(&ro_dir).unwrap();
    }

    #[tokio::test]
    async fn d74_integration_switch_is_serialized_and_idempotent() {
        let (dir, store) = temp_config(
            "d74-concurrent",
            Some(json!({"integration": {"enabled": false, "reconcile_interval_seconds": 60}})),
        );
        let state = test_state(store);
        initialize_integration(state.clone()).await;
        // Repeated startup initialization is a no-op.
        initialize_integration(state.clone()).await;
        let addr = spawn_routes(state.clone()).await;

        let (a, b, c, d) = tokio::join!(
            request(
                addr,
                "POST",
                "/api/integration-config",
                &[],
                Some(r#"{"enabled":true}"#)
            ),
            request(
                addr,
                "POST",
                "/api/integration-config",
                &[],
                Some(r#"{"enabled":true}"#)
            ),
            request(
                addr,
                "POST",
                "/api/integration-config",
                &[],
                Some(r#"{"enabled":true}"#)
            ),
            request(
                addr,
                "POST",
                "/api/integration-config",
                &[],
                Some(r#"{"enabled":true}"#)
            ),
        );
        for resp in [a, b, c, d] {
            assert_eq!(resp.status, 200);
            assert_eq!(resp.json(), json!({"success": true, "enabled": true}));
        }
        let on = request(addr, "GET", "/api/integration-config", &[], None).await;
        assert_eq!(on.json(), json!({"enabled": true}));
        let active = request(addr, "GET", "/api/integration/pair/requests", &[], None).await;
        assert_eq!(active.status, 200);

        let (e, f, g, h) = tokio::join!(
            request(
                addr,
                "POST",
                "/api/integration-config",
                &[],
                Some(r#"{"enabled":false}"#)
            ),
            request(
                addr,
                "POST",
                "/api/integration-config",
                &[],
                Some(r#"{"enabled":false}"#)
            ),
            request(
                addr,
                "POST",
                "/api/integration-config",
                &[],
                Some(r#"{"enabled":false}"#)
            ),
            request(
                addr,
                "POST",
                "/api/integration-config",
                &[],
                Some(r#"{"enabled":false}"#)
            ),
        );
        for resp in [e, f, g, h] {
            assert_eq!(resp.status, 200);
            assert_eq!(resp.json(), json!({"success": true, "enabled": false}));
        }
        let off = request(addr, "GET", "/api/integration-config", &[], None).await;
        assert_eq!(off.json(), json!({"enabled": false}));
        let inactive = request(addr, "GET", "/api/integration/pair/requests", &[], None).await;
        assert_eq!(inactive.status, 404);
        assert_eq!(inactive.json()["code"], json!("disabled"));
        let stored: Value =
            serde_json::from_str(&fs::read_to_string(dir.join("config.json")).unwrap()).unwrap();
        assert_eq!(stored["integration"]["enabled"], json!(false));
        fs::remove_dir_all(&dir).unwrap();
    }
    #[test]
    fn d80_logout_revocation_persists_ignores_forged_tokens_and_prunes_expired() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let store = ConfigStore::initialize(path).unwrap();
        let hash = auth::hash_password("d80-pass-123");
        let secret = "s".repeat(64);
        let mut updates = Map::new();
        updates.insert("web_password_hash".into(), json!(hash.clone()));
        updates.insert("web_session_secret".into(), json!(secret.clone()));
        {
            let mut store = store;
            store.update(updates).unwrap();
            let config = Arc::new(Mutex::new(store));
            let rev_path = dir.path().join("web_session_revocations.json");
            let queue = Arc::new(crate::transfers::TransferQueue::new());
            let state = Arc::new(AppState {
                config,
                auth: Mutex::new(AuthRuntime::with_store(Some(rev_path.clone()))),
                integration: IntegrationRuntime::new(),
                transfers: Scheduler::unavailable(queue, 1),
                cloud: None,
                update_gate: tokio::sync::Mutex::new(()),
                logs: LogStore::new(),
            });
            let now = auth::now_secs();
            let token = auth::issue_session_token(&secret, &hash, now, 3600);
            let mut headers = HeaderMap::new();
            headers.insert("x-web-session", HeaderValue::from_str(&token).unwrap());
            assert!(is_authenticated(&state, &headers, None));
            revoke_token(&state, &token);
            assert!(!is_authenticated(&state, &headers, None));
            // 3000 forged logout tokens must neither enter nor clear revocations.
            for i in 0..3000 {
                revoke_token(&state, &format!("1.forged{i}.00"));
            }
            assert!(!is_authenticated(&state, &headers, None));
            assert_eq!(lock_auth(&state).revoked.len(), 1);
            // Persisted revocation survives reload.
            let reloaded = AuthRuntime::with_store(Some(rev_path.clone()));
            assert_eq!(reloaded.revoked.len(), 1);
            let nonce = auth::token_nonce(&token).unwrap();
            assert!(reloaded.revoked.contains_key(&nonce));
            // Expired entries are pruned only after expiry; live entries survive.
            let bytes = fs::read(&rev_path).unwrap();
            let mut value: Value = serde_json::from_slice(&bytes).unwrap();
            value["expired-nonce"] = json!(now - 10);
            fs::write(&rev_path, serde_json::to_vec(&value).unwrap()).unwrap();
            let pruned = AuthRuntime::with_store(Some(rev_path));
            assert!(!pruned.revoked.contains_key("expired-nonce"));
            assert!(pruned.revoked.contains_key(&nonce));
        }
    }
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn d80_update_routes_serialize_concurrent_start_and_confirm() {
        let (dir, store) = temp_config(
            "d80-update-gate",
            Some(json!({"web_session_secret": "s".repeat(64)})),
        );
        let state = test_state(store);
        let addr = spawn_routes(state.clone()).await;
        let guard = state.update_gate.lock().await;
        let start_task = tokio::spawn(async move {
            request(addr, "POST", "/api/update/start", &[], Some("{}")).await
        });
        std::thread::sleep(Duration::from_millis(80));
        assert!(
            !start_task.is_finished(),
            "update/start must wait for the Web-side update gate"
        );
        drop(guard);
        let started = start_task.await.unwrap();
        // Platform unsupported or no pending state: deterministic non-500 error.
        assert!(
            started.status == 400 || started.status == 409,
            "unexpected status {}",
            started.status
        );

        let guard = state.update_gate.lock().await;
        let confirm_task = tokio::spawn(async move {
            request(
                addr,
                "POST",
                "/api/update/confirm",
                &[],
                Some(r#"{"fingerprint":"fp-test"}"#),
            )
            .await
        });
        std::thread::sleep(Duration::from_millis(80));
        assert!(
            !confirm_task.is_finished(),
            "update/confirm must wait for the Web-side update gate"
        );
        drop(guard);
        let confirmed = confirm_task.await.unwrap();
        assert!(
            confirmed.status == 409 || confirmed.status == 400,
            "unexpected status {}",
            confirmed.status
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn d91_download_diagnostics_defaults_and_normalizes_bool() {
        let cases: Vec<(Option<Value>, bool)> = vec![
            (None, false),
            (Some(json!(true)), true),
            (Some(json!(false)), false),
            (Some(json!("true")), true),
            (Some(json!("TRUE")), true),
            (Some(json!("1")), true),
            (Some(json!("on")), true),
            (Some(json!("false")), false),
            (Some(json!("0")), false),
            (Some(json!("off")), false),
            (Some(json!("")), false),
            (Some(json!("bad")), false),
            (Some(json!(1)), true),
            (Some(json!(0)), false),
            (Some(json!(2)), false),
            (Some(json!(null)), false),
            (Some(json!([])), false),
            (Some(json!({})), false),
        ];
        for (stored, expected) in cases {
            let dir = std::env::temp_dir().join(format!(
                "gyp-d91-diag-{}-{}",
                std::process::id(),
                SEQ.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            let path = dir.join("config.json");
            let mut stored_value = json!({});
            if let Some(value) = stored.clone() {
                stored_value["download_diagnostics_enabled"] = value;
            }
            fs::write(&path, serde_json::to_string_pretty(&stored_value).unwrap()).unwrap();
            let store = ConfigStore::initialize(path).unwrap();
            let payload = settings_payload_with_aria2(&store, false);
            assert_eq!(
                payload["download_diagnostics_enabled"],
                json!(expected),
                "stored={stored_value}"
            );
            assert_eq!(payload["download_buffer_kb"], json!(512));
            for key in [
                "download_dir",
                "max_concurrent_downloads",
                "max_concurrent_uploads",
                "file_page_size",
                "download_limit_kbps",
                "upload_limit_kbps",
                "download_connections",
                "use_aria2",
                "web_password_enabled",
                "config_path",
                "version",
                "github_url",
            ] {
                assert!(payload.get(key).is_some(), "missing legacy field {key}");
            }
            fs::remove_dir_all(&dir).unwrap();
        }
    }

    #[test]
    fn d91_apply_settings_persists_and_normalizes_download_diagnostics() {
        let (dir, mut store) = temp_config(
            "d91-apply",
            Some(json!({
                "web_session_secret": "s".repeat(64),
                "download_limit_kbps": 100,
                "download_buffer_kb": 1024,
                "download_connections": 4
            })),
        );
        assert_eq!(
            settings_payload(&store)["download_diagnostics_enabled"],
            json!(false)
        );
        for (sent, expected) in [
            (json!(true), true),
            (json!("true"), true),
            (json!(1), true),
            (json!("on"), true),
            (json!(false), false),
            (json!("false"), false),
            (json!(0), false),
            (json!("bad"), false),
            (json!(null), false),
        ] {
            let mut body = Map::new();
            body.insert("download_diagnostics_enabled".into(), sent.clone());
            apply_settings(&mut store, &body).unwrap();
            let saved: Value =
                serde_json::from_str(&fs::read_to_string(store.path()).unwrap()).unwrap();
            assert_eq!(
                saved["download_diagnostics_enabled"],
                json!(expected),
                "posted={sent}"
            );
            assert_eq!(
                settings_payload(&store)["download_diagnostics_enabled"],
                json!(expected)
            );
            assert!(saved["download_diagnostics_enabled"].is_boolean());
            // Unrelated settings keep their values.
            assert_eq!(saved["download_limit_kbps"], json!(100));
            assert_eq!(saved["download_buffer_kb"], json!(1024));
            assert_eq!(saved["download_connections"], json!(4));
        }
        // True survives a simulated process restart (fresh ConfigStore::initialize).
        let mut body = Map::new();
        body.insert("download_diagnostics_enabled".into(), json!(true));
        apply_settings(&mut store, &body).unwrap();
        let restarted = ConfigStore::initialize(store.path().to_path_buf()).unwrap();
        assert_eq!(
            settings_payload(&restarted)["download_diagnostics_enabled"],
            json!(true)
        );
        assert!(download_diagnostics_enabled(restarted.data()));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn d91_settings_route_exposes_and_persists_download_diagnostics() {
        let (dir, store) = temp_config(
            "d91-route",
            Some(json!({"web_session_secret": "s".repeat(64)})),
        );
        let state = test_state(store);
        let addr = spawn_routes(state).await;
        let settings = request(addr, "GET", "/api/settings", &[], None).await;
        assert_eq!(settings.status, 200);
        assert_eq!(
            settings.json()["download_diagnostics_enabled"],
            json!(false)
        );
        let saved = request(
            addr,
            "POST",
            "/api/settings",
            &[],
            Some(r#"{"download_diagnostics_enabled": true}"#),
        )
        .await;
        assert_eq!(saved.status, 200);
        assert_eq!(saved.json()["success"], json!(true));
        assert_eq!(saved.json()["download_diagnostics_enabled"], json!(true));
        let after = request(addr, "GET", "/api/settings", &[], None).await;
        assert_eq!(after.json()["download_diagnostics_enabled"], json!(true));
        let persisted: Value =
            serde_json::from_str(&fs::read_to_string(dir.join("config.json")).unwrap()).unwrap();
        assert_eq!(persisted["download_diagnostics_enabled"], json!(true));
        // Invalid non-boolean input normalizes back to false instead of storing junk.
        let invalid = request(
            addr,
            "POST",
            "/api/settings",
            &[],
            Some(r#"{"download_diagnostics_enabled": "yes"}"#),
        )
        .await;
        assert_eq!(invalid.status, 200);
        assert_eq!(invalid.json()["download_diagnostics_enabled"], json!(false));
        let after_invalid = request(addr, "GET", "/api/settings", &[], None).await;
        assert_eq!(
            after_invalid.json()["download_diagnostics_enabled"],
            json!(false)
        );
        let persisted: Value =
            serde_json::from_str(&fs::read_to_string(dir.join("config.json")).unwrap()).unwrap();
        assert_eq!(persisted["download_diagnostics_enabled"], json!(false));
        fs::remove_dir_all(&dir).unwrap();
    }
}
