use super::*;
use serde_json::json;
use std::io::{Read, Write};

const TEST_CA_PEM: &[u8] = include_bytes!("../../tests/fixtures/cloud_tls/ca.pem");
const WRONG_CA_PEM: &[u8] = include_bytes!("../../tests/fixtures/cloud_tls/wrong-ca.pem");
const SERVER_DER: &[u8] = include_bytes!("../../tests/fixtures/cloud_tls/server.der");
const SERVER_KEY_DER: &[u8] = include_bytes!("../../tests/fixtures/cloud_tls/server-key.der");

fn fixture_path(name: &str) -> std::ffi::OsString {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/cloud_tls")
        .join(name)
        .into_os_string()
}

fn test_server_config() -> std::sync::Arc<rustls::ServerConfig> {
    let provider = rustls::crypto::aws_lc_rs::default_provider();
    let cert = rustls::pki_types::CertificateDer::from(SERVER_DER.to_vec());
    let key = rustls::pki_types::PrivateKeyDer::Pkcs8(rustls::pki_types::PrivatePkcs8KeyDer::from(
        SERVER_KEY_DER.to_vec(),
    ));
    let config = rustls::ServerConfig::builder_with_provider(std::sync::Arc::new(provider))
        .with_safe_default_protocol_versions()
        .expect("protocol versions")
        .with_no_client_auth()
        .with_single_cert(vec![cert], key)
        .expect("test server cert");
    std::sync::Arc::new(config)
}

fn spawn_tls_server() -> (SocketAddr, std::thread::JoinHandle<Option<String>>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind test listener");
    let addr = listener.local_addr().expect("test listener addr");
    let config = test_server_config();
    let handle = std::thread::spawn(move || {
        let (stream, _) = listener.accept().ok()?;
        let connection = rustls::ServerConnection::new(config).ok()?;
        let mut tls = rustls::StreamOwned::new(connection, stream);
        let mut request = Vec::new();
        let mut chunk = [0u8; 2048];
        loop {
            match tls.read(&mut chunk) {
                Ok(0) => break,
                Ok(read) => {
                    request.extend_from_slice(&chunk[..read]);
                    if request.windows(4).any(|window| window == b"\r\n\r\n") {
                        break;
                    }
                }
                Err(_) => return None,
            }
        }
        if request.is_empty() {
            return None;
        }
        let observed = String::from_utf8_lossy(&request).into_owned();
        let _ = tls.write_all(
            b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
        );
        let _ = tls.flush();
        Some(observed)
    });
    (addr, handle)
}

#[test]
fn production_transport_is_default_and_isolated_transport_needs_explicit_pair() {
    assert!(
        explicit_test_transport(None, None).unwrap().is_none(),
        "unset dedicated test variables must select production TLS"
    );
    production_http_client().expect("production TLS builder must not report Isolation");
    let selected = explicit_test_transport(
        Some("http://127.0.0.1:43210".to_owned()),
        Some(fixture_path("ca.pem")),
    )
    .expect("explicit pair accepted")
    .expect("test transport selected");
    assert!(selected.0.ip().is_loopback());
    assert!(!selected.1.is_empty());
    assert!(matches!(
        explicit_test_transport(Some("http://127.0.0.1:43210".to_owned()), None),
        Err(CloudError::Isolation)
    ));
    assert!(matches!(
        explicit_test_transport(None, Some(fixture_path("ca.pem"))),
        Err(CloudError::Isolation)
    ));
    assert!(matches!(
        explicit_test_transport(
            Some("http://192.0.2.10:43210".to_owned()),
            Some(fixture_path("ca.pem")),
        ),
        Err(CloudError::Isolation)
    ));
    assert!(matches!(
        explicit_test_transport(
            Some("http://127.0.0.1:43210".to_owned()),
            Some(fixture_path("missing-ca.pem")),
        ),
        Err(CloudError::Isolation)
    ));
}

#[test]
fn only_official_https_hosts_are_allowed() {
    for allowed in [
        "https://api.guangyapan.com/userres/v1/file/get_file_list",
        "https://account.guangyapan.com/v1/user/me",
        "https://account.guangyapan.com:443/v1/auth/token",
    ] {
        assert!(validate_official_url(allowed).is_ok(), "{allowed}");
    }
    for denied in [
        "http://api.guangyapan.com/userres/v1/file/get_file_list",
        "https://api.guangyapan.com.evil.invalid/x",
        "https://evil.invalid/https://api.guangyapan.com/",
        "https://api.guangyapan.com:8443/x",
        "https://user:pass@api.guangyapan.com/x",
        "https://api.guangyapan.com/x#fragment",
        "https://guangyapan.com/x",
        "https://127.0.0.1:8080/x",
        "",
    ] {
        assert!(
            matches!(validate_official_url(denied), Err(CloudError::Transport)),
            "{denied}"
        );
    }
}

