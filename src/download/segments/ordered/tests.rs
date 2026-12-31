use super::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[tokio::test]
async fn read_ahead_calendar_is_shared_cancellable_and_never_spends_write_credit() {
    let limiter = Arc::new(RateLimiter::new(Some(1 << 20)));
    let opts = PartOptions {
        limiter: Some(limiter.clone()),
        ..options()
    };
    assert!(reserve(&opts).is_none());
    let gate = limiter.read_ahead();
    assert!(std::ptr::eq(
        gate,
        opts.limiter.as_ref().unwrap().read_ahead()
    ));
    gate.acquire(256 << 10).await;
    assert!(
        tokio::time::timeout(Duration::from_millis(20), gate.acquire(1 << 20))
            .await
            .is_err()
    );
    tokio::time::timeout(Duration::from_millis(100), limiter.acquire(256 << 10))
        .await
        .unwrap();
    limiter.set_limit(None);
    assert_eq!(limiter.read_ahead().limit(), None);
    limiter.set_limit(Some(8 << 20));
    assert_eq!(gate as *const _, limiter.read_ahead() as *const _);
    assert_eq!(gate.limit(), Some(8 << 20));
}

#[test]
fn holes_never_overlap_or_cross_a_durable_prefix() {
    let mut map = dispatch::layout(AUTO_DISPATCH_MIN + 13, 0).unwrap();
    map[0].written = 123;
    map[1].written = map[1].length();
    map[2].written = map[2].length() - 9;
    let mut next: Vec<_> = map.iter().map(|s| s.start + s.written).collect();
    let mut prior = 0;
    for b in blocks(&map) {
        assert!(b.start >= prior && b.end <= map[b.index].end && b.end - b.start < BLOCK);
        assert_eq!(b.start, next[b.index]);
        next[b.index] = b.end + 1;
        prior = b.end + 1;
    }
    for (end, s) in next.into_iter().zip(map) {
        assert_eq!(end, s.end + 1);
    }
}

const TOTAL: u64 = AUTO_DISPATCH_MIN + 13;
#[derive(Clone, Copy)]
enum Fault {
    Short,
    Busy(u16),
    Normal,
    Stall,
}
struct Origin {
    url: String,
    requests: Arc<Mutex<Vec<(u64, u64)>>>,
    server: tokio::task::JoinHandle<()>,
}
impl Drop for Origin {
    fn drop(&mut self) {
        self.server.abort();
    }
}

