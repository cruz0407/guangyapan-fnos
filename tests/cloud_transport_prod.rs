//! D26 production transport regression: building the cloud client must never
//! require a loopback proxy or a private test CA. Nothing here performs a
//! network request; only client construction and explicit test opt-in checks.

use guangyapan_hash::cloud::{CloudClient, CloudError};
use serde_json::json;

fn config() -> serde_json::Value {
    json!({
        "access_token": "synthetic-access-only",
        "refresh_token": "synthetic-refresh-only",
        "expires_at": 4102444800_u64,
    })
}

#[test]
fn production_client_builds_without_loopback_proxy_or_test_ca() {
    for key in [
        "GUANGYAPAN_TEST_CLOUD_PROXY",
        "GUANGYAPAN_TEST_CLOUD_CA_FILE",
        "HTTPS_PROXY",
        "https_proxy",
        "SSL_CERT_FILE",
    ] {
        // SAFETY: this integration test binary contains only this one test and
        // no other thread reads the environment concurrently.
        unsafe {
            std::env::remove_var(key);
        }
    }
    CloudClient::from_env(&config())
        .expect("production transport must not report Isolation without test env");

    // Generic proxy/CA variables belong to the host environment (for example
    // another NAS service) and must not switch the cloud client into the
    // isolated test transport or make construction fail.
    unsafe {
        std::env::set_var("HTTPS_PROXY", "http://127.0.0.1:9");
        std::env::set_var("SSL_CERT_FILE", "/nonexistent/d26-test-ca.pem");
    }
    CloudClient::from_env(&config())
        .expect("generic env must not select the test transport or fail construction");

    // The dedicated explicit pair is required to opt in, and half a pair fails
    // closed instead of silently using production TLS or an untrusted proxy.
    unsafe {
        std::env::set_var("GUANGYAPAN_TEST_CLOUD_PROXY", "http://127.0.0.1:43210");
    }
    let missing_ca = CloudClient::from_env(&config());
    assert!(matches!(missing_ca, Err(CloudError::Isolation)));

    unsafe {
        std::env::set_var(
            "GUANGYAPAN_TEST_CLOUD_CA_FILE",
            concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/cloud_tls/ca.pem"
            ),
        );
    }
    CloudClient::from_env(&config())
        .expect("complete explicit test transport pair must build the pinned client");
}
