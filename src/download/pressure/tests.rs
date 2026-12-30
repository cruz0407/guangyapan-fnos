use super::*;
use crate::download::StorageKind;
use crate::download::{PartOptions, fetch_to_part};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    sync::mpsc,
    time::timeout,
};

type Events = mpsc::UnboundedReceiver<(Instant, String)>;

async fn source(script: &'static [(u16, &str)]) -> (String, Events) {
    let socket = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/file", socket.local_addr().unwrap());
    let (tx, rx) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        for (status, hint) in script {
            let (mut stream, _) = socket.accept().await.unwrap();
            let mut request = vec![];
            while !request.ends_with(b"\r\n\r\n") {
                request.push(stream.read_u8().await.unwrap());
            }
            tx.send((
                Instant::now(),
                String::from_utf8(request).unwrap().to_lowercase(),
            ))
            .unwrap();
            let response = format!(
                "HTTP/1.1 {status} Test\r\nConnection: close\r\nRetry-After: {hint}\r\nContent-Length: 4\r\nContent-Range: bytes 4-7/8\r\n\r\nnext"
            );
            let _ = stream.write_all(response.as_bytes()).await;
        }
    });
    (url, rx)
}

#[test]
fn retry_after_delta_date_invalid_and_pressure_expiry() {
    let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let date = httpdate::fmt_http_date(now + Duration::from_secs(17));
    assert_eq!(retry_after(&date, now), Some(Duration::from_secs(17)));
    assert_eq!(retry_after(" 17 ", now), Some(Duration::from_secs(17)));
    assert_eq!(retry_after("-2", now), None);
    assert_eq!(
        retry_after("99999999999999999999999", now),
        Some(Duration::from_secs(u64::MAX))
    );
    let now = Instant::now();
    let state = State {
        active: 1,
        pressure: Some((now, 503)),
    };
    assert_eq!(Origin::wait_for(&state, now).unwrap(), Some(RECOVERY));
    assert_eq!(Origin::wait_for(&state, now + RECOVERY).unwrap(), None);
    assert!(!transient(403) && !transient(416) && !transient(500));
}

#[tokio::test]
async fn pressure_retries_exact_get_and_preserves_verified_prefix() {
    let (url, mut rx) = source(&[(503, "1"), (206, "0")]).await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("file.part");
    std::fs::write(&path, b"good").unwrap();
    let mut observed = Vec::new();
    let result = fetch_to_part(
        &url,
        &path,
        4,
        PartOptions {
            expected: Some(8),
            storage_kind: Some(StorageKind::Unknown),
            ..Default::default()
        },
        CancellationToken::new(),
        Duration::from_secs(8),
        |p| observed.push(p.downloaded),
    )
    .await;
    assert_eq!(result.unwrap(), 8);
    let (t1, a) = rx.recv().await.unwrap();
    let (t2, b) = rx.recv().await.unwrap();
    assert!(t2.duration_since(t1) >= Duration::from_secs(1));
    assert_eq!(a, b);
    assert!(a.contains("range: bytes=4-"));
    assert_eq!(std::fs::read(path).unwrap(), b"goodnext");
    assert_eq!(observed.last(), Some(&8));
}

