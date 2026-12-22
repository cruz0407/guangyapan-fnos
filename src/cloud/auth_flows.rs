//! Remaining account flows: OAuth 2.0 device authorization/polling and SMS
//! verification-code login. Every request reuses the isolated loopback
//! CONNECT + private CA `CloudClient` transport with TLS verification kept on,
//! redirects disabled and no direct fallback. Responses follow the sealed
//! legacy JSON contract without echoing tokens, verification codes, phone
//! numbers or upstream URLs in error text.
use super::*;
use reqwest::header::{HeaderMap, HeaderValue};
use serde_json::Map;
use std::time::Duration;

const ACCOUNT: &str = "https://account.guangyapan.com";
// Synthetic loopback-fixture application identity; no real OAuth secret is stored here.
const CLIENT_ID: &str = "loopback-fixture";
const CLIENT_SECRET: &str = "synthetic-only";
const AUTH_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_TEXT: usize = 256;
const HIDDEN: &str = "请求失败，已隐藏敏感信息";

enum Reply {
    Ok(Value),
    Status(u16, Value),
}

fn clean_digits(raw: &str) -> String {
    raw.chars().filter(char::is_ascii_digit).collect()
}

fn valid_phone(digits: &str) -> bool {
    digits.len() == 11 && digits.starts_with('1')
}

fn normalize_prefix(raw: &str) -> String {
    let trimmed = raw.trim();
    let base = if trimmed.is_empty() { "+86" } else { trimmed };
    if base.starts_with('+') {
        base.to_owned()
    } else {
        format!("+{base}")
    }
}

fn format_phone(phone_prefix: &str, digits: &str) -> String {
    format!("{} {digits}", normalize_prefix(phone_prefix))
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

fn nonempty(value: &Value) -> Option<&str> {
    value.as_str().filter(|text| !text.trim().is_empty())
}

fn ttl_seconds(data: &Value) -> f64 {
    data["expires_in"]
        .as_f64()
        .or_else(|| {
            data["expires_in"]
                .as_str()
                .and_then(|text| text.trim().parse::<f64>().ok())
        })
        .filter(|value| value.is_finite() && *value > 0.0)
        .unwrap_or(7200.0)
}

fn normalized_key(key: &str) -> String {
    key.to_ascii_lowercase().replace(['_', '-'], "")
}

fn sensitive_key(key: &str) -> bool {
    let key = normalized_key(key);
    [
        "token",
        "secret",
        "authorization",
        "accesskey",
        "signature",
        "creds",
        "credentials",
        "cookie",
        "password",
    ]
    .iter()
    .any(|marker| key.contains(marker))
}

fn contains_secret(text: &str, secrets: &[String]) -> bool {
    secrets
        .iter()
        .any(|secret| !secret.is_empty() && text.contains(secret.as_str()))
}

fn mask_text(raw: &str, secrets: &[String]) -> String {
    if raw.chars().any(char::is_control) {
        return HIDDEN.to_owned();
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let lower = trimmed.to_ascii_lowercase();
    let unsafe_markers = [
        "http://",
        "https://",
        "magnet:",
        "bearer ",
        "signature=",
        "access_token=",
        "refresh_token=",
        "client_secret",
        "sessiontoken",
    ];
    if contains_secret(trimmed, secrets)
        || unsafe_markers.iter().any(|marker| lower.contains(marker))
    {
        return HIDDEN.to_owned();
    }
    trimmed.chars().take(MAX_TEXT).collect()
}

fn localized_error(text: &str, secrets: &[String]) -> String {
    let lower = text.to_ascii_lowercase();
    if lower.contains("too frequent") {
        return "操作过于频繁，请稍后再试".to_owned();
    }
    if lower.contains("verification_code")
        || lower.contains("invalid verification")
        || lower.contains("code is invalid")
    {
        return "短信验证码错误或已过期".to_owned();
    }
    if lower.contains("captcha_required") || lower.contains("captcha_invalid") {
        return "触发安全验证，请稍后重试或使用扫码登录".to_owned();
    }
    mask_text(text, secrets)
}

fn account_error(data: &Value, status: u16, secrets: &[String]) -> String {
    if let Some(details) = data.get("details").and_then(Value::as_array) {
        for item in details {
            if let Some(message) = item
                .get("message")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|text| !text.is_empty())
            {
                if message.to_ascii_lowercase().contains("too frequent") {
                    return "操作过于频繁，请稍后再试".to_owned();
                }
                return mask_text(message, secrets);
            }
        }
    }
    let description = data
        .get("error_description")
        .and_then(Value::as_str)
        .or_else(|| data.get("error").and_then(Value::as_str))
        .map(str::trim)
        .filter(|text| !text.is_empty());
    if let Some(description) = description {
        let mapped = localized_error(description, secrets);
        if !mapped.is_empty() {
            return mapped;
        }
    }
    format!("请求失败 (HTTP {status})")
}

fn sanitize_payload(value: &Value, secrets: &[String]) -> Value {
    match value {
        Value::Object(map) => {
            let mut sanitized = Map::new();
            for (key, child) in map {
                if sensitive_key(key) {
                    continue;
                }
                sanitized.insert(key.clone(), sanitize_payload(child, secrets));
            }
            Value::Object(sanitized)
        }
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|item| sanitize_payload(item, secrets))
                .collect(),
        ),
        Value::String(text) => {
            if contains_secret(text, secrets) || text.chars().any(char::is_control) {
                Value::String("[redacted]".to_owned())
            } else if text.chars().count() > 2048 {
                Value::String(text.chars().take(2048).collect())
            } else {
                Value::String(text.clone())
            }
        }
        other => other.clone(),
    }
}

