//! `/api/version/check` route: legacy `a422a06` GitHub latest-release probe
//! with a 300s success cache, a 15s failure cache and `force=1` refresh.
//!
//! The request target is a fixed GitHub API URL, never caller supplied, so
//! this endpoint cannot be used as a generic SSRF primitive. Outbound traffic
//! observes the same explicit `HTTPS_PROXY` / `SSL_CERT_FILE` isolation
//! contract as the cloud client; there is no direct fallback after a proxy
//! failure and redirects are disabled.
use super::*;
use reqwest::Proxy;
use reqwest::redirect::Policy;
use std::net::SocketAddr;
use std::sync::{Mutex, OnceLock};

const RELEASE_API: &str = "https://api.github.com/repos/lawzhougc/guangyapan-fnos/releases/latest";
const SUCCESS_TTL_SECS: f64 = 300.0;
const FAILURE_TTL_SECS: f64 = 15.0;
const ERROR_HINT: &str =
    "无法连接 GitHub API 或仓库为私有，请直接访问 GitHub Releases 页面查看最新发布包";
const MAX_RELEASE_BYTES: usize = 2 * 1024 * 1024;

/// D46/G-18: legacy `result["error"] = str(e)` for `urllib.error.HTTPError` is
/// `HTTP Error <code>: <reason>` (e.g. `HTTP Error 403: Forbidden`). Keep the
/// same text for non-200 answers; network/TLS/JSON failures keep the clearer
/// classified wording documented as an approved difference.
pub fn legacy_http_error(status: u16) -> String {
    let reason = match status {
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        406 => "Not Acceptable",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        _ => "Unknown",
    };
    format!("HTTP Error {status}: {reason}")
}

struct VersionCache {
    last_check: f64,
    data: Option<Value>,
}

fn cache() -> &'static Mutex<VersionCache> {
    static CACHE: OnceLock<Mutex<VersionCache>> = OnceLock::new();
    CACHE.get_or_init(|| {
        Mutex::new(VersionCache {
            last_check: 0.0,
            data: None,
        })
    })
}

pub(super) fn routes() -> Router<Arc<AppState>> {
    Router::new().route("/api/version/check", get(version_check))
}

pub(super) fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs_f64())
        .unwrap_or(0.0)
}

fn github_client() -> Result<reqwest::Client, String> {
    let mut builder = reqwest::Client::builder()
        .redirect(Policy::none())
        .retry(reqwest::retry::never())
        .connect_timeout(Duration::from_secs(4))
        .timeout(Duration::from_secs(4))
        .https_only(true)
        .user_agent("Guangyapan-fnOS");
    if let Ok(raw) = std::env::var("HTTPS_PROXY") {
        let parsed = reqwest::Url::parse(raw.trim()).map_err(|_| "代理地址无效".to_string())?;
        if parsed.scheme() != "http" || parsed.host_str().is_none() {
            return Err("代理地址无效".to_string());
        }
        if parsed.username() != "" || parsed.password().is_some() {
            return Err("代理地址无效".to_string());
        }
        let proxy = Proxy::https(parsed.as_str()).map_err(|_| "代理地址无效".to_string())?;
        builder = builder.no_proxy().proxy(proxy);
    } else {
        builder = builder.no_proxy();
    }
    if let Some(path) = std::env::var_os("SSL_CERT_FILE") {
        let pem = std::fs::read(path).map_err(|_| "版本检查信任证书不可用".to_string())?;
        let ca = reqwest::Certificate::from_pem(&pem)
            .map_err(|_| "版本检查信任证书不可用".to_string())?;
        builder = builder.tls_certs_only([ca]);
    }
    builder
        .build()
        .map_err(|_| "版本检查客户端不可用".to_string())
}

fn parse_version(value: &str) -> Vec<u64> {
    let mut numbers = Vec::new();
    let mut current = String::new();
    for c in value.chars() {
        if c.is_ascii_digit() {
            current.push(c);
        } else if !current.is_empty() {
            if let Ok(number) = current.parse::<u64>() {
                numbers.push(number);
            }
            current.clear();
        }
    }
    if !current.is_empty()
        && let Ok(number) = current.parse::<u64>()
    {
        numbers.push(number);
    }
    numbers
}

async fn fetch_latest_release(client: &reqwest::Client) -> Result<Value, String> {
    let response = client
        .get(RELEASE_API)
        .header("Accept", "application/vnd.github.v3+json")
        .send()
        .await
        .map_err(|_| "无法连接 GitHub API".to_string())?;
    if response.status().as_u16() != 200 {
        return Err(legacy_http_error(response.status().as_u16()));
    }
    let bytes = response
        .bytes()
        .await
        .map_err(|_| "GitHub API 响应读取失败".to_string())?;
    if bytes.len() > MAX_RELEASE_BYTES {
        return Err("GitHub API 响应超出限制".to_string());
    }
    let data: Value =
        serde_json::from_slice(&bytes).map_err(|_| "GitHub API 返回格式无效".to_string())?;
    if !data.is_object() {
        return Err("GitHub API 返回格式无效".to_string());
    }
    Ok(data)
}

fn base_payload() -> Value {
    json!({
        "current_version": APP_VERSION,
        "latest_version": APP_VERSION,
        "has_update": false,
        "release_url": format!("{GITHUB_REPO_URL}/releases"),
        "release_title": "",
        "release_notes": "",
        "published_at": "",
        "error": null,
    })
}

