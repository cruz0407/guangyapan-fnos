use super::*;
use serde_json::json;
use std::sync::Mutex;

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
