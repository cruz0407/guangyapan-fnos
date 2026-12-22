// Resolve actions only after shared token authentication.
use crate::integration::Action;

use std::collections::HashSet;
use std::path::Path;

use axum::http::StatusCode;
use serde_json::{Map, Value, json};

use crate::auth;
use crate::crypto::constant_time_eq;

pub const API_CONTRACT: &str = "guangyapan-download-integration/v1";

pub struct RequestInput<'a> {
    pub method: &'a str,
    pub path: &'a str,
    pub token: &'a str,
    pub env_token: Option<&'a str>,
    pub app_version: &'a str,
}

pub enum Route {
    Respond(StatusCode, Value),
    GetJob(String),
    Command(Action),
}

struct IntegrationConfig {
    enabled: bool,
    token_hash: String,
    env_token: String,
    allowed_roots_count: usize,
}

fn json_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().map(|n| n != 0.0).unwrap_or(false),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(map) => !map.is_empty(),
    }
}

fn normalize_root(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let replaced = trimmed.replace('\\', "/");
    let path = Path::new(&replaced);
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().ok()?.join(path)
    };
    let normalized = absolute.to_string_lossy().replace('\\', "/");
    let trimmed_end = normalized.trim_end_matches('/');
    if trimmed_end.is_empty() {
        Some("/".to_string())
    } else {
        Some(trimmed_end.to_string())
    }
}

fn allowed_roots_count(cfg: &Map<String, Value>) -> usize {
    let raw = cfg.get("allowed_roots");
    let mut candidates: Vec<&str> = Vec::new();
    match raw {
        Some(Value::String(text)) => candidates.push(text),
        Some(Value::Array(items)) => {
            for item in items {
                if let Some(text) = item.as_str() {
                    candidates.push(text);
                }
            }
        }
        _ => {}
    }
    let mut cleaned = HashSet::new();
    for candidate in candidates {
        if let Some(root) = normalize_root(candidate) {
            cleaned.insert(root);
        }
    }
    cleaned.len()
}

fn load_config(data: &Map<String, Value>, env_token: Option<&str>) -> IntegrationConfig {
    let cfg = data
        .get("integration")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let enabled = cfg.get("enabled").map(json_truthy).unwrap_or(false);
    let token_hash = cfg
        .get("token_hash")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let env_token = env_token.unwrap_or("").trim().to_string();
    IntegrationConfig {
        enabled,
        token_hash,
        env_token,
        allowed_roots_count: allowed_roots_count(&cfg),
    }
}