fn apply_release(mut result: Value, data: &Value) -> Value {
    let tag = data["tag_name"]
        .as_str()
        .unwrap_or("")
        .trim_start_matches('v')
        .to_string();
    result["latest_version"] = json!(tag);
    if let Some(url) = data.get("html_url").and_then(Value::as_str) {
        result["release_url"] = json!(url);
    }
    result["release_title"] = json!(data.get("name").and_then(Value::as_str).unwrap_or(""));
    result["release_notes"] = json!(data.get("body").and_then(Value::as_str).unwrap_or(""));
    result["published_at"] = json!(
        data.get("published_at")
            .and_then(Value::as_str)
            .unwrap_or("")
    );
    result["has_update"] = json!(parse_version(&tag) > parse_version(APP_VERSION));
    result
}

async fn version_check(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if !is_authenticated(&state, &headers, Some(&query)) {
        return unauthorized_response();
    }
    let force = matches!(
        query.get("force").map(String::as_str),
        Some("1") | Some("true")
    );
    let now = now_secs();
    {
        let guard = cache().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(cached) = &guard.data {
            let failed = !matches!(cached.get("error"), None | Some(Value::Null))
                && cached.get("error").is_some_and(truthy_error);
            let ttl = if failed {
                FAILURE_TTL_SECS
            } else {
                SUCCESS_TTL_SECS
            };
            if !force && now - guard.last_check < ttl {
                return json_response(StatusCode::OK, cached.clone(), None);
            }
        }
    }
    let result = match github_client() {
        Ok(client) => match fetch_latest_release(&client).await {
            Ok(data) => apply_release(base_payload(), &data),
            Err(message) => failure_payload(message),
        },
        Err(message) => failure_payload(message),
    };
    {
        let mut guard = cache().lock().unwrap_or_else(|e| e.into_inner());
        guard.last_check = now;
        guard.data = Some(result.clone());
    }
    json_response(StatusCode::OK, result, None)
}

fn failure_payload(message: String) -> Value {
    let mut result = base_payload();
    result["error"] = json!(message);
    result["error_hint"] = json!(ERROR_HINT);
    result
}

fn truthy_error(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().is_some_and(|v| v != 0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(map) => !map.is_empty(),
    }
}

// Keep the address type referenced through one helper so future proxy
// validation stays explicit about loopback-only transports.
#[allow(dead_code)]
fn is_loopback_proxy(raw: &str) -> bool {
    raw.strip_prefix("http://")
        .and_then(|value| value.parse::<SocketAddr>().ok())
        .is_some_and(|addr| addr.ip().is_loopback() && addr.port() != 0)
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_compare_and_release_mapping_follow_legacy_fields() {
        assert!(parse_version("v1.3.0") > parse_version(APP_VERSION));
        assert!(parse_version("1.2.19") > parse_version("1.2.9"));
        assert!(parse_version("1.2.19") < parse_version("1.2.19.0"));
        let data = json!({
            "tag_name": "v1.3.0",
            "html_url": "https://github.com/lawzhougc/guangyapan-fnos/releases/tag/v1.3.0",
            "name": "Release 1.3.0",
            "body": "synthetic notes",
            "published_at": "2025-12-01T00:00:00Z"
        });
        let mapped = apply_release(base_payload(), &data);
        assert_eq!(mapped["current_version"], json!(APP_VERSION));
        assert_eq!(mapped["latest_version"], json!("1.3.0"));
        assert_eq!(mapped["has_update"], json!(true));
        assert_eq!(mapped["release_title"], json!("Release 1.3.0"));
        assert_eq!(mapped["release_notes"], json!("synthetic notes"));
        assert_eq!(mapped["error"], Value::Null);
        let failed = failure_payload("无法连接 GitHub API".to_string());
        assert_eq!(failed["latest_version"], json!(APP_VERSION));
        assert_eq!(failed["has_update"], json!(false));
        assert_eq!(
            failed["release_url"],
            json!(format!("{GITHUB_REPO_URL}/releases"))
        );
        assert_eq!(failed["error_hint"], json!(ERROR_HINT));
        assert!(truthy_error(&failed["error"]));
        assert!(!truthy_error(&Value::Null));
    }

    #[test]
    fn version_error_text_matches_legacy_http_error_wording() {
        // Legacy `str(urllib.error.HTTPError)` for non-200 GitHub answers.
        assert_eq!(legacy_http_error(403), "HTTP Error 403: Forbidden");
        assert_eq!(legacy_http_error(404), "HTTP Error 404: Not Found");
        assert_eq!(
            legacy_http_error(500),
            "HTTP Error 500: Internal Server Error"
        );
        assert_eq!(legacy_http_error(418), "HTTP Error 418: Unknown");
        // Approved differences: classified wording for other failures.
        assert!(
            failure_payload("无法连接 GitHub API".to_string())["error"]
                .as_str()
                .unwrap()
                .contains("无法连接")
        );
        assert!(
            failure_payload("GitHub API 返回格式无效".to_string())["error"]
                .as_str()
                .unwrap()
                .contains("格式无效")
        );
    }

    #[test]
    fn loopback_proxy_helper_accepts_only_loopback_http() {
        assert!(is_loopback_proxy("http://127.0.0.1:8080"));
        assert!(!is_loopback_proxy("http://192.0.2.1:8080"));
        assert!(!is_loopback_proxy("https://127.0.0.1:8080"));
    }
}
