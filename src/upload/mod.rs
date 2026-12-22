//! Confirmed flash uploads and injectable physical transport. No implicit SDK.
use crate::hash::{CancelToken, calculate_all_hashes_with_progress_and_cancel};
use serde_json::Value;
use std::{future::Future, io, path::Path, time::Duration};

pub mod oss;
pub mod oss_http;
#[cfg(test)]
mod tests;
pub mod wiring;

/// Implement on the authenticated client. Return full envelopes; never log token data.
pub trait UploadCloud: Sync {
    type Error: Send;
    fn wait_before_poll(&self) -> impl Future<Output = ()> + Send {
        tokio::time::sleep(Duration::from_secs(1))
    }
    fn upload_token(
        &self,
        name: &str,
        parent: &str,
        size: u64,
        md5: &str,
    ) -> impl Future<Output = Result<Value, Self::Error>> + Send;
    /// Official upload token carries MD5 below 1 MiB and GCID/CID at/above it.
    fn upload_token_hashed(
        &self,
        name: &str,
        parent: &str,
        size: u64,
        md5: &str,
        _gcid: &str,
        _cid: &str,
    ) -> impl Future<Output = Result<Value, Self::Error>> + Send {
        self.upload_token(name, parent, size, md5)
    }
    /// Resume/refresh an existing upload task via the official resume endpoint.
    fn resume_upload_token(
        &self,
        _task: &str,
        _size: u64,
        _object: &str,
        _provider: i64,
        _gcid: &str,
        _cid: &str,
    ) -> impl Future<Output = Result<Value, Self::Error>> + Send {
        async { Ok(serde_json::json!({"code": "resume_unsupported"})) }
    }
    /// Best-effort cleanup of the remote upload task on pre-commit cancel.
    fn delete_upload_task(
        &self,
        _task: &str,
    ) -> impl Future<Output = Result<Value, Self::Error>> + Send {
        async { Ok(serde_json::json!({"code": 0})) }
    }
    fn check_flash(
        &self,
        task: &str,
        gcid: &str,
        cid: &str,
    ) -> impl Future<Output = Result<Value, Self::Error>> + Send;
    fn uploaded_file(&self, task: &str) -> impl Future<Output = Result<Value, Self::Error>> + Send;
}

#[derive(Debug, PartialEq, Eq)]
pub enum Progress {
    Hashing {
        hashed: u64,
        total: u64,
        percent: u8,
    },
    HashReady,
    Uploading {
        uploaded: u64,
        total: u64,
        percent: u8,
    },
    Verifying,
    /// Confirmed instant upload only (including a valid 156 response).
    FlashHit,
}

