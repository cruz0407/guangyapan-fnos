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

// ---------------- D69: server-side search & account rights ----------------

struct RouteResponse {
    status: u16,
    fragment: &'static str,
    body: &'static str,
}

fn spawn_route_capture_server(
    responses: Vec<RouteResponse>,
) -> (SocketAddr, std::thread::JoinHandle<Vec<String>>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind test listener");
    let addr = listener.local_addr().expect("test listener addr");
    let config = test_server_config();
    let handle = std::thread::spawn(move || {
        let mut observed = Vec::new();
        for _ in 0..responses.len() {
            let Ok((stream, _)) = listener.accept() else {
                break;
            };
            let connection = rustls::ServerConnection::new(config.clone()).expect("tls conn");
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
                    Err(_) => break,
                }
            }
            if request.is_empty() {
                continue;
            }
            let text = String::from_utf8_lossy(&request).into_owned();
            let response = responses
                .iter()
                .find(|candidate| text.starts_with(&format!("POST {}", candidate.fragment)))
                .or_else(|| responses.first())
                .expect("route response");
            let reason = if response.status == 200 {
                "OK"
            } else {
                "Error"
            };
            let raw = format!(
                "HTTP/1.1 {} {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                response.status,
                reason,
                response.body.len(),
                response.body
            );
            let _ = tls.write_all(raw.as_bytes());
            let _ = tls.flush();
            observed.push(text);
        }
        observed
    });
    (addr, handle)
}

async fn capture_client_route_result(
    response_body: &'static str,
    call: impl FnOnce(
        CloudClient,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Value>> + Send>>,
) -> (String, Result<Value>) {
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
    let result = call(client).await;
    let observed = handle.join().expect("server thread").expect("request");
    (observed, result)
}

fn request_body(observed: &str) -> Value {
    let (_, body) = observed.split_once("\r\n\r\n").expect("body separator");
    serde_json::from_str(body.trim()).expect("json body")
}

#[tokio::test]
async fn d69_search_files_request_matches_skill_and_omits_empty_parent() {
    let (observed, result) = capture_client_route_result(
        r#"{"code":0,"data":{"items":[],"page":0,"page_size":50,"total":0,"has_more":false}}"#,
        |client| Box::pin(async move { client.search_files("  movie  ", None, 0, 50, None).await }),
    )
    .await;
    result.expect("search envelope");
    assert!(
        observed.starts_with("POST /userres/v1/file/search_files HTTP/1.1"),
        "{observed}"
    );
    let body = request_body(&observed);
    assert_eq!(body, json!({"name":"movie","page":0,"pageSize":50}));
    assert!(body.get("parentId").is_none(), "{body}");
    assert!(body.get("fileTypes").is_none(), "{body}");

    let (observed, result) = capture_client_route_result(
        r#"{"data":{"items":[],"page":2,"page_size":100,"has_more":false}}"#,
        |client| {
            Box::pin(async move {
                client
                    .search_files("clip", Some("  p-1 "), 2, 100, Some(&[2, 3, 2]))
                    .await
            })
        },
    )
    .await;
    result.expect("search envelope without code");
    let body = request_body(&observed);
    assert_eq!(
        body,
        json!({"name":"clip","parentId":"p-1","page":2,"pageSize":100,"fileTypes":[2,3]})
    );

    let (observed, result) =
        capture_client_route_result(r#"{"code":0,"data":{"items":[]}}"#, |client| {
            Box::pin(async move {
                client
                    .search_files("clip", Some("   "), 0, 500, Some(&[]))
                    .await
            })
        })
        .await;
    result.expect("blank parent and empty types omitted");
    let body = request_body(&observed);
    assert_eq!(body, json!({"name":"clip","page":0,"pageSize":100}));
    assert!(body.get("parentId").is_none());
    assert!(body.get("fileTypes").is_none());
}

#[tokio::test]
async fn d69_search_files_rejects_zero_and_out_of_range_file_types() {
    let client = CloudClient::from_http(
        production_http_client().expect("production client"),
        &json!({"access_token":"synthetic","refresh_token":""}),
    )
    .expect("session");
    for invalid in [vec![0u32], vec![12u32], vec![2, 0]] {
        let error = client
            .search_files("x", None, 0, 20, Some(&invalid))
            .await
            .expect_err("invalid file type must fail before any request");
        assert!(error.to_string().contains("无效的文件类型"), "{error}");
    }
    let empty = client.search_files(" ", None, 0, 20, None).await;
    assert!(empty.is_err(), "blank keyword must fail");
}

