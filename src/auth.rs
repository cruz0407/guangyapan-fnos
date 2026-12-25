use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::crypto::{
    HmacSha256, constant_time_eq, hex_decode, hex_encode, pbkdf2_hmac_sha256, random_bytes,
};

pub const PBKDF2_ITERATIONS: u32 = 120_000;
pub const SESSION_TTL_SECS: i64 = 30 * 86400;

pub fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}

pub fn hash_password(password: &str) -> String {
    let salt = random_bytes::<16>();
    let dk = pbkdf2_hmac_sha256(password.as_bytes(), &salt, PBKDF2_ITERATIONS, 32);
    format!("pbkdf2_sha256${}${}", hex_encode(&salt), hex_encode(&dk))
}

pub fn verify_password(password: &str, stored: &str) -> bool {
    if stored.is_empty() {
        return true;
    }
    let mut parts = stored.split('$');
    let (Some("pbkdf2_sha256"), Some(salt_hex), Some(expected_hex), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    let Some(salt) = hex_decode(salt_hex) else {
        return false;
    };
    let Some(expected) = hex_decode(expected_hex) else {
        return false;
    };
    let actual = pbkdf2_hmac_sha256(
        password.as_bytes(),
        &salt,
        PBKDF2_ITERATIONS,
        expected.len(),
    );
    constant_time_eq(&actual, &expected)
}

fn password_tag(password_hash: &str) -> &str {
    if password_hash.is_empty() {
        "open"
    } else if password_hash.len() <= 16 {
        password_hash
    } else {
        &password_hash[password_hash.len() - 16..]
    }
}

fn sign_payload(secret: &str, payload: &str) -> String {
    let mac = HmacSha256::new(secret.as_bytes());
    hex_encode(&mac.mac(payload.as_bytes()))
}

pub fn issue_session_token(
    secret: &str,
    password_hash: &str,
    now_secs: i64,
    ttl_secs: i64,
) -> String {
    let exp = now_secs + ttl_secs;
    let nonce = hex_encode(&random_bytes::<12>());
    let payload = format!("{exp}.{nonce}.{}", password_tag(password_hash));
    let sig = sign_payload(secret, &payload);
    format!("{exp}.{nonce}.{sig}")
}

pub fn verify_session_token(
    token: &str,
    secret: &str,
    password_hash: &str,
    revoked: &HashMap<String, i64>,
    now_secs: i64,
) -> bool {
    if password_hash.is_empty() {
        return true;
    }
    let token = token.trim();
    if token.is_empty() {
        return false;
    }
    let mut parts = token.split('.');
    let (Some(exp_str), Some(nonce), Some(sig), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    let Ok(exp) = exp_str.parse::<i64>() else {
        return false;
    };
    if now_secs >= exp {
        return false;
    }
    if revoked.get(nonce).is_some_and(|exp| *exp > now_secs) {
        return false;
    }
    let payload = format!("{exp}.{nonce}.{}", password_tag(password_hash));
    let expected = sign_payload(secret, &payload);
    constant_time_eq(sig.as_bytes(), expected.as_bytes())
}

/// Verify signature/expiry and return `(nonce, exp)` for a live token. Used by
/// logout so unauthenticated forged tokens can never grow the revocation set.
pub fn verify_token_for_revocation(
    token: &str,
    secret: &str,
    password_hash: &str,
    now_secs: i64,
) -> Option<(String, i64)> {
    if password_hash.is_empty() {
        return None;
    }
    let token = token.trim();
    if token.is_empty() {
        return None;
    }
    let mut parts = token.split('.');
    let (Some(exp_str), Some(nonce), Some(sig), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return None;
    };
    if nonce.is_empty() || sig.is_empty() {
        return None;
    }
    let exp = exp_str.parse::<i64>().ok()?;
    if now_secs >= exp {
        return None;
    }
    let payload = format!("{exp}.{nonce}.{}", password_tag(password_hash));
    let expected = sign_payload(secret, &payload);
    constant_time_eq(sig.as_bytes(), expected.as_bytes()).then(|| (nonce.to_string(), exp))
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn token_nonce(token: &str) -> Option<String> {
    let mut parts = token.trim().split('.');
    let (_exp, nonce, sig, rest) = (parts.next()?, parts.next()?, parts.next()?, parts.next());
    if rest.is_some() || nonce.is_empty() || sig.is_empty() {
        return None;
    }
    Some(nonce.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const VECTOR_PASSWORD: &str = "parity-pass-123";
    const VECTOR_HASH: &str = "pbkdf2_sha256$00112233445566778899aabbccddeeff$18a9b4fd4bbf4637663c04bfbfbfaade4f1edeff07caacfd33f5ca5e9d149147";

    #[test]
    fn password_hash_verifies_python_pbkdf2_vector() {
        assert!(verify_password(VECTOR_PASSWORD, VECTOR_HASH));
        assert!(!verify_password("wrong-password", VECTOR_HASH));
        assert!(!verify_password(VECTOR_PASSWORD, "not-a-hash"));
        assert!(!verify_password(VECTOR_PASSWORD, "pbkdf2_sha256$zz$zz"));
    }

    #[test]
    fn password_hash_format_is_pbkdf2_and_salted() {
        let first = hash_password("parity-new-pass");
        let second = hash_password("parity-new-pass");
        assert!(first.starts_with("pbkdf2_sha256$"));
        let parts: Vec<&str> = first.split('$').collect();
        assert_eq!(parts.len(), 3);
        assert_eq!(parts[1].len(), 32);
        assert_eq!(parts[2].len(), 64);
        assert!(parts[1].chars().all(|c| c.is_ascii_hexdigit()));
        assert!(parts[2].chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(first, second);
        assert!(verify_password("parity-new-pass", &first));
        assert!(verify_password("parity-new-pass", &second));
        assert!(!verify_password("different", &first));
    }

    #[test]
    fn session_token_roundtrip_expiry_revocation_and_password_fingerprint() {
        let secret = "s".repeat(64);
        let now = 1_700_000_000i64;
        let token = issue_session_token(&secret, VECTOR_HASH, now, 30 * 86400);
        let parts: Vec<&str> = token.split('.').collect();
        assert_eq!(parts.len(), 3);
        assert_eq!(parts[0], (now + 30 * 86400).to_string());
        assert_eq!(parts[1].len(), 24);
        assert_eq!(parts[2].len(), 64);
        assert!(verify_session_token(
            &token,
            &secret,
            VECTOR_HASH,
            &HashMap::new(),
            now + 1
        ));
        assert!(!verify_session_token(
            &token,
            &"x".repeat(64),
            VECTOR_HASH,
            &HashMap::new(),
            now + 1
        ));
        assert!(!verify_session_token(
            &token,
            &secret,
            "pbkdf2_sha256$aa$differentfingerprint",
            &HashMap::new(),
            now + 1
        ));
        assert!(!verify_session_token(
            &token,
            &secret,
            VECTOR_HASH,
            &HashMap::new(),
            now + 30 * 86400
        ));

        let nonce = token_nonce(&token).unwrap();
        let mut revoked = HashMap::new();
        revoked.insert(nonce, now + 30 * 86400);
        assert!(!verify_session_token(
            &token,
            &secret,
            VECTOR_HASH,
            &revoked,
            now + 1
        ));
        assert!(token_nonce(&token).is_some());
        assert!(verify_token_for_revocation(&token, &secret, VECTOR_HASH, now + 1).is_some());
        assert!(
            verify_token_for_revocation("1.forged.00", &secret, VECTOR_HASH, now + 1).is_none()
        );
        assert!(!verify_session_token(
            "garbage",
            &secret,
            VECTOR_HASH,
            &HashMap::new(),
            now + 1
        ));
        assert!(!verify_session_token(
            "",
            &secret,
            VECTOR_HASH,
            &HashMap::new(),
            now + 1
        ));
    }

    #[test]
    fn disabled_password_allows_verification() {
        let secret = "s".repeat(64);
        assert!(verify_password("", ""));
        assert!(verify_session_token("", &secret, "", &HashMap::new(), 0));
    }
}
