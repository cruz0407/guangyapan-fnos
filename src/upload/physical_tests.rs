use super::*;
use oss::{OssSession, Part, Physical, RateLimiter, Report, StsProvider, Target};

#[derive(Clone, Copy)]
enum Fault {
    ShortPut,
    ShortPart,
    EmptyEtag,
    WrongNumber,
    ShortComplete,
    Cancel,
}
#[derive(Clone)]
struct Sink {
    fault: Fault,
    calls: Arc<Mutex<Vec<&'static str>>>,
}
impl Sink {
    fn record(&self, op: &'static str) {
        self.calls.lock().unwrap().push(op);
    }
}
impl StsProvider for Sink {
    fn session(&self, target: Target<'_>) -> Result<Box<dyn OssSession>, UploadError> {
        assert_eq!(target.endpoint, "https://bucket.example.invalid");
        Ok(Box::new(self.clone()))
    }
}
impl RateLimiter for Sink {
    fn active(&self) -> bool {
        true
    }
    fn consume(&self, _: usize, cancel: &CancelToken) -> bool {
        self.record("consume");
        if matches!(self.fault, Fault::Cancel) {
            cancel.cancel();
        }
        true
    }
}
impl OssSession for Sink {
    fn put(&mut self, path: &Path, report: &mut Report<'_>) -> Result<u64, UploadError> {
        self.record("put");
        let size = path.metadata().unwrap().len();
        report(size, size)?;
        Ok(size - 1)
    }
    fn resumable(&mut self, _: &Path, _: usize, _: &mut Report<'_>) -> Result<u64, UploadError> {
        self.record("resumable");
        Err(UploadError::Storage("injected"))
    }
    fn initiate(&mut self) -> Result<String, UploadError> {
        self.record("init");
        Ok("id".into())
    }
    fn upload_part(&mut self, _: &str, number: u32, bytes: &[u8]) -> Result<Part, UploadError> {
        self.record("part");
        let mut part = Part {
            number,
            etag: "opaque".into(),
            size: bytes.len() as u64,
        };
        match self.fault {
            Fault::ShortPart => part.size -= 1,
            Fault::EmptyEtag => part.etag.clear(),
            Fault::WrongNumber => part.number += 1,
            _ => {}
        }
        Ok(part)
    }
    fn complete(&mut self, _: &str, parts: &[Part]) -> Result<u64, UploadError> {
        self.record("complete");
        Ok(parts[0].size - 1)
    }
    fn abort(&mut self, id: &str) -> Result<(), UploadError> {
        assert_eq!(id, "id");
        self.record("abort");
        Err(UploadError::Storage("abort"))
    }
}
#[tokio::test]
async fn multipart_failure_never_replays_large_file_as_put() {
    let sink = Arc::new(Sink {
        fault: Fault::ShortPut,
        calls: Default::default(),
    });
    let physical = Physical {
        provider: sink.clone(),
        limiter: None,
    };
    let token = Cloud.upload_token("", "", 0, "").await.unwrap();
    let file = tempfile::NamedTempFile::new().unwrap();
    for size in [64 << 20, 128 << 20] {
        file.as_file().set_len(size).unwrap();
        let result = physical.send(
            &token["data"],
            file.path(),
            size,
            &CancelToken::new(),
            &mut |_| {},
        );
        assert_eq!(sink.calls.lock().unwrap().as_slice(), &["resumable"]);
        assert!(matches!(result, Err(UploadError::Storage("injected"))));
        sink.calls.lock().unwrap().clear();
    }
}
struct Cloud;
impl UploadCloud for Cloud {
    type Error = ();
    async fn upload_token(&self, _: &str, _: &str, _: u64, _: &str) -> Result<Value, ()> {
        Ok(
            json!({"code":0,"data":{"taskId":"test","provider":1,"bucketName":"bucket","endPoint":"example.invalid","objectPath":"data","creds":{"accessKeyID":"test","secretAccessKey":"fake","sessionToken":"fake"}}}),
        )
    }
    async fn check_flash(&self, _: &str, _: &str, _: &str) -> Result<Value, ()> {
        Ok(json!({"code":0,"data":{"canFlashUpload":false}}))
    }
    async fn uploaded_file(&self, _: &str) -> Result<Value, ()> {
        panic!("incomplete bytes must not poll")
    }
}
#[tokio::test]
async fn reject_short_receipts_and_corrupt_parts_before_poll() {
    let file = tempfile::NamedTempFile::new().unwrap();
    for fault in [
        Fault::ShortPut,
        Fault::ShortPart,
        Fault::EmptyEtag,
        Fault::WrongNumber,
        Fault::ShortComplete,
        Fault::Cancel,
    ] {
        let sink = Arc::new(Sink {
            fault,
            calls: Default::default(),
        });
        let physical = Physical {
            provider: sink.clone(),
            limiter: Some(sink.clone()),
        };
        file.as_file()
            .set_len(if matches!(fault, Fault::ShortPut) {
                1
            } else {
                102400
            })
            .unwrap();
        let result = upload_file(
            &Cloud,
            file.path(),
            "",
            None,
            &CancelToken::new(),
            Some(physical),
            |event| assert!(!matches!(event, Progress::FlashHit | Progress::Verifying)),
        )
        .await;
        let calls = sink.calls.lock().unwrap();
        if matches!(fault, Fault::Cancel) {
            assert!(matches!(result, Err(UploadError::Cancelled)));
        } else {
            assert!(matches!(result, Err(UploadError::Integrity)));
        }
        let expected: &[&str] = match fault {
            Fault::ShortPut => &["put"],
            Fault::ShortComplete => &["init", "consume", "part", "complete", "abort"],
            Fault::Cancel => &["init", "consume", "abort"],
            _ => &["init", "consume", "part", "abort"],
        };
        assert_eq!(calls.as_slice(), expected);
    }
}
