use super::*;
use serde_json::json;
use std::sync::{Arc, Mutex};

#[path = "http_tests.rs"]
mod http;
#[path = "physical_tests.rs"]
mod physical;

struct Denied {
    token: Value,
    poll: Value,
}
impl UploadCloud for Denied {
    type Error = ();
    async fn wait_before_poll(&self) {}
    async fn upload_token(&self, _: &str, _: &str, _: u64, _: &str) -> Result<Value, ()> {
        Ok(self.token.clone())
    }
    async fn check_flash(&self, _: &str, _: &str, _: &str) -> Result<Value, ()> {
        Ok(json!({"code":0,"data":{"canFlashUpload":true}}))
    }
    async fn uploaded_file(&self, _: &str) -> Result<Value, ()> {
        Ok(self.poll.clone())
    }
}

#[tokio::test]
async fn cloud_denials_keep_prefixes_without_exposing_envelopes() {
    let file = tempfile::NamedTempFile::new().unwrap();
    let accepted = json!({"code":0,"data":{"taskId":"test"}});
    for (token, poll, expected) in [
        (
            json!({"code":1,"msg":"token denied","data":{"creds":"PRIVATE"}}),
            Value::Null,
            "Failed to get upload token: code 1: token denied",
        ),
        (
            json!({"code":0,"msg":"token denied\nPRIVATE","data":{}}),
            Value::Null,
            "Failed to get upload token: code 0: request rejected",
        ),
        (
            accepted.clone(),
            json!({"code":148,"msg":"verify failed","data":{"creds":"PRIVATE"}}),
            "Upload verification failed with code 148: verify failed",
        ),
        (
            accepted,
            json!({"code":148,"msg":"PRIVATE"}),
            "Upload verification failed with code 148: request rejected",
        ),
    ] {
        let err = upload_flash(
            &Denied { token, poll },
            file.path(),
            "",
            None,
            &CancelToken::new(),
            |event| assert_ne!(event, Progress::FlashHit),
        )
        .await
        .unwrap_err();
        assert_eq!(err.to_string(), expected);
        assert!(!format!("{err:?}").contains("PRIVATE"));
    }
}

struct Pending(Mutex<usize>);
impl UploadCloud for Pending {
    type Error = ();
    async fn wait_before_poll(&self) {}
    async fn upload_token(&self, _: &str, _: &str, _: u64, _: &str) -> Result<Value, ()> {
        Ok(json!({"code":0,"data":{"taskId":"pending"}}))
    }
    async fn check_flash(&self, _: &str, _: &str, _: &str) -> Result<Value, ()> {
        Ok(json!({"code":0,"data":{"canFlashUpload":true}}))
    }
    async fn uploaded_file(&self, _: &str) -> Result<Value, ()> {
        let mut n = self.0.lock().unwrap();
        *n += 1;
        Ok(match *n {
            1 => json!({"code":147,"data":{"fileId":"not-final"}}),
            2 => json!({"code":0,"data":{"fileId":""}}),
            _ => json!({"code":0,"data":{}}),
        })
    }
}
#[tokio::test]
async fn pending_never_completes_before_timeout() {
    let file = tempfile::NamedTempFile::new().unwrap();
    let cloud = Pending(Mutex::new(0));
    let events = Arc::new(Mutex::new(Vec::new()));
    let record = events.clone();
    let result = upload_flash(
        &cloud,
        file.path(),
        "",
        None,
        &CancelToken::new(),
        move |e| record.lock().unwrap().push(e),
    )
    .await;
    assert!(matches!(result, Err(UploadError::Timeout(_))));
    assert_eq!(*cloud.0.lock().unwrap(), 30);
    assert_eq!(*events.lock().unwrap(), [Progress::HashReady]);
}

struct Direct(bool);
impl UploadCloud for Direct {
    type Error = ();
    async fn upload_token(&self, _: &str, _: &str, _: u64, _: &str) -> Result<Value, ()> {
        Ok(json!({"code":156,"data":{"fileId":self.0.then_some("confirmed")}}))
    }
    async fn check_flash(&self, _: &str, _: &str, _: &str) -> Result<Value, ()> {
        panic!("156 must not check flash")
    }
    async fn uploaded_file(&self, _: &str) -> Result<Value, ()> {
        panic!("156 must not poll")
    }
}
#[tokio::test]
async fn direct_requires_id_before_success() {
    let file = tempfile::NamedTempFile::new().unwrap();
    let cancel = CancelToken::new();
    let missing = upload_flash(&Direct(false), file.path(), "", None, &cancel, |e| {
        assert_ne!(e, Progress::FlashHit)
    })
    .await;
    assert!(missing.is_err());
    let data = upload_flash(&Direct(true), file.path(), "", None, &cancel, |_| {})
        .await
        .unwrap();
    assert_eq!(data, json!({"fileId":"confirmed","instant":true}));
}

