use super::segments::*;
use super::*;
use std::sync::{Arc, Mutex};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    time::sleep,
};

const SIZE: usize = 1024 * 1024;
fn bytes() -> Vec<u8> {
    (0..SIZE).map(|i| (i % 251) as u8).collect()
}

#[derive(Clone, Copy)]
enum Reply {
    Full,
    Range,
    Slow,
    Short,
    Unknown,
    Empty,
    Stall,
    Status(u16),
    BrokenChunk,
}
struct Source {
    url: String,
    requests: Arc<Mutex<Vec<String>>>,
    task: tokio::task::JoinHandle<()>,
}
impl Drop for Source {
    fn drop(&mut self) {
        self.task.abort()
    }
}
async fn source(kind: Reply) -> Source {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/file", listener.local_addr().unwrap());
    let requests = Arc::new(Mutex::new(Vec::new()));
    let log = requests.clone();
    let task = tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut request = Vec::new();
            let mut buf = [0; 1024];
            while !request.ends_with(b"\r\n\r\n") && request.len() < 8192 {
                match stream.read(&mut buf).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => request.extend_from_slice(&buf[..n]),
                }
            }
            let request = String::from_utf8(request).unwrap();
            log.lock().unwrap().push(request.clone());
            if request.starts_with("HEAD ") && !matches!(kind, Reply::Range) {
                let _ = stream
                    .write_all(b"HTTP/1.1 405 Nope\r\nConnection: close\r\n\r\n")
                    .await;
                continue;
            }
            if matches!(kind, Reply::Range)
                && request
                    .to_lowercase()
                    .contains(&format!("\r\nrange: bytes={}-", SIZE / 2))
            {
                let header = format!(
                    "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {}-{}/{SIZE}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    SIZE / 2,
                    SIZE - 1,
                    SIZE / 2
                );
                if stream.write_all(header.as_bytes()).await.is_ok() {
                    let _ = stream.write_all(&bytes()[SIZE / 2..]).await;
                }
                continue;
            }
            let status = match kind {
                Reply::Status(n) => n,
                _ => 200,
            };
            let length = match kind {
                Reply::Empty | Reply::Status(_) => "Content-Length: 0\r\n".to_owned(),
                Reply::Unknown => String::new(),
                Reply::BrokenChunk => "Transfer-Encoding: chunked\r\n".to_owned(),
                _ => format!("Content-Length: {SIZE}\r\n"),
            };
            let ranges = if matches!(kind, Reply::Range) {
                "Accept-Ranges: bytes\r\n"
            } else {
                ""
            };
            let header =
                format!("HTTP/1.1 {status} Test\r\n{length}{ranges}Connection: close\r\n\r\n");
            if stream.write_all(header.as_bytes()).await.is_err() || request.starts_with("HEAD ") {
                continue;
            }
            if matches!(kind, Reply::BrokenChunk) {
                let _ = stream.write_all(b"20\r\nabc").await;
                continue;
            }
            let n = match kind {
                Reply::Status(_) | Reply::Empty => 0,
                Reply::Short => SIZE / 2,
                Reply::Unknown => 3000,
                _ => SIZE,
            };
            for chunk in bytes()[..n].chunks(65536) {
                if stream.write_all(chunk).await.is_err() {
                    break;
                }
                match kind {
                    Reply::Slow => sleep(Duration::from_millis(60)).await,
                    Reply::Stall => sleep(Duration::from_secs(30)).await,
                    _ => {}
                }
            }
        }
    });
    Source {
        url,
        requests,
        task,
    }
}
#[tokio::test]
async fn single_get_without_head_or_range_support() {
    for kind in [
        Reply::Full,
        Reply::Status(500),
        Reply::Short,
        Reply::Status(206),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("out");
        let src = source(kind).await;
        let mut complete = false;
        let result = download(
            &src.url,
            &path,
            None,
            CancellationToken::new(),
            LIMIT,
            |p| complete |= p.percent == Some(100),
        )
        .await;
        let log = src.requests.lock().unwrap();
        assert_eq!(log.len(), 1, "{log:?}");
        assert!(log[0].starts_with("GET ") && !log[0].to_lowercase().contains("\r\nrange:"));
        if matches!(kind, Reply::Full) {
            assert_eq!(result.unwrap(), SIZE as u64);
            assert_eq!(std::fs::read(path).unwrap(), bytes());
        } else {
            assert!(result.is_err() && !complete);
            clean(tmp.path());
        }
    }
}
#[tokio::test]
async fn fresh_get_obeys_rate_limit() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("out");
    let src = source(Reply::Full).await;
    let start = std::time::Instant::now();
    run(
        &src.url,
        &path,
        Options {
            rate_bps: Some(SIZE as u64 / 2),
            ..Default::default()
        },
        CancellationToken::new(),
        LIMIT,
        |_| {},
    )
    .await
    .unwrap();
    assert!(start.elapsed() >= Duration::from_millis(800));
    assert_eq!(std::fs::read(path).unwrap(), bytes());
}
#[tokio::test]
async fn verified_prefix_gets_only_suffix() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("out");
    std::fs::write(&path, &bytes()[..SIZE / 2]).unwrap();
    let src = source(Reply::Range).await;
    run(
        &src.url,
        &path,
        Options {
            replace: true,
            resume_verified_prefix: true,
            ..Default::default()
        },
        CancellationToken::new(),
        LIMIT,
        |_| {},
    )
    .await
    .unwrap();
    let log = src.requests.lock().unwrap();
    let gets: Vec<_> = log.iter().filter(|r| r.starts_with("GET ")).collect();
    assert_eq!(gets.len(), 1, "{log:?}");
    assert!(
        gets[0]
            .to_lowercase()
            .contains(&format!("\r\nrange: bytes={}-", SIZE / 2))
    );
    assert_eq!(std::fs::read(path).unwrap(), bytes());
    assert_eq!(tmp.path().read_dir().unwrap().count(), 1);
}
fn clean(dir: &Path) {
    assert_eq!(std::fs::read_dir(dir).unwrap().count(), 0);
}
const LIMIT: Duration = Duration::from_secs(6);
#[tokio::test]
async fn exact_bytes_incremental_progress_and_private_staging() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("nested/out");
    let src = source(Reply::Slow).await;
    let mut events = vec![];
    let n = download(
        &src.url,
        &path,
        None,
        CancellationToken::new(),
        LIMIT,
        |p| {
            if p.percent != Some(100) {
                assert!(!path.exists());
            }
            events.push(p)
        },
    )
    .await
    .unwrap();
    assert_eq!(n, SIZE as u64);
    assert_eq!(std::fs::read(&path).unwrap(), bytes());
    assert_eq!(path.parent().unwrap().read_dir().unwrap().count(), 1);
    assert!(events.len() >= 2);
    assert!(events[0].downloaded > 0 && events[0].percent.unwrap() < 100);
    assert!(
        events
            .windows(2)
            .all(|w| w[0].downloaded <= w[1].downloaded)
    );
    assert_eq!(events.last().unwrap().percent, Some(100));
    let log = src.requests.lock().unwrap();
    assert_eq!(log.iter().filter(|r| r.starts_with("GET ")).count(), 1);
    assert!(
        log.iter()
            .all(|r| r.contains("GuangShanYun/1.0.0") && !r.to_lowercase().contains("\r\nrange:"))
    );
}
#[tokio::test]
async fn unknown_eof_and_empty() {
    for (kind, n) in [(Reply::Unknown, 3000), (Reply::Empty, 0)] {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("out");
        let src = source(kind).await;
        assert_eq!(
            download(
                &src.url,
                &path,
                None,
                CancellationToken::new(),
                LIMIT,
                |p| assert_eq!(p.percent, None)
            )
            .await
            .unwrap(),
            n as u64
        );
        assert_eq!(std::fs::read(path).unwrap(), bytes()[..n]);
    }
}
#[tokio::test]
async fn short_body_or_invalid_chunk_never_publishes() {
    for kind in [Reply::Short, Reply::BrokenChunk] {
        for existing in [false, true] {
            let tmp = tempfile::tempdir().unwrap();
            let path = tmp.path().join("out");
            if existing {
                std::fs::write(&path, b"GOOD").unwrap();
            }
            let src = source(kind).await;
            assert!(
                download(
                    &src.url,
                    &path,
                    None,
                    CancellationToken::new(),
                    LIMIT,
                    |p| assert_ne!(p.percent, Some(100))
                )
                .await
                .is_err()
            );
            assert!(
                src.requests
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|r| r.starts_with("GET "))
            );
            if existing {
                assert_eq!(std::fs::read(path).unwrap(), b"GOOD");
                assert_eq!(tmp.path().read_dir().unwrap().count(), 1);
            } else {
                clean(tmp.path())
            }
        }
    }
}
#[tokio::test]
async fn external_size_mismatch_and_no_clobber() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("out");
    let src = source(Reply::Full).await;
    for n in [0, SIZE as u64 - 1, SIZE as u64 + 1] {
        assert!(matches!(
            download(
                &src.url,
                &path,
                Some(n),
                CancellationToken::new(),
                LIMIT,
                |p| assert_ne!(p.percent, Some(100))
            )
            .await,
            Err(DownloadError::Length { .. })
        ));
        clean(tmp.path())
    }
    std::fs::write(&path, b"GOOD").unwrap();
    assert!(matches!(
        download(
            &src.url,
            &path,
            None,
            CancellationToken::new(),
            LIMIT,
            |p| assert_ne!(p.percent, Some(100))
        )
        .await,
        Err(DownloadError::Exists)
    ));
    assert_eq!(std::fs::read(path).unwrap(), b"GOOD");
    assert_eq!(tmp.path().read_dir().unwrap().count(), 1);
}
#[tokio::test]
async fn cancel_before_network_and_during_transfer() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("nested/out");
    let src = source(Reply::Slow).await;
    let token = CancellationToken::new();
    token.cancel();
    assert!(matches!(
        download(&src.url, &path, None, token, LIMIT, |_| {}).await,
        Err(DownloadError::Cancelled)
    ));
    clean(tmp.path());
    assert!(src.requests.lock().unwrap().is_empty());
    let token = CancellationToken::new();
    assert!(matches!(
        download(&src.url, &path, None, token.clone(), LIMIT, |_| token
            .cancel())
        .await,
        Err(DownloadError::Cancelled)
    ));
    clean(path.parent().unwrap());
}
#[tokio::test]
async fn idle_timeout_is_not_a_total_deadline_or_cancellation() {
    let src = source(Reply::Stall).await;
    let client = reqwest::Client::builder()
        .read_timeout(Duration::from_millis(200))
        .build()
        .unwrap();
    let token = CancellationToken::new();
    let mut response = network(&token, client.get(&src.url).send()).await.unwrap();
    let mut received = 0;
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            match network(&token, response.chunk()).await {
                Ok(Some(bytes)) => received += bytes.len(),
                Err(DownloadError::IdleTimeout) => break,
                other => panic!("unexpected read: {other:?}"),
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(received, 65536);
    assert!(!token.is_cancelled());
}

#[tokio::test]
async fn timeout_cleans_partial() {
    let tmp = tempfile::tempdir().unwrap();
    let src = source(Reply::Stall).await;
    assert!(matches!(
        download(
            &src.url,
            &tmp.path().join("out"),
            None,
            CancellationToken::new(),
            Duration::from_millis(500),
            |_| {}
        )
        .await,
        Err(DownloadError::Timeout)
    ));
    assert!(
        src.requests
            .lock()
            .unwrap()
            .iter()
            .any(|r| r.starts_with("GET "))
    );
    clean(tmp.path());
}
#[tokio::test]
async fn errors_surface_and_retry_is_caller_owned() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("out");
    for status in [404, 500] {
        let src = source(Reply::Status(status)).await;
        let err = download(
            &src.url,
            &path,
            None,
            CancellationToken::new(),
            LIMIT,
            |_| {},
        )
        .await
        .unwrap_err();
        assert!(err.to_string().contains(&status.to_string()), "{err}");
        clean(tmp.path());
    }
    let src = source(Reply::Full).await;
    let url = src.url.clone();
    src.task.abort();
    let _ = tokio::task::yield_now().await;
    assert!(
        download(&url, &path, None, CancellationToken::new(), LIMIT, |_| {})
            .await
            .is_err()
    );
    clean(tmp.path());
    let src = source(Reply::Full).await;
    download(
        &src.url,
        &path,
        Some(SIZE as u64),
        CancellationToken::new(),
        LIMIT,
        |_| {},
    )
    .await
    .unwrap();
    assert_eq!(std::fs::read(path).unwrap(), bytes());
}