#[test]
fn production_oauth_identity_matches_the_sealed_legacy_client() {
    assert_eq!(CLIENT_ID, "aMe_SVSlkrbQXpUT");
    assert_eq!(CLIENT_SECRET, "FNAfp5IFEfCn5MYsIUTewg");
    assert!(!CLIENT_ID.contains("loopback"));
    assert!(!CLIENT_SECRET.contains("synthetic"));
}

#[tokio::test]
async fn injected_test_root_accepts_valid_certificate_and_rejects_wrong_root() {
    let (addr, handle) = spawn_tls_server();
    let ca = Certificate::from_pem(TEST_CA_PEM).expect("test root");
    let client = http_builder()
        .tls_certs_only([ca])
        .resolve("api.guangyapan.com", addr)
        .build()
        .expect("client");
    let response = client
        .get("https://api.guangyapan.com/v1/probe")
        .send()
        .await
        .expect("trusted test root must verify the official host");
    assert_eq!(response.status().as_u16(), 200);
    let observed = handle
        .join()
        .expect("server thread")
        .expect("observed request");
    assert!(observed.starts_with("GET /v1/probe "), "{observed}");
    assert!(
        observed
            .to_ascii_lowercase()
            .contains("host: api.guangyapan.com")
    );

    let (addr, handle) = spawn_tls_server();
    let wrong = Certificate::from_pem(WRONG_CA_PEM).expect("wrong root");
    let client = http_builder()
        .tls_certs_only([wrong])
        .resolve("api.guangyapan.com", addr)
        .build()
        .expect("client");
    let error = client
        .get("https://api.guangyapan.com/v1/probe")
        .send()
        .await;
    assert!(error.is_err(), "wrong root must be rejected");
    assert!(
        handle.join().expect("server thread").is_none(),
        "failed handshake must not deliver a request"
    );
}

#[tokio::test]
async fn non_official_request_is_rejected_before_connecting() {
    let client = CloudClient::from_http(
        production_http_client().expect("production client"),
        &json!({"access_token":"synthetic","refresh_token":""}),
    )
    .expect("session");
    let result = client
        .authorized("@evil.invalid/v1/probe", "application/json", vec![])
        .await;
    assert!(matches!(result, Err(CloudError::Transport)));
}

#[test]
fn rejects_non_loopback_and_ambiguous_proxies_before_connecting() {
    for proxy in [
        "http://example.invalid:80",
        "http://127.0.0.1:0",
        "http://127.0.0.1:1@elsewhere",
        "http://127.0.0.1:8/path",
        "",
    ] {
        assert!(loopback_proxy(proxy).is_err());
    }
    assert!(loopback_proxy("http://127.0.0.1:1234").is_ok());
}

#[test]
fn business_errors_keep_safe_messages_without_secrets() {
    let bad = checked(json!({"code":1,"msg":"mock list failure"})).unwrap_err();
    assert!(bad.to_string().contains("mock list failure"));
    for value in [
        "Bearer synthetic",
        "https://example.invalid/p?signature=synthetic",
        "access_token=synthetic",
        "magnet:?xt=synthetic",
        "line\nsynthetic",
    ] {
        let err = checked(clean(json!({"code":1,"msg":value}), &[], false)).unwrap_err();
        assert!(!format!("{err:?} {err}").contains("synthetic"));
    }
}

#[test]
fn secrets_never_escape_preflight_or_list() {
    let input = json!({"code":0,"data":{"taskId":"ut","creds":{"sessionToken":"SECRET"},"signedURL":"https://example.invalid/?sig=SECRET","items":[{"fileName":"movie","access_token":"SECRET"}],"unexpected":"SECRET"}});
    let safe = clean(input.clone(), &["SECRET"], false);
    assert_eq!(safe["data"]["taskId"], "ut");
    assert_eq!(safe["data"]["items"][0]["fileName"], "movie");
    assert!(!safe.to_string().contains("SECRET"));
    assert!(safe["data"].get("creds").is_none());
    assert!(safe["data"].get("signedURL").is_none());
    assert!(clean(input, &[], true)["data"]["signedURL"].is_string());
}