#[derive(Default)]
struct Fake(Mutex<Vec<&'static str>>);
impl UploadCloud for Fake {
    type Error = ();
    async fn upload_token(
        &self,
        name: &str,
        parent: &str,
        size: u64,
        md5: &str,
    ) -> Result<Value, ()> {
        assert_eq!((name, parent, size), ("Uploaded.txt", "up-dir", 11));
        assert_eq!(md5.to_ascii_lowercase(), "5eb63bbbe01eeed093cb22bb8f5acdc3");
        self.0.lock().unwrap().push("token");
        Ok(json!({"code":0,"data":{"taskId":"ut-1","provider":0}}))
    }
    async fn check_flash(&self, task: &str, gcid: &str, cid: &str) -> Result<Value, ()> {
        assert_eq!(task, "ut-1");
        assert_eq!(gcid.len(), 40);
        assert_eq!(
            cid.to_ascii_lowercase(),
            "2aae6c35c94fcfb415dbe95f408b9ce91ee846ed"
        );
        self.0.lock().unwrap().push("flash");
        Ok(json!({"code":0,"data":{"canFlashUpload":true}}))
    }
    async fn uploaded_file(&self, task: &str) -> Result<Value, ()> {
        assert_eq!(task, "ut-1");
        self.0.lock().unwrap().push("poll");
        Ok(json!({"code":0,"data":{"fileId":"uf-1","fileSize":11}}))
    }
}

#[tokio::test]
async fn flash_and_missing_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("upload.txt");
    let cloud = Fake::default();
    let cancel = CancelToken::new();
    let missing = upload_flash(&cloud, &path, "", None, &cancel, |_| {}).await;
    assert!(matches!(missing,Err(UploadError::Local(e)) if e.kind()==std::io::ErrorKind::NotFound));
    assert!(cloud.0.lock().unwrap().is_empty());
    std::fs::write(&path, b"hello world").unwrap();
    let events = std::sync::Arc::new(Mutex::new(Vec::new()));
    let record = events.clone();
    let data = upload_flash(
        &cloud,
        &path,
        "up-dir",
        Some("Uploaded.txt"),
        &cancel,
        move |e| record.lock().unwrap().push(e),
    )
    .await
    .unwrap();
    assert_eq!(data, json!({"fileId":"uf-1","fileSize":11}));
    assert_eq!(*cloud.0.lock().unwrap(), ["token", "flash", "poll"]);
    assert!(
        events
            .lock()
            .unwrap()
            .ends_with(&[Progress::HashReady, Progress::FlashHit])
    );
}

#[tokio::test]
async fn token_rejections_keep_safe_code_and_cloud_message() {
    let file = tempfile::NamedTempFile::new().unwrap();
    for (token, expected) in [
        (
            json!({"code":112,"msg":"参数错误","data":{}}),
            "Failed to get upload token: code 112: 参数错误",
        ),
        (
            json!({"code":"112","msg":"参数错误","data":{}}),
            "Failed to get upload token: code 112: 参数错误",
        ),
        (
            json!({"code":"112","msg":"request rejected","data":{}}),
            "Failed to get upload token: code 112: request rejected",
        ),
        (
            json!({"msg":"request rejected","data":{}}),
            "Failed to get upload token: code unknown: request rejected",
        ),
        (
            json!({"code":"PRIVATE\n112","msg":"参数错误","data":{}}),
            "Failed to get upload token: code unknown: 参数错误",
        ),
        (
            json!({"code":112,"msg":"https://evil.invalid/PRIVATE","data":{}}),
            "Failed to get upload token: code 112: request rejected",
        ),
    ] {
        let err = upload_flash(
            &Denied {
                token,
                poll: Value::Null,
            },
            file.path(),
            "",
            None,
            &CancelToken::new(),
            |_| {},
        )
        .await
        .unwrap_err();
        assert_eq!(err.to_string(), expected);
        assert!(!format!("{err:?}").contains("PRIVATE"));
    }
}