#[tokio::test]
async fn fetch_to_part_default_is_unlimited() {
    let tmp = tempfile::tempdir().unwrap();
    let part = tmp.path().join("out.part");
    let src = source(Reply::Full).await;
    let start = std::time::Instant::now();
    let n = fetch_to_part(
        &src.url,
        &part,
        0,
        PartOptions {
            expected: Some(SIZE as u64),
            storage_kind: Some(StorageKind::Unknown),
            ..Default::default()
        },
        CancellationToken::new(),
        LIMIT,
        |_| {},
    )
    .await
    .unwrap();
    assert_eq!(n, SIZE as u64);
    assert!(start.elapsed() < Duration::from_secs(2));
    assert_eq!(std::fs::read(&part).unwrap(), bytes());
}

#[tokio::test]
async fn fetch_to_part_shared_limiter_caps_aggregate_and_cancels_promptly() {
    // Two concurrent fetches share one limiter at 1 MiB/s for 2 MiB total.
    // The first chunk burst is one second of budget (1 MiB), so the second
    // task must wait about one second; per-task limiters would both finish
    // immediately.
    let limiter = Arc::new(RateLimiter::new(Some(SIZE as u64)));
    let tmp = tempfile::tempdir().unwrap();
    let src = source(Reply::Full).await;
    let start = std::time::Instant::now();
    let mut handles = Vec::new();
    for i in 0..2 {
        let limiter = limiter.clone();
        let url = src.url.clone();
        let part = tmp.path().join(format!("out{i}.part"));
        let token = CancellationToken::new();
        handles.push(tokio::spawn(async move {
            fetch_to_part(
                &url,
                &part,
                0,
                PartOptions {
                    expected: Some(SIZE as u64),
                    limiter: Some(limiter),
                    storage_kind: Some(StorageKind::Unknown),
                    ..Default::default()
                },
                token,
                LIMIT,
                |_| {},
            )
            .await
            .map(|n| (part, n))
        }));
    }
    for handle in handles {
        let (part, n) = handle.await.unwrap().unwrap();
        assert_eq!(n, SIZE as u64);
        assert_eq!(std::fs::read(part).unwrap(), bytes());
    }
    assert!(
        start.elapsed() >= Duration::from_millis(700),
        "shared limiter did not cap aggregate: {:?}",
        start.elapsed()
    );

    // A task waiting for limiter credit must still cancel promptly.
    let slow = Arc::new(RateLimiter::new(Some(16 * 1024)));
    let tmp = tempfile::tempdir().unwrap();
    let part = tmp.path().join("cancel.part");
    let token = CancellationToken::new();
    let child = token.clone();
    let url = src.url.clone();
    let job = tokio::spawn(async move {
        fetch_to_part(
            &url,
            &part,
            0,
            PartOptions {
                expected: Some(SIZE as u64),
                limiter: Some(slow),
                storage_kind: Some(StorageKind::Unknown),
                ..Default::default()
            },
            child,
            LIMIT,
            |_| {},
        )
        .await
    });
    sleep(Duration::from_millis(200)).await;
    let cancelled_at = std::time::Instant::now();
    token.cancel();
    let result = tokio::time::timeout(Duration::from_secs(1), job)
        .await
        .expect("cancel stuck behind limiter")
        .unwrap();
    assert!(matches!(result, Err(DownloadError::Cancelled)));
    assert!(cancelled_at.elapsed() < Duration::from_millis(500));
}