#[tokio::test]
async fn d69_search_files_maps_items_pagination_and_nested_data() {
    let (_, result) = capture_client_route_result(
        r#"{"code":false,"data":{"data":{"items":[{"id":"f-1","name":"a.mp4","type":"file","size":123,"parent_id":"p-1"},{"fileId":"d-1","fileName":"Movies","resType":2,"fileSize":0}],"page":1,"page_size":30,"total":null,"has_more":true}}}"#,
        |client| Box::pin(async move { client.search_files("a", None, 0, 20, None).await }),
    )
    .await;
    let mapped = result.expect("false code is treated as success");
    assert_eq!(mapped["page"], json!(1));
    assert_eq!(mapped["page_size"], json!(30));
    assert_eq!(mapped["total"], Value::Null);
    assert_eq!(mapped["has_more"], json!(true));
    let items = mapped["items"].as_array().expect("items array");
    assert_eq!(items.len(), 2, "{mapped}");
    assert_eq!(
        items[0],
        json!({"id":"f-1","name":"a.mp4","type":"file","size":123,"parent_id":"p-1"})
    );
    assert_eq!(
        items[1],
        json!({"id":"d-1","name":"Movies","type":"directory","size":0,"parent_id":""})
    );

    let (_, result) = capture_client_route_result(
        r#"{"data":{"list":[{"fileId":"f-2","fileName":"b.mkv","fileSize":"9","parentId":"p-2","isDir":true}]}}"#,
        |client| Box::pin(async move { client.search_files("b", None, 0, 50, None).await }),
    )
    .await;
    let mapped = result.expect("absent code and list shape accepted");
    assert_eq!(mapped["page"], json!(0));
    assert_eq!(mapped["page_size"], json!(50));
    assert_eq!(mapped["total"], Value::Null);
    assert_eq!(mapped["has_more"], json!(false));
    assert_eq!(
        mapped["items"][0],
        json!({"id":"f-2","name":"b.mkv","type":"directory","size":9,"parent_id":"p-2"})
    );
}

#[tokio::test]
async fn d69_search_files_errors_are_sanitized_and_do_not_leak() {
    let (_, result) = capture_client_route_result(
        r#"{"code":1,"msg":"search denied","debug":"SECRET"}"#,
        |client| Box::pin(async move { client.search_files("x", None, 0, 20, None).await }),
    )
    .await;
    let error = result.expect_err("business error must fail");
    let text = format!("{error:?} {error}");
    assert!(!text.contains("SECRET"), "{text}");
    assert!(text.contains("search denied"), "{text}");

    let (_, result) = capture_client_route_result(
        r#"{"code":1,"msg":"redirect https://evil.example/x?access_token=SECRET"}"#,
        |client| Box::pin(async move { client.search_files("x", None, 0, 20, None).await }),
    )
    .await;
    let error = result.expect_err("url-shaped business error must fail");
    let text = format!("{error:?} {error}");
    assert!(!text.contains("SECRET"), "{text}");
    assert!(!text.contains("evil.example"), "{text}");
}

#[tokio::test]
async fn share_status_rejects_non_json_without_exposing_upstream_text() {
    let (observed, result) = capture_client_route_result("not-json-private", |client| {
        Box::pin(async move {
            let error = client
                .share("status", json!({"task_id":"receipt"}), "")
                .await
                .expect_err("non-JSON is not a task result");
            Ok(json!(error))
        })
    })
    .await;
    assert!(observed.starts_with("POST /userres/v1/get_task_status HTTP/1.1"));
    assert_eq!(request_body(&observed), json!({"taskId":"receipt"}));
    let error = result.expect("captured error");
    assert_eq!(error["code"], "INVALID_API_RESPONSE");
    assert!(!error.to_string().contains("not-json-private"));
}

async fn capture_account_rights(responses: Vec<RouteResponse>) -> (Vec<String>, Value) {
    let (addr, handle) = spawn_route_capture_server(responses);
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
    let result = client.get_account_rights().await;
    let observed = handle.join().expect("server thread");
    (observed, result)
}

