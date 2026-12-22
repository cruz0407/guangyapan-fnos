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

#[derive(Default)]
struct Official {
    calls: Mutex<Vec<String>>,
    flash_task: Option<&'static str>,
    token_error: bool,
    cancel_in_flash: bool,
    poll_code: Option<u64>,
    poll_size: Option<u64>,
    poll_file_id: &'static str,
}

impl UploadCloud for Official {
    type Error = ();
    async fn wait_before_poll(&self) {}
    async fn upload_token(&self, _: &str, _: &str, _: u64, _: &str) -> Result<Value, ()> {
        unreachable!("official flow uses upload_token_hashed")
    }
    async fn upload_token_hashed(
        &self,
        _: &str,
        _: &str,
        _: u64,
        _: &str,
        _: &str,
        _: &str,
    ) -> Result<Value, ()> {
        self.calls.lock().unwrap().push("token".into());
        if self.token_error {
            return Err(());
        }
        Ok(json!({"code":0,"data":{"taskId":"task-1","provider":1}}))
    }
    async fn check_flash(&self, task: &str, _: &str, _: &str) -> Result<Value, ()> {
        self.calls.lock().unwrap().push(format!("flash:{task}"));
        let mut data = json!({"canFlashUpload": true});
        if let Some(task_id) = self.flash_task {
            data["taskId"] = json!(task_id);
        }
        Ok(json!({"code": 0, "data": data}))
    }
    async fn uploaded_file(&self, task: &str) -> Result<Value, ()> {
        self.calls.lock().unwrap().push(format!("poll:{task}"));
        if self.cancel_in_flash {
            return Ok(json!({"code":0,"data":{"fileId":"","fileName":"a"}}));
        }
        if let Some(code) = self.poll_code {
            return Ok(json!({"code":code,"msg":"verify failed","data":{}}));
        }
        let size = self.poll_size.unwrap_or(11);
        Ok(json!({"code":0,"data":{"fileId":self.poll_file_id,"fileName":"a","fileSize":size}}))
    }
    async fn delete_upload_task(&self, task: &str) -> Result<Value, ()> {
        self.calls.lock().unwrap().push(format!("delete:{task}"));
        Ok(json!({"code":0}))
    }
}

fn official_file() -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("f.txt");
    std::fs::write(&path, b"hello world").unwrap();
    (dir, path)
}

#[tokio::test]
async fn official_flash_task_override_and_hashed_token_are_used() {
    let (_dir, path) = official_file();
    let cloud = Official {
        flash_task: Some("task-override"),
        poll_file_id: "f-1",
        ..Default::default()
    };
    let result = upload_flash(&cloud, &path, "", None, &CancelToken::new(), |_| {})
        .await
        .unwrap();
    assert_eq!(result["fileId"], "f-1");
    assert_eq!(
        *cloud.calls.lock().unwrap(),
        ["token", "flash:task-1", "poll:task-override"]
    );
}

#[tokio::test]
async fn cancel_before_commit_deletes_remote_task() {
    let (_dir, path) = official_file();
    let cloud = Official::default();
    let cancel = CancelToken::new();
    // Cancel during token response handling: poll is never reached; remote task
    // created by token must be cleaned up best-effort.
    struct CancelAfterToken<'a> {
        inner: &'a Official,
        cancel: &'a CancelToken,
    }
    impl UploadCloud for CancelAfterToken<'_> {
        type Error = ();
        async fn upload_token(&self, _: &str, _: &str, _: u64, _: &str) -> Result<Value, ()> {
            self.cancel.cancel();
            self.inner.upload_token("", "", 0, "").await
        }
        async fn upload_token_hashed(
            &self,
            _: &str,
            _: &str,
            _: u64,
            _: &str,
            _: &str,
            _: &str,
        ) -> Result<Value, ()> {
            self.cancel.cancel();
            self.inner.upload_token_hashed("", "", 0, "", "", "").await
        }
        async fn check_flash(&self, task: &str, g: &str, c: &str) -> Result<Value, ()> {
            self.inner.check_flash(task, g, c).await
        }
        async fn uploaded_file(&self, task: &str) -> Result<Value, ()> {
            self.inner.uploaded_file(task).await
        }
        async fn delete_upload_task(&self, task: &str) -> Result<Value, ()> {
            self.inner.delete_upload_task(task).await
        }
    }
    let err = upload_flash(
        &CancelAfterToken {
            inner: &cloud,
            cancel: &cancel,
        },
        &path,
        "",
        None,
        &cancel,
        |_| {},
    )
    .await
    .unwrap_err();
    assert!(matches!(err, UploadError::Cancelled));
    assert_eq!(*cloud.calls.lock().unwrap(), ["token", "delete:task-1"]);
}