#[tokio::test]
async fn fetch_to_part_limit_provider_applies_live_and_zero_lifts() {
    use std::sync::atomic::{AtomicU64, Ordering};
    let kbps = Arc::new(AtomicU64::new(16)); // 16 KiB/s -> ~3 s for first chunk
    let read = kbps.clone();
    let provider: LimitProvider = Arc::new(move || {
        let value = read.load(Ordering::Relaxed);
        (value > 0).then_some(value * 1024)
    });
    let limiter = Arc::new(RateLimiter::new(None));
    let tmp = tempfile::tempdir().unwrap();
    let part = tmp.path().join("live.part");
    let src = source(Reply::Full).await;
    let url = src.url.clone();
    let token = CancellationToken::new();
    let job = tokio::spawn(async move {
        fetch_to_part(
            &url,
            &part,
            0,
            PartOptions {
                expected: Some(SIZE as u64),
                limiter: Some(limiter),
                limit_provider: Some(provider),
                storage_kind: Some(StorageKind::Unknown),
                ..Default::default()
            },
            token,
            LIMIT,
            |_| {},
        )
        .await
        .map(|n| (part, n))
    });
    sleep(Duration::from_millis(300)).await;
    kbps.store(0, Ordering::Relaxed); // save settings to 0 mid-wait
    let (part, n) = tokio::time::timeout(Duration::from_secs(2), job)
        .await
        .expect("limiter did not lift to unlimited promptly")
        .unwrap()
        .unwrap();
    assert_eq!(n, SIZE as u64);
    assert_eq!(std::fs::read(part).unwrap(), bytes());
}

/// Fast loopback source with a configurable size and no artificial delay; the
/// kernel's socket buffers provide the backpressure a real CDN would.
async fn large_source(total: usize) -> Source {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/big", listener.local_addr().unwrap());
    let requests = Arc::new(Mutex::new(Vec::new()));
    let log = requests.clone();
    let task = tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut request = Vec::new();
            let mut buf = [0; 1024];
            while !request.ends_with(b"\r\n\r\n") && request.len() < 8192 {
                match stream.read(&mut buf).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => request.extend_from_slice(&buf[..n]),
                }
            }
            let request = String::from_utf8(request).unwrap();
            log.lock().unwrap().push(request.clone());
            if request.starts_with("HEAD ") {
                let _ = stream
                    .write_all(b"HTTP/1.1 405 Nope\r\nConnection: close\r\n\r\n")
                    .await;
                continue;
            }
            let header =
                format!("HTTP/1.1 200 OK\r\nContent-Length: {total}\r\nConnection: close\r\n\r\n");
            if stream.write_all(header.as_bytes()).await.is_err() {
                continue;
            }
            let block = vec![9u8; 65536];
            let mut sent = 0;
            while sent < total {
                let n = (total - sent).min(block.len());
                if stream.write_all(&block[..n]).await.is_err() {
                    break;
                }
                sent += n;
            }
        }
    });
    Source {
        url,
        requests,
        task,
    }
}

#[test]
fn batch_budget_is_rate_quarter_bounded_by_user_buffer_cap() {
    // Unlimited transfers flush every chunk; the cap does not apply.
    assert_eq!(batch_budget(None, DEFAULT_BUFFER_CAP), 1);
    assert_eq!(batch_budget(None, MAX_BUFFER_CAP), 1);
    // 0.25 s of data floored at 16 KiB; a large cap never enlarges a batch.
    assert_eq!(batch_budget(Some(16 * 1024), MAX_BUFFER_CAP), 16 * 1024);
    assert_eq!(batch_budget(Some(64 * 1024), MAX_BUFFER_CAP), 16 * 1024);
    assert_eq!(batch_budget(Some(512 * 1024), MAX_BUFFER_CAP), 128 * 1024);
    assert_eq!(
        batch_budget(Some(2 * 1024 * 1024), MAX_BUFFER_CAP),
        512 * 1024
    );
    // D50: the cap only bounds a high-rate batch (default 512 KiB).
    assert_eq!(
        batch_budget(Some(50 * 1024 * 1024), DEFAULT_BUFFER_CAP),
        512 * 1024
    );
    assert_eq!(
        batch_budget(Some(50 * 1024 * 1024), 2 * 1024 * 1024),
        2 * 1024 * 1024
    );
    assert_eq!(batch_budget(Some(50 * 1024 * 1024), 64 * 1024), 64 * 1024);
    assert_eq!(
        batch_budget(Some(50 * 1024 * 1024), MAX_BUFFER_CAP),
        8192 * 1024
    );
    assert_eq!(batch_budget(Some(1 << 40), DEFAULT_BUFFER_CAP), 512 * 1024);
    // The cap itself is clamped to the user range 64 KiB..=8 MiB.
    assert_eq!(batch_budget(Some(50 * 1024 * 1024), 1024), 64 * 1024);
    assert_eq!(
        batch_budget(Some(50 * 1024 * 1024), 64 * 1024 * 1024),
        8192 * 1024
    );
    // Low-rate batches stay at rate/4 even when a small cap is configured.
    assert_eq!(batch_budget(Some(256 * 1024), 64 * 1024), 64 * 1024);
    assert_eq!(batch_budget(Some(256 * 1024), MAX_BUFFER_CAP), 64 * 1024);
}