#[test]
fn numeric_zero_codes_match_python_semantics() {
    assert_eq!(
        checked(json!({"code": 0.0, "data": {"fileId": "f"}})).unwrap(),
        json!({"fileId": "f"})
    );
    assert!(checked(json!({"code": 1.0, "msg": "bad"})).is_err());
    assert!(checked(json!({"code": "0", "data": {}})).is_err());
}

#[test]
fn invalid_envelopes_fail_closed() {
    for bad in [
        json!(null),
        json!([]),
        json!({"code":0,"data":"wrong"}),
        json!({"code":0,"data":[]}),
    ] {
        assert!(checked(bad).is_err());
    }
    assert_eq!(checked(json!({"code":0,"data":{}})).unwrap(), json!({}));
}

#[test]
fn multipart_filename_cannot_inject_headers() {
    let (content_type, bytes) =
        torrent_form(b"\0torrent", "file\"\r\nX-Injected: yes\\.torrent").unwrap();
    let body = String::from_utf8(bytes).unwrap();
    let boundary = content_type.split_once("boundary=").unwrap().1;
    assert!(body.contains("name=\"torrent\""));
    assert!(!body.contains("\r\nX-Injected"));
    assert!(body.ends_with(&format!("\0torrent\r\n--{boundary}--\r\n")));
}