#[tokio::test]
async fn zero_byte_token_transport_error_is_result_unknown() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("empty.bin");
    std::fs::write(&path, b"").unwrap();
    let cloud = Official {
        token_error: true,
        ..Default::default()
    };
    let err = upload_flash(&cloud, &path, "", None, &CancelToken::new(), |_| {})
        .await
        .unwrap_err();
    assert!(matches!(err, UploadError::ResultUnknown("zero-byte token")));
}

#[tokio::test]
async fn poll_size_mismatch_and_conflict_code_are_safe_errors() {
    let (_dir, path) = official_file();
    let cloud = Official {
        poll_size: Some(99),
        poll_file_id: "f-size",
        ..Default::default()
    };
    let err = upload_flash(&cloud, &path, "", None, &CancelToken::new(), |_| {})
        .await
        .unwrap_err();
    assert!(matches!(err, UploadError::SizeMismatch));

    let cloud = Official {
        poll_code: Some(160),
        ..Default::default()
    };
    let err = upload_flash(&cloud, &path, "", None, &CancelToken::new(), |_| {})
        .await
        .unwrap_err();
    assert!(matches!(err, UploadError::Conflict(_)));
}

#[tokio::test]
async fn instant_156_with_task_id_polls_when_inline_file_info_is_absent() {
    let (_dir, path) = official_file();
    struct Instant(std::sync::atomic::AtomicU32);
    impl UploadCloud for Instant {
        type Error = ();
        async fn wait_before_poll(&self) {}
        async fn upload_token(&self, _: &str, _: &str, _: u64, _: &str) -> Result<Value, ()> {
            Ok(json!({"code":156,"data":{"taskId":"task-156"}}))
        }
        async fn upload_token_hashed(
            &self,
            _: &str,
            _: &str,
            _: u64,
            _: &str,
            _: &str,
            _: &str,
        ) -> Result<Value, ()> {
            self.upload_token("", "", 0, "").await
        }
        async fn check_flash(&self, _: &str, _: &str, _: &str) -> Result<Value, ()> {
            panic!("156 never checks flash")
        }
        async fn uploaded_file(&self, task: &str) -> Result<Value, ()> {
            assert_eq!(task, "task-156");
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(json!({"code":0,"data":{"fileId":"f-156","fileName":"f.txt","fileSize":11}}))
        }
    }
    let cloud = Instant(std::sync::atomic::AtomicU32::new(0));
    let events = Arc::new(Mutex::new(Vec::new()));
    let record = events.clone();
    let result = upload_flash(&cloud, &path, "", None, &CancelToken::new(), move |e| {
        record.lock().unwrap().push(e)
    })
    .await
    .unwrap();
    assert_eq!(result["fileId"], "f-156");
    assert_eq!(cloud.0.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert_eq!(events.lock().unwrap().last(), Some(&Progress::FlashHit));
}

#[tokio::test]
async fn absent_or_string_business_codes_are_success_like_official_sdk() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Uploaded.txt");
    std::fs::write(&path, b"hello world").unwrap();
    struct SdkLike(Mutex<u32>);
    impl UploadCloud for SdkLike {
        type Error = ();
        async fn wait_before_poll(&self) {}
        // Official success envelopes omit `code` (treated as 0 by the SDK).
        async fn upload_token(&self, _: &str, _: &str, _: u64, _: &str) -> Result<Value, ()> {
            Ok(json!({"data":{"taskId":"t-no-code"}}))
        }
        async fn upload_token_hashed(
            &self,
            _: &str,
            _: &str,
            _: u64,
            _: &str,
            _: &str,
            _: &str,
        ) -> Result<Value, ()> {
            self.upload_token("", "", 0, "").await
        }
        async fn check_flash(&self, task: &str, _: &str, _: &str) -> Result<Value, ()> {
            assert_eq!(task, "t-no-code");
            Ok(json!({"code":"0","data":{"canFlashUpload":true}}))
        }
        async fn uploaded_file(&self, task: &str) -> Result<Value, ()> {
            assert_eq!(task, "t-no-code");
            let n = {
                let mut guard = self.0.lock().unwrap();
                *guard += 1;
                *guard
            };
            if n == 1 {
                Ok(json!({"code":"147"}))
            } else {
                Ok(json!({"data":{"fileInfo":{
                    "fileId":"f-nested","fileName":"Uploaded.txt","fileSize":11
                }}}))
            }
        }
    }
    let cloud = SdkLike(Mutex::new(0));
    let events = Arc::new(Mutex::new(Vec::new()));
    let record = events.clone();
    let data = upload_flash(&cloud, &path, "dir", None, &CancelToken::new(), move |e| {
        record.lock().unwrap().push(e)
    })
    .await
    .unwrap();
    assert_eq!(data["fileId"], "f-nested");
    assert_eq!(data["fileSize"], 11);
    assert_eq!(*cloud.0.lock().unwrap(), 2);
    assert_eq!(events.lock().unwrap().last(), Some(&Progress::FlashHit));
}