#[tokio::test]
async fn fetch_to_part_raising_limit_mid_run_reaches_new_rate() {
    use std::sync::atomic::{AtomicU64, Ordering};
    // D49 loopback: 512 KiB/s stable, then raise to 8 MiB/s while running
    // (same shape as the reported 5 MB -> 50 MB change). The remaining bytes
    // must move at the new rate within ~1 second instead of staying on the
    // old limiter debt (which would need ~30 s here).
    const TOTAL: usize = 16 * 1024 * 1024;
    let kbps = Arc::new(AtomicU64::new(512));
    let read = kbps.clone();
    let provider: LimitProvider = Arc::new(move || {
        let value = read.load(Ordering::Relaxed);
        (value > 0).then_some(value * 1024)
    });
    let limiter = Arc::new(RateLimiter::new(None));
    let tmp = tempfile::tempdir().unwrap();
    let part = tmp.path().join("raise.part");
    let src = large_source(TOTAL).await;
    let url = src.url.clone();
    let token = CancellationToken::new();
    let progress = Arc::new(Mutex::new(0u64));
    let sink = progress.clone();
    let job = tokio::spawn(async move {
        fetch_to_part(
            &url,
            &part,
            0,
            PartOptions {
                expected: Some(TOTAL as u64),
                limiter: Some(limiter),
                limit_provider: Some(provider),
                storage_kind: Some(StorageKind::Unknown),
                ..Default::default()
            },
            token,
            Duration::from_secs(60),
            |p| *sink.lock().unwrap() = p.downloaded,
        )
        .await
        .map(|n| (part, n))
    });
    // Old limit stable: ~1 MiB after one second, far below the 16 MiB body.
    sleep(Duration::from_secs(1)).await;
    let before = *progress.lock().unwrap();
    assert!(
        (512 * 1024..=2 * 1024 * 1024).contains(&before),
        "old limit not applied before raise: {before} bytes"
    );
    kbps.store(8192, Ordering::Relaxed); // 8 MiB/s
    // The gosh_dl bucket resets to one second of the new budget on change, so
    // the next ~8 MiB may burst; measure the throttled tail after that.
    let tail_start = TOTAL as u64 - 7 * 1024 * 1024;
    let burst_done = {
        let mut at = None;
        for _ in 0..300 {
            if *progress.lock().unwrap() >= tail_start {
                at = Some(std::time::Instant::now());
                break;
            }
            sleep(Duration::from_millis(10)).await;
        }
        at.expect("raise did not release the limiter (still throttled at 512 KiB/s)")
    };
    let (part, n) = tokio::time::timeout(Duration::from_secs(3), job)
        .await
        .expect("raised limit did not finish the remaining bytes promptly")
        .unwrap()
        .unwrap();
    let tail = (TOTAL as u64 - tail_start) as f64;
    let rate = tail / burst_done.elapsed().as_secs_f64();
    assert_eq!(n, TOTAL as u64);
    let body = std::fs::read(&part).unwrap();
    assert_eq!(body.len(), TOTAL);
    assert!(body.iter().all(|byte| *byte == 9));
    // New limit is reached (8 MiB/s) rather than stuck near the old 512 KiB/s.
    assert!(
        (5.0 * 1024.0 * 1024.0..=11.0 * 1024.0 * 1024.0).contains(&rate),
        "post-raise throughput did not converge to the new limit: {rate} B/s"
    );
    assert!(
        burst_done.elapsed() <= Duration::from_secs(2),
        "post-raise throughput took too long: {:?}",
        burst_done.elapsed()
    );
}

#[tokio::test]
async fn fetch_to_part_buffer_cap_sizes_batches_and_applies_live() {
    use std::sync::atomic::{AtomicU64, Ordering};
    // D50: at 16 MiB/s the throttled batch is min(cap, max(16 KiB, rate/4)).
    // Start with a 64 KiB cap, then raise it to 4 MiB while the transfer is
    // still running; the flush granularity must follow the raised cap.
    const TOTAL: usize = 24 * 1024 * 1024;
    let kbps = Arc::new(AtomicU64::new(16384)); // 16 MiB/s -> rate/4 = 4 MiB
    let read = kbps.clone();
    let limit_provider: LimitProvider = Arc::new(move || {
        let value = read.load(Ordering::Relaxed);
        (value > 0).then_some(value * 1024)
    });
    let cap_kb = Arc::new(AtomicU64::new(64));
    let cap_read = cap_kb.clone();
    let cap_provider: LimitProvider =
        Arc::new(move || Some(cap_read.load(Ordering::Relaxed) * 1024));
    let limiter = Arc::new(RateLimiter::new(None));
    let tmp = tempfile::tempdir().unwrap();
    let part = tmp.path().join("cap.part");
    let src = large_source(TOTAL).await;
    let url = src.url.clone();
    let token = CancellationToken::new();
    let flushes = Arc::new(Mutex::new(Vec::<u64>::new()));
    let sink = flushes.clone();
    let job = tokio::spawn(async move {
        fetch_to_part(
            &url,
            &part,
            0,
            PartOptions {
                expected: Some(TOTAL as u64),
                limiter: Some(limiter),
                limit_provider: Some(limit_provider),
                buffer_cap_provider: Some(cap_provider),
                storage_kind: Some(StorageKind::Unknown),
                ..Default::default()
            },
            token,
            Duration::from_secs(60),
            |p| sink.lock().unwrap().push(p.downloaded),
        )
        .await
        .map(|n| (part, n))
    });
    // Wait for the first flush (64 KiB cap) then raise the cap to 4 MiB.
    let mut first = None;
    for _ in 0..2000 {
        if let Some(value) = flushes.lock().unwrap().first().copied() {
            first = Some(value);
            break;
        }
        sleep(Duration::from_millis(1)).await;
    }
    let first = first.expect("transfer never flushed");
    cap_kb.store(4096, Ordering::Relaxed);
    let (part, n) = tokio::time::timeout(Duration::from_secs(10), job)
        .await
        .expect("transfer did not finish")
        .unwrap()
        .unwrap();
    assert_eq!(n, TOTAL as u64);
    assert_eq!(std::fs::metadata(&part).unwrap().len(), TOTAL as u64);
    // First flush honours the 64 KiB cap (plus at most one HTTP chunk of slack).
    assert!(
        first <= 1024 * 1024,
        "initial cap was not applied to the first batch: {first}"
    );
    // After the live raise at least one flush reaches the 4 MiB budget.
    let flushes = flushes.lock().unwrap();
    let max_delta = flushes
        .windows(2)
        .map(|pair| pair[1].saturating_sub(pair[0]))
        .chain(flushes.first().copied())
        .max()
        .unwrap_or(0);
    assert!(
        max_delta >= 3 * 1024 * 1024,
        "raised buffer cap was not applied to running task batches: {max_delta}"
    );
    assert!(
        max_delta <= 4 * 1024 * 1024 + 1024 * 1024,
        "batch exceeded the 4 MiB user cap: {max_delta}"
    );
}

// ---------------------------------------------------------------------------
// D53: configurable multi-connection Range downloads
// ---------------------------------------------------------------------------

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

#[derive(Clone, Copy)]
enum RangeMode {
    Normal,
    ChangedEntity,
    IgnoreRange,
    BadRange,
    Truncate(usize),
}