#[tokio::test]
async fn pressure_backoff_releases_capacity_is_cancellable_and_isolates_origins() {
    static ONE: Semaphore = Semaphore::const_new(1);
    let (url, mut rx) = source(&[(429, "25")]).await;
    let token = CancellationToken::new();
    let client = reqwest::Client::new();
    let stop = token.clone();
    let get = client.get(&url);
    let first = url.clone();
    let task = tokio::spawn(async move { send(&first, get, &ONE, &stop).await });
    rx.recv().await.unwrap();
    let origin = Origin::lookup(&url).unwrap();
    timeout(Duration::from_secs(2), async {
        while origin.state.lock().unwrap().pressure.is_none() || ONE.available_permits() != 1 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(Arc::ptr_eq(
        &origin,
        &Origin::lookup(&format!("{url}/other?key=dummy")).unwrap()
    ));
    let (other, _events) = source(&[(403, "0")]).await;
    let (response, lease) = timeout(
        Duration::from_secs(2),
        send(&other, client.get(&other), &ONE, &token),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(response.status(), 403);
    drop((response, lease));
    token.cancel();
    assert!(matches!(
        timeout(Duration::from_secs(2), task)
            .await
            .unwrap()
            .unwrap(),
        Err(DownloadError::Cancelled)
    ));
    assert_eq!(ONE.available_permits(), 1);
}

#[tokio::test]
async fn pressure_reserved_single_pool_bypasses_saturated_range_pool() {
    static RANGE: Semaphore = Semaphore::const_new(0);
    static SINGLE: Semaphore = Semaphore::const_new(1);
    let origin = Arc::new(Origin::default());
    let token = CancellationToken::new();
    let waiter = origin.admit(&RANGE, &token);
    tokio::pin!(waiter);
    assert!(
        timeout(Duration::from_millis(25), &mut waiter)
            .await
            .is_err()
    );
    let lease = timeout(Duration::from_secs(2), origin.admit(&SINGLE, &token))
        .await
        .unwrap()
        .unwrap();
    origin.reject(429, Duration::from_secs(180));
    RANGE.add_permits(1);
    assert!(matches!(waiter.await, Err(DownloadError::Status(429))));
    assert_eq!(RANGE.available_permits(), 1);
    drop(lease);
    assert_eq!(SINGLE.available_permits(), 1);
}

#[tokio::test]
async fn pressure_drains_existing_bodies_then_serializes_probes() {
    static POOL: Semaphore = Semaphore::const_new(4);
    let origin = Arc::new(Origin::default());
    let token = CancellationToken::new();
    let a = origin.admit(&POOL, &token).await.unwrap();
    let b = origin.admit(&POOL, &token).await.unwrap();
    origin.reject(429, Duration::ZERO);
    let probe = origin.admit(&POOL, &token);
    tokio::pin!(probe);
    drop(a);
    assert!(
        timeout(Duration::from_millis(25), &mut probe)
            .await
            .is_err()
    );
    assert_eq!(POOL.available_permits(), 3);
    drop(b);
    let c = timeout(Duration::from_secs(2), probe)
        .await
        .unwrap()
        .unwrap();
    assert!(
        timeout(Duration::from_millis(25), origin.admit(&POOL, &token))
            .await
            .is_err()
    );
    drop(c);
    assert_eq!(POOL.available_permits(), 4);
}

#[tokio::test]
async fn automatic_origin_capacity_is_fifo_cancellable_and_not_global() {
    static POOL: Semaphore = Semaphore::const_new(1);
    let (url, mut rx) = source(&[(206, "0")]).await;
    let origin = Origin::lookup(&url).unwrap();
    let hold = origin
        .automatic
        .acquire_many(AUTO_PER_ORIGIN as u32)
        .await
        .unwrap();
    let stop = CancellationToken::new();
    let client = reqwest::Client::new();
    let blocked = send_controlled(&url, client.get(&url), &POOL, &stop, Some(&|| {}));
    tokio::pin!(blocked);
    assert!(
        timeout(Duration::from_millis(30), &mut blocked)
            .await
            .is_err()
    );
    assert_eq!(POOL.available_permits(), 1);
    assert!(rx.try_recv().is_err());
    stop.cancel();
    assert!(matches!(blocked.await, Err(DownloadError::Cancelled)));
    // Explicit manual transfers aren't subject to the automatic-only cap.
    let (_response, lease) = send(&url, client.get(&url), &POOL, &CancellationToken::new())
        .await
        .unwrap();
    drop((lease, hold));
    assert_eq!(origin.automatic.available_permits(), AUTO_PER_ORIGIN);
}

#[tokio::test]
async fn gateway_retry_does_not_poison_capacity_or_change_the_request() {
    static POOL: Semaphore = Semaphore::const_new(1);
    let (url, mut rx) = source(&[(502, "0"), (504, "0"), (206, "0")]).await;
    let (response, lease) = send_controlled(
        &url,
        reqwest::Client::new()
            .get(&url)
            .header("Range", "bytes=4-7"),
        &POOL,
        &CancellationToken::new(),
        Some(&|| panic!("not a lane refusal")),
    )
    .await
    .unwrap();
    assert_eq!(response.status(), 206);
    let request = rx.recv().await.unwrap().1;
    for _ in 0..2 {
        assert_eq!(rx.recv().await.unwrap().1, request);
    }
    drop((response, lease));
    assert_eq!(POOL.available_permits(), 1);
}

#[tokio::test]
async fn pressure_exhaustion_keeps_status_and_never_accepts_error_body() {
    static POOL: Semaphore = Semaphore::const_new(1);
    let (url, mut rx) = source(&[(408, "0"), (408, "bogus"), (408, "0")]).await;
    let result = send(
        &url,
        reqwest::Client::new().get(&url),
        &POOL,
        &CancellationToken::new(),
    )
    .await;
    assert!(matches!(result, Err(DownloadError::Status(408))));
    let a = rx.recv().await.unwrap();
    let b = rx.recv().await.unwrap();
    let c = rx.recv().await.unwrap();
    assert!(b.0.duration_since(a.0) >= Duration::from_millis(500));
    assert!(c.0.duration_since(b.0) >= Duration::from_secs(1));
    assert_eq!(POOL.available_permits(), 1);
}