fn failed(message: &str) -> Value {
    json!({"status": "failed", "error": message})
}

impl CloudClient {
    async fn session_secrets(&self, extra: &[&str]) -> Vec<String> {
        let mut secrets = Vec::new();
        {
            let session = self.session.lock().await;
            if session.access.len() >= 4 {
                secrets.push(session.access.clone());
            }
            if session.refresh.len() >= 4 {
                secrets.push(session.refresh.clone());
            }
        }
        for value in extra {
            let trimmed = value.trim();
            if trimmed.len() >= 4 && !secrets.iter().any(|item| item == trimmed) {
                secrets.push(trimmed.to_owned());
            }
        }
        secrets
    }

    fn ensure_device_id_saved(&self) {
        if !self
            .device_id_saved
            .swap(true, std::sync::atomic::Ordering::SeqCst)
        {
            let _ = (self.persist)(&json!({"device_id": self.device_id}));
        }
    }

    fn account_headers(&self, captcha: Option<&str>) -> Vec<(&'static str, String)> {
        let mut headers = vec![
            ("accept-language", "zh-CN".to_owned()),
            ("x-client-id", CLIENT_ID.to_owned()),
            ("x-sdk-version", "0.2.1".to_owned()),
            ("x-protocol-version", "301".to_owned()),
            ("x-platform-version", "0".to_owned()),
            ("x-device-id", self.device_id.clone()),
            ("x-device-name", "fnOS-NAS".to_owned()),
            ("x-device-model", "PC".to_owned()),
        ];
        if let Some(token) = captcha.filter(|token| !token.is_empty()) {
            headers.push(("x-captcha-token", token.to_owned()));
        }
        headers
    }

    async fn account_call(
        &self,
        url: &str,
        headers: Vec<(&'static str, String)>,
        body: Option<&Value>,
    ) -> Result<Reply> {
        let mut map = HeaderMap::new();
        for (name, value) in headers {
            let value = HeaderValue::from_str(&value).map_err(|_| CloudError::InvalidResponse)?;
            map.insert(reqwest::header::HeaderName::from_static(name), value);
        }
        let mut request = if body.is_some() {
            self.http.post(url)
        } else {
            self.http.get(url)
        }
        .timeout(AUTH_TIMEOUT)
        .header(CONTENT_TYPE, "application/json")
        .headers(map);
        if let Some(body) = body {
            request = request.body(body.to_string());
        }
        let mut response = request.send().await.map_err(|_| CloudError::Transport)?;
        let status = response.status().as_u16();
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| CloudError::Transport)? {
            if chunk.len() > MAX_RESPONSE - bytes.len() {
                return Err(CloudError::InvalidResponse);
            }
            bytes.extend_from_slice(&chunk);
        }
        let parsed = serde_json::from_slice::<Value>(&bytes).ok();
        if (200..=299).contains(&status) {
            match parsed {
                Some(value) if value.is_object() => Ok(Reply::Ok(value)),
                _ => Err(CloudError::InvalidResponse),
            }
        } else {
            Ok(Reply::Status(
                status,
                parsed.filter(Value::is_object).unwrap_or(Value::Null),
            ))
        }
    }

