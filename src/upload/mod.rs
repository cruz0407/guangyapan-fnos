//! Flash upload only. The physical transfer contract is not an active fallback.
use crate::hash::{CancelToken, calculate_all_hashes_with_progress_and_cancel};
use serde_json::Value;
use std::{future::Future, io, path::Path, time::Duration};

pub mod oss;
#[cfg(test)]
mod tests;

/// Implement on the authenticated client. Return full envelopes; never log token data.
pub trait UploadCloud: Sync {
    type Error: Send;
    fn upload_token(
        &self,
        name: &str,
        parent: &str,
        size: u64,
        md5: &str,
    ) -> impl Future<Output = Result<Value, Self::Error>> + Send;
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
    /// Legacy CLI prints this before lookup. Not proof of successful verification.
    FlashHit,
}

#[derive(Debug, thiserror::Error)]
pub enum UploadError {
    #[error("local file: {0}")]
    Local(io::Error),
    #[error("上传任务已取消")]
    Cancelled,
    #[error("hash worker stopped")]
    Worker,
    #[error("upload request failed at {0}")]
    Request(&'static str),
    #[error("invalid response at {0}")]
    Invalid(&'static str),
    #[error("direct token hit not supported yet")]
    DirectHitUnsupported,
    #[error("physical upload not supported yet")]
    PhysicalUnsupported,
    #[error("file not confirmed on first lookup")]
    Unconfirmed,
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
        .upload_token(name, parent, hash.file_size, &hash.md5)
        .await
        .map_err(|_| UploadError::Request("token"))?;
    check(cancel)?;
    if token["code"] == 156 {
        return Err(UploadError::DirectHitUnsupported);
    }
    if token["code"] != 0 {
        return Err(UploadError::Invalid("token"));
    }
    let task = token["data"]["taskId"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or(UploadError::Invalid("token"))?
        .to_owned();
    drop(token);
    let flash = cloud
        .check_flash(&task, &hash.gcid, &hash.cid)
        .await
        .map_err(|_| UploadError::Request("flash"))?;
    check(cancel)?;
    if flash["code"] != 0 {
        return Err(UploadError::Invalid("flash"));
    }
    match flash["data"]["canFlashUpload"].as_bool() {
        Some(true) => progress(Progress::FlashHit),
        Some(false) => return Err(UploadError::PhysicalUnsupported),
        None => return Err(UploadError::Invalid("flash")),
    }
    check(cancel)?;
    tokio::time::sleep(Duration::from_secs(1)).await;
    check(cancel)?;
    let mut reply = cloud
        .uploaded_file(&task)
        .await
        .map_err(|_| UploadError::Request("lookup"))?;
    check(cancel)?;
    if reply["code"] != 0 || reply["data"]["fileId"].as_str().is_none_or(str::is_empty) {
        return Err(UploadError::Unconfirmed);
    }
    Ok(reply["data"].take())
}