#[tokio::test]
async fn d69_get_assets_uses_skill_rights_and_traffic_flags() {
    let (observed, result) =
        capture_client_route_result(r#"{"code":0,"data":{"capacity":1000}}"#, |client| {
            Box::pin(async move { client.get_user_assets().await })
        })
        .await;
    result.expect("assets envelope");
    assert!(observed.starts_with("POST /assets/v1/get_assets HTTP/1.1"));
    assert_eq!(
        request_body(&observed),
        json!({"needRights":true,"needTrafficData":true})
    );
}

#[tokio::test]
async fn d69_account_rights_merges_both_endpoints_without_precision_loss() {
    let (observed, rights) = capture_account_rights(vec![
        RouteResponse {
            status: 200,
            fragment: "/assets/v1/get_assets",
            body: r#"{"code":0,"data":{"totalSpaceSize":"12345678901234567890","usedSpaceSize":"10","vipStatus":2,"vipExpireTime":1760000000,"uploadTraffic":{"total":"88888888888888888888","used":"1","remaining":"88888888888888888887","reported":true}}}"#,
        },
        RouteResponse {
            status: 200,
            fragment: "/nd.bizassets.s/v1/get_user_rights",
            body: r#"{"data":{"space":{"total":"20000000000000000000","used":"15","remaining":"19999999999999999985","reported":true},"upload_traffic":{"total":"100","used":"1","remaining":"99","reported":true},"high_speed_download_traffic":{"reported":false,"total":null,"remaining":null},"membership":{"level":1,"expireTime":1760000000},"capabilities":{"upload":true,"share":false}}}"#,
        },
    ])
    .await;
    assert_eq!(observed.len(), 2, "{observed:?}");
    let rights_body = observed
        .iter()
        .find(|text| text.starts_with("POST /nd.bizassets.s/v1/get_user_rights"))
        .expect("rights request");
    assert_eq!(request_body(rights_body), json!({}));
    assert_eq!(rights["status"], json!("ok"));
    assert_eq!(rights["reported"], json!(true));
    assert_eq!(rights["assets_status"], json!("ok"));
    assert_eq!(rights["user_rights_status"], json!("ok"));
    assert_eq!(rights["space"]["total"], json!("20000000000000000000"));
    assert_eq!(rights["space"]["used"], json!("15"));
    assert_eq!(rights["upload_traffic"]["total"], json!("100"));
    assert_eq!(rights["upload_traffic"]["remaining"], json!("99"));
    assert_eq!(
        rights["assets"]["uploadTraffic"]["total"],
        json!("88888888888888888888")
    );
    assert_eq!(rights["high_speed_download_traffic"], Value::Null);
    assert_eq!(rights["membership"]["level"], json!(1));
    assert_eq!(rights["membership"]["active"], json!(true));
    assert_eq!(rights["membership"]["vipStatus"], json!(2));
    assert_eq!(rights["capabilities"], json!({"upload":true,"share":false}));
    assert_eq!(
        rights["assets"]["totalSpaceSize"],
        json!("12345678901234567890")
    );
    assert!(!rights.to_string().contains("synthetic-access"));
}

#[tokio::test]
async fn d69_account_rights_keeps_unreported_values_null_not_zero() {
    let (_, rights) = capture_account_rights(vec![
        RouteResponse {
            status: 200,
            fragment: "/assets/v1/get_assets",
            body: r#"{"code":0,"data":{}}"#,
        },
        RouteResponse {
            status: 200,
            fragment: "/nd.bizassets.s/v1/get_user_rights",
            body: r#"{"code":null,"data":{"space":null,"upload_traffic":{"reported":false,"total":3},"high_speed_download_traffic":null,"membership":null,"capabilities":{"reported":null,"total":4}}}"#,
        },
    ])
    .await;
    assert_eq!(rights["status"], json!("ok"));
    assert_eq!(rights["reported"], json!(false));
    for key in [
        "space",
        "upload_traffic",
        "high_speed_download_traffic",
        "membership",
        "capabilities",
    ] {
        assert_eq!(rights[key], Value::Null, "{key} must stay unknown");
    }
    let text = rights.to_string();
    assert!(!text.contains("total\":0"), "{text}");
}