#[tokio::test]
async fn zero_byte_156_lookup_without_code_confirms_remote_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("empty.txt");
    std::fs::write(&path, b"").unwrap();
    struct Empty;
    impl UploadCloud for Empty {
        type Error = ();
        async fn wait_before_poll(&self) {}
        async fn upload_token(&self, _: &str, _: &str, size: u64, md5: &str) -> Result<Value, ()> {
            assert_eq!(size, 0);
            assert_eq!(md5, "d41d8cd98f00b204e9800998ecf8427e");
            Ok(json!({"code":156,"data":{"taskId":"zero-task"}}))
        }
        async fn upload_token_hashed(
            &self,
            _: &str,
            _: &str,
            size: u64,
            md5: &str,
            _: &str,
            _: &str,
        ) -> Result<Value, ()> {
            self.upload_token("", "", size, md5).await
        }
        async fn check_flash(&self, _: &str, _: &str, _: &str) -> Result<Value, ()> {
            panic!("156 never checks flash")
        }
        async fn uploaded_file(&self, task: &str) -> Result<Value, ()> {
            assert_eq!(task, "zero-task");
            Ok(json!({"data":{"fileId":"zero-id","fileName":"empty.txt","fileSize":0}}))
        }
    }
    let events = Arc::new(Mutex::new(Vec::new()));
    let record = events.clone();
    let data = upload_flash(&Empty, &path, "", None, &CancelToken::new(), move |e| {
        record.lock().unwrap().push(e)
    })
    .await
    .unwrap();
    assert_eq!(data["fileId"], "zero-id");
    let recorded = events.lock().unwrap();
    assert!(recorded.contains(&Progress::Verifying));
    assert_eq!(recorded.last(), Some(&Progress::FlashHit));
}

struct FlashVariant {
    flash: Value,
    token: Value,
    poll: Value,
    polls: Mutex<usize>,
}

impl UploadCloud for FlashVariant {
    type Error = ();
    async fn wait_before_poll(&self) {}
    async fn upload_token(&self, _: &str, _: &str, _: u64, _: &str) -> Result<Value, ()> {
        Ok(self.token.clone())
    }
    async fn check_flash(&self, _: &str, _: &str, _: &str) -> Result<Value, ()> {
        Ok(self.flash.clone())
    }
    async fn uploaded_file(&self, _: &str) -> Result<Value, ()> {
        *self.polls.lock().unwrap() += 1;
        Ok(self.poll.clone())
    }
}

#[tokio::test]
async fn flash_truthiness_accepts_scalar_nested_and_missing_code_variants() {
    let file = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(file.path(), b"hello").unwrap();
    for flash in [
        json!({"code": 0, "data": {"canFlashUpload": true}}),
        json!({"data": {"canFlashUpload": 1}}),
        json!({"code": "0", "data": {"canFlashUpload": "true"}}),
        json!({"code": null, "data": {"data": {"canFlashUpload": 1}}}),
        json!({"code": "", "data": {"canFlashUpload": {"enabled": true}}}),
        json!({"code": false, "data": {"result": {"canFlashUpload": "1"}}}),
    ] {
        let cloud = FlashVariant {
            flash: flash.clone(),
            token: json!({"data": {"taskId": "t-1", "provider": 1}}),
            poll: json!({"data": {"fileInfo": {"fileId": "f-1", "fileSize": 5}}}),
            polls: Mutex::new(0),
        };
        let events = Arc::new(Mutex::new(Vec::new()));
        let record = events.clone();
        let data = upload_flash(
            &cloud,
            file.path(),
            "",
            None,
            &CancelToken::new(),
            move |event| record.lock().unwrap().push(event),
        )
        .await
        .unwrap_or_else(|err| panic!("flash {flash}: {err}"));
        assert_eq!(data["fileId"], "f-1", "flash {flash}");
        assert_eq!(*cloud.polls.lock().unwrap(), 1, "flash {flash}");
        assert_eq!(events.lock().unwrap().last(), Some(&Progress::FlashHit));
    }
}

