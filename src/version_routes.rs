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
use std::cmp::Ordering;
use std::net::SocketAddr;
use std::sync::{Mutex, OnceLock};

pub(crate) const RELEASE_API: &str =
    "https://api.github.com/repos/cruz0407/guangyapan-fnos/releases/latest";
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

pub(crate) fn github_client() -> Result<reqwest::Client, String> {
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

#[derive(Debug, Clone, PartialEq, Eq)]
enum PrereleasePart {
    Numeric(u64),
    Alpha(String),
}

impl Ord for PrereleasePart {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Self::Numeric(left), Self::Numeric(right)) => left.cmp(right),
            (Self::Numeric(_), Self::Alpha(_)) => Ordering::Less,
            (Self::Alpha(_), Self::Numeric(_)) => Ordering::Greater,
            (Self::Alpha(left), Self::Alpha(right)) => left.cmp(right),
        }
    }
}

impl PartialOrd for PrereleasePart {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedVersion {
    core: Vec<u64>,
    prerelease: Vec<PrereleasePart>,
}

impl Ord for ParsedVersion {
    fn cmp(&self, other: &Self) -> Ordering {
        match self.core.cmp(&other.core) {
            Ordering::Equal => {}
            ordering => return ordering,
        }
        match (self.prerelease.is_empty(), other.prerelease.is_empty()) {
            (true, true) => Ordering::Equal,
            (true, false) => Ordering::Greater,
            (false, true) => Ordering::Less,
            (false, false) => self.prerelease.cmp(&other.prerelease),
        }
    }
}

impl PartialOrd for ParsedVersion {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

pub(crate) fn is_newer(candidate: &str, current: &str) -> bool {
    parse_version(candidate) > parse_version(current)
}

/// D47: compare numeric release versions (preserving legacy tuple ordering,
/// e.g. `1.2.19 < 1.2.19.0`) and semver pre-release/build suffixes such as
/// `1.3.2-rc.1`. A pre-release sorts below its final release and above an
/// older core version, so a pre-release build never treats GitHub's
/// `v1.2.19` as a newer release or downgrade.
fn parse_version(value: &str) -> ParsedVersion {
    let trimmed = value.trim();
    let trimmed = trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed);
    let start = trimmed
        .find(|c: char| c.is_ascii_digit())
        .unwrap_or(trimmed.len());
    let rest = &trimmed[start..];
    let bytes = rest.as_bytes();
    let mut core = Vec::new();
    let mut index = 0;
    while index < bytes.len() && bytes[index].is_ascii_digit() {
        let begin = index;
        while index < bytes.len() && bytes[index].is_ascii_digit() {
            index += 1;
        }
        if let Ok(number) = rest[begin..index].parse::<u64>() {
            core.push(number);
        }
        if index < bytes.len()
            && bytes[index] == b'.'
            && index + 1 < bytes.len()
            && bytes[index + 1].is_ascii_digit()
        {
            index += 1;
            continue;
        }
        break;
    }
    let remainder = rest[index..].split('+').next().unwrap_or("");
    let remainder = remainder.trim_start_matches(['-', '+', '.']);
    let prerelease = remainder
        .split(['.', '-'])
        .filter(|part| !part.is_empty())
        .map(|part| {
            if part.chars().all(|c| c.is_ascii_digit())
                && let Ok(number) = part.parse::<u64>()
            {
                PrereleasePart::Numeric(number)
            } else {
                PrereleasePart::Alpha(part.to_ascii_lowercase())
            }
        })
        .collect();
    ParsedVersion { core, prerelease }
}

pub(crate) async fn fetch_latest_release(client: &reqwest::Client) -> Result<Value, String> {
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

pub(crate) fn base_payload_for(version: &str) -> Value {
    json!({
        "current_version": version,
        "latest_version": version,
        "has_update": false,
        "release_url": format!("{GITHUB_REPO_URL}/releases"),
        "release_title": "",
        "release_notes": "",
        "published_at": "",
        "error": null,
    })
}

fn base_payload() -> Value {
    base_payload_for(runtime_profile_version())
}

pub(crate) fn apply_release_for(mut result: Value, data: &Value, current_version: &str) -> Value {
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
    result["has_update"] = json!(parse_version(&tag) > parse_version(current_version));
    result
}

fn apply_release(result: Value, data: &Value) -> Value {
    apply_release_for(result, data, runtime_profile_version())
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
    let result = latest_status(force).await;
    json_response(StatusCode::OK, result, None)
}

/// Shared D62 release check used by `/api/version/check` and the in-app
/// updater start gate. Uses the same 300s success / 15s failure cache and the
/// fixed GitHub latest-release endpoint with redirects disabled.
pub(crate) async fn latest_status(force: bool) -> Value {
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
                return cached.clone();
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
    result
}

fn failure_payload_for(version: &str, message: String) -> Value {
    let mut result = base_payload_for(version);
    result["error"] = json!(message);
    result["error_hint"] = json!(ERROR_HINT);
    result
}

fn failure_payload(message: String) -> Value {
    failure_payload_for(runtime_profile_version(), message)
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
        assert!(parse_version("v1.3.2") > parse_version(APP_VERSION));
        assert!(parse_version("1.2.19") > parse_version("1.2.9"));
        assert!(parse_version("1.2.19") < parse_version("1.2.19.0"));
        let data = json!({
            "tag_name": "v1.3.2",
            "html_url": "https://github.com/cruz0407/guangyapan-fnos/releases/tag/v1.3.2",
            "name": "Release 1.3.2",
            "body": "synthetic notes",
            "published_at": "2025-12-01T00:00:00Z"
        });
        let mapped = apply_release(base_payload(), &data);
        assert_eq!(mapped["current_version"], json!(runtime_profile_version()));
        assert_eq!(mapped["latest_version"], json!("1.3.2"));
        assert_eq!(mapped["has_update"], json!(true));
        assert_eq!(mapped["release_title"], json!("Release 1.3.2"));
        assert_eq!(mapped["release_notes"], json!("synthetic notes"));
        assert_eq!(mapped["error"], Value::Null);
        let failed = failure_payload("无法连接 GitHub API".to_string());
        assert_eq!(failed["latest_version"], json!(runtime_profile_version()));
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
    fn d47_parse_version_handles_rust_profile_and_legacy_release_order() {
        let legacy_release = parse_version("v1.2.19");
        let injected = parse_version("1.3.2-rc.1");
        assert!(injected > legacy_release);
        assert!(!(legacy_release > injected));
        assert_eq!(parse_version("1.3.2-rc.1"), injected);
        assert_eq!(parse_version("v1.3.2-rc.1"), injected);
        assert!(parse_version("1.3.2-rc.2") > injected);
        assert!(parse_version("1.3.2-rc.10") > parse_version("1.3.2-rc.2"));
        assert!(parse_version("1.3.2") > injected);
        assert!(parse_version("1.3.2+build.7") == parse_version("1.3.2"));
        assert!(parse_version("1.2.19") < parse_version("1.2.19.0"));
        assert!(parse_version("1.2.19") > parse_version("1.2.9"));
    }

    #[test]
    fn d47_injected_profile_version_drives_current_latest_and_update_compare() {
        let injected = "1.3.2-rc.1";
        let base = base_payload_for(injected);
        assert_eq!(base["current_version"], json!(injected));
        assert_eq!(base["latest_version"], json!(injected));
        assert_eq!(base["has_update"], json!(false));

        let failed = failure_payload_for(injected, "offline".to_string());
        assert_eq!(failed["current_version"], json!(injected));
        assert_eq!(failed["latest_version"], json!(injected));
        assert_eq!(failed["has_update"], json!(false));

        let legacy_tag = json!({
            "tag_name": "v1.2.19",
            "html_url": "https://github.com/cruz0407/guangyapan-fnos/releases/tag/v1.2.19",
            "name": "v1.2.19"
        });
        let mapped = apply_release_for(base_payload_for(injected), &legacy_tag, injected);
        assert_eq!(mapped["current_version"], json!(injected));
        assert_eq!(mapped["latest_version"], json!("1.2.19"));
        assert_eq!(
            mapped["has_update"],
            json!(false),
            "a pre-release runtime must not report GitHub v1.2.19 as an update/downgrade"
        );

        let newer_tag = json!({"tag_name": "v1.3.2"});
        let newer = apply_release_for(base_payload_for(injected), &newer_tag, injected);
        assert_eq!(newer["has_update"], json!(true));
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