#[tokio::test]
async fn d69_account_rights_partial_failure_does_not_fabricate_entitlements() {
    let (_, rights) = capture_account_rights(vec![
        RouteResponse {
            status: 200,
            fragment: "/assets/v1/get_assets",
            body: r#"{"code":0,"data":{"totalSpaceSize":"1000","usedSpaceSize":"250"}}"#,
        },
        RouteResponse {
            status: 200,
            fragment: "/nd.bizassets.s/v1/get_user_rights",
            body: r#"{"code":1,"msg":"rights-down"}"#,
        },
    ])
    .await;
    assert_eq!(rights["status"], json!("partial"));
    assert_eq!(rights["assets_status"], json!("ok"));
    assert_eq!(rights["user_rights_status"], json!("failed"));
    assert_eq!(rights["space"]["total"], json!("1000"));
    assert_eq!(rights["space"]["used"], json!("250"));
    assert_eq!(rights["space"]["remaining"], json!("750"));
    assert_eq!(rights["upload_traffic"], Value::Null);
    assert_eq!(rights["high_speed_download_traffic"], Value::Null);
    assert_eq!(rights["membership"], Value::Null);
    assert_eq!(rights["capabilities"], Value::Null);
    assert_eq!(rights["reported"], json!(true));
    assert!(rights["error"].is_string(), "{rights}");
    assert!(!rights.to_string().contains("rights-down"));
}

#[tokio::test]
async fn d69_account_rights_unauthorized_returns_clear_status_without_values() {
    let (_, rights) = capture_account_rights(vec![
        RouteResponse {
            status: 401,
            fragment: "/assets/v1/get_assets",
            body: "{}",
        },
        RouteResponse {
            status: 401,
            fragment: "/nd.bizassets.s/v1/get_user_rights",
            body: "{}",
        },
    ])
    .await;
    assert_eq!(rights["status"], json!("unauthorized"));
    assert_eq!(rights["reported"], json!(false));
    assert_eq!(rights["space"], Value::Null);
    assert_eq!(rights["capabilities"], Value::Null);
    assert!(
        rights["error"]
            .as_str()
            .is_some_and(|value| value.contains("重新登录")),
        "{rights}"
    );
}

// ---------------- D75: paired integration production cloud transport ----------------

#[tokio::test]
async fn d75_integration_cloud_post_uses_fixed_cloudcollection_endpoints_and_auth() {
    let magnet = "magnet:?xt=urn:btih:EEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEE";
    for (endpoint, request, expected_path, response, expected_data) in [
        (
            "v1/resolve_res",
            json!({"url": magnet}),
            "/cloudcollection/v1/resolve_res",
            r#"{"code":0,"msg":"ok","data":{"btResInfo":{"fileName":"movie.mp4","subfilesNum":1,"subfiles":[{"fileIndex":0,"fileName":"movie.mp4","fileSize":4}]}}}"#,
            json!({"btResInfo":{"fileName":"movie.mp4","subfilesNum":1,"subfiles":[{"fileIndex":0,"fileName":"movie.mp4","fileSize":4}]}}),
        ),
        (
            "v1/create_task",
            json!({"url": magnet, "parentId": "p-1", "fileIndexes": [1, 2], "newName": "Movie"}),
            "/cloudcollection/v1/create_task",
            r#"{"code":0,"msg":"ok","data":{"taskId":"ct-1"}}"#,
            json!({"taskId":"ct-1"}),
        ),
        (
            "v2/retry_task",
            json!({"taskIds": ["ct-1"]}),
            "/cloudcollection/v2/retry_task",
            r#"{"code":0,"msg":"ok","data":{}}"#,
            json!({}),
        ),
        (
            "v1/list_task",
            json!({"page":0,"pageSize":100,"type":0}),
            "/cloudcollection/v1/list_task",
            r#"{"code":0,"msg":"ok","data":{"list":[{"taskId":"ct-1","status":1}],"total":1}}"#,
            json!({"list":[{"taskId":"ct-1","status":1}],"total":1}),
        ),
    ] {
        let expected_request = request.clone();
        let (observed, data) = capture_client_call(response, |client| async move {
            client.integration_cloud_post(endpoint, request).await
        })
        .await;
        let lower = observed.to_ascii_lowercase();
        assert!(
            observed.starts_with(&format!("POST {expected_path} HTTP/1.1")),
            "{observed}"
        );
        assert!(
            lower.contains("authorization: bearer synthetic-access"),
            "{observed}"
        );
        assert!(lower.contains("did:"), "{observed}");
        assert!(lower.contains("smid:"), "{observed}");
        assert!(lower.contains("av: 1.1.0"), "{observed}");
        assert!(lower.contains("vc: 1008"), "{observed}");
        assert!(lower.contains("dt: 5"), "{observed}");
        assert!(lower.contains("traceparent:"), "{observed}");
        assert_eq!(request_body(&observed), expected_request);
        assert_eq!(data, expected_data);
        assert!(data.get("code").is_none(), "data object must be returned");
    }
}

