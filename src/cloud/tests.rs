use super::*;
use serde_json::json;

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
