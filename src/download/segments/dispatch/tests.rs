use super::*;

#[test]
fn automatic_layout_is_balanced_aligned_compatible_and_manual_plans_are_unchanged() {
    for size in [
        MIN_TOTAL - 1,
        MIN_TOTAL,
        MIN_TOTAL + 13,
        (271 << 20) + 3,
        u64::MAX,
    ] {
        for n in 1..=16 {
            assert_eq!(layout(size, n), plan_segments(size, n));
        }
        let map = layout(size, 0).unwrap();
        assert_eq!(map.len(), if size < MIN_TOTAL { 4 } else { 16 });
        assert_eq!(map[0].start, 0);
        assert_eq!(map.last().unwrap().end, size - 1);
        for pair in map.windows(2) {
            assert_eq!(pair[0].end + 1, pair[1].start);
            assert!(pair[0].length().abs_diff(pair[1].length()) <= 1 << 20);
            if size >= MIN_TOTAL {
                assert_eq!(pair[1].start % (1 << 20), 0);
            }
        }
    }
}

#[tokio::test]
async fn grouped_truncation_preserves_individual_prefixes_then_resumes_byte_exactly() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let total = (16u64 << 20) + 13;
    let map = plan_segments(total, 16).unwrap();
    let first_end = map[0].end;
    let grouped_end = map[2].end;
    let dir = tempfile::tempdir().unwrap();
    let part = dir.path().join("group.part");
    let file = std::fs::File::create_new(&part).unwrap();
    file.set_len(total).unwrap();
    let meta = SegmentMeta {
        total,
        part: part_identity(&part).unwrap(),
        segments: map.clone(),
        legacy: false,
    };
    let shared = Arc::new(Shared::new(part.clone(), file, &meta, false));
    shared.persist(Commit::Periodic).await.unwrap();
    let queue = Dispatch::new(&map, None, false, None);
    queue.update(|s| {
        s.policy.ready(Instant::now());
        s.group = true;
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/large", listener.local_addr().unwrap());
    let serve = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut head = vec![];
        while !head.ends_with(b"\r\n\r\n") {
            head.push(socket.read_u8().await.unwrap());
        }
        assert!(
            String::from_utf8(head)
                .unwrap()
                .to_lowercase()
                .contains(&format!("range: bytes=0-{grouped_end}\r\n"))
        );
        socket.write_all(format!("HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-{grouped_end}/{total}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",grouped_end+1).as_bytes()).await.unwrap();
        socket
            .write_all(&vec![7; first_end as usize + 1 + 65536])
            .await
            .unwrap();
    });
    let (tx, _rx) = tokio::sync::watch::channel((0, Some(total)));
    let result = run_segment(SegmentJob {
        representation: Default::default(),
        automatic: true,
        dispatch: Some(queue),
        url,
        total,
        index: 0,
        start: 0,
        end: first_end,
        written: 0,
        connections: 4,
        opt: Default::default(),
        limiter: Arc::new(RateLimiter::new(None)),
        client: reqwest::Client::new(),
        shared: shared.clone(),
        semaphore: Arc::new(tokio::sync::Semaphore::new(1)),
        token: CancellationToken::new(),
        tx,
    })
    .await;
    serve.await.unwrap();
    assert!(matches!(
        result,
        Err(WorkerFailure::Error(DownloadError::Transfer))
    ));
    shared.persist(Commit::Finish).await.unwrap();
    drop(shared);
    let MetaLoad::Valid(saved) = load_meta(&part) else {
        panic!("checkpoint missing")
    };
    assert_eq!(saved.segments[0].written, first_end + 1);
    assert_eq!(saved.segments[1].written, 65536);
    assert!(saved.segments[2..].iter().all(|s| s.written == 0));
    let src = super::super::super::d76_tests::fast_source(total).await;
    let n = fetch_to_part(
        &src.url,
        &part,
        0,
        PartOptions {
            expected: Some(total),
            connections: Some(2),
            ..Default::default()
        },
        CancellationToken::new(),
        Duration::from_secs(30),
        |_| {},
    )
    .await
    .unwrap();
    assert_eq!(n, total);
    assert!(std::fs::read(&part).unwrap().iter().all(|b| *b == 7));
}