fn spawn_token_capture_server() -> (SocketAddr, std::thread::JoinHandle<Option<String>>) {
    spawn_capture_server(r#"{"code":0,"msg":"success","data":{"taskId":"t-1"}}"#)
}

fn spawn_capture_server(
    response_body: &'static str,
) -> (SocketAddr, std::thread::JoinHandle<Option<String>>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind test listener");
    let addr = listener.local_addr().expect("test listener addr");
    let config = test_server_config();
    let handle = std::thread::spawn(move || {
        let (stream, _) = listener.accept().ok()?;
        let connection = rustls::ServerConnection::new(config).ok()?;
        let mut tls = rustls::StreamOwned::new(connection, stream);
        let mut request = Vec::new();
        let mut chunk = [0u8; 4096];
        let mut expected_total = None;
        loop {
            match tls.read(&mut chunk) {
                Ok(0) => break,
                Ok(read) => {
                    request.extend_from_slice(&chunk[..read]);
                    let text = String::from_utf8_lossy(&request);
                    if let Some(end) = text.find("\r\n\r\n") {
                        if expected_total.is_none() {
                            let length = text[..end]
                                .lines()
                                .find_map(|line| {
                                    let lower = line.to_ascii_lowercase();
                                    lower
                                        .strip_prefix("content-length:")
                                        .and_then(|value| value.trim().parse::<usize>().ok())
                                })
                                .unwrap_or(0);
                            expected_total = Some(end + 4 + length);
                        }
                        if request.len() >= expected_total.unwrap_or(0) {
                            break;
                        }
                    }
                }
                Err(_) => return None,
            }
        }
        if request.is_empty() {
            return None;
        }
        let observed = String::from_utf8_lossy(&request).into_owned();
        let body = response_body;
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        let _ = tls.write_all(response.as_bytes());
        let _ = tls.flush();
        Some(observed)
    });
    (addr, handle)
}

#[tokio::test]
async fn upload_token_request_sends_resource_center_device_headers_and_body() {
    let (addr, handle) = spawn_token_capture_server();
    let ca = Certificate::from_pem(TEST_CA_PEM).expect("test root");
    let http = http_builder()
        .tls_certs_only([ca])
        .resolve("api.guangyapan.com", addr)
        .build()
        .expect("client");
    let device_id = "0123456789abcdef0123456789abcdef";
    let client = CloudClient::from_http(
        http,
        &json!({"access_token":"synthetic-access","refresh_token":"","device_id":device_id,"smid":"captured-shumei-id"}),
    )
    .expect("session");
    let envelope = client
        .upload_transfer_token(
            "probe.txt",
            "parent-9",
            11,
            "900150983cd24fb0d6963f7d28e17f72",
        )
        .await
        .expect("token envelope");
    assert_eq!(envelope["data"]["taskId"], "t-1");

    let observed = handle.join().expect("server thread").expect("request");
    let lower = observed.to_ascii_lowercase();
    assert!(
        observed.starts_with("POST /userres/v2/get_res_center_token HTTP/1.1"),
        "{observed}"
    );
    assert!(
        lower.contains("authorization: bearer synthetic-access"),
        "{observed}"
    );
    assert!(
        lower.contains("content-type: application/json"),
        "{observed}"
    );
    assert!(lower.contains("user-agent: mozilla/5.0 (x11; agent) applewebkit/537.36 (khtml, like gecko) chrome/120.0.0.0 safari/537.36 guangyapan-drive/1.0.3"), "{observed}");
    assert!(lower.contains("av: 1.0.3"), "{observed}");
    assert!(lower.contains("vc: 28"), "{observed}");
    assert!(lower.contains("dt: 13"), "{observed}");
    assert!(lower.contains("x-platform-version: 13"), "{observed}");
    assert!(lower.contains("x-device-name: agent"), "{observed}");
    assert!(lower.contains("x-device-model: agent"), "{observed}");
    let did = super::account::agent_device_id(device_id);
    assert!(super::account::is_agent_device_uuid_v5(&did), "{did}");
    assert!(lower.contains(&format!("did: {did}")), "{observed}");
    assert!(lower.contains(&format!("x-device-id: {did}")), "{observed}");
    assert!(!lower.contains("smid:"), "{observed}");
    assert!(!lower.contains("traceparent:"), "{observed}");
    assert!(!lower.contains("client_secret"), "{observed}");

    let (_, body) = observed.split_once("\r\n\r\n").expect("body separator");
    let body: Value = serde_json::from_str(body.trim()).expect("json body");
    assert_eq!(body["capacity"], 30);
    assert_eq!(body["name"], "probe.txt");
    assert_eq!(body["parentId"], "parent-9");
    assert_eq!(body["res"]["fileSize"], 11);
    assert_eq!(body["res"]["md5"], "900150983cd24fb0d6963f7d28e17f72");
}

#[test]
fn device_fingerprint_headers_fall_back_safely() {
    let http = production_http_client().expect("production client");
    let device_id = "0123456789abcdef0123456789abcdef";
    let base = json!({"access_token":"synthetic","refresh_token":"","device_id":device_id});
    let derived = CloudClient::from_http(http.clone(), &base).expect("session");
    assert_eq!(derived.smid, derive_smid(device_id));
    assert!(valid_device_header(&derived.smid));
    let long_value = "x".repeat(257);
    for unsafe_value in [
        "",
        "   ",
        "bad\r\nvalue",
        "line\nbreak",
        long_value.as_str(),
    ] {
        let mut config = base.clone();
        config["smid"] = json!(unsafe_value);
        let client = CloudClient::from_http(http.clone(), &config).expect("session");
        assert_eq!(client.smid, derive_smid(device_id));
    }
    let mut config = base.clone();
    config["smid"] = json!("captured-shumei-id");
    let custom = CloudClient::from_http(http, &config).expect("session");
    assert_eq!(custom.smid, "captured-shumei-id");
}

async fn capture_client_call<F, Fut>(response_body: &'static str, call: F) -> (String, Value)
where
    F: FnOnce(CloudClient) -> Fut,
    Fut: std::future::Future<Output = std::result::Result<Value, CloudError>>,
{
    let (addr, handle) = spawn_capture_server(response_body);
    let ca = Certificate::from_pem(TEST_CA_PEM).expect("test root");
    let http = http_builder()
        .tls_certs_only([ca])
        .resolve("api.guangyapan.com", addr)
        .build()
        .expect("client");
    let client = CloudClient::from_http(
        http,
        &json!({"access_token":"synthetic-access","refresh_token":"","device_id":"0123456789abcdef0123456789abcdef"}),
    )
    .expect("session");
    let result = call(client).await.expect("cloud call");
    let observed = handle.join().expect("server thread").expect("request");
    (observed, result)
}

#[tokio::test]
async fn upload_protocol_hashed_token_resume_and_delete_requests_are_official() {
    let (observed, _) = capture_client_call(
        r#"{"code":0,"msg":"ok","data":{"taskId":"t-2"}}"#,
        |client| async move {
            client
                .upload_transfer_token_hashed(
                    "big.bin",
                    "parent-1",
                    2 * 1024 * 1024,
                    "ignored",
                    "GCID-1",
                    "CID-1",
                )
                .await
        },
    )
    .await;
    let lower = observed.to_ascii_lowercase();
    assert!(
        observed.starts_with("POST /userres/v2/get_res_center_token HTTP/1.1"),
        "{observed}"
    );
    assert!(lower.contains("dt: 13"), "{observed}");
    let (_, body) = observed.split_once("\r\n\r\n").expect("body separator");
    let body: Value = serde_json::from_str(body.trim()).expect("json body");
    assert_eq!(body["res"]["fileSize"], 2 * 1024 * 1024);
    assert_eq!(body["res"]["gcid"], "GCID-1");
    assert_eq!(body["res"]["cid"], "CID-1");
    assert!(body["res"].get("md5").is_none(), "{body}");

    let (observed, _) = capture_client_call(
        r#"{"code":0,"msg":"ok","data":{"taskId":"t-2","objectPath":"obj","provider":1}}"#,
        |client| async move {
            client
                .upload_resume_token("t-2", 2048, "obj", 1, "G", "C")
                .await
        },
    )
    .await;
    assert!(
        observed.starts_with("POST /userres/v1/get_res_center_resume_token HTTP/1.1"),
        "{observed}"
    );
    let (_, body) = observed.split_once("\r\n\r\n").expect("body separator");
    let body: Value = serde_json::from_str(body.trim()).expect("json body");
    assert_eq!(body["taskId"], "t-2");
    assert_eq!(body["capacity"], 30);
    assert_eq!(body["res"]["gcid"], "G");
    assert_eq!(body["object"]["objectPath"], "obj");
    assert_eq!(body["object"]["provider"], 1);

    let (observed, _) =
        capture_client_call(r#"{"code":0,"msg":"ok","data":{}}"#, |client| async move {
            client.delete_upload_task("t-2").await
        })
        .await;
    assert!(
        observed.starts_with("POST /userres/v1/file/delete_upload_task HTTP/1.1"),
        "{observed}"
    );
    let (_, body) = observed.split_once("\r\n\r\n").expect("body separator");
    let body: Value = serde_json::from_str(body.trim()).expect("json body");
    assert_eq!(body["taskIds"], json!(["t-2"]));
}

#[tokio::test]
async fn uploaded_file_flattens_nested_file_info_and_keeps_missing_code() {
    let (_, result) = capture_client_call(
        r#"{"data":{"fileInfo":{"fileId":"f-1","fileName":"a.txt","fileSize":3}}}"#,
        |client| async move { client.uploaded_file("t-1").await },
    )
    .await;
    assert!(result["code"].is_null());
    assert_eq!(result["data"]["fileId"], "f-1");
    assert_eq!(result["data"]["fileName"], "a.txt");
    assert_eq!(result["data"]["fileSize"], 3);
}

#[tokio::test]
async fn check_flash_keeps_nested_flags_string_codes_and_drops_unrelated_fields() {
    for (body, expected_flag, expected_code) in [
        (
            r#"{"data":{"canFlashUpload":1,"taskId":"t-1"}}"#,
            json!(1),
            Value::Null,
        ),
        (
            r#"{"code":"0","data":{"canFlashUpload":true}}"#,
            json!(true),
            json!("0"),
        ),
        (
            r#"{"code":null,"data":{"data":{"canFlashUpload":"true"}}}"#,
            json!("true"),
            Value::Null,
        ),
        (
            r#"{"code":0,"data":{"canFlashUpload":{"enabled":true},"taskId":"t-2","extra":"SECRET"}}"#,
            json!({"enabled": true}),
            json!(0),
        ),
    ] {
        let (_, result) = capture_client_call(body, |client| async move {
            client.check_flash("t-1", "g", "c").await
        })
        .await;
        assert_eq!(result["code"], expected_code, "{body}");
        let flag = result["data"]
            .get("canFlashUpload")
            .or_else(|| result["data"]["data"].get("canFlashUpload"))
            .expect("flash flag kept");
        assert_eq!(*flag, expected_flag, "{body}");
        assert!(!result.to_string().contains("SECRET"), "{body}");
        if body.contains("taskId") {
            assert!(
                result["data"]["taskId"] == "t-1" || result["data"]["taskId"] == "t-2",
                "{body}"
            );
        }
    }
}

#[tokio::test]
async fn download_url_accepts_missing_null_string_codes_and_empty_file_envelopes() {
    for (body, expected) in [
        (
            r#"{"data":{"signedURL":"https://bucket.cos.ap-shanghai.myqcloud.com/empty.txt?q-signature=1","urlDuration":1800}}"#,
            json!({"signedURL":"https://bucket.cos.ap-shanghai.myqcloud.com/empty.txt?q-signature=1","urlDuration":1800}),
        ),
        (
            r#"{"code":null,"data":{"signedURL":"https://bucket.obs.cn-north-4.myhuaweicloud.com/e"}}"#,
            json!({"signedURL":"https://bucket.obs.cn-north-4.myhuaweicloud.com/e"}),
        ),
        (
            r#"{"code":"0","data":{"signedURL":"https://bucket.tos-cn-beijing.volces.com/e"}}"#,
            json!({"signedURL":"https://bucket.tos-cn-beijing.volces.com/e"}),
        ),
        (r#"{"code":"0","data":{"signedURL":""}}"#, json!({})),
        (r#"{"code":"0","data":null}"#, json!({})),
        (r#"{"data":{}}"#, json!({})),
    ] {
        let (_, result) = capture_client_call(body, |client| async move {
            client.get_download_url("f-empty").await
        })
        .await;
        assert_eq!(result, expected, "{body}");
    }
    for envelope in [
        json!({"code":"1","msg":"download denied","data":{"signedURL":"https://evil.example/SECRET"}}),
        json!({"code":1,"data":{"signedURL":"https://evil.example/SECRET"}}),
    ] {
        let had_msg = envelope["msg"].is_string();
        let err = checked_download(clean(envelope, &["SECRET"], true)).unwrap_err();
        assert!(err.to_string().contains("download denied") || !had_msg);
        assert!(!format!("{err:?} {err}").contains("SECRET"));
        assert!(!format!("{err:?} {err}").contains("evil"));
    }
    assert!(checked_download(json!({"code":"0","data":"wrong"})).is_err());
    assert!(checked_download(json!(null)).is_err());
}

#[test]
fn btih_extraction_and_subfiles_cache_match_legacy() {
    assert_eq!(
        extract_btih("magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567&dn=x"),
        "0123456789ABCDEF0123456789ABCDEF01234567"
    );
    assert_eq!(extract_btih("magnet:?xt=urn:btih:short"), "");
    assert_eq!(extract_btih("http://example.invalid/a"), "");

    let url = "magnet:?xt=urn:btih:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
    let no_subfiles = json!({"btResInfo": {"infoHash": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "subfilesNum": 0, "subfiles": []}});
    assert!(!record_resolved_subfiles(url, &no_subfiles));
    assert_eq!(subfiles_cache_get(url), Some(false));
    assert_eq!(
        subfiles_cache_get("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"),
        Some(false)
    );
    let with_subfiles = json!({"btResInfo": {"infoHash": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb", "subfilesNum": 1, "subfiles": [{"fileIndex": 0}]}});
    assert!(record_resolved_subfiles(
        "http://example.invalid/with-subfiles",
        &with_subfiles
    ));
    assert_eq!(
        subfiles_cache_get("BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB"),
        Some(true)
    );
}

#[tokio::test]
async fn magnet_without_subfiles_drops_file_indexes_before_create_task() {
    // Seed the legacy subfiles cache for a unique URL across both cases.
    let empty_url = "magnet:?xt=urn:btih:CCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCC";
    let empty_data = json!({"btResInfo": {"infoHash": "cccccccccccccccccccccccccccccccccccccccc", "subfilesNum": 0, "subfiles": []}});
    record_resolved_subfiles(empty_url, &empty_data);

    let (observed, _) = capture_client_call(
        r#"{"code":0,"msg":"ok","data":{"taskId":"ct-1"}}"#,
        |client| async move {
            client
                .cloud_add_magnet(empty_url, "p1", Some(&[0, 1]), None)
                .await
        },
    )
    .await;
    let (_, body) = observed.split_once("\r\n\r\n").expect("body separator");
    let body: Value = serde_json::from_str(body.trim()).expect("json body");
    assert_eq!(body, json!({"url": empty_url, "parentId": "p1"}));
    assert!(body.get("fileIndexes").is_none());

    let multi_url = "magnet:?xt=urn:btih:DDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDD";
    let multi_data = json!({"btResInfo": {"infoHash": "dddddddddddddddddddddddddddddddddddddddd", "subfilesNum": 2, "subfiles": [{"fileIndex": 0}, {"fileIndex": 1}]}});
    record_resolved_subfiles(multi_url, &multi_data);
    let (observed, _) = capture_client_call(
        r#"{"code":0,"msg":"ok","data":{"taskId":"ct-2"}}"#,
        |client| async move {
            client
                .cloud_add_magnet(multi_url, "p2", Some(&[1]), Some("Name"))
                .await
        },
    )
    .await;
    let (_, body) = observed.split_once("\r\n\r\n").expect("body separator");
    let body: Value = serde_json::from_str(body.trim()).expect("json body");
    assert_eq!(
        body,
        json!({"url": multi_url, "parentId": "p2", "fileIndexes": [1], "newName": "Name"})
    );
}