#[tokio::test]
async fn d75_integration_cloud_post_rejects_unlisted_or_arbitrary_paths_before_network() {
    let client = CloudClient::from_http(
        production_http_client().expect("production client"),
        &json!({"access_token":"synthetic","refresh_token":""}),
    )
    .expect("session");
    for denied in [
        "",
        "v1/list_task?x=1",
        "v1/../v1/list_task",
        "v2/delete_task",
        "/cloudcollection/v1/list_task",
        "https://api.guangyapan.com/cloudcollection/v1/list_task",
        "/userres/v1/file/get_file_list",
        "https://evil.example/cloudcollection/v1/list_task",
    ] {
        let error = client
            .integration_cloud_post(denied, json!({"page":0,"pageSize":100,"type":0}))
            .await
            .expect_err("unlisted endpoint must fail closed");
        assert_eq!(error.to_string(), "云端请求失败", "{denied}");
    }
    let error = client
        .integration_cloud_post("v1/create_task", json!("not-an-object"))
        .await
        .expect_err("non-object body must fail closed");
    assert_eq!(error.to_string(), "云端返回格式无效");
}

#[tokio::test]
async fn d75_integration_cloud_post_maps_business_errors_and_redacts_response() {
    let (_, result) = capture_client_call(
        r#"{"code":0,"data":{"taskId":"ct-secret","access_token":"SECRET","signedURL":"https://evil.example/SECRET","nested":{"token":"SECRET"},"list":[{"taskId":"ct-1","fileName":"movie.mp4"}]}}"#,
        |client| async move {
            client
                .integration_cloud_post("v1/list_task", json!({"page":0,"pageSize":100,"type":0}))
                .await
        },
    )
    .await;
    assert_eq!(result["taskId"], "ct-secret");
    assert_eq!(result["list"][0]["taskId"], "ct-1");
    assert!(!result.to_string().contains("SECRET"), "{result}");
    assert!(!result.to_string().contains("evil.example"), "{result}");

    let (_, result) = capture_client_route_result(
        r#"{"code":1,"msg":"quota exceeded","debug":"SECRET"}"#,
        |client| {
            Box::pin(async move {
                client
                    .integration_cloud_post(
                        "v1/create_task",
                        json!({"url":"magnet:?xt=urn:btih:EEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEE"}),
                    )
                    .await
            })
        },
    )
    .await;
    let error = result.expect_err("business error must fail");
    assert!(error.to_string().contains("quota exceeded"), "{error}");
    assert!(!format!("{error:?} {error}").contains("SECRET"));

    let (_, result) = capture_client_route_result(
        r#"{"code":1,"msg":"magnet:?xt=urn:btih:SECRET","debug":"SECRET"}"#,
        |client| {
            Box::pin(async move {
                client
                    .integration_cloud_post(
                        "v1/create_task",
                        json!({"url":"magnet:?xt=urn:btih:EEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEE"}),
                    )
                    .await
            })
        },
    )
    .await;
    let error = result.expect_err("magic error must be sanitized");
    assert_eq!(error.to_string(), "云端请求失败: [redacted]");
    assert!(!format!("{error:?} {error}").contains("SECRET"));
}

#[tokio::test]
async fn d75_has_credentials_tracks_login_rotation_and_logout() {
    let signed_in = CloudClient::from_http(
        production_http_client().expect("production client"),
        &json!({"access_token":"access-only","refresh_token":""}),
    )
    .expect("session");
    assert!(signed_in.has_credentials());
    let refresh_only = CloudClient::from_http(
        production_http_client().expect("production client"),
        &json!({"access_token":"","refresh_token":"refresh-only"}),
    )
    .expect("session");
    assert!(refresh_only.has_credentials());
    let anonymous = CloudClient::from_http(
        production_http_client().expect("production client"),
        &json!({"access_token":"","refresh_token":""}),
    )
    .expect("session");
    assert!(!anonymous.has_credentials());
    signed_in.logout().await.expect("logout commit");
    assert!(!signed_in.has_credentials());
}