#[tokio::test]
async fn flash_missing_or_malformed_flag_falls_back_without_invalid_flash() {
    let file = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(file.path(), b"hello").unwrap();
    for flash in [
        json!({"code": 0, "data": {"canFlashUpload": false}}),
        json!({"code": 0, "data": {"canFlashUpload": 0}}),
        json!({"code": 0, "data": {"canFlashUpload": "false"}}),
        json!({"code": 0, "data": {}}),
        json!({"code": 0, "data": null}),
        json!({"code": 500, "data": {"canFlashUpload": true}}),
        json!({"code": "weird", "data": {"canFlashUpload": true}}),
        json!({"data": {"canFlashUpload": null}}),
        json!({"code": 0, "data": {"data": {"foo": "bar"}}, "msg": "SECRET"}),
    ] {
        let cloud = FlashVariant {
            flash: flash.clone(),
            token: json!({"data": {"taskId": "t-1", "provider": 1}}),
            poll: json!({"data": {"fileId": "should-not-poll"}}),
            polls: Mutex::new(0),
        };
        let err = upload_flash(
            &cloud,
            file.path(),
            "",
            None,
            &CancelToken::new(),
            |event| assert_ne!(event, Progress::FlashHit),
        )
        .await
        .unwrap_err();
        assert!(
            matches!(err, UploadError::PhysicalUnsupported),
            "flash {flash}: {err:?}"
        );
        assert!(!format!("{err:?} {err}").contains("SECRET"));
        assert_eq!(*cloud.polls.lock().unwrap(), 0, "flash {flash}");
    }
}

struct LookupVariants {
    token: Value,
    polls: Mutex<Vec<Value>>,
}

impl UploadCloud for LookupVariants {
    type Error = ();
    async fn wait_before_poll(&self) {}
    async fn upload_token(&self, _: &str, _: &str, _: u64, _: &str) -> Result<Value, ()> {
        Ok(self.token.clone())
    }
    async fn check_flash(&self, _: &str, _: &str, _: &str) -> Result<Value, ()> {
        Ok(json!({"data": {"canFlashUpload": true}}))
    }
    async fn uploaded_file(&self, _: &str) -> Result<Value, ()> {
        let mut polls = self.polls.lock().unwrap();
        Ok(if polls.is_empty() {
            json!({"data": {}})
        } else {
            polls.remove(0)
        })
    }
}

#[tokio::test]
async fn lookup_accepts_missing_null_string_codes_and_nested_or_string_sizes() {
    let file = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(file.path(), b"hello").unwrap();
    for polls in [
        vec![json!({"data": {"fileId": "f-ok", "fileSize": 5}})],
        vec![json!({"code": null, "data": {"fileId": "f-ok", "fileSize": "5"}})],
        vec![json!({"code": "0", "data": {"fileInfo": {"fileId": "f-ok", "fileSize": 5}}})],
        vec![
            json!({"code": "147", "data": {}}),
            json!({"code": "", "data": {"fileInfo": {"fileId": "f-ok", "fileSize": "5"}}}),
        ],
    ] {
        let cloud = LookupVariants {
            token: json!({"data": {"taskId": "t-1", "provider": 1}}),
            polls: Mutex::new(polls.clone()),
        };
        let data = upload_flash(&cloud, file.path(), "", None, &CancelToken::new(), |_| {})
            .await
            .unwrap_or_else(|err| panic!("polls {polls:?}: {err}"));
        assert_eq!(data["fileId"], "f-ok", "polls {polls:?}");
    }
}

#[tokio::test]
async fn zero_byte_156_lookup_accepts_missing_null_string_and_nested_variants() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("empty.txt");
    std::fs::write(&path, b"").unwrap();
    for poll in [
        json!({"data": {"fileId": "zero-id", "fileSize": 0}}),
        json!({"code": null, "data": {"fileId": "zero-id", "fileSize": "0"}}),
        json!({"code": "0", "data": {"fileInfo": {"fileId": "zero-id", "fileSize": 0}}}),
    ] {
        let cloud = LookupVariants {
            token: json!({"code": "156", "data": {"taskId": "zero-task"}}),
            polls: Mutex::new(vec![poll.clone()]),
        };
        let events = Arc::new(Mutex::new(Vec::new()));
        let record = events.clone();
        let data = upload_flash(&cloud, &path, "", None, &CancelToken::new(), move |event| {
            record.lock().unwrap().push(event)
        })
        .await
        .unwrap_or_else(|err| panic!("poll {poll}: {err}"));
        assert_eq!(data["fileId"], "zero-id");
        assert_eq!(events.lock().unwrap().last(), Some(&Progress::FlashHit));
    }
}
