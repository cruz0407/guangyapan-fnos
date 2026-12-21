//! Single-attempt HTTP adapter. Queue owns retries and destination reservations.
use gosh_dl::{
    EngineConfig, EngineError, NetworkErrorKind,
    http::{ConnectionPool, HttpDownloader},
};
use std::{path::Path, time::Duration};
use tokio::io::AsyncWriteExt;
use tokio_util::sync::CancellationToken;
#[cfg(test)]
mod tests;

#[derive(Debug, thiserror::Error)]
pub enum DownloadError {
    #[error("cancelled")]
    Cancelled,
    #[error("deadline exceeded")]
    Timeout,
    #[error("destination exists")]
    Exists,
    #[error("length mismatch: expected {expected}, got {actual}")]
    Length { expected: u64, actual: u64 },
    #[error("HTTP {0}")]
    Status(u16),
    #[error("transfer failed")]
    Transfer,
    #[error("local I/O: {0}")]
    Io(#[from] std::io::Error),
}
impl From<EngineError> for DownloadError {
    fn from(e: EngineError) -> Self {
        match e {
            EngineError::Network {
                kind: NetworkErrorKind::HttpStatus(s),
                ..
            } => Self::Status(s),
            _ => Self::Transfer,
        }
    }
}
#[derive(Debug, Clone, Copy)]
pub struct Progress {
    pub downloaded: u64,
    pub percent: Option<u8>,
}
#[derive(Default)]
pub struct Options {
    pub expected: Option<u64>,
    pub rate_bps: Option<u64>,
    /// Caller guarantees exclusive destination ownership.
    pub replace: bool,
    /// Only enable for a verified prefix of this exact representation.
    pub resume_verified_prefix: bool,
}
pub async fn download(
    url: &str,
    path: &Path,
    expected: Option<u64>,
    token: CancellationToken,
    limit: Duration,
    notify: impl FnMut(Progress),
) -> Result<u64, DownloadError> {
    run(
        url,
        path,
        Options {
            expected,
            ..Default::default()
        },
        token,
        limit,
        notify,
    )
    .await
}
// HttpDownloader probes with a second GET when HEAD is rejected. Without a
// prefix, the response to the actual GET is all the metadata we need.
async fn fresh_get(
    config: &EngineConfig,
    url: &str,
    stage: &Path,
    tx: tokio::sync::mpsc::UnboundedSender<(u64, Option<u64>)>,
) -> Result<std::path::PathBuf, DownloadError> {
    let pool = ConnectionPool::with_limits(&config.http, config.global_download_limit, None)?;
    let mut response = pool
        .client()
        .get(url)
        .header("User-Agent", "GuangShanYun/1.0.0")
        .header("Accept-Encoding", "identity")
        .send()
        .await
        .map_err(|_| DownloadError::Transfer)?;
    if response.status().as_u16() != 200 {
        return Err(DownloadError::Status(response.status().as_u16()));
    }
    if response.headers().contains_key("content-range") {
        return Err(DownloadError::Transfer);
    }
    let total = response.content_length();
    let path = stage.join("payload");
    let mut file = tokio::fs::File::create(&path).await?;
    let mut received = 0;
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| DownloadError::Transfer)?
    {
        let n = chunk.len() as u64;
        pool.acquire_download(n).await;
        file.write_all(&chunk).await?;
        received += n;
        let _ = tx.send((received, total));
    }
    file.flush().await?;
    if let Some(expected) = total
        && received != expected
    {
        return Err(DownloadError::Length {
            expected,
            actual: received,
        });
    }
    Ok(path)
}

pub async fn run(
    url: &str,
    path: &Path,
    opt: Options,
    token: CancellationToken,
    limit: Duration,
    mut notify: impl FnMut(Progress),
) -> Result<u64, DownloadError> {
    if token.is_cancelled() {
        return Err(DownloadError::Cancelled);
    }
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    std::fs::create_dir_all(parent)?;
    let stage = tempfile::tempdir_in(parent)?;
    let mut config = EngineConfig::default();
    config.http.max_retries = 0;
    config.http.accept_invalid_certs = false;
    config.global_download_limit = opt.rate_bps.filter(|n| *n > 0);
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let transfer = async {
        if !(opt.replace
            && opt.resume_verified_prefix
            && path.try_exists()?
            && path.metadata()?.len() > 0)
        {
            return fresh_get(&config, url, stage.path(), tx).await;
        }
        let engine = HttpDownloader::new(&config)?;
        tokio::fs::copy(path, stage.path().join("payload.part")).await?;
        engine
            .download(
                url,
                stage.path(),
                Some("payload"),
                Some("GuangShanYun/1.0.0"),
                None,
                &[],
                None,
                None,
                token.child_token(),
                move |p| {
                    let _ = tx.send((p.completed_size, p.total_size));
                },
            )
            .await
            .map_err(DownloadError::from)
    };
    tokio::pin!(transfer);
    let mut total = None;
    let deadline = tokio::time::sleep(limit);
    tokio::pin!(deadline);
    let file = loop {
        tokio::select! {biased;
        _=token.cancelled()=>return Err(DownloadError::Cancelled),
        _=&mut deadline=>return Err(DownloadError::Timeout),
        Some((n,size))=rx.recv()=>{total=size;notify(Progress{downloaded:n,percent:size.filter(|s|*s>0).map(|s|((n as u128*100/s as u128).min(99)) as u8)});},
        r=&mut transfer=>break r?,
        }
    };
    while let Ok((_, size)) = rx.try_recv() {
        total = size;
    }
    let actual = file.metadata()?.len();
    for expected in [opt.expected, total].into_iter().flatten() {
        if actual != expected {
            return Err(DownloadError::Length { expected, actual });
        }
    }
    if token.is_cancelled() {
        return Err(DownloadError::Cancelled);
    }
    let staged = tempfile::TempPath::try_from_path(file)?;
    if opt.replace {
        staged.persist(path)
    } else {
        staged.persist_noclobber(path)
    }
    .map_err(|e| {
        if e.error.kind() == std::io::ErrorKind::AlreadyExists {
            DownloadError::Exists
        } else {
            e.error.into()
        }
    })?;
    notify(Progress {
        downloaded: actual,
        percent: total.filter(|s| *s > 0).map(|_| 100),
    });
    Ok(actual)
}