struct MultiRangeSource {
    url: String,
    log: Arc<Mutex<Vec<String>>>,
    mode: Arc<Mutex<RangeMode>>,
    max_active: Arc<AtomicUsize>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for MultiRangeSource {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl MultiRangeSource {
    fn set_mode(&self, mode: RangeMode) {
        *self.mode.lock().unwrap() = mode;
    }

    fn clear_log(&self) {
        self.log.lock().unwrap().clear();
    }

    fn requests(&self) -> Vec<String> {
        self.log.lock().unwrap().clone()
    }

    fn max_active(&self) -> usize {
        self.max_active.load(Ordering::SeqCst)
    }
}

struct ActiveGuard {
    active: Arc<AtomicUsize>,
    max: Arc<AtomicUsize>,
}

impl ActiveGuard {
    fn enter(active: Arc<AtomicUsize>, max: Arc<AtomicUsize>) -> Self {
        let now = active.fetch_add(1, Ordering::SeqCst) + 1;
        max.fetch_max(now, Ordering::SeqCst);
        Self { active, max }
    }
}

impl Drop for ActiveGuard {
    fn drop(&mut self) {
        let _ = &self.max;
        self.active.fetch_sub(1, Ordering::SeqCst);
    }
}

fn multi_bytes(total: usize) -> Vec<u8> {
    (0..total).map(|i| ((i * 13 + 7) % 251) as u8).collect()
}

fn req_range(request_lower: &str) -> Option<(u64, u64)> {
    request_lower.lines().find_map(|line| {
        let value = line.strip_prefix("range: bytes=")?;
        let (start, end) = value.trim().split_once('-')?;
        Some((start.parse().ok()?, end.parse().ok()?))
    })
}

async fn multi_range_source(total: usize, mode: RangeMode, delay_ms: u64) -> MultiRangeSource {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/multi", listener.local_addr().unwrap());
    let log = Arc::new(Mutex::new(Vec::new()));
    let shared_log = log.clone();
    let shared_mode = Arc::new(Mutex::new(mode));
    let handler_mode = shared_mode.clone();
    let active = Arc::new(AtomicUsize::new(0));
    let max_active = Arc::new(AtomicUsize::new(0));
    let body: Arc<Vec<u8>> = Arc::new(multi_bytes(total));
    let handler_active = active.clone();
    let handler_max = max_active.clone();
    let task = tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let log = shared_log.clone();
            let mode = handler_mode.clone();
            let active = handler_active.clone();
            let max_active = handler_max.clone();
            let body = body.clone();
            tokio::spawn(async move {
                let mut head = Vec::new();
                let mut buf = [0u8; 1024];
                while !head.ends_with(b"\r\n\r\n") && head.len() < 16384 {
                    match socket.read(&mut buf).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => head.extend_from_slice(&buf[..n]),
                    }
                }
                let text = String::from_utf8_lossy(&head).to_ascii_lowercase();
                log.lock().unwrap().push(text.clone());
                if text.starts_with("head ") {
                    let _ = socket
                        .write_all(
                            b"HTTP/1.1 405 Nope\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                        )
                        .await;
                    return;
                }
                let mode = *mode.lock().unwrap();
                let range = req_range(&text);
                let total = body.len();
                let _guard = ActiveGuard::enter(active, max_active);
                match mode {
                    RangeMode::IgnoreRange => {
                        let header = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {total}\r\nConnection: close\r\n\r\n"
                        );
                        let _ = socket.write_all(header.as_bytes()).await;
                        let _ = socket.write_all(&body).await;
                    }
                    RangeMode::BadRange => {
                        let header = format!(
                            "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-{}/{total}\r\nContent-Length: {total}\r\nConnection: close\r\n\r\n",
                            total - 1
                        );
                        let _ = socket.write_all(header.as_bytes()).await;
                        let _ = socket.write_all(&body).await;
                    }
                    RangeMode::Normal | RangeMode::ChangedEntity | RangeMode::Truncate(_) => {
                        let (slice, header) = match range {
                            Some((start, end)) if start <= end && end < total as u64 => {
                                let len = end - start + 1;
                                let tag = if matches!(mode, RangeMode::ChangedEntity) {
                                    format!("ETag: \"rev-{start}\"\r\n")
                                } else {
                                    String::new()
                                };
                                (
                                    &body[start as usize..=end as usize],
                                    format!(
                                        "HTTP/1.1 206 Partial Content\r\n{tag}Content-Range: bytes {start}-{end}/{total}\r\nContent-Length: {len}\r\nConnection: close\r\n\r\n"
                                    ),
                                )
                            }
                            _ => (
                                &body[..],
                                format!(
                                    "HTTP/1.1 200 OK\r\nContent-Length: {total}\r\nConnection: close\r\n\r\n"
                                ),
                            ),
                        };
                        if socket.write_all(header.as_bytes()).await.is_err() {
                            return;
                        }
                        let cut = match mode {
                            RangeMode::Truncate(cut) => cut.min(slice.len()),
                            _ => slice.len(),
                        };
                        for chunk in slice[..cut].chunks(65536) {
                            if socket.write_all(chunk).await.is_err() {
                                return;
                            }
                            if delay_ms > 0 {
                                sleep(Duration::from_millis(delay_ms)).await;
                            }
                        }
                    }
                }
            });
        }
    });
    MultiRangeSource {
        url,
        log,
        mode: shared_mode,
        max_active,
        task,
    }
}

