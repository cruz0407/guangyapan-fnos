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
