//! Independent account authentication routes (device code login, SMS login,
//! token login and logout). Kept in a separate router merged by `web.rs` so
//! the D17 business routes and `AppState` stay untouched. Every route enforces
//! the same Web password check as the other management APIs and only returns
//! sanitized legacy-shaped payloads.
use super::{
    AppState, error_json, is_authenticated, json_response, lock_config, parse_body,
    unauthorized_response,
};
use axum::Extension;
use axum::Router;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::post;
use guangyapan_hash::cloud::CloudClient;
use guangyapan_hash::cloud::logging;
use guangyapan_hash::local_admin::LogStore;
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::sync::Arc;

const MAX_AUTH_BODY: usize = 10 * 1024 * 1024;

pub(super) fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/auth/device-code", post(post_device_code))
        .route("/api/auth/poll-login", post(post_poll_login))
        .route("/api/auth/send-sms", post(post_send_sms))
        .route("/api/auth/sms-login", post(post_sms_login))
        .route("/api/auth/token-login", post(post_token_login))
        .route("/api/auth/logout", post(post_logout))
        .layer(DefaultBodyLimit::max(MAX_AUTH_BODY))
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

fn cloud_client(state: &Arc<AppState>) -> Result<CloudClient, guangyapan_hash::cloud::CloudError> {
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

fn cloud_error_message(err: guangyapan_hash::cloud::CloudError) -> String {
    match err {
        // The loopback/private-CA wording is test-transport diagnostics only and
        // must never reach the login UI.
        guangyapan_hash::cloud::CloudError::Isolation => "云端请求失败".to_owned(),
        other => other.to_string(),
    }
}

fn cloud_error_text(err: &guangyapan_hash::cloud::CloudError) -> String {
    match err {
        guangyapan_hash::cloud::CloudError::Isolation => "云端请求失败".to_owned(),
        other => other.to_string(),
    }
}

fn cloud_error(err: guangyapan_hash::cloud::CloudError) -> Response {
    error_json(StatusCode::INTERNAL_SERVER_ERROR, &cloud_error_message(err))
}

fn string_field(body: &Map<String, Value>, key: &str) -> String {
    body.get(key)
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_owned()
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().is_some_and(|value| value != 0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(map) => !map.is_empty(),
    }
}

fn bad_body() -> Response {
    json_response(
        StatusCode::BAD_REQUEST,
        json!({"error": "请求格式无效"}),
        None,
    )
}

fn payload_message(payload: &Value) -> String {
    payload
        .get("error")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .or_else(|| {
            payload
                .get("message")
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
        })
        .or_else(|| {
            payload
                .get("msg")
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
        })
        .unwrap_or("")
        .to_owned()
}

async fn post_device_code(
    State(state): State<Arc<AppState>>,
    Extension(logs): Extension<LogStore>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    _body: Bytes,
) -> Response {
    if let Some(response) = unauthorized(&state, &headers, &query) {
        return response;
    }
    let client = match cloud_client(&state) {
        Ok(client) => client,
        Err(err) => {
            logging::system(
                &logs,
                "WARN",
                "❌ 创建设备扫码登录授权失败",
                &format!("错误: {}", logging::error_details(&cloud_error_text(&err))),
            );
            return cloud_error(err);
        }
    };
    let payload = client.create_device_authorization().await;
    if payload.get("error").is_some() {
        logging::system(
            &logs,
            "WARN",
            "❌ 创建设备扫码登录授权失败",
            &format!(
                "原因: {}",
                logging::error_details(&payload_message(&payload))
            ),
        );
    } else {
        logging::system(&logs, "INFO", "📱 已创建设备扫码登录授权", "");
    }
    json_response(StatusCode::OK, payload, None)
}

async fn post_poll_login(
    State(state): State<Arc<AppState>>,
    Extension(logs): Extension<LogStore>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body: Bytes,
) -> Response {
    if let Some(response) = unauthorized(&state, &headers, &query) {
        return response;
    }
    let Some(body) = parse_body(&body) else {
        return bad_body();
    };
    let device_code = string_field(&body, "device_code");
    let client = match cloud_client(&state) {
        Ok(client) => client,
        Err(err) => return cloud_error(err),
    };
    match client.poll_device_token(&device_code).await {
        Ok(payload) => {
            if payload.get("status").and_then(Value::as_str) == Some("success") {
                logging::system(&logs, "SUCCESS", "🔑 用户扫码授权成功登录网盘", "");
            }
            json_response(StatusCode::OK, payload, None)
        }
        Err(err) => {
            logging::system(
                &logs,
                "WARN",
                "❌ 用户扫码登录失败",
                &format!("错误: {}", logging::error_details(&cloud_error_text(&err))),
            );
            cloud_error(err)
        }
    }
}

async fn post_send_sms(
    State(state): State<Arc<AppState>>,
    Extension(logs): Extension<LogStore>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body: Bytes,
) -> Response {
    if let Some(response) = unauthorized(&state, &headers, &query) {
        return response;
    }
    let Some(body) = parse_body(&body) else {
        return bad_body();
    };
    let phone = string_field(&body, "phone");
    let mut prefix = string_field(&body, "phone_prefix");
    if prefix.is_empty() {
        prefix = "+86".to_owned();
    }
    let client = match cloud_client(&state) {
        Ok(client) => client,
        Err(err) => return cloud_error(err),
    };
    let payload = client.send_sms_code(&phone, &prefix).await;
    if payload.get("status").and_then(Value::as_str) == Some("success") {
        logging::system(
            &logs,
            "INFO",
            &format!(
                "📲 已向手机号 {} 发送登录短信验证码",
                logging::mask_phone(&phone)
            ),
            "",
        );
    } else {
        logging::system(
            &logs,
            "WARN",
            "❌ 发送短信验证码失败",
            &format!(
                "原因: {}",
                logging::error_details(&payload_message(&payload))
            ),
        );
    }
    json_response(StatusCode::OK, payload, None)
}

async fn post_sms_login(
    State(state): State<Arc<AppState>>,
    Extension(logs): Extension<LogStore>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body: Bytes,
) -> Response {
    if let Some(response) = unauthorized(&state, &headers, &query) {
        return response;
    }
    let Some(body) = parse_body(&body) else {
        return bad_body();
    };
    let phone = string_field(&body, "phone");
    let code = string_field(&body, "verification_code");
    let verification_id = string_field(&body, "verification_id");
    let is_user = body.get("is_user").map(truthy).unwrap_or(true);
    let mut prefix = string_field(&body, "phone_prefix");
    if prefix.is_empty() {
        prefix = "+86".to_owned();
    }
    let client = match cloud_client(&state) {
        Ok(client) => client,
        Err(err) => return cloud_error(err),
    };
    match client
        .login_with_sms_code(&phone, &code, &verification_id, is_user, &prefix)
        .await
    {
        Ok(payload) => {
            if payload.get("status").and_then(Value::as_str) == Some("success") {
                logging::system(
                    &logs,
                    "SUCCESS",
                    &format!(
                        "🔑 用户通过手机号 ({}) 短信验证码成功登录网盘",
                        logging::mask_phone(&phone)
                    ),
                    "",
                );
            } else {
                logging::system(
                    &logs,
                    "WARN",
                    "❌ 用户手机验证码登录失败",
                    &format!(
                        "错误: {}",
                        logging::error_details(&payload_message(&payload))
                    ),
                );
            }
            json_response(StatusCode::OK, payload, None)
        }
        Err(err) => {
            logging::system(
                &logs,
                "WARN",
                "❌ 用户手机验证码登录失败",
                &format!("错误: {}", logging::error_details(&cloud_error_text(&err))),
            );
            cloud_error(err)
        }
    }
}

async fn post_token_login(
    State(state): State<Arc<AppState>>,
    Extension(logs): Extension<LogStore>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body: Bytes,
) -> Response {
    if let Some(response) = unauthorized(&state, &headers, &query) {
        return response;
    }
    let Some(body) = parse_body(&body) else {
        return bad_body();
    };
    let access = string_field(&body, "access_token");
    let refresh = string_field(&body, "refresh_token");
    let client = match cloud_client(&state) {
        Ok(client) => client,
        Err(err) => return cloud_error(err),
    };
    match client.login_with_tokens(&access, &refresh).await {
        Ok(payload) => {
            let ok = payload.get("status").and_then(Value::as_str) == Some("success")
                || payload["code"].as_f64() == Some(0.0);
            if ok {
                logging::system(&logs, "SUCCESS", "🔑 用户使用 Token 成功登录网盘", "");
            } else {
                logging::system(
                    &logs,
                    "WARN",
                    "❌ 用户 Token 登录失败",
                    &format!(
                        "错误: {}",
                        logging::error_details(&payload_message(&payload))
                    ),
                );
            }
            json_response(StatusCode::OK, payload, None)
        }
        Err(err) => {
            logging::system(
                &logs,
                "WARN",
                "❌ 用户 Token 登录失败",
                &format!("错误: {}", logging::error_details(&cloud_error_text(&err))),
            );
            cloud_error(err)
        }
    }
}

async fn post_logout(
    State(state): State<Arc<AppState>>,
    Extension(logs): Extension<LogStore>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    _body: Bytes,
) -> Response {
    if let Some(response) = unauthorized(&state, &headers, &query) {
        return response;
    }
    let client = match cloud_client(&state) {
        Ok(client) => client,
        Err(err) => return cloud_error(err),
    };
    match client.logout().await {
        Ok(()) => {
            logging::system(&logs, "INFO", "🚪 用户退出网盘账号登录", "");
            json_response(
                StatusCode::OK,
                json!({"code": 0, "msg": "已退出登录"}),
                None,
            )
        }
        Err(err) => {
            logging::system(
                &logs,
                "WARN",
                "❌ 用户退出网盘账号登录失败",
                &format!("错误: {}", logging::error_details(&cloud_error_text(&err))),
            );
            cloud_error(err)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_user_flag_matches_python_truthiness() {
        assert!(truthy(&json!(true)));
        assert!(!truthy(&json!(false)));
        assert!(!truthy(&json!(0)));
        assert!(!truthy(&Value::Null));
        assert!(!truthy(&json!("")));
        assert!(truthy(&json!("false")));
    }

    #[test]
    fn string_fields_trim_and_reject_non_strings() {
        let body = parse_body(&Bytes::from_static(
            br#"{"phone":" 13800138000 ","is_user":false}"#,
        ))
        .unwrap();
        assert_eq!(string_field(&body, "phone"), "13800138000");
        assert_eq!(string_field(&body, "missing"), "");
        assert_eq!(string_field(&body, "is_user"), "");
        assert!(parse_body(&Bytes::from_static(b"not-json")).is_none());
        assert!(parse_body(&Bytes::from_static(b"[]")).is_none());
    }

    #[test]
    fn cloud_errors_never_expose_test_transport_wording() {
        let message = cloud_error_message(guangyapan_hash::cloud::CloudError::Isolation);
        assert_eq!(message, "云端请求失败");
        for leaked in ["回环", "TLS", "Isolation", "证书"] {
            assert!(!message.contains(leaked), "{message} leaked {leaked}");
        }
        assert_eq!(
            cloud_error_message(guangyapan_hash::cloud::CloudError::Transport),
            "云端请求失败"
        );
    }
}
