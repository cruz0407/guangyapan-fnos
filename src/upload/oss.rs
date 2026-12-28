//! Blocking SDK boundary, invoked only on Tokio's blocking pool.
use super::{Progress, UploadError as Error, check};
use crate::hash::CancelToken;
use serde_json::Value;
use std::{fs::File, io::Read, path::Path, sync::Arc};

type Result<T> = std::result::Result<T, Error>;
pub type Report<'a> = dyn FnMut(u64, u64) -> Result<()> + 'a;

/// Never derive Debug, persist, or log these temporary credentials.
pub struct Target<'a> {
    pub endpoint: String,
    /// Official storage provider id (1 Aliyun, 2 Tencent COS, 3 Huawei OBS, 4
    /// Volcengine TOS); drives the default endpoint-domain allowlist.
    pub provider: Option<u8>,
    pub bucket: &'a str,
    pub object: &'a str,
    pub access_key: &'a str,
    pub secret: &'a str,
    pub session_token: &'a str,
}
fn field<'a>(data: &'a Value, key: &'static str) -> Result<&'a str> {
    data[key]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or(Error::Invalid(key))
}
impl<'a> Target<'a> {
    fn parse(data: &'a Value) -> Result<Self> {
        let bucket = field(data, "bucketName")?;
        let endpoint = match data["fullEndPoint"].as_str().filter(|s| !s.is_empty()) {
            Some(s) => s.to_owned(),
            None => format!("https://{bucket}.{}", field(data, "endPoint")?),
        };
        let creds = &data["creds"];
        let provider = data["provider"]
            .as_u64()
            .or_else(|| data["provider"].as_str()?.trim().parse::<u64>().ok())
            .and_then(|value| u8::try_from(value).ok());
        Ok(Self {
            endpoint,
            provider,
            bucket,
            object: field(data, "objectPath")?,
            access_key: field(creds, "accessKeyID")?,
            secret: field(creds, "secretAccessKey")?,
            session_token: field(creds, "sessionToken")?,
        })
    }
}

/// Production providers must verify the HTTPS host against the official
/// provider domain table (or an explicit override), use CNAME addressing,
/// verify TLS, and reject cross-host redirects. No ambient auth.
pub trait StsProvider: Send + Sync {
    fn session(&self, target: Target<'_>) -> Result<Box<dyn OssSession>>;
}
pub trait RateLimiter: Send + Sync {
    fn active(&self) -> bool;
    fn consume(&self, bytes: usize, cancel: &CancelToken) -> bool;
    /// HTTP adapters request a fresh paid prefix for each body poll and retry.
    /// Legacy providers retain their synchronous, whole-part contract.
    fn grant<'a>(
        &'a self,
        bytes: usize,
        cancel: &'a CancelToken,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = usize> + Send + 'a>> {
        Box::pin(async move {
            if self.consume(bytes, cancel) {
                bytes
            } else {
                0
            }
        })
    }
}
pub struct Part {
    pub number: u32,
    pub etag: String,
    pub size: u64,
}

/// Return confirmed byte counts, never inferred from input size or progress.
/// `resumable` failures never fall back to a whole-file PUT. Interrupts
/// and integrity errors must be distinguished and never retried.
pub trait OssSession {
    fn meter_attempts(
        &mut self,
        _limiter: Option<Arc<dyn RateLimiter>>,
        _cancel: CancelToken,
    ) -> bool {
        false
    }
    fn put(&mut self, path: &Path, report: &mut Report<'_>) -> Result<u64>;
    fn resumable(&mut self, path: &Path, threads: usize, report: &mut Report<'_>) -> Result<u64>;
    fn initiate(&mut self) -> Result<String>;
    fn upload_part(&mut self, id: &str, number: u32, bytes: &[u8]) -> Result<Part>;
    fn complete(&mut self, id: &str, parts: &[Part]) -> Result<u64>;
    fn abort(&mut self, id: &str) -> Result<()>;
}

#[derive(Clone)]
pub struct Physical {
    pub provider: Arc<dyn StsProvider>,
    pub limiter: Option<Arc<dyn RateLimiter>>,
}
impl Physical {
    pub(super) fn send(
        &self,
        data: &Value,
        path: &Path,
        size: u64,
        cancel: &CancelToken,
        progress: &mut dyn FnMut(Progress),
    ) -> Result<()> {
        check(cancel)?;
        let target = Target::parse(data)?;
        let mut session = self.provider.session(target)?;
        check(cancel)?;
        let metered = session.meter_attempts(self.limiter.clone(), cancel.clone());
        let mut report = |uploaded: u64, total: u64| {
            check(cancel)?;
            if total != size || uploaded > total {
                return Err(Error::Integrity);
            }
            if total != 0 {
                progress(Progress::Uploading {
                    uploaded,
                    total,
                    percent: ((uploaded as u128 * 100) / total as u128) as u8,
                });
            }
            check(cancel)
        };
        let bytes = if let Some(limiter) = self
            .limiter
            .as_deref()
            .filter(|l| size >= 100 * 1024 && l.active())
        {
            multipart(
                session.as_mut(),
                path,
                size,
                cancel,
                (!metered).then_some(limiter),
                &mut report,
            )?
        } else if size > 50 * 1024 * 1024 {
            session.resumable(path, 2, &mut report)?
        } else {
            session.put(path, &mut report)?
        };
        if bytes != size {
            return Err(Error::Integrity);
        }
        check(cancel)
    }
}

fn multipart(
    session: &mut dyn OssSession,
    path: &Path,
    size: u64,
    cancel: &CancelToken,
    limiter: Option<&dyn RateLimiter>,
    report: &mut Report<'_>,
) -> Result<u64> {
    let mut file = File::open(path).map_err(Error::Local)?;
    let part_size = size.div_ceil(1000).clamp(1 << 20, 8 << 20);
    if size.div_ceil(part_size) > 10000 {
        return Err(Error::Invalid("part count"));
    }
    let mut buf = vec![0; part_size as usize];
    let id = session.initiate()?;
    if id.is_empty() {
        return Err(Error::Invalid("upload id"));
    }
    let result = (|| {
        let mut sent = 0;
        let mut parts = Vec::new();
        while sent < size {
            check(cancel)?;
            let chunk = &mut buf[..part_size.min(size - sent) as usize];
            file.read_exact(chunk).map_err(Error::Local)?;
            if limiter.is_some_and(|l| !l.consume(chunk.len(), cancel)) {
                return Err(Error::Cancelled);
            }
            check(cancel)?;
            let number = parts.len() as u32 + 1;
            let part = session.upload_part(&id, number, chunk)?;
            check(cancel)?;
            if part.number != number
                || part.size != chunk.len() as u64
                || part.etag.trim().is_empty()
            {
                return Err(Error::Integrity);
            }
            sent += part.size;
            parts.push(part);
            report(sent, size)?;
        }
        if file.read(&mut buf[..1]).map_err(Error::Local)? != 0 {
            return Err(Error::Integrity);
        }
        check(cancel)?;
        let confirmed = session.complete(&id, &parts)?;
        if confirmed != size {
            return Err(Error::Integrity);
        }
        Ok(confirmed)
    })();
    if result.is_err() {
        let _ = session.abort(&id);
    }
    result
}
