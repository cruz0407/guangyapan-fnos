use super::*;

#[test]
fn share_contract_title() {
    let name = format!("{}😀tail", "中".repeat(111));
    assert_eq!(
        default_title(&name, 2),
        format!("{}等2个文件", "中".repeat(111))
    );
    assert_eq!(default_title("😀", 1), "😀");
}

#[tokio::test]
async fn logout_invalidates_a_pending_share_preflight() {
    let http = crate::cloud::http_builder()
        .resolve(
            "api.guangyapan.com",
            "127.0.0.1:9".parse().expect("loopback"),
        )
        .build()
        .expect("test transport");
    let client =
        CloudClient::from_http(http, &json!({"access_token":"{placeholder}"})).expect("client");
    let req = Request {
        client: &client,
        epoch: client.session.lock().await.epoch,
    };
    client.logout().await.expect("local logout");
    let err = req
        .post(SAVE, json!({}))
        .await
        .expect_err("must not submit after logout");
    assert_eq!(err.code, "LOGIN_REQUIRED");
}

#[test]
fn share_contract_validation() {
    let ids: Vec<_> = (0..100).map(|n| format!("item-{n}")).collect();
    assert!(
        parse(
            "create",
            json!({"remote_ids":ids,"validity_seconds":31536000,"title":"a".repeat(255)})
        )
        .is_ok()
    );
    for extra in [
        json!({"remote_ids":[]}),
        json!({"remote_ids":["a","a"]}),
        json!({"remote_ids":["a".repeat(41)]}),
        json!({"remote_ids":(0..101).map(|n| n.to_string()).collect::<Vec<_>>()}),
        json!({"code":"test"}),
        json!({"share_type":2}),
        json!({"share_type":2,"code":"abc-"}),
        json!({"share_type":3}),
        json!({"download_type":2}),
        json!({"title":"😀".repeat(128)}),
        json!({"title":null}),
        json!({"validity_seconds":31536001}),
        json!({"maxRestoreCount":1}),
    ] {
        let mut body = json!({"remote_ids":["item"]});
        body.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        assert!(parse("create", body).is_err());
    }
    for url in [
        "http://guangyapan.com/s/mock",
        "https://guangyapan.com.evil/s/mock",
        "https://u@guangyapan.com/s/mock",
        "https://guangyapan.com/s/",
    ] {
        assert!(reference(url, None).is_err());
    }
    for extra in [
        json!({"page":10000001}),
        json!({"page_size":0}),
        json!({"page_size":101}),
        json!({"keyword":" "}),
        json!({"code":"a".repeat(65)}),
    ] {
        let mut body = json!({"share_url":"https://guangyapan.com/s/mock","keyword":"x"});
        body.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        assert!(parse("search", body).is_err());
    }
}
