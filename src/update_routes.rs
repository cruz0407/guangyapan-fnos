//! D66: authenticated Web API for in-app auto update.
//!
//! * `GET  /api/update/status`  – sanitized progress/stage/confirmation state.
//! * `POST /api/update/start`   – validate a newer GitHub release and spawn
//!   the hidden update worker via `systemd-run` (no caller URL/path accepted).
//! * `POST /api/update/confirm` – explicitly confirm an unsigned/unverified
//!   App Center package using the internally bound fingerprint only.
use super::*;

pub(super) fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/update/status", get(update_status))
        .route("/api/update/start", post(update_start))
        .route("/api/update/confirm", post(update_confirm))
}

async fn update_status(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if !is_authenticated(&state, &headers, Some(&query)) {
        return unauthorized_response();
    }
    json_response(
        StatusCode::OK,
        crate::update::public_status(&crate::update::state_dir()),
        None,
    )
}

async fn update_start(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if !is_authenticated(&state, &headers, Some(&query)) {
        return unauthorized_response();
    }
    let _update_guard = state.update_gate.lock().await;
    let dir = crate::update::state_dir();
    let support = crate::update::platform_support();
    if !support.supported {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({
                "error": support.reason,
                "unsupported": true,
                "fallback_manual": true,
                "release_url": format!("{GITHUB_REPO_URL}/releases"),
            }),
            None,
        );
    }
    if let Some(reason) = crate::update::start_block_reason(&dir) {
        return json_response(
            StatusCode::CONFLICT,
            json!({"error": reason, "blocked": true}),
            None,
        );
    }
    let release = version_routes::latest_status(false).await;
    if let Some(error) = release
        .get("error")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
    {
        return json_response(
            StatusCode::BAD_GATEWAY,
            json!({"error": format!("无法检查最新版本: {error}")}),
            None,
        );
    }
    if release.get("has_update") != Some(&Value::Bool(true)) {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({"error": "当前已是最新版本，无需更新"}),
            None,
        );
    }
    let current = runtime_profile_version().to_string();
    let target = release
        .get("latest_version")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    if target.is_empty() || !crate::web::version_is_newer(&target, &current) {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({"error": "当前已是最新版本，无需更新"}),
            None,
        );
    }
    if let Err(message) = crate::update::begin_prepare(&dir, &target, &current) {
        return json_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({"error": format!("无法初始化更新状态: {message}")}),
            None,
        );
    }
    if let Err(message) = crate::update::spawn_worker("prepare", Some(&target), None) {
        let _ = crate::update::mark_start_failed(&dir, &message);
        return json_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({"error": message}),
            None,
        );
    }
    json_response(
        StatusCode::OK,
        json!({
            "ok": true,
            "stage": "checking",
            "target_version": target,
            "current_version": current,
        }),
        None,
    )
}

async fn update_confirm(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body: Bytes,
) -> Response {
    if !is_authenticated(&state, &headers, Some(&query)) {
        return unauthorized_response();
    }
    let Some(map) = parse_body(&body) else {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({"error": "请求格式无效"}),
            None,
        );
    };
    let fingerprint = map
        .get("fingerprint")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("")
        .to_string();
    if fingerprint.is_empty() {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({"error": "缺少包校验指纹"}),
            None,
        );
    }
    let _update_guard = state.update_gate.lock().await;
    let dir = crate::update::state_dir();
    if let Some(reason) = crate::update::start_block_reason(&dir) {
        // Only an awaiting confirmation state may be blocked for confirmation.
        let status = crate::update::public_status(&dir);
        if status.get("needs_confirmation") != Some(&Value::Bool(true)) {
            return json_response(
                StatusCode::CONFLICT,
                json!({"error": reason, "blocked": true}),
                None,
            );
        }
    }
    let target = match crate::update::can_confirm(&dir, &fingerprint) {
        Ok(target) => target,
        Err(message) => {
            return json_response(
                StatusCode::CONFLICT,
                json!({"error": message, "blocked": true}),
                None,
            );
        }
    };
    if let Err(message) = crate::update::spawn_worker("confirm", Some(&target), Some(&fingerprint))
    {
        let _ = crate::update::mark_start_failed(&dir, &message);
        return json_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({"error": message}),
            None,
        );
    }
    json_response(
        StatusCode::OK,
        json!({"ok": true, "stage": "installing", "target_version": target}),
        None,
    )
}