#[tokio::test]
async fn conflicting_strong_entities_are_not_spliced_or_left_as_resumable_coverage() {
    let total = 8 << 20;
    let src = multi_range_source(total, RangeMode::ChangedEntity, 0).await;
    let dir = tempfile::tempdir().unwrap();
    let part = dir.path().join("conflict.part");
    let n = fetch_to_part(
        &src.url,
        &part,
        0,
        PartOptions {
            expected: Some(total as u64),
            storage_kind: Some(StorageKind::Unknown),
            ..Default::default()
        },
        CancellationToken::new(),
        Duration::from_secs(30),
        |_| {},
    )
    .await
    .unwrap();
    assert_eq!(n, total as u64);
    assert_eq!(
        src.requests()
            .iter()
            .filter(|s| req_range(s).is_none())
            .count(),
        1
    );
    assert_eq!(segment_state(&part), SegmentState::Absent);
    assert_eq!(std::fs::read(part).unwrap(), multi_bytes(total));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn auto_dispatch_uses_immutable_pieces_and_never_reslices_on_manual_resume() {
    let total = 256u64 << 20;
    let src = super::d76_tests::fast_source(total).await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("auto.part");
    let stop = CancellationToken::new();
    let result = fetch_to_part(
        &src.url,
        &path,
        0,
        PartOptions {
            expected: Some(total),
            connections: Some(0),
            storage_kind: Some(StorageKind::Unknown),
            ..Default::default()
        },
        stop.clone(),
        Duration::from_secs(30),
        |p| {
            if p.downloaded >= 20 << 20 {
                stop.cancel()
            }
        },
    )
    .await;
    assert!(matches!(result, Err(DownloadError::Cancelled)));
    let MetaLoad::Valid(meta) = load_meta(&path) else {
        panic!("lost plan")
    };
    assert_eq!(meta.segments.len(), 16);
    let bytes: u64 = meta.segments.iter().map(|s| s.written).sum();
    assert!(bytes >= 20 << 20 && bytes < total);
    assert!(meta.segments.iter().any(|s| s.written == 0));
    let again = super::d76_tests::fast_source(total).await;
    let stop = CancellationToken::new();
    let result = fetch_to_part(
        &again.url,
        &path,
        0,
        PartOptions {
            expected: Some(total),
            connections: Some(1),
            storage_kind: Some(StorageKind::Unknown),
            ..Default::default()
        },
        stop.clone(),
        Duration::from_secs(30),
        |p| {
            if p.downloaded > bytes {
                stop.cancel()
            }
        },
    )
    .await;
    assert!(matches!(result, Err(DownloadError::Cancelled)));
    let MetaLoad::Valid(after) = load_meta(&path) else {
        panic!("lost resume")
    };
    assert_eq!(after.segments.len(), meta.segments.len());
    for (old, new) in meta.segments.iter().zip(after.segments.iter()) {
        assert_eq!((old.start, old.end), (new.start, new.end));
        assert!(old.written <= new.written);
    }
    assert_eq!(again.peak.load(std::sync::atomic::Ordering::Relaxed), 1);
}

#[test]
fn d53_plan_segments_auto_single_manual_and_min_segment() {
    const MIB: u64 = 1024 * 1024;
    assert!(
        plan_segments(4 * MIB, 4).is_none(),
        "small files stay single"
    );
    assert!(plan_segments(8 * MIB - 1, 16).is_none());
    assert!(plan_segments(8 * MIB, 1).is_none(), "1 = single stream");
    assert!(plan_segments(0, 4).is_none());
    // 0 = automatic: 4 connections for a large file, 2 MiB pieces at 8 MiB.
    assert_eq!(
        plan_segments(8 * MIB, 0).unwrap(),
        vec![
            Segment {
                start: 0,
                end: 2 * MIB - 1,
                written: 0
            },
            Segment {
                start: 2 * MIB,
                end: 4 * MIB - 1,
                written: 0
            },
            Segment {
                start: 4 * MIB,
                end: 6 * MIB - 1,
                written: 0
            },
            Segment {
                start: 6 * MIB,
                end: 8 * MIB - 1,
                written: 0
            },
        ]
    );
    assert_eq!(effective_connections(8 * MIB, 0), 4);
    assert_eq!(effective_connections(8 * MIB, 1), 1);
    assert_eq!(effective_connections(4 * MIB, 4), 1);
    assert_eq!(effective_connections(8 * MIB, 2), 2);
    assert_eq!(effective_connections(8 * MIB, 4), 4);
    // min_segment (1 MiB) limits manual/auto counts.
    let capped = plan_segments(8 * MIB, 16).unwrap();
    assert_eq!(capped.len(), 8);
    assert!(capped.iter().all(|segment| segment.length() == MIB));
    assert_eq!(plan_segments(8 * MIB, 99).unwrap().len(), 8);
    // Clamp to 16 connections and cover arbitrary totals exactly.
    assert_eq!(plan_segments(20 * MIB, 99).unwrap().len(), 16);
    let total = 9 * MIB + 12345;
    let plan = plan_segments(total, 4).unwrap();
    assert_eq!(plan.len(), 4);
    let mut cursor = 0u64;
    for segment in &plan {
        assert_eq!(segment.start, cursor);
        assert!(segment.end >= segment.start);
        assert_eq!(segment.written, 0);
        cursor = segment.end + 1;
    }
    assert_eq!(cursor, total);
    let lengths: Vec<u64> = plan.iter().map(Segment::length).collect();
    assert!(lengths.iter().max().unwrap() - lengths.iter().min().unwrap() <= 1);
}

#[test]
fn segment_batch_budget_is_shared_across_connections() {
    assert_eq!(segment_batch_budget(None, DEFAULT_BUFFER_CAP, 4), 1);
    // 16 MiB/s across 4 connections: min(cap/N = 128 KiB, rate/(4N) = 1 MiB).
    assert_eq!(
        segment_batch_budget(Some(16 * 1024 * 1024), DEFAULT_BUFFER_CAP, 4),
        128 * 1024
    );
    // 16 connections with the default 512 KiB cap: 32 KiB each (sum = cap).
    assert_eq!(
        segment_batch_budget(Some(64 * 1024 * 1024), DEFAULT_BUFFER_CAP, 16),
        32 * 1024
    );
    // A low total rate is split across connections (sum = rate/4).
    assert_eq!(
        segment_batch_budget(Some(1024 * 1024), DEFAULT_BUFFER_CAP, 4),
        64 * 1024
    );
    // The user cap is clamped to 64 KiB before being divided.
    assert_eq!(
        segment_batch_budget(Some(64 * 1024 * 1024), 1024, 4),
        16 * 1024
    );
    assert_eq!(
        segment_batch_budget(Some(64 * 1024 * 1024), MAX_BUFFER_CAP, 4),
        2 * 1024 * 1024
    );
}

#[tokio::test]
async fn d53_segmented_download_uses_parallel_ranges_and_aggregates_progress() {
    const TOTAL: usize = 9 * 1024 * 1024;
    let body = multi_bytes(TOTAL);
    let src = multi_range_source(TOTAL, RangeMode::Normal, 8).await;
    let tmp = tempfile::tempdir().unwrap();
    let part = tmp.path().join("parallel.part");
    let mut progress = Vec::new();
    let mut percents = Vec::new();
    let n = fetch_to_part(
        &src.url,
        &part,
        0,
        PartOptions {
            expected: Some(TOTAL as u64),
            connections: Some(4),
            storage_kind: Some(StorageKind::Unknown),
            ..Default::default()
        },
        CancellationToken::new(),
        Duration::from_secs(30),
        |p| {
            progress.push(p.downloaded);
            percents.push(p.percent);
        },
    )
    .await
    .unwrap();
    assert_eq!(n, TOTAL as u64);
    assert_eq!(std::fs::read(&part).unwrap(), body);
    assert!(
        progress.windows(2).all(|pair| pair[0] <= pair[1]),
        "aggregate progress must be monotonic: {progress:?}"
    );
    assert_eq!(progress.last().copied(), Some(TOTAL as u64));
    assert_eq!(percents.last().copied(), Some(Some(100)));
    let requests = src.requests();
    assert_eq!(requests.len(), 4, "expected 4 Range GETs: {requests:?}");
    let mut ranges: Vec<(u64, u64)> = requests.iter().filter_map(|r| req_range(r)).collect();
    assert_eq!(ranges.len(), 4);
    ranges.sort();
    let mut cursor = 0u64;
    for (start, end) in ranges {
        assert_eq!(
            start, cursor,
            "segments must be contiguous and non-overlapping"
        );
        assert!(end >= start);
        cursor = end + 1;
    }
    assert_eq!(cursor, TOTAL as u64);
    assert!(
        src.max_active() >= 2,
        "segments did not overlap: max_active={}",
        src.max_active()
    );
    assert!(src.max_active() <= 4);
    assert_eq!(segment_state(&part), SegmentState::Complete);
}

#[tokio::test]
async fn d53_segmented_shared_limiter_caps_aggregate_and_dynamic_raise_applies() {
    const TOTAL: usize = 9 * 1024 * 1024;
    let body = multi_bytes(TOTAL);
    // 1) All segment connections draw from one bucket: 9 MiB at 4 MiB/s with a
    // 4 MiB burst needs ~1.25 s; per-connection limiters would finish instantly.
    let src = multi_range_source(TOTAL, RangeMode::Normal, 0).await;
    let tmp = tempfile::tempdir().unwrap();
    let part = tmp.path().join("limit.part");
    let limiter = Arc::new(RateLimiter::new(Some(4 * 1024 * 1024)));
    let start = std::time::Instant::now();
    let n = fetch_to_part(
        &src.url,
        &part,
        0,
        PartOptions {
            expected: Some(TOTAL as u64),
            connections: Some(4),
            limiter: Some(limiter),
            storage_kind: Some(StorageKind::Unknown),
            ..Default::default()
        },
        CancellationToken::new(),
        Duration::from_secs(30),
        |_| {},
    )
    .await
    .unwrap();
    assert_eq!(n, TOTAL as u64);
    assert_eq!(std::fs::read(&part).unwrap(), body);
    assert!(
        start.elapsed() >= Duration::from_millis(900),
        "shared limiter did not cap the aggregate: {:?}",
        start.elapsed()
    );

    // 2) Raising the limit while segments run applies within the refresh tick.
    let src = multi_range_source(TOTAL, RangeMode::Normal, 0).await;
    let tmp = tempfile::tempdir().unwrap();
    let part = tmp.path().join("raise.part");
    let kbps = Arc::new(AtomicU64::new(256));
    let read = kbps.clone();
    let provider: LimitProvider = Arc::new(move || {
        let value = read.load(Ordering::Relaxed);
        (value > 0).then_some(value * 1024)
    });
    let limiter = Arc::new(RateLimiter::new(None));
    let progress = Arc::new(Mutex::new(0u64));
    let sink = progress.clone();
    let url = src.url.clone();
    let job = tokio::spawn(async move {
        fetch_to_part(
            &url,
            &part,
            0,
            PartOptions {
                expected: Some(TOTAL as u64),
                connections: Some(4),
                limiter: Some(limiter),
                limit_provider: Some(provider),
                storage_kind: Some(StorageKind::Unknown),
                ..Default::default()
            },
            CancellationToken::new(),
            Duration::from_secs(60),
            |p| *sink.lock().unwrap() = p.downloaded,
        )
        .await
        .map(|n| (part, n))
    });
    sleep(Duration::from_millis(400)).await;
    let before = *progress.lock().unwrap();
    assert!(
        before < 2 * 1024 * 1024,
        "old shared limit not applied to segments: {before} bytes"
    );
    kbps.store(16384, Ordering::Relaxed); // 16 MiB/s
    let (part, n) = tokio::time::timeout(Duration::from_secs(3), job)
        .await
        .expect("raised limit did not finish segments promptly")
        .unwrap()
        .unwrap();
    assert_eq!(n, TOTAL as u64);
    assert_eq!(std::fs::read(&part).unwrap(), body);
}

#[tokio::test]
async fn d53_segmented_falls_back_to_single_stream_on_200_or_invalid_206() {
    const TOTAL: usize = 9 * 1024 * 1024;
    let body = multi_bytes(TOTAL);
    // Range ignored (200): every segment is aborted and one clean single GET
    // rewrites the part from zero; no sidecar survives.
    let src = multi_range_source(TOTAL, RangeMode::IgnoreRange, 0).await;
    let tmp = tempfile::tempdir().unwrap();
    let part = tmp.path().join("fallback.part");
    let n = fetch_to_part(
        &src.url,
        &part,
        0,
        PartOptions {
            expected: Some(TOTAL as u64),
            connections: Some(4),
            storage_kind: Some(StorageKind::Unknown),
            ..Default::default()
        },
        CancellationToken::new(),
        Duration::from_secs(30),
        |_| {},
    )
    .await
    .unwrap();
    assert_eq!(n, TOTAL as u64);
    assert_eq!(std::fs::read(&part).unwrap(), body);
    let requests = src.requests();
    let ranged = requests.iter().filter(|r| req_range(r).is_some()).count();
    let plain = requests
        .iter()
        .filter(|r| r.starts_with("get ") && req_range(r).is_none())
        .count();
    assert!(ranged >= 1, "initial Range request expected: {requests:?}");
    assert_eq!(plain, 1, "exactly one fallback GET expected: {requests:?}");
    assert_eq!(
        segment_state(&part),
        SegmentState::Absent,
        "fallback must remove the sidecar"
    );

    // A server that always answers 206 with a wrong Content-Range is rejected
    // as well; no part or metadata is left behind.
    let bad = multi_range_source(TOTAL, RangeMode::BadRange, 0).await;
    let tmp = tempfile::tempdir().unwrap();
    let part = tmp.path().join("bad.part");
    let error = fetch_to_part(
        &bad.url,
        &part,
        0,
        PartOptions {
            expected: Some(TOTAL as u64),
            connections: Some(4),
            storage_kind: Some(StorageKind::Unknown),
            ..Default::default()
        },
        CancellationToken::new(),
        Duration::from_secs(30),
        |_| {},
    )
    .await
    .unwrap_err();
    assert!(
        matches!(
            error,
            DownloadError::Status(206) | DownloadError::Range | DownloadError::Transfer
        ),
        "unexpected error: {error:?}"
    );
    assert!(
        !part.exists(),
        "invalid Content-Range must not leave a part"
    );
    assert!(
        !meta_path(&part).exists(),
        "invalid Content-Range must not leave metadata"
    );
}

#[tokio::test]
async fn d53_interrupted_segments_resume_only_missing_ranges() {
    const TOTAL: usize = 9 * 1024 * 1024;
    const CUT: usize = 512 * 1024;
    let body = multi_bytes(TOTAL);
    let src = multi_range_source(TOTAL, RangeMode::Truncate(CUT), 2).await;
    let tmp = tempfile::tempdir().unwrap();
    let part = tmp.path().join("resume.part");
    let options = || PartOptions {
        expected: Some(TOTAL as u64),
        connections: Some(4),
        storage_kind: Some(StorageKind::Unknown),
        ..Default::default()
    };
    let error = fetch_to_part(
        &src.url,
        &part,
        0,
        options(),
        CancellationToken::new(),
        Duration::from_secs(30),
        |_| {},
    )
    .await
    .unwrap_err();
    assert!(
        matches!(
            error,
            DownloadError::Transfer | DownloadError::Length { .. }
        ),
        "interrupted segments must fail safely: {error:?}"
    );
    let written_before = segment_progress(&part).expect("valid sidecar after interruption");
    assert!(written_before > 0 && written_before < TOTAL as u64);
    assert_eq!(segment_state(&part), SegmentState::Incomplete);
    assert_eq!(
        src.requests()
            .iter()
            .filter(|r| req_range(r).is_some())
            .count(),
        4
    );
    let persisted: Vec<(u64, u64)> = {
        let value: serde_json::Value =
            serde_json::from_slice(&std::fs::read(meta_path(&part)).unwrap()).unwrap();
        value["segments"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| {
                (
                    item["start"].as_u64().unwrap(),
                    item["written"].as_u64().unwrap(),
                )
            })
            .collect()
    };
    src.clear_log();
    src.set_mode(RangeMode::Normal);
    let n = fetch_to_part(
        &src.url,
        &part,
        TOTAL as u64, // transfer_exec passes the preallocated part length
        options(),
        CancellationToken::new(),
        Duration::from_secs(30),
        |_| {},
    )
    .await
    .unwrap();
    assert_eq!(n, TOTAL as u64);
    assert_eq!(std::fs::read(&part).unwrap(), body);
    let mut resumed: Vec<(u64, u64)> = src.requests().iter().filter_map(|r| req_range(r)).collect();
    assert_eq!(resumed.len(), 4, "only missing ranges must be requested");
    resumed.sort();
    for (index, (start, _end)) in resumed.iter().enumerate() {
        let (segment_start, written) = persisted[index];
        assert_eq!(
            *start,
            segment_start + written,
            "segment {index} must resume at its persisted offset"
        );
    }
    let requested: u64 = resumed.iter().map(|(start, end)| end - start + 1).sum();
    assert_eq!(requested, TOTAL as u64 - written_before);
    assert_eq!(segment_state(&part), SegmentState::Complete);
}

#[tokio::test]
async fn d53_corrupt_or_mismatched_segmeta_restarts_without_splicing() {
    const TOTAL: usize = 9 * 1024 * 1024;
    let body = multi_bytes(TOTAL);
    let src = multi_range_source(TOTAL, RangeMode::Truncate(512 * 1024), 2).await;
    let tmp = tempfile::tempdir().unwrap();
    let part = tmp.path().join("corrupt.part");
    let options = || PartOptions {
        expected: Some(TOTAL as u64),
        connections: Some(4),
        storage_kind: Some(StorageKind::Unknown),
        ..Default::default()
    };
    assert!(
        fetch_to_part(
            &src.url,
            &part,
            0,
            options(),
            CancellationToken::new(),
            Duration::from_secs(30),
            |_| {},
        )
        .await
        .is_err()
    );
    assert_eq!(segment_state(&part), SegmentState::Incomplete);
    std::fs::write(meta_path(&part), b"{not json").unwrap();
    assert_eq!(segment_state(&part), SegmentState::Invalid);
    src.clear_log();
    src.set_mode(RangeMode::Normal);
    let n = fetch_to_part(
        &src.url,
        &part,
        TOTAL as u64,
        options(),
        CancellationToken::new(),
        Duration::from_secs(30),
        |_| {},
    )
    .await
    .unwrap();
    assert_eq!(n, TOTAL as u64);
    assert_eq!(std::fs::read(&part).unwrap(), body);
    let mut restarted: Vec<(u64, u64)> =
        src.requests().iter().filter_map(|r| req_range(r)).collect();
    assert_eq!(restarted.len(), 4, "corrupt metadata restarts all segments");
    restarted.sort();
    let plan = plan_segments(TOTAL as u64, 4).unwrap();
    for (index, (start, end)) in restarted.iter().enumerate() {
        assert_eq!(*start, plan[index].start);
        assert_eq!(*end, plan[index].end);
    }
}

#[tokio::test]
async fn d53_small_file_unknown_size_and_single_connection_use_single_stream() {
    const SMALL: usize = 1024 * 1024;
    let small_body = multi_bytes(SMALL);
    // Known small file with connections=4 -> one plain GET, no Range.
    let src = multi_range_source(SMALL, RangeMode::Normal, 0).await;
    let tmp = tempfile::tempdir().unwrap();
    let part = tmp.path().join("small.part");
    let n = fetch_to_part(
        &src.url,
        &part,
        0,
        PartOptions {
            expected: Some(SMALL as u64),
            connections: Some(4),
            storage_kind: Some(StorageKind::Unknown),
            ..Default::default()
        },
        CancellationToken::new(),
        Duration::from_secs(30),
        |_| {},
    )
    .await
    .unwrap();
    assert_eq!(n, SMALL as u64);
    assert_eq!(std::fs::read(&part).unwrap(), small_body);
    let requests = src.requests();
    assert_eq!(requests.len(), 1, "{requests:?}");
    assert!(requests[0].starts_with("get ") && req_range(&requests[0]).is_none());
    assert_eq!(segment_state(&part), SegmentState::Absent);

    // Unknown size with connections=4 -> one plain GET.
    let src = multi_range_source(SMALL, RangeMode::Normal, 0).await;
    let tmp = tempfile::tempdir().unwrap();
    let part = tmp.path().join("unknown.part");
    let n = fetch_to_part(
        &src.url,
        &part,
        0,
        PartOptions {
            expected: None,
            connections: Some(4),
            storage_kind: Some(StorageKind::Unknown),
            ..Default::default()
        },
        CancellationToken::new(),
        Duration::from_secs(30),
        |_| {},
    )
    .await
    .unwrap();
    assert_eq!(n, SMALL as u64);
    assert_eq!(std::fs::read(&part).unwrap(), small_body);
    let requests = src.requests();
    assert_eq!(requests.len(), 1, "{requests:?}");
    assert!(requests[0].starts_with("get ") && req_range(&requests[0]).is_none());

    // connections=1 on a large file stays single-stream (no Range).
    const TOTAL: usize = 9 * 1024 * 1024;
    let body = multi_bytes(TOTAL);
    let src = multi_range_source(TOTAL, RangeMode::Normal, 0).await;
    let tmp = tempfile::tempdir().unwrap();
    let part = tmp.path().join("single.part");
    let n = fetch_to_part(
        &src.url,
        &part,
        0,
        PartOptions {
            expected: Some(TOTAL as u64),
            connections: Some(1),
            storage_kind: Some(StorageKind::Unknown),
            ..Default::default()
        },
        CancellationToken::new(),
        Duration::from_secs(30),
        |_| {},
    )
    .await
    .unwrap();
    assert_eq!(n, TOTAL as u64);
    assert_eq!(std::fs::read(&part).unwrap(), body);
    let requests = src.requests();
    assert_eq!(requests.len(), 1, "{requests:?}");
    assert!(requests[0].starts_with("get ") && req_range(&requests[0]).is_none());
    assert_eq!(segment_state(&part), SegmentState::Absent);
}

#[tokio::test]
async fn d53_segmented_cancel_is_prompt() {
    const TOTAL: usize = 9 * 1024 * 1024;
    let src = multi_range_source(TOTAL, RangeMode::Normal, 40).await;
    let tmp = tempfile::tempdir().unwrap();
    let part = tmp.path().join("cancel.part");
    let token = CancellationToken::new();
    let child = token.clone();
    let url = src.url.clone();
    let job = tokio::spawn(async move {
        fetch_to_part(
            &url,
            &part,
            0,
            PartOptions {
                expected: Some(TOTAL as u64),
                connections: Some(4),
                storage_kind: Some(StorageKind::Unknown),
                ..Default::default()
            },
            child,
            Duration::from_secs(60),
            |_| {},
        )
        .await
    });
    sleep(Duration::from_millis(250)).await;
    let cancelled_at = std::time::Instant::now();
    token.cancel();
    let result = tokio::time::timeout(Duration::from_secs(1), job)
        .await
        .expect("multi-connection cancel stuck")
        .unwrap();
    assert!(matches!(result, Err(DownloadError::Cancelled)));
    assert!(
        cancelled_at.elapsed() < Duration::from_millis(500),
        "segmented cancel was not prompt: {:?}",
        cancelled_at.elapsed()
    );
}