    async fn fetch_captcha(
        &self,
        action: &str,
        meta: Value,
        secrets: &[String],
    ) -> std::result::Result<String, String> {
        let body = json!({
            "client_id": CLIENT_ID,
            "action": action,
            "device_id": self.device_id,
            "meta": meta,
        });
        match self
            .account_call(
                &format!("{ACCOUNT}/v1/shield/captcha/init"),
                self.account_headers(None),
                Some(&body),
            )
            .await
        {
            Ok(Reply::Ok(data)) => {
                let token = data["captcha_token"]
                    .as_str()
                    .unwrap_or("")
                    .trim()
                    .to_owned();
                if token.is_empty() && nonempty(&data["url"]).is_some() {
                    return Err("当前网络环境触发滑块安全验证，请使用扫码登录或稍后再试".to_owned());
                }
                Ok(token)
            }
            Ok(Reply::Status(status, data)) => Err(account_error(&data, status, secrets)),
            Err(CloudError::InvalidResponse) => Err("云端返回格式无效".to_owned()),
            Err(CloudError::Persistence) => Err("认证信息持久化失败".to_owned()),
            Err(_) => Err("云端请求失败".to_owned()),
        }
    }

    /// RFC 8628 device authorization request. Returns the upstream payload with
    /// sensitive keys stripped, or `{"error": ...}` on any failure.
    pub async fn create_device_authorization(&self) -> Value {
        let secrets = self.session_secrets(&[]).await;
        let body = json!({"client_id": CLIENT_ID});
        match self
            .account_call(
                &format!("{ACCOUNT}/v1/auth/device/code"),
                Vec::new(),
                Some(&body),
            )
            .await
        {
            Ok(Reply::Ok(data)) => sanitize_payload(&data, &secrets),
            Ok(Reply::Status(status, data)) => {
                let description = data
                    .get("error_description")
                    .and_then(Value::as_str)
                    .or_else(|| data.get("error").and_then(Value::as_str))
                    .map(str::trim)
                    .filter(|text| !text.is_empty());
                let message = match description {
                    Some(text) => mask_text(text, &secrets),
                    None => format!("HTTP {status}"),
                };
                json!({"error": message})
            }
            Err(CloudError::InvalidResponse) => json!({"error": "云端返回格式无效"}),
            Err(_) => json!({"error": "云端请求失败"}),
        }
    }

