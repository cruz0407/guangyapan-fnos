//! Cloud/account/upload event logging helpers shared by the Web route layer.
//!
//! Legacy `web_server.py` wrote account, file, upload and cloud-add events into
//! the same `AppLogger` categories (`system` / `cloud`) exposed by
//! `/api/logs`. These helpers keep the message format aligned while making
//! sure tokens, passwords, SMS verification codes, signed URLs, device
//! fingerprints (`did`/`smid`) and credentials never reach the log store.

use crate::local_admin::LogStore;

/// Mask a phone number like the legacy route did: first 3 + `****` + last 4
/// when long enough, otherwise unchanged (legacy behaviour for short input).
pub fn mask_phone(phone: &str) -> String {
    let chars: Vec<char> = phone.chars().collect();
    if chars.len() >= 7 {
        let head: String = chars[..3].iter().collect();
        let tail: String = chars[chars.len() - 4..].iter().collect();
        format!("{head}****{tail}")
    } else {
        phone.to_owned()
    }
}

/// Scrub free-form details before writing them to the log store.
///
/// Control characters are flattened, URL-like or credential-like tokens are
/// replaced, and the result is bounded so an upstream error cannot flood the
/// log entry.
pub fn sanitize_details(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect();
    let mut words: Vec<String> = Vec::new();
    let mut redact_next = false;
    for word in cleaned.split_whitespace() {
        let lower = word.to_ascii_lowercase();
        let sensitive = redact_next
            || lower.contains("://")
            || lower.starts_with("magnet:")
            || lower.contains("bearer")
            || lower.contains("access_token")
            || lower.contains("refresh_token")
            || lower.contains("token=")
            || lower.contains("token:")
            || lower.contains("password")
            || lower.contains("secret")
            || lower.contains("signature")
            || lower.contains("authorization")
            || lower.contains("credential")
            || lower.contains("smid")
            || lower.contains("device_id")
            || lower.contains("did=")
            || lower.contains("captcha")
            || lower.contains("verification_code");
        redact_next = lower == "bearer" || lower.ends_with("authorization:");
        if sensitive {
            words.push("[redacted]".to_owned());
        } else {
            words.push(word.to_owned());
        }
    }
    words.join(" ").chars().take(300).collect()
}

/// Record a `system` category event (account, file, upload lifecycle).
pub fn system(logs: &LogStore, level: &str, message: &str, details: &str) {
    logs.log(level, "system", message, &sanitize_details(details));
}

/// Record a `cloud` category event (cloud-add resolve/magnet/torrent/control).
pub fn cloud(logs: &LogStore, level: &str, message: &str, details: &str) {
    logs.log(level, "cloud", message, &sanitize_details(details));
}

/// Sanitize an error value for the `details` column.
pub fn error_details(error: &str) -> String {
    sanitize_details(error)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phone_masking_matches_legacy_shape() {
        assert_eq!(mask_phone("13800138000"), "138****8000");
        assert_eq!(mask_phone("12345"), "12345");
        assert_eq!(mask_phone(""), "");
    }

    #[test]
    fn details_never_keep_urls_or_credentials() {
        let scrubbed = sanitize_details(
            "错误: https://api.example.com/file?signature=abc Bearer abc.def access_token=secret\n\tsmid-123",
        );
        assert!(!scrubbed.contains("https://"));
        assert!(!scrubbed.contains("abc.def"));
        assert!(!scrubbed.contains("access_token"));
        assert!(!scrubbed.contains("smid-123"));
        assert!(!scrubbed.contains('\n'));
        assert!(scrubbed.contains("[redacted]"));
    }

    #[test]
    fn log_entries_are_written_to_the_requested_category() {
        let logs = LogStore::new();
        system(&logs, "SUCCESS", "🔑 用户使用 Token 成功登录网盘", "");
        cloud(&logs, "INFO", "⏸️ 暂停云端离线任务 (ID: t1)", "");
        let system_logs = logs.get_logs(Some("system"), None, None, 50, 0);
        let cloud_logs = logs.get_logs(Some("cloud"), None, None, 50, 0);
        assert_eq!(system_logs["total"], 1);
        assert_eq!(cloud_logs["total"], 1);
        assert!(
            system_logs["logs"][0]["message"]
                .as_str()
                .unwrap()
                .contains("Token")
        );
    }
}