fn verify_token(token: &str, config: &IntegrationConfig) -> bool {
    let token = token.trim();
    if token.is_empty() {
        return false;
    }
    if !config.token_hash.is_empty() {
        // Same PBKDF2-SHA256 contract as legacy hash_token()/verify_token_hash().
        return auth::verify_password(token, &config.token_hash);
    }
    if !config.env_token.is_empty() {
        return constant_time_eq(token.as_bytes(), config.env_token.as_bytes());
    }
    false
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && index + 2 < bytes.len()
            && let Some(high) = hex_value(bytes[index + 1])
            && let Some(low) = hex_value(bytes[index + 2])
        {
            out.push((high << 4) | low);
            index += 3;
            continue;
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn respond(status: StatusCode, body: Value) -> Route {
    Route::Respond(status, body)
}

fn disabled() -> Route {
    respond(
        StatusCode::NOT_FOUND,
        json!({"error": "联动接口未启用", "code": "disabled"}),
    )
}

fn unauthorized() -> Route {
    respond(
        StatusCode::UNAUTHORIZED,
        json!({"error": "未授权", "code": "unauthorized"}),
    )
}

pub fn resolve(input: &RequestInput<'_>, data: &Map<String, Value>) -> Route {
    let config = load_config(data, input.env_token);
    if !config.enabled {
        return disabled();
    }
    if !verify_token(input.token, &config) {
        return unauthorized();
    }
    let method = input.method.trim().to_ascii_uppercase();
    let relative = input
        .path
        .strip_prefix("/api/integration")
        .unwrap_or(input.path)
        .trim_end_matches('/');
    if method == "GET" && relative == "/health" {
        return respond(
            StatusCode::OK,
            json!({
                "enabled": config.enabled,
                "version": input.app_version,
                "api": API_CONTRACT,
                "allowed_roots_count": config.allowed_roots_count,
            }),
        );
    }
    if method == "GET"
        && let Some(job_segment) = relative.strip_prefix("/jobs/")
        && !job_segment.is_empty()
        && !job_segment.contains('/')
    {
        return Route::GetJob(percent_decode(job_segment));
    }
    match (method.as_str(), relative) {
        ("GET", "/jobs") => return Route::Command(Action::List),
        ("POST", "/jobs") => return Route::Command(Action::Create),
        ("POST", path) => {
            if let Some((id, op)) = path.strip_prefix("/jobs/").and_then(|p| p.split_once('/'))
                && !id.is_empty()
            {
                match op {
                    "retry" => return Route::Command(Action::Retry(percent_decode(id))),
                    "cancel" => return Route::Command(Action::Cancel(percent_decode(id))),
                    _ => (),
                }
            }
        }
        _ => (),
    }
    respond(
        StatusCode::NOT_FOUND,
        json!({"error": "接口不存在", "code": "not_found"}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEST_TOKEN: &str = "parity-pass-123";
    const TEST_HASH: &str = "pbkdf2_sha256$00112233445566778899aabbccddeeff$18a9b4fd4bbf4637663c04bfbfbfaade4f1edeff07caacfd33f5ca5e9d149147";

    fn request<'a>(method: &'a str, path: &'a str, token: &'a str) -> RequestInput<'a> {
        RequestInput {
            method,
            path,
            token,
            env_token: None,
            app_version: "1.2.19",
        }
    }

    fn enabled_config(token_hash: Value, roots: Value) -> Map<String, Value> {
        let mut integration = Map::new();
        integration.insert("enabled".into(), json!(true));
        integration.insert("token_hash".into(), token_hash);
        integration.insert("allowed_roots".into(), roots);
        let mut data = Map::new();
        data.insert("integration".into(), Value::Object(integration));
        data
    }

    fn respond(route: Route) -> (StatusCode, Value) {
        match route {
            Route::Respond(status, body) => (status, body),
            _ => panic!("unexpected job route"),
        }
    }

    #[test]
    fn missing_section_and_explicit_disabled_are_always_404_disabled() {
        let mut missing = Map::new();
        missing.insert("download_dir".into(), json!("/d"));
        let (status, body) = respond(resolve(
            &request("GET", "/api/integration/health", TEST_TOKEN),
            &missing,
        ));
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(body["code"], json!("disabled"));
        assert_eq!(body["error"], json!("联动接口未启用"));

        let mut disabled = enabled_config(json!(TEST_HASH), json!([]));
        disabled
            .get_mut("integration")
            .and_then(Value::as_object_mut)
            .unwrap()
            .insert("enabled".into(), json!(false));
        for token in ["", TEST_TOKEN, "wrong"] {
            let (status, body) = respond(resolve(
                &request("GET", "/api/integration/health", token),
                &disabled,
            ));
            assert_eq!(status, StatusCode::NOT_FOUND);
            assert_eq!(body["code"], json!("disabled"));
        }
    }

    #[test]
    fn enabled_requires_valid_token_and_health_reports_separate_versions() {
        let data = enabled_config(
            json!(TEST_HASH),
            json!(["/tmp/downloads/", "/tmp/downloads", "  "]),
        );
        let (status, body) = respond(resolve(
            &request("GET", "/api/integration/health", ""),
            &data,
        ));
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert_eq!(body["code"], json!("unauthorized"));
        let (status, body) = respond(resolve(
            &request("GET", "/api/integration/health", "wrong"),
            &data,
        ));
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert_eq!(body["code"], json!("unauthorized"));

        let (status, body) = respond(resolve(
            &request("GET", "/api/integration/health", TEST_TOKEN),
            &data,
        ));
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["enabled"], json!(true));
        assert_eq!(body["version"], json!("1.2.19"));
        assert_eq!(body["api"], json!("guangyapan-download-integration/v1"));
        assert_ne!(body["api"], body["version"]);
        assert_eq!(body["allowed_roots_count"], json!(1));
        assert!(body.get("jobs").is_none());
    }

    #[test]
    fn d47_health_reports_injected_runtime_profile_version() {
        let data = enabled_config(json!(TEST_HASH), json!(["/tmp/downloads/"]));
        let input = RequestInput {
            method: "GET",
            path: "/api/integration/health",
            token: TEST_TOKEN,
            env_token: None,
            app_version: "1.3.0-rust.1",
        };
        let (status, body) = respond(resolve(&input, &data));
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["version"], json!("1.3.0-rust.1"));
        assert_eq!(body["api"], json!("guangyapan-download-integration/v1"));
        assert_ne!(body["api"], body["version"]);
        assert!(!body.to_string().contains("1.2.19"));
    }

    #[test]
    fn malformed_token_hash_never_authorizes() {
        let data = enabled_config(json!("not-a-hash"), json!([]));
        let (status, body) = respond(resolve(
            &request("GET", "/api/integration/health", "anything"),
            &data,
        ));
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert_eq!(body["code"], json!("unauthorized"));
    }

    #[test]
    fn env_token_is_fallback_only_when_no_token_hash() {
        let no_hash = enabled_config(json!(""), json!("C:\\data\\roots"));
        let input = RequestInput {
            method: "GET",
            path: "/api/integration/health",
            token: "env-secret",
            env_token: Some(" env-secret "),
            app_version: "1.2.19",
        };
        let (status, body) = respond(resolve(&input, &no_hash));
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["allowed_roots_count"], json!(1));

        let wrong = RequestInput {
            token: "wrong",
            ..input
        };
        let (status, _) = respond(resolve(&wrong, &no_hash));
        assert_eq!(status, StatusCode::UNAUTHORIZED);

        let hashed = enabled_config(json!(TEST_HASH), json!([]));
        let env_with_hash = RequestInput {
            method: "GET",
            path: "/api/integration/health",
            token: "env-secret",
            env_token: Some("env-secret"),
            app_version: "1.2.19",
        };
        let (status, _) = respond(resolve(&env_with_hash, &hashed));
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }

    #[test]
    fn authenticated_job_routes_and_unauthorized_mutations() {
        let data = enabled_config(json!(TEST_HASH), json!([]));
        match resolve(
            &request("GET", "/api/integration/jobs/gy%2Done", TEST_TOKEN),
            &data,
        ) {
            Route::GetJob(id) => assert_eq!(id, "gy-one"),
            _ => panic!("expected job route"),
        }
        // Unauthorized requests never resolve to a state-mutating or query handler.
        match resolve(
            &request("GET", "/api/integration/jobs/gy-one", "wrong"),
            &data,
        ) {
            Route::Respond(status, body) => {
                assert_eq!(status, StatusCode::UNAUTHORIZED);
                assert_eq!(body["code"], json!("unauthorized"));
            }
            _ => panic!("unauthorized job query must not reach the store"),
        }
        assert!(matches!(
            resolve(&request("GET", "/api/integration/jobs", TEST_TOKEN), &data),
            Route::Command(Action::List)
        ));
        assert!(
            matches!(resolve(&request("POST", "/api/integration/jobs/gy-one/retry", TEST_TOKEN), &data), Route::Command(Action::Retry(id)) if id == "gy-one")
        );
        for path in [
            "/api/integration/jobs",
            "/api/integration/jobs/gy-one/retry",
            "/api/integration/jobs/gy-one/cancel",
        ] {
            assert_eq!(
                respond(resolve(&request("POST", path, ""), &data)).0,
                StatusCode::UNAUTHORIZED
            );
        }

        let (status, body) = respond(resolve(
            &request("GET", "/api/integration/unknown", TEST_TOKEN),
            &data,
        ));
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(body["code"], json!("not_found"));

        let (status, body) = respond(resolve(
            &request("POST", "/api/integration/health", TEST_TOKEN),
            &data,
        ));
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(body["code"], json!("not_found"));
    }
}