    /// Poll the OAuth token endpoint for a device code. Legacy statuses
    /// (pending/slow_down/expired/denied/failed/success) are preserved, but a
    /// token is only committed after profile validation succeeds.
    pub async fn poll_device_token(&self, device_code: &str) -> Result<Value> {
        let secrets = self.session_secrets(&[]).await;
        let body = json!({
            "client_id": CLIENT_ID,
            "grant_type": "urn:ietf:params:oauth:grant-type:device_code",
            "device_code": device_code,
        });
        let reply = match self
            .account_call(&format!("{ACCOUNT}/v1/auth/token"), Vec::new(), Some(&body))
            .await
        {
            Ok(reply) => reply,
            Err(CloudError::InvalidResponse) => return Ok(failed("云端返回格式无效")),
            Err(_) => return Ok(failed("云端请求失败")),
        };
        match reply {
            Reply::Ok(data) => {
                let Some(access) = nonempty(&data["access_token"]) else {
                    return Ok(failed("云端未返回有效令牌"));
                };
                let refresh = data["refresh_token"].as_str().unwrap_or("").trim();
                let sub = data["sub"].as_str().unwrap_or("").trim();
                let ttl = ttl_seconds(&data);
                match self.accept_with(access, refresh, ttl, Some(sub)).await {
                    Ok((user, _)) => Ok(json!({"status": "success", "user": user})),
                    Err(CloudError::Persistence) => Err(CloudError::Persistence),
                    Err(_) => Ok(failed("Token 验证失败")),
                }
            }
            Reply::Status(status, data) => {
                let err_type = data["error"].as_str().unwrap_or("").trim();
                match err_type {
                    "authorization_pending" => Ok(json!({"status": "pending"})),
                    "slow_down" => Ok(json!({"status": "slow_down"})),
                    "expired_token" => Ok(json!({
                        "status": "expired",
                        "error": "二维码已过期，请点击刷新"
                    })),
                    "access_denied" => Ok(json!({
                        "status": "denied",
                        "error": "用户已取消或拒绝授权"
                    })),
                    _ => {
                        let description = data
                            .get("error_description")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|text| !text.is_empty())
                            .or(if err_type.is_empty() {
                                None
                            } else {
                                Some(err_type)
                            });
                        let message = match description {
                            Some(text) => mask_text(text, &secrets),
                            None => format!("HTTP {status}"),
                        };
                        Ok(failed(&message))
                    }
                }
            }
        }
    }

    /// Send an SMS login verification code through the shield captcha and
    /// account verification endpoints.
    pub async fn send_sms_code(&self, phone: &str, phone_prefix: &str) -> Value {
        let digits = clean_digits(phone);
        if !valid_phone(&digits) {
            return failed("请输入正确的 11 位手机号码");
        }
        let formatted = format_phone(phone_prefix, &digits);
        self.ensure_device_id_saved();
        let secrets = self.session_secrets(&[&digits, &formatted]).await;
        let captcha = match self
            .fetch_captcha(
                "POST:/v1/auth/verification",
                json!({"phone_number": formatted}),
                &secrets,
            )
            .await
        {
            Ok(token) => token,
            Err(message) => return failed(&message),
        };
        let body = json!({
            "client_id": CLIENT_ID,
            "phone_number": formatted,
            "target": "ANY",
            "usage": "SIGN_IN",
            "selected_channel": "VERIFICATION_PHONE",
        });
        match self
            .account_call(
                &format!("{ACCOUNT}/v1/auth/verification"),
                self.account_headers(Some(&captcha)),
                Some(&body),
            )
            .await
        {
            Ok(Reply::Ok(data)) => {
                let verification_id = data["verification_id"]
                    .as_str()
                    .map(str::trim)
                    .unwrap_or("");
                if verification_id.is_empty() {
                    return failed("未获取到验证码会话 ID，请稍后重试");
                }
                let is_user = data.get("is_user").map(truthy).unwrap_or(true);
                json!({
                    "status": "success",
                    "verification_id": verification_id,
                    "is_user": is_user,
                })
            }
            Ok(Reply::Status(status, data)) => failed(&account_error(&data, status, &secrets)),
            Err(CloudError::InvalidResponse) => failed("云端返回格式无效"),
            Err(_) => failed("云端请求失败"),
        }
    }

    /// Verify the SMS code and sign in (or sign up) with the resulting token.
    /// The candidate token is validated before it replaces the active session.
    pub async fn login_with_sms_code(
        &self,
        phone: &str,
        verification_code: &str,
        verification_id: &str,
        is_user: bool,
        phone_prefix: &str,
    ) -> Result<Value> {
        let digits = clean_digits(phone);
        if !valid_phone(&digits) {
            return Ok(failed("请输入正确的 11 位手机号码"));
        }
        let verification_id = verification_id.trim();
        if verification_id.is_empty() {
            return Ok(failed("请先获取短信验证码"));
        }
        let code = clean_digits(verification_code);
        if code.is_empty() {
            return Ok(failed("请输入短信验证码"));
        }
        let formatted = format_phone(phone_prefix, &digits);
        self.ensure_device_id_saved();
        let mut secrets = self
            .session_secrets(&[&digits, &formatted, &code, verification_id])
            .await;
        let verify_body = json!({
            "client_id": CLIENT_ID,
            "verification_code": code,
            "verification_id": verification_id,
        });
        let verify = match self
            .account_call(
                &format!("{ACCOUNT}/v1/auth/verification/verify"),
                self.account_headers(None),
                Some(&verify_body),
            )
            .await
        {
            Ok(Reply::Ok(data)) => data,
            Ok(Reply::Status(status, data)) => {
                return Ok(failed(&account_error(&data, status, &secrets)));
            }
            Err(CloudError::InvalidResponse) => return Ok(failed("云端返回格式无效")),
            Err(_) => return Ok(failed("云端请求失败")),
        };
        let verification_token = verify["verification_token"]
            .as_str()
            .map(str::trim)
            .unwrap_or("")
            .to_owned();
        if verification_token.is_empty() {
            return Ok(failed("验证码校验失败，请重新获取验证码"));
        }
        if verification_token.len() >= 4 {
            secrets.push(verification_token.clone());
        }
        let (url, headers, body) = if is_user {
            let captcha = match self
                .fetch_captcha(
                    "POST:/v1/auth/signin",
                    json!({"phone_number": formatted}),
                    &secrets,
                )
                .await
            {
                Ok(token) => token,
                Err(message) => return Ok(failed(&message)),
            };
            (
                format!("{ACCOUNT}/v1/auth/signin"),
                self.account_headers(Some(&captcha)),
                json!({
                    "client_id": CLIENT_ID,
                    "username": formatted,
                    "verification_code": code,
                    "verification_token": verification_token,
                }),
            )
        } else {
            (
                format!("{ACCOUNT}/v1/auth/signup"),
                self.account_headers(None),
                json!({
                    "client_id": CLIENT_ID,
                    "client_secret": CLIENT_SECRET,
                    "phone_number": formatted,
                    "verification_code": code,
                    "verification_token": verification_token,
                }),
            )
        };
        let data = match self.account_call(&url, headers, Some(&body)).await {
            Ok(Reply::Ok(data)) => data,
            Ok(Reply::Status(status, data)) => {
                return Ok(failed(&account_error(&data, status, &secrets)));
            }
            Err(CloudError::InvalidResponse) => return Ok(failed("云端返回格式无效")),
            Err(_) => return Ok(failed("云端请求失败")),
        };
        let Some(access) = nonempty(&data["access_token"]) else {
            return Ok(failed("云端未返回有效令牌"));
        };
        let refresh = data["refresh_token"].as_str().unwrap_or("").trim();
        let sub = data["sub"].as_str().unwrap_or("").trim();
        let ttl = ttl_seconds(&data);
        match self.accept_with(access, refresh, ttl, Some(sub)).await {
            Ok((user, _)) => Ok(json!({"status": "success", "user": user})),
            Err(CloudError::Persistence) => Err(CloudError::Persistence),
            Err(_) => Ok(failed("Token 验证失败")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phone_validation_and_prefix_formatting_match_legacy() {
        assert_eq!(clean_digits("138-0013-8000"), "13800138000");
        assert!(valid_phone("13800138000"));
        assert!(!valid_phone("23800138000"));
        assert!(!valid_phone("1380013800"));
        assert_eq!(format_phone("+86", "13800138000"), "+86 13800138000");
        assert_eq!(format_phone("86", "13800138000"), "+86 13800138000");
        assert_eq!(format_phone("  ", "13800138000"), "+86 13800138000");
        assert_eq!(format_phone("+1", "13800138000"), "+1 13800138000");
    }

    #[test]
    fn account_error_mapping_matches_legacy_messages() {
        let secrets = vec!["13800138000".to_owned(), "123456".to_owned()];
        assert_eq!(
            account_error(
                &json!({"error_description": "too frequent requests"}),
                429,
                &secrets
            ),
            "操作过于频繁，请稍后再试"
        );
        assert_eq!(
            account_error(
                &json!({"error_description": "verification_code expired"}),
                400,
                &secrets
            ),
            "短信验证码错误或已过期"
        );
        assert_eq!(
            account_error(&json!({"error": "captcha_required"}), 403, &secrets),
            "触发安全验证，请稍后重试或使用扫码登录"
        );
        assert_eq!(
            account_error(
                &json!({"details": [{"message": "too frequent now"}]}),
                429,
                &secrets
            ),
            "操作过于频繁，请稍后再试"
        );
        assert_eq!(
            account_error(
                &json!({"details": [{"message": "phone 13800138000 blocked"}]}),
                400,
                &secrets
            ),
            HIDDEN
        );
        assert_eq!(
            account_error(&json!({}), 503, &secrets),
            "请求失败 (HTTP 503)"
        );
    }

    #[test]
    fn sensitive_text_and_payload_are_masked() {
        let secrets = vec!["synthetic-access-token".to_owned()];
        for raw in [
            "echo synthetic-access-token",
            "https://example.invalid/p?signature=synthetic",
            "Bearer synthetic",
            "line\nsynthetic",
            "access_token=synthetic",
        ] {
            let masked = mask_text(raw, &secrets);
            assert!(!masked.contains("synthetic"), "{raw} -> {masked}");
        }
        assert_eq!(mask_text("plain failure", &secrets), "plain failure");
        let payload = sanitize_payload(
            &json!({
                "device_code": "dev-code-1",
                "verification_uri_complete": "https://example.invalid/device?code=abc",
                "access_token": "synthetic-access-token",
                "nested": {"client_secret": "synthetic", "ok": 1}
            }),
            &secrets,
        );
        assert_eq!(payload["device_code"], "dev-code-1");
        assert_eq!(
            payload["verification_uri_complete"],
            "https://example.invalid/device?code=abc"
        );
        assert!(payload.get("access_token").is_none());
        assert!(payload["nested"].get("client_secret").is_none());
        assert_eq!(payload["nested"]["ok"], 1);
    }

    #[test]
    fn truthy_and_expiry_parsing_are_defensive() {
        assert!(truthy(&json!(true)));
        assert!(!truthy(&json!(false)));
        assert!(!truthy(&json!(0)));
        assert!(!truthy(&json!("")));
        assert!(truthy(&json!("false")));
        assert!(!truthy(&Value::Null));
        assert_eq!(ttl_seconds(&json!({"expires_in": 3600})), 3600.0);
        assert_eq!(ttl_seconds(&json!({"expires_in": "1800"})), 1800.0);
        assert_eq!(ttl_seconds(&json!({"expires_in": 0})), 7200.0);
        assert_eq!(ttl_seconds(&json!({"expires_in": "bad"})), 7200.0);
        assert_eq!(ttl_seconds(&json!({})), 7200.0);
    }
}
