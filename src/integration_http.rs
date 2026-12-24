//! Route classification for the paired integration API.
//!
//! Manual token configuration (`token_hash`, environment token, handwritten
//! `allowed_roots`) is intentionally gone. Authentication lives in the paired
//! client store (`implementation/pairing.rs`, re-exported by `integration`):
//! public pairing requests/polls, administrator approval endpoints (Web session
//! auth), and credential-authenticated job endpoints carried in the existing
//! `X-Integration-Token` header.

use serde_json::{Value, json};

pub const API_CONTRACT: &str = "guangyapan-download-integration/v1";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Endpoint {
    PairCreate,
    PairPoll(String),
    AdminPairList,
    AdminApprove(String),
    AdminReject(String),
    AdminClientsList,
    AdminClientRevoke(String),
    ClientSelfRevoke,
    Health,
    Resolve,
    JobsList,
    JobsCreate,
    JobGet(String),
    JobRetry(String),
    JobCancel(String),
    NotFound,
}

impl Endpoint {
    pub fn requires_admin(&self) -> bool {
        matches!(
            self,
            Self::AdminPairList
                | Self::AdminApprove(_)
                | Self::AdminReject(_)
                | Self::AdminClientsList
                | Self::AdminClientRevoke(_)
        )
    }

    pub fn requires_credential(&self) -> bool {
        matches!(
            self,
            Self::Health
                | Self::Resolve
                | Self::JobsList
                | Self::JobsCreate
                | Self::JobGet(_)
                | Self::JobRetry(_)
                | Self::JobCancel(_)
                | Self::ClientSelfRevoke
        )
    }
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

pub fn classify(method: &str, path: &str) -> Endpoint {
    let method = method.trim().to_ascii_uppercase();
    let relative = path
        .strip_prefix("/api/integration")
        .unwrap_or(path)
        .trim_end_matches('/');
    match (method.as_str(), relative) {
        ("POST", "/pair/requests") => Endpoint::PairCreate,
        ("GET", "/pair/requests") => Endpoint::AdminPairList,
        ("GET", "/clients") => Endpoint::AdminClientsList,
        ("POST", "/clients/self/revoke") => Endpoint::ClientSelfRevoke,
        ("DELETE", "/clients/self") => Endpoint::ClientSelfRevoke,
        ("GET", "/health") => Endpoint::Health,
        ("POST", "/resolve") => Endpoint::Resolve,
        ("GET", "/jobs") => Endpoint::JobsList,
        ("POST", "/jobs") => Endpoint::JobsCreate,
        _ => {
            if let Some(rest) = relative.strip_prefix("/pair/requests/") {
                let segments: Vec<&str> = rest.split('/').collect();
                match (method.as_str(), segments.as_slice()) {
                    ("GET", [id]) if !id.is_empty() => {
                        return Endpoint::PairPoll(percent_decode(id));
                    }
                    ("POST", [id, "approve"]) if !id.is_empty() => {
                        return Endpoint::AdminApprove(percent_decode(id));
                    }
                    ("POST", [id, "reject"]) if !id.is_empty() => {
                        return Endpoint::AdminReject(percent_decode(id));
                    }
                    _ => {}
                }
            }
            if let Some(rest) = relative.strip_prefix("/clients/") {
                let segments: Vec<&str> = rest.split('/').collect();
                match (method.as_str(), segments.as_slice()) {
                    ("DELETE", [id]) if !id.is_empty() => {
                        return Endpoint::AdminClientRevoke(percent_decode(id));
                    }
                    ("POST", [id, "revoke"]) if !id.is_empty() => {
                        return Endpoint::AdminClientRevoke(percent_decode(id));
                    }
                    _ => {}
                }
            }
            if let Some(rest) = relative.strip_prefix("/jobs/") {
                let segments: Vec<&str> = rest.split('/').collect();
                match (method.as_str(), segments.as_slice()) {
                    ("GET", [id]) if !id.is_empty() => {
                        return Endpoint::JobGet(percent_decode(id));
                    }
                    ("POST", [id, "retry"]) if !id.is_empty() => {
                        return Endpoint::JobRetry(percent_decode(id));
                    }
                    ("POST", [id, "cancel"]) if !id.is_empty() => {
                        return Endpoint::JobCancel(percent_decode(id));
                    }
                    _ => {}
                }
            }
            Endpoint::NotFound
        }
    }
}

pub fn health_payload(app_version: &str, clients_count: usize) -> Value {
    json!({
        "enabled": true,
        "version": app_version,
        "api": API_CONTRACT,
        "clients_count": clients_count,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_public_pairing_poll_admin_and_job_routes() {
        assert_eq!(
            classify("POST", "/api/integration/pair/requests"),
            Endpoint::PairCreate
        );
        assert_eq!(
            classify("GET", "/api/integration/pair/requests/pair-abc"),
            Endpoint::PairPoll("pair-abc".into())
        );
        assert_eq!(
            classify("GET", "/api/integration/pair/requests"),
            Endpoint::AdminPairList
        );
        assert_eq!(
            classify("POST", "/api/integration/pair/requests/pair%2Dabc/approve"),
            Endpoint::AdminApprove("pair-abc".into())
        );
        assert_eq!(
            classify("POST", "/api/integration/pair/requests/pair-abc/reject"),
            Endpoint::AdminReject("pair-abc".into())
        );
        assert_eq!(
            classify("GET", "/api/integration/clients"),
            Endpoint::AdminClientsList
        );
        assert_eq!(
            classify("DELETE", "/api/integration/clients/client-one"),
            Endpoint::AdminClientRevoke("client-one".into())
        );
        assert_eq!(
            classify("POST", "/api/integration/clients/self/revoke"),
            Endpoint::ClientSelfRevoke
        );
        assert_eq!(
            classify("DELETE", "/api/integration/clients/self"),
            Endpoint::ClientSelfRevoke
        );
        assert_eq!(
            classify("POST", "/api/integration/clients/client-one/revoke"),
            Endpoint::AdminClientRevoke("client-one".into())
        );
        assert_eq!(classify("GET", "/api/integration/health"), Endpoint::Health);
        assert_eq!(
            classify("POST", "/api/integration/resolve"),
            Endpoint::Resolve
        );
        assert_eq!(
            classify("GET", "/api/integration/resolve"),
            Endpoint::NotFound
        );
        assert_eq!(
            classify("POST", "/api/integration/jobs"),
            Endpoint::JobsCreate
        );
        assert_eq!(classify("GET", "/api/integration/jobs"), Endpoint::JobsList);
        assert_eq!(
            classify("GET", "/api/integration/jobs/gy%2Done"),
            Endpoint::JobGet("gy-one".into())
        );
        assert_eq!(
            classify("POST", "/api/integration/jobs/gy-one/retry"),
            Endpoint::JobRetry("gy-one".into())
        );
        assert_eq!(
            classify("POST", "/api/integration/jobs/gy-one/cancel"),
            Endpoint::JobCancel("gy-one".into())
        );
        assert_eq!(
            classify("POST", "/api/integration/health"),
            Endpoint::NotFound
        );
        assert_eq!(
            classify("GET", "/api/integration/unknown"),
            Endpoint::NotFound
        );
        assert_eq!(
            classify("DELETE", "/api/integration/jobs/gy-one"),
            Endpoint::NotFound
        );
        assert_eq!(
            classify("GET", "/api/integration/pair/requests/"),
            Endpoint::AdminPairList
        );
    }

    #[test]
    fn health_reports_runtime_version_separately_from_api_contract() {
        let body = health_payload("1.3.2", 2);
        assert_eq!(body["enabled"], json!(true));
        assert_eq!(body["version"], json!("1.3.2"));
        assert_eq!(body["api"], json!("guangyapan-download-integration/v1"));
        assert_ne!(body["api"], body["version"]);
        assert_eq!(body["clients_count"], json!(2));
        assert!(body.get("allowed_roots_count").is_none());
        assert!(body.get("jobs").is_none());
    }

    #[test]
    fn endpoint_auth_categories_are_disjoint() {
        assert!(Endpoint::AdminPairList.requires_admin());
        assert!(!Endpoint::AdminPairList.requires_credential());
        assert!(!Endpoint::PairCreate.requires_admin());
        assert!(!Endpoint::PairCreate.requires_credential());
        assert!(!Endpoint::PairPoll("x".into()).requires_admin());
        assert!(!Endpoint::PairPoll("x".into()).requires_credential());
        assert!(Endpoint::JobsList.requires_credential());
        assert!(!Endpoint::JobsList.requires_admin());
        assert!(Endpoint::ClientSelfRevoke.requires_credential());
        assert!(!Endpoint::ClientSelfRevoke.requires_admin());
        assert!(!Endpoint::NotFound.requires_admin());
        assert!(!Endpoint::NotFound.requires_credential());
    }
}