// Every 64 KiB region has distinct deterministic content. Later requests
// can finish first, but they must never authorize a hole in the file.
async fn origin(fault: Fault, first: u64) -> Origin {
    let tcp = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/data", tcp.local_addr().unwrap());
    let requests = Arc::new(Mutex::new(Vec::new()));
    let record = requests.clone();
    let server = tokio::spawn(async move {
        let mut handlers = JoinSet::new();
        loop {
            let (mut socket, _) = tcp.accept().await.unwrap();
            let record = record.clone();
            handlers.spawn(async move {
                let mut input = vec![];
                while !input.ends_with(b"\r\n\r\n") {
                    let mut buf = [0;1024];
                    let Ok(n) = socket.read(&mut buf).await else { return };
                    if n == 0 { return; }
                    input.extend_from_slice(&buf[..n]);
                }
                let text = String::from_utf8_lossy(&input).to_ascii_lowercase();
                let Some((a,b)) = text.lines().find_map(|l| l.strip_prefix("range: bytes=")?.split_once('-')) else { return };
                let (start,end) = (a.parse::<u64>().unwrap(),b.parse::<u64>().unwrap());
                record.lock().unwrap().push((start,end));
                if let Fault::Busy(code) = fault && start == first + READERS as u64 * BLOCK {
                    let reply = format!("HTTP/1.1 {code} busy\r\nRetry-After: 90\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                    let _ = socket.write_all(reply.as_bytes()).await;
                    return;
                }
                let len = end-start+1;
                let header = format!("HTTP/1.1 206 Partial Content\r\nETag: \"test\"\r\nContent-Range: bytes {start}-{end}/{TOTAL}\r\nContent-Length: {len}\r\nConnection: close\r\n\r\n");
                if socket.write_all(header.as_bytes()).await.is_err() { return; }
                if start == first {
                    if matches!(fault,Fault::Stall) { std::future::pending::<()>().await; }
                    tokio::time::sleep(Duration::from_millis(30)).await;
                }
                let mut at = start;
                let mut bytes = vec![0;65536];
                while at <= end {
                    bytes.fill(((at>>16)%251) as u8);
                    let n = (65536-at%65536).min(end-at+1) as usize;
                    if socket.write_all(&bytes[..n]).await.is_err() { return; }
                    if matches!(fault,Fault::Short) && start == first + BLOCK { return; }
                    at += n as u64;
                }
            });
        }
    });
    Origin {
        url,
        requests,
        server,
    }
}
fn options() -> PartOptions {
    PartOptions {
        ordered_reads: true,
        storage_kind: Some(StorageKind::Rotational),
        expected: Some(TOTAL),
        ..Default::default()
    }
}

#[tokio::test]
async fn stalled_head_bounds_reads_cancel_is_prompt_and_no_late_write() {
    let src = origin(Fault::Stall, 0).await;
    let dir = tempfile::tempdir().unwrap();
    let part = dir.path().join("stall.part");
    let stop = CancellationToken::new();
    let read = fetch_to_part(
        &src.url,
        &part,
        0,
        options(),
        stop.clone(),
        Duration::from_secs(15),
        |_| {},
    );
    let cancel = async {
        while src.requests.lock().unwrap().len() < READERS {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        tokio::time::sleep(Duration::from_millis(80)).await;
        assert_eq!(src.requests.lock().unwrap().len(), READERS);
        stop.cancel();
    };
    let (result, ()) =
        tokio::time::timeout(Duration::from_secs(5), async { tokio::join!(read, cancel) })
            .await
            .unwrap();
    assert!(matches!(result, Err(DownloadError::Cancelled)));
    assert_eq!(segment_progress(&part), Some(0));
    remove_segment_metadata(&part);
    std::fs::remove_file(&part).unwrap();
    tokio::task::yield_now().await;
    assert!(!part.exists() && !meta_path(&part).exists());

    let src = origin(Fault::Normal, 0).await;
    let short = dir.path().join("ordered-short-write.part");
    let result = fetch_to_part(
        &src.url,
        &short,
        0,
        options(),
        CancellationToken::new(),
        Duration::from_secs(10),
        |_| {},
    )
    .await;
    assert!(matches!(result, Err(DownloadError::Io(_))));
    assert_eq!(segment_progress(&short), Some(0));
    assert!(!meta_path(&short).with_extension("segmeta.tmp").exists());
}

#[tokio::test]
async fn only_ordered_prefix_survives_short_body_busy_cancel_and_restart() {
    let dir = tempfile::tempdir().unwrap();
    let part = dir.path().join("ordered.part");
    let mut covered = 0;
    let observer = SegmentObserver::default();
    for fault in [
        Fault::Short,
        Fault::Busy(429),
        Fault::Busy(503),
        Fault::Normal,
        Fault::Normal,
    ] {
        let src = origin(fault, covered).await;
        let stop = CancellationToken::new();
        let pause = matches!(fault, Fault::Normal) && covered == 9 * BLOCK;
        let result = fetch_to_part(
            &src.url,
            &part,
            0,
            PartOptions {
                segment_observer: Some(observer.clone()),
                ..options()
            },
            stop.clone(),
            Duration::from_secs(30),
            |p| {
                if pause && p.downloaded > covered {
                    stop.cancel();
                }
            },
        )
        .await;
        let progress = segment_progress(&part).unwrap();
        let mut requests = src.requests.lock().unwrap().clone();
        requests.sort_unstable();
        assert_eq!(requests[0].0, covered);
        assert!(requests.windows(2).all(|pair| pair[0].1 < pair[1].0));
        match fault {
            Fault::Short => {
                assert!(result.is_err());
                assert_eq!(progress, BLOCK);
            }
            Fault::Busy(code) => {
                assert!(matches!(result,Err(DownloadError::Status(s)) if s==code));
                assert_eq!(progress, covered + READERS as u64 * BLOCK);
            }
            Fault::Normal if pause => {
                assert!(matches!(result, Err(DownloadError::Cancelled)));
                assert!(progress > covered && progress < TOTAL);
            }
            Fault::Normal => assert_eq!(result.unwrap(), TOTAL),
            Fault::Stall => unreachable!(),
        }
        covered = progress;
    }
    assert_eq!(covered, TOTAL);
    assert!((2..=READERS).contains(&observer.ordered_peak()));
    let mut file = std::fs::File::open(&part).unwrap();
    let mut buf = vec![0; 65536];
    for (i, offset) in (0..TOTAL).step_by(65536).enumerate() {
        let n = (TOTAL - offset).min(65536) as usize;
        std::io::Read::read_exact(&mut file, &mut buf[..n]).unwrap();
        assert!(buf[..n].iter().all(|b| *b == (i % 251) as u8));
    }
}