#[test]
fn only_fresh_fast_payloads_can_overlap_expensive_setup() {
    let map = layout(MIN_TOTAL, 0).unwrap();
    let d = Dispatch::new(&map, None, false, None);
    d.update(|s| {
        let mut pieces = vec![];
        for _ in 0..BASE {
            let (i, _, more) = s.take().unwrap();
            pieces.push((i, more.len() + 1));
        }
        assert_eq!(pieces, [(0, 1), (1, 3), (4, 3), (7, 3)]);
        assert!(s.take().is_none());
        s.ready = BASE;
        s.slow_headers = BASE;
        assert_eq!(s.policy.target, BASE);
        for (expected, start) in [(5, 10), (6, 12)] {
            s.observe_body(true);
            s.observe_body(true);
            assert_eq!(s.policy.target, expected);
            let (i, _, more) = s.take().unwrap();
            assert_eq!((i, more.len()), (start, 1));
        }
        s.assigned -= 1;
        let (i, _, more) = s.take().unwrap();
        assert_eq!((i, more.len()), (14, 1));
        assert!(s.pending.is_empty());
    });
    for (limit, slow) in [(Some(45 << 20), false), (None, true)] {
        let d = Dispatch::new(&map, limit, slow, None);
        d.update(|s| assert!(!s.stagger));
    }
    for headers in [BASE - 1, BASE] {
        Dispatch::new(&map, None, false, None).update(|s| {
            s.ready = BASE;
            s.slow_headers = headers;
            for _ in 0..BASE {
                s.observe_body(headers < BASE);
            }
            assert_eq!(s.policy.target, BASE);
            assert_eq!(s.policy.probes, 0);
        });
    }
    let mut resumed = map;
    resumed[1].written = 1;
    Dispatch::new(&resumed, None, false, None).update(|s| assert!(!s.stagger));
}

#[test]
fn gain_confirmation_plateau_limiter_and_disk_hysteresis() {
    let mut t = Instant::now();
    let mut p = Policy::new(t, None, false);
    assert_eq!(p.target, BASE);
    t += Duration::from_secs(3);
    p.ready(t);
    assert_eq!(p.last, t);
    assert_eq!(p.target, 4);
    let mut window = |p: &mut Policy, mb: u64, busy: u64, limit: Option<u64>| {
        t += SAMPLE;
        p.record(t, mb << 20, Duration::from_millis(busy), limit, p.target);
    };
    for _ in 0..2 {
        window(&mut p, 10, 2, None);
    }
    assert_eq!(p.target, 5);
    for _ in 0..2 {
        window(&mut p, 12, 2, None);
    }
    assert_eq!(p.target, 6);
    for _ in 0..2 {
        window(&mut p, 12, 2, None);
    }
    assert_eq!(p.target, 5);
    window(&mut p, 4, 1, Some(2 << 20));
    assert_eq!(p.target, 2);
    window(&mut p, 1, 1, Some(256 << 10));
    assert_eq!(p.target, 1);
    for _ in 0..18 {
        window(&mut p, 1, 1, Some(256 << 10));
    }
    window(&mut p, 20, 1, Some(45 << 20));
    assert_eq!(p.target, 4);
    window(&mut p, 20, 440, Some(45 << 20));
    assert_eq!(p.target, 2);
    for _ in 0..6 {
        window(&mut p, 1, 1, None);
        assert_eq!(p.target, 2);
    }
    for _ in 0..4 {
        window(&mut p, 1, 1, None);
    }
    assert!(p.target > 2);
}

#[test]
fn slow_origin_starts_narrow_and_only_measures_validated_width() {
    let mut now = Instant::now();
    let mut p = Policy::new(now, None, true);
    p.ready(now);
    assert_eq!(p.target, 2);
    for _ in 0..2 {
        now += SAMPLE;
        p.record(now, 1 << 20, Duration::ZERO, None, 1);
    }
    assert_eq!(p.target, 2);
    for _ in 0..2 {
        now += SAMPLE;
        p.record(now, 1 << 20, Duration::ZERO, None, 2);
    }
    assert_eq!(p.target, 3);
    for _ in 0..2 {
        now += SAMPLE;
        p.record(now, 1 << 16, Duration::ZERO, None, 3);
    }
    assert_eq!(p.target, 2);
}

#[tokio::test]
async fn work_is_claimed_once_and_cancellation_never_assigns_a_waiting_piece() {
    let mut map = layout(MIN_TOTAL, 0).unwrap();
    map[0].written = 1;
    map[1].written = map[1].length();
    let observer = SegmentObserver::default();
    let d = Dispatch::new(&map, None, false, Some(observer.clone()));
    let stop = CancellationToken::new();
    let mut a = d.claim(&stop).await.unwrap().unwrap();
    let mut b = d.claim(&stop).await.unwrap().unwrap();
    assert_eq!((a.index, b.index), (2, 3));
    // No response headers yet: four independent GETs, but not a fifth.
    assert_eq!(observer.dispatch_stats().unwrap().target, 4);
    let c = d.claim(&stop).await.unwrap().unwrap();
    let e = d.claim(&stop).await.unwrap().unwrap();
    assert_eq!((c.index, e.index), (4, 5));
    assert!(d.update(|s| s.take().is_none()));
    a.ready(Duration::ZERO);
    b.ready(Duration::ZERO);
    assert_eq!(observer.dispatch_stats().unwrap().target, 4);
    d.refused();
    assert_eq!(observer.dispatch_stats().unwrap().target, 1);
    let cancelled = stop.child_token();
    cancelled.cancel();
    assert!(matches!(
        d.claim(&cancelled).await,
        Err(DownloadError::Cancelled)
    ));
    drop((a, b, c, e));
    let mut ids = vec![];
    for _ in 0..11 {
        ids.push(d.claim(&stop).await.unwrap().unwrap().index);
    }
    assert_eq!(ids, vec![6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 0]);
    assert_eq!(observer.dispatch_stats().unwrap().pending, 0);
}