impl Progress {
    /// Wire shape consumed by legacy web/CLI progress listeners. Never includes STS.
    pub fn event(&self, file: &str) -> Value {
        use serde_json::json;
        match self {
            Self::Hashing {
                hashed,
                total,
                percent,
            } => {
                json!({"stage":"hashing","file":file,"hashed":hashed,"total":total,"percent":percent})
            }
            Self::HashReady => json!({"stage":"hash_ready","file":file,"percent":15}),
            Self::Uploading {
                uploaded,
                total,
                percent,
            } => {
                json!({"stage":"uploading","file":file,"uploaded":uploaded,"total":total,"percent":percent})
            }
            Self::Verifying => json!({"stage":"verifying","file":file,"percent":99}),
            Self::FlashHit => json!({"stage":"completed","file":file,"percent":100,"instant":true}),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum UploadError {
    #[error("local file: {0}")]
    Local(io::Error),
    #[error("上传任务已取消")]
    Cancelled,
    #[error("upload worker stopped")]
    Worker,
    #[error("upload request failed at {0}")]
    Request(&'static str),
    #[error("invalid response at {0}")]
    Invalid(&'static str),
    #[error("physical transport not configured")]
    PhysicalUnsupported,
    #[error("missing storage config: {0}")]
    Config(&'static str),
    #[error("Unsupported storage provider: {0}")]
    Provider(i64),
    #[error("storage operation failed at {0}")]
    Storage(&'static str),
    #[error("uploaded data does not match source")]
    Integrity,
    #[error("Failed to get upload token: code {0}: {1}")]
    Token(String, &'static str),
    #[error("Upload verification failed with code {0}: {1}")]
    Verification(i64, &'static str),
    #[error("Timed out polling upload completion for task {0}")]
    Timeout(String),
    #[error("上传创建结果未知，请核对远端文件后再决定是否重新上传 ({0})")]
    ResultUnknown(&'static str),
    #[error("remote name conflict: {0}")]
    Conflict(&'static str),
    #[error("uploaded file size does not match source")]
    SizeMismatch,
}

// An upstream message can echo credentials, even when it looks like plain text.
// Keep only recognized public phrases; never retain the envelope in an error.
// `参数错误`/`请求被拒绝` are the cloud's own safe business phrases (for example
// code 112 when a request shape is rejected); anything unrecognized still
// collapses to `request rejected`.
fn public_message(reply: &Value) -> &'static str {
    match reply["msg"].as_str() {
        Some("token denied") => "token denied",
        Some("verify failed") => "verify failed",
        Some("request rejected") => "request rejected",
        Some("参数错误") => "参数错误",
        Some("请求被拒绝") => "请求被拒绝",
        _ => "request rejected",
    }
}

/// Keep a bounded ASCII business code (numeric or short string) so a cloud
/// rejection like code 112 is not reported as `unknown`; unsafe text drops to
/// `unknown` instead of echoing the envelope.
fn safe_code(reply: &Value) -> String {
    match &reply["code"] {
        Value::Number(number) => number
            .as_i64()
            .map_or_else(|| "unknown".to_owned(), |code| code.to_string()),
        Value::String(text) => {
            let safe = !text.is_empty()
                && text.len() <= 32
                && text
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'));
            if safe {
                text.clone()
            } else {
                "unknown".to_owned()
            }
        }
        _ => "unknown".to_owned(),
    }
}

/// Official clients treat an absent/null business code as success (0), while a
/// numeric rejection code still wins. Numeric strings are accepted for the
/// same decision without ever being echoed. Returns `None` for unusable codes.
fn reply_code(reply: &Value) -> Option<i64> {
    match &reply["code"] {
        Value::Null => Some(0),
        Value::Number(number) => number.as_i64().or_else(|| {
            let value = number.as_f64()?;
            (value.fract() == 0.0 && value >= i64::MIN as f64 && value <= i64::MAX as f64)
                .then_some(value as i64)
        }),
        Value::String(text) => text.trim().parse::<i64>().ok(),
        _ => None,
    }
}

/// Lookup replies may carry file metadata directly under `data` or nested in
/// `data.fileInfo` (official SDK accepts both).
fn reply_file(reply: &Value) -> &Value {
    let nested = &reply["data"]["fileInfo"];
    if nested.is_object() {
        nested
    } else {
        &reply["data"]
    }
}

fn token_error(reply: &Value) -> UploadError {
    match reply["code"].as_i64() {
        Some(160) => UploadError::Conflict("目标目录存在同名文件或目录"),
        _ => UploadError::Token(safe_code(reply), public_message(reply)),
    }
}

fn check(cancel: &CancelToken) -> Result<(), UploadError> {
    if cancel.is_cancelled() {
        Err(UploadError::Cancelled)
    } else {
        Ok(())
    }
}

/// Requires a Tokio runtime. Hash callbacks run on the blocking pool.
/// Only return the confirmed file data, never a token or raw transport error.
pub async fn upload_flash<C: UploadCloud>(
    cloud: &C,
    path: &Path,
    parent: &str,
    custom_name: Option<&str>,
    cancel: &CancelToken,
    progress: impl FnMut(Progress) + Send + 'static,
) -> Result<Value, UploadError> {
    upload_file(cloud, path, parent, custom_name, cancel, None, progress).await
}

/// Physical transfers are opt-in. Await cancellation to allow multipart cleanup.
pub async fn upload_file<C: UploadCloud>(
    cloud: &C,
    path: &Path,
    parent: &str,
    custom_name: Option<&str>,
    cancel: &CancelToken,
    physical: Option<oss::Physical>,
    mut progress: impl FnMut(Progress) + Send + 'static,
) -> Result<Value, UploadError> {
    check(cancel)?;
    let name = custom_name
        .filter(|s| !s.is_empty())
        .or_else(|| path.file_name()?.to_str())
        .ok_or_else(|| UploadError::Local(io::Error::from(io::ErrorKind::InvalidInput)))?;
    let source = path.to_owned();
    let flag = cancel.clone();
    let (result, mut progress) = tokio::task::spawn_blocking(move || {
        let result =
            calculate_all_hashes_with_progress_and_cancel(source, Some(&flag), |hashed, total| {
                if total > 0 {
                    progress(Progress::Hashing {
                        hashed,
                        total,
                        percent: ((hashed as u128 * 15) / total as u128) as u8,
                    });
                }
            });
        (result, progress)
    })
    .await
    .map_err(|_| UploadError::Worker)?;
    check(cancel)?;
    let hash = result.map_err(UploadError::Local)?;
    progress(Progress::HashReady);
    check(cancel)?;
    let token = cloud
        .upload_token_hashed(
            name,
            parent,
            hash.file_size,
            &hash.md5,
            &hash.gcid,
            &hash.cid,
        )
        .await
        .map_err(|_| {
            if hash.file_size == 0 {
                UploadError::ResultUnknown("zero-byte token")
            } else {
                UploadError::Request("token")
            }
        })?;
    let token_code = reply_code(&token);
    if token_code == Some(156) {
        let inline_task = token["data"]["taskId"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .map(str::to_owned);
        if let Some(id) = file_id(&token) {
            check(cancel)?;
            progress(Progress::FlashHit);
            return Ok(serde_json::json!({"fileId":id,"instant":true}));
        }
        let task_id = inline_task.ok_or(UploadError::ResultUnknown("156 taskId"))?;
        check(cancel)?;
        progress(Progress::Verifying);
        let data = poll(cloud, task_id, hash.file_size, cancel).await?;
        progress(Progress::FlashHit);
        return Ok(data);
    }
    if token_code != Some(0) {
        return Err(token_error(&token));
    }
    let task = token["data"]["taskId"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| token_error(&token))?
        .to_owned();
    if cancel.is_cancelled() {
        let _ = cloud.delete_upload_task(&task).await;
        return Err(UploadError::Cancelled);
    }
    let flash = cloud
        .check_flash(&task, &hash.gcid, &hash.cid)
        .await
        .map_err(|_| UploadError::Request("flash"))?;
    // OSS-12: a failed flash optimization can still use the valid STS token.
    // Do not silently treat a malformed success envelope as a physical request.
    let hit = match reply_code(&flash) {
        Some(0) => flash["data"]["canFlashUpload"]
            .as_bool()
            .ok_or(UploadError::Invalid("flash"))?,
        Some(_) => false,
        None => return Err(UploadError::Invalid("flash")),
    };
    let flash_task = flash["data"]["taskId"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned);
    if !hit && cancel.is_cancelled() {
        let _ = cloud.delete_upload_task(&task).await;
        return Err(UploadError::Cancelled);
    }
    if !hit {
        let provider = token["data"]["provider"]
            .as_i64()
            .ok_or(UploadError::Invalid("provider"))?;
        if provider != 1 {
            return Err(UploadError::Provider(provider));
        }
        let physical = physical.ok_or(UploadError::PhysicalUnsupported)?;
        let source = path.to_owned();
        let flag = cancel.clone();
        let sent = tokio::task::spawn_blocking(move || {
            physical.send(
                &token["data"],
                &source,
                hash.file_size,
                &flag,
                &mut progress,
            )?;
            Ok::<_, UploadError>(progress)
        })
        .await
        .map_err(|_| UploadError::Worker);
        match sent {
            Ok(Ok(next)) => progress = next,
            Ok(Err(UploadError::Cancelled)) => {
                let _ = cloud.delete_upload_task(&task).await;
                return Err(UploadError::Cancelled);
            }
            Ok(Err(err)) => return Err(err),
            Err(err) => return Err(err),
        }
        if cancel.is_cancelled() {
            let _ = cloud.delete_upload_task(&task).await;
            return Err(UploadError::Cancelled);
        }
        progress(Progress::Verifying);
    }
    let poll_task = flash_task.unwrap_or(task);
    let data = poll(cloud, poll_task, hash.file_size, cancel).await?;
    if hit {
        progress(Progress::FlashHit);
    }
    Ok(data)
}

async fn poll(
    cloud: &impl UploadCloud,
    task: String,
    size: u64,
    cancel: &CancelToken,
) -> Result<Value, UploadError> {
    for _ in 0..30 {
        check(cancel)?;
        cloud.wait_before_poll().await;
        check(cancel)?;
        let reply = cloud
            .uploaded_file(&task)
            .await
            .map_err(|_| UploadError::Request("lookup"))?;
        check(cancel)?;
        match reply_code(&reply) {
            Some(147) => continue,
            Some(0) => {}
            Some(160) => return Err(UploadError::Conflict("目标目录存在同名文件或目录")),
            Some(code) => return Err(UploadError::Verification(code, public_message(&reply))),
            None => return Err(UploadError::Invalid("lookup")),
        }
        if file_id(&reply).is_some() {
            let data = reply_file(&reply);
            if let Some(reported) = data["fileSize"].as_u64()
                && reported != 0
                && reported != size
            {
                return Err(UploadError::SizeMismatch);
            }
            return Ok(data.clone());
        }
    }
    Err(UploadError::Timeout(task))
}

fn file_id(reply: &Value) -> Option<&str> {
    reply_file(reply)["fileId"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
}