fn spawn_sequential_capture_server(
    bodies: Vec<&'static str>,
) -> (SocketAddr, std::thread::JoinHandle<Vec<String>>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind test listener");
    let addr = listener.local_addr().expect("test listener addr");
    let config = test_server_config();
    let handle = std::thread::spawn(move || {
        let mut observed = Vec::new();
        for body in bodies {
            let Ok((stream, _)) = listener.accept() else {
                break;
            };
            let connection = rustls::ServerConnection::new(config.clone()).expect("tls conn");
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
                    Err(_) => break,
                }
            }
            if request.is_empty() {
                break;
            }
            observed.push(String::from_utf8_lossy(&request).into_owned());
            let raw = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = tls.write_all(raw.as_bytes());
            let _ = tls.flush();
        }
        observed
    });
    (addr, handle)
}

async fn capture_client_sequential(
    bodies: Vec<&'static str>,
    call: impl FnOnce(
        CloudClient,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Value>> + Send>>,
) -> (Vec<String>, Result<Value>) {
    let (addr, handle) = spawn_sequential_capture_server(bodies);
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
    let result = call(client).await;
    let observed = handle.join().expect("server thread");
    (observed, result)
}

async fn capture_client_responses(
    responses: Vec<RouteResponse>,
    call: impl FnOnce(
        CloudClient,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Value>> + Send>>,
) -> (Vec<String>, Result<Value>) {
    let (addr, handle) = spawn_route_capture_server(responses);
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
    let result = call(client).await;
    let observed = handle.join().expect("server thread");
    (observed, result)
}

#[tokio::test]
async fn large_file_cloud_task_list_normalizes_empty_and_new_shapes() {
    // Live 1.3.34 evidence: an account without task records answers only
    // statusCounts (no `list` key at all).
    let (observed, result) = capture_client_call(
        r#"{"code":0,"msg":"ok","data":{"statusCounts":[{},{"status":1},{"status":2},{"status":3},{"status":1},{"status":5}]}}"#,
        |client| async move { client.list_cloud_tasks(0, 100, 0).await },
    )
    .await;
    assert!(observed.starts_with("POST /cloudcollection/v1/list_task HTTP/1.1"));
    assert_eq!(
        request_body(&observed),
        json!({"page":0,"pageSize":100,"type":0})
    );
    assert_eq!(
        result["list"],
        json!([]),
        "empty account must still expose list"
    );
    assert_eq!(result["statusCounts"][5], json!({"status":5}));

    // Huge-file task from the new API shape: 64-bit ids stay exact strings,
    // numeric strings normalize to numbers, unknown extras pass through.
    let (_, result) = capture_client_call(
        r#"{"code":0,"msg":"ok","data":{"list":[{"taskId":1985040382926712915,"status":"1","progress":"0%","totalSize":"26242646022","fileId":1985040393043357778,"errCode":"0","fileName":"489155.com@SNOS-334.mp4","isDir":false,"files":[{"name":"489155.com@SNOS-334.mp4","size":"26242646022","progress":"0","status":"1","btIndex":0,"selected":true}]}],"total":1,"hasMore":false}}"#,
        |client| async move { client.list_cloud_tasks(0, 100, 0).await },
    )
    .await;
    let task = &result["list"][0];
    assert_eq!(task["taskId"], json!("1985040382926712915"));
    assert_eq!(task["fileId"], json!("1985040393043357778"));
    assert_eq!(task["status"], json!(1));
    assert_eq!(task["progress"], json!(0.0));
    assert_eq!(task["totalSize"], json!(26_242_646_022_u64));
    assert_eq!(task["errCode"], json!(0));
    assert_eq!(task["fileName"], json!("489155.com@SNOS-334.mp4"));
    assert_eq!(task["files"][0]["size"], json!(26_242_646_022_u64));
    assert_eq!(result["total"], json!(1));
    assert_eq!(result["hasMore"], json!(false));

    // A legacy `tasks` container is accepted and exposed as `list`.
    let (_, result) = capture_client_call(
        r#"{"code":0,"msg":"ok","data":{"tasks":[{"taskId":"legacy-1","status":2,"progress":100,"fileName":"Done.mp4"}],"total":1}}"#,
        |client| async move { client.list_cloud_tasks(0, 20, 0).await },
    )
    .await;
    assert_eq!(result["list"][0]["taskId"], json!("legacy-1"));
    assert_eq!(result.get("tasks"), None, "alias container folds into list");
}

#[tokio::test]
async fn list_cloud_tasks_by_ids_uses_the_official_skill_lookup_body() {
    let (observed, result) = capture_client_call(
        r#"{"code":0,"msg":"ok","data":{"list":[{"taskId":"t1","status":2,"progress":100,"fileId":"f1"}],"hasMore":false}}"#,
        |client| async move {
            client
                .list_cloud_tasks_by_ids(&[" t1 ".to_owned(), "2".to_owned()])
                .await
        },
    )
    .await;
    assert_eq!(
        request_body(&observed),
        json!({"cursor":"","pageSize":2,"taskIds":["t1","2"]})
    );
    assert_eq!(result["list"][0]["taskId"], json!("t1"));
    assert_eq!(result["list"][0]["status"], json!(2));

    // No ids means no network call at all.
    let client = CloudClient::from_http(
        production_http_client().expect("production client"),
        &json!({"access_token":"synthetic","refresh_token":""}),
    )
    .expect("session");
    let empty = client
        .list_cloud_tasks_by_ids(&[])
        .await
        .expect("empty lookup");
    assert_eq!(empty, json!({"list": []}));
}

#[tokio::test]
async fn clear_cloud_task_records_keeps_running_tasks_with_placeholder_file_id() {
    let (observed, result) = capture_client_responses(
        vec![
            RouteResponse {
                status: 200,
                fragment: "/cloudcollection/v1/list_task",
                body: r#"{"code":0,"data":{"list":[{"taskId":"run-1","status":1,"fileId":"placeholder","errCode":"0","fileName":"SNOS-334.mp4"},{"taskId":"done-1","status":2,"fileId":"f-done","progress":100},{"taskId":"fail-1","status":3,"errCode":7}],"total":3}}"#,
            },
            RouteResponse {
                status: 200,
                fragment: "/cloudcollection/v2/delete_task",
                body: r#"{"code":0,"data":{}}"#,
            },
        ],
        |client| Box::pin(async move { client.clear_cloud_task_records().await }),
    )
    .await;
    assert_eq!(
        request_body(&observed[0]),
        json!({"page":0,"pageSize":100,"type":0})
    );
    assert_eq!(
        request_body(&observed[1]),
        json!({"taskIds":["done-1","fail-1"],"deleteFile":false}),
        "only terminal records may be cleared; the running task keeps its record"
    );
    let reply = result.expect("clear reply");
    assert_eq!(reply["cleared"], json!(2));
    assert_eq!(reply["failed"], json!(0));
    assert_eq!(reply["total"], json!(3));
}

#[tokio::test]
async fn clear_cloud_task_records_follows_cursor_pages_and_never_loops() {
    let (observed, result) = capture_client_sequential(
        vec![
            r#"{"code":0,"data":{"list":[{"taskId":"t1","status":2,"fileId":"f1"}],"hasMore":true,"cursor":"c2"}}"#,
            r#"{"code":0,"data":{"list":[{"taskId":"t2","status":5,"fileId":"f2"}],"hasMore":false,"cursor":"c3"}}"#,
            r#"{"code":0,"data":{}}"#,
        ],
        |client| Box::pin(async move { client.clear_cloud_task_records().await }),
    )
    .await;
    assert_eq!(
        request_body(&observed[0]),
        json!({"page":0,"pageSize":100,"type":0})
    );
    assert_eq!(
        request_body(&observed[1]),
        json!({"page":1,"pageSize":100,"type":0,"cursor":"c2"}),
        "cursor continuation echoes the cloud cursor on the next page"
    );
    assert_eq!(
        request_body(&observed[2]),
        json!({"taskIds":["t1","t2"],"deleteFile":false})
    );
    let reply = result.expect("clear reply");
    assert_eq!(reply["total"], json!(2));
    assert_eq!(reply["cleared"], json!(2));
}
