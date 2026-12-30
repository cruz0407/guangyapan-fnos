use super::*;
use std::sync::atomic::Ordering;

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
    let queue = Dispatch::new(&map, None, false, false, None);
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
            storage_kind: Some(crate::download::StorageKind::Unknown),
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
    let d = Dispatch::new(&map, None, false, false, None);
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
        let d = Dispatch::new(&map, limit, slow, false, None);
        d.update(|s| assert!(!s.stagger));
    }
    for headers in [BASE - 1, BASE] {
        Dispatch::new(&map, None, false, false, None).update(|s| {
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
    Dispatch::new(&resumed, None, false, false, None).update(|s| assert!(!s.stagger));
}

#[test]
fn gain_confirmation_plateau_limiter_and_disk_hysteresis() {
    let mut t = Instant::now();
    let mut p = Policy::new(t, None, false, false);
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
    let mut p = Policy::new(now, None, true, false);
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
    let d = Dispatch::new(&map, None, false, false, Some(observer.clone()));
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

#[test]
fn sequential_policy_stays_one_lane_without_probing_or_backoff() {
    let mut now = Instant::now();
    let mut p = Policy::new(now, Some(45 << 20), false, true);
    assert_eq!(p.target, 1);
    p.ready(now);
    for _ in 0..40 {
        now += SAMPLE;
        // Neither a healthy sub-limit rate nor a saturated writer may widen
        // or halve a sequential HDD plan.
        p.record(now, 1 << 20, Duration::from_millis(400), Some(45 << 20), 1);
        assert_eq!(p.target, 1);
        assert_eq!((p.probes, p.reductions), (0, 0));
    }
    p.record(now, 1 << 20, Duration::ZERO, None, 1);
    assert_eq!(p.target, 1);
    p.back_off(now, 4, Duration::from_secs(4));
    assert_eq!(p.target, 1);
    assert_eq!(Policy::new(now, None, false, true).target, 1);
    assert_eq!(Policy::new(now, None, true, true).target, 1);
}

#[tokio::test]
async fn sequential_dispatch_runs_one_lane_and_never_emits_tail_batches() {
    let map = layout(MIN_TOTAL, 0).unwrap();
    let observer = super::super::SegmentObserver::default();
    let d = Dispatch::new(&map, Some(45 << 20), false, true, Some(observer.clone()));
    assert_eq!(d.lane_width(), 1);
    let stop = CancellationToken::new();
    let mut first = d.claim(&stop).await.unwrap().unwrap();
    assert_eq!(first.index, 0);
    // The single lane holds the only claim: an observer / second worker sees
    // target 1 and cannot start another range.
    assert_eq!(observer.dispatch_stats().unwrap().target, 1);
    first.ready(Duration::ZERO);
    assert_eq!(observer.dispatch_stats().unwrap().peak, 1);
    assert_eq!(first.record(256 << 10, Duration::ZERO, Some(45 << 20)), 1);
    let blocked = tokio::time::timeout(Duration::from_millis(50), d.claim(&stop)).await;
    assert!(
        blocked.is_err(),
        "a sequential plan must not start a second lane"
    );
    drop(first);
    let mut next = d.claim(&stop).await.unwrap().unwrap();
    assert_eq!(
        next.index, 1,
        "the next range starts only after the first ends"
    );
    next.ready(Duration::ZERO);
    let stats = observer.dispatch_stats().unwrap();
    assert_eq!(
        (stats.target, stats.peak, stats.probes, stats.reductions),
        (1, 1, 0, 0)
    );
    drop(next);
}

#[tokio::test]
async fn rotational_auto_fresh_plan_uses_single_stream_while_ssd_and_unknown_keep_ranges() {
    use crate::download::{PartOptions, StorageKind, fetch_to_part};
    let total = (16u64 << 20) + 13;
    for (storage, expected_segments) in [
        (StorageKind::Rotational, 0usize),
        (StorageKind::NonRotational, 4),
        (StorageKind::Unknown, 4),
    ] {
        let source = super::super::super::d76_tests::fast_source(total).await;
        let dir = tempfile::tempdir().unwrap();
        let part = dir.path().join("storage-route.part");
        let observer = super::super::SegmentObserver::default();
        let n = fetch_to_part(
            &source.url,
            &part,
            0,
            PartOptions {
                expected: Some(total),
                connections: Some(0),
                storage_kind: Some(storage),
                segment_observer: Some(observer.clone()),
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
        match (expected_segments, load_meta(&part)) {
            (0, MetaLoad::Absent) => {
                assert_eq!(source.peak.load(Ordering::Relaxed), 1, "single stream only");
                assert!(observer.snapshot().is_empty());
                assert!(observer.dispatch_stats().is_none());
            }
            (count, MetaLoad::Valid(meta)) => {
                assert_eq!(meta.segments.len(), count);
                assert!(meta.is_complete());
            }
            (_, other) => panic!("unexpected sidecar state for {storage:?}: {other:?}"),
        }
    }
}

#[tokio::test]
async fn rotational_auto_keeps_only_the_slow_origin_cautious_range_plan() {
    use crate::download::{PartOptions, StorageKind, fetch_to_part};
    let total = (16u64 << 20) + 13;
    for (hint, expected_segments) in [(Some(2), 2usize), (Some(4), 0), (None, 0)] {
        let source = super::super::super::d76_tests::fast_source(total).await;
        let dir = tempfile::tempdir().unwrap();
        let part = dir.path().join("hint-route.part");
        let n = fetch_to_part(
            &source.url,
            &part,
            0,
            PartOptions {
                expected: Some(total),
                connections: Some(0),
                auto_hint: hint,
                storage_kind: Some(StorageKind::Rotational),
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
        match (expected_segments, load_meta(&part)) {
            (0, MetaLoad::Absent) => assert_eq!(source.peak.load(Ordering::Relaxed), 1),
            (count, MetaLoad::Valid(meta)) => assert_eq!(meta.segments.len(), count),
            (_, other) => panic!("unexpected sidecar state for hint {hint:?}: {other:?}"),
        }
    }
}

#[tokio::test]
async fn resumed_auto_plan_on_rotational_disk_runs_one_sequential_lane() {
    use crate::download::{PartOptions, StorageKind, fetch_to_part};
    let total = MIN_TOTAL;
    let mut segments = layout(total, 0).unwrap();
    assert_eq!(segments.len(), 16);
    for (index, segment) in segments.iter_mut().enumerate() {
        segment.written = if index == 15 {
            segment.length() - (1 << 20)
        } else {
            segment.length()
        };
    }
    let dir = tempfile::tempdir().unwrap();
    let part = dir.path().join("rotational-resume.part");
    let file = std::fs::File::create_new(&part).unwrap();
    file.set_len(total).unwrap();
    drop(file);
    let meta = SegmentMeta {
        total,
        part: part_identity(&part).unwrap(),
        segments: segments.clone(),
        legacy: false,
    };
    save_meta(&part, &meta, || {}).unwrap();
    let source = super::super::super::d76_tests::fast_source(total).await;
    let observer = super::super::SegmentObserver::default();
    let n = fetch_to_part(
        &source.url,
        &part,
        0,
        PartOptions {
            expected: Some(total),
            connections: Some(0),
            storage_kind: Some(StorageKind::Rotational),
            segment_observer: Some(observer.clone()),
            ..Default::default()
        },
        CancellationToken::new(),
        Duration::from_secs(30),
        |_| {},
    )
    .await
    .unwrap();
    assert_eq!(n, total);
    assert_eq!(source.peak.load(Ordering::Relaxed), 1);
    let stats = observer.dispatch_stats().expect("auto dispatch observer");
    assert_eq!((stats.target, stats.peak, stats.probes), (1, 1, 0));
    assert_eq!(stats.reductions, 0);
    let mut file = std::fs::File::open(&part).unwrap();
    use std::io::{Read, Seek, SeekFrom};
    let mut head = [1u8; 4096];
    file.read_exact(&mut head).unwrap();
    assert!(head.iter().all(|b| *b == 0), "completed ranges untouched");
    let tail = total - (1 << 20);
    file.seek(SeekFrom::Start(tail)).unwrap();
    let mut hole = vec![0u8; 1 << 20];
    file.read_exact(&mut hole).unwrap();
    assert!(hole.iter().all(|b| *b == 7));
    assert_eq!(segment_progress(&part), Some(total));
}

#[tokio::test]
async fn sequential_resume_claims_ranges_in_file_offset_order() {
    // 16-piece plan with two trailing gaps: offset order, not gap size.
    let mut segments = layout(MIN_TOTAL + 13, 0).unwrap();
    segments[0].written = 1 << 20;
    segments[2].written = 2 << 20;
    let d = Dispatch::new(&segments, None, false, true, None);
    let mut ids = Vec::new();
    let token = CancellationToken::new();
    while let Some(claim) = d.claim(&token).await.unwrap() {
        ids.push(claim.index);
    }
    assert_eq!(ids, (0..16).collect::<Vec<_>>());

    // Small automatic plan (four segments) with the same gaps also walks
    // forward: a semaphore alone would not order the claims.
    let mut small = plan_segments(16 << 20, 4).unwrap();
    assert_eq!(small.len(), 4);
    small[0].written = 1 << 20;
    small[2].written = 2 << 20;
    let d = Dispatch::new(&small, None, false, true, None);
    let mut small_ids = Vec::new();
    while let Some(claim) = d.claim(&token).await.unwrap() {
        small_ids.push(claim.index);
    }
    assert_eq!(small_ids, vec![0, 1, 2, 3]);

    // Non-sequential resume keeps the existing large-gap-first ordering for
    // the normal automatic multi-connection path.
    let d = Dispatch::new(&segments, None, false, false, None);
    let first = d.claim(&token).await.unwrap().unwrap();
    assert_eq!(
        first.index, 15,
        "non-sequential resume still takes the largest remaining hole first"
    );
}

#[test]
fn slow_origin_cautious_plan_starts_at_two_and_can_still_grow() {
    let mut now = Instant::now();
    let mut p = Policy::new(now, None, true, false);
    p.ready(now);
    assert_eq!(p.target, 2);
    for _ in 0..2 {
        now += SAMPLE;
        p.record(now, 12 << 20, Duration::ZERO, None, 2);
    }
    assert_eq!(p.target, 3, "cautious start must not be pinned to two");
    assert_eq!(p.probes, 1);
}

#[test]
fn planned_connections_matches_auto_single_and_cautious_plans() {
    use crate::download::StorageKind;
    let mib = 1u64 << 20;
    assert_eq!(
        super::super::planned_connections(512 * mib, 0, None, StorageKind::Rotational),
        1
    );
    assert_eq!(
        super::super::planned_connections(512 * mib, 0, Some(4), StorageKind::Rotational),
        1
    );
    assert_eq!(
        super::super::planned_connections(512 * mib, 0, Some(2), StorageKind::Rotational),
        2
    );
    assert_eq!(
        super::super::planned_connections(512 * mib, 0, None, StorageKind::NonRotational),
        4
    );
    assert_eq!(
        super::super::planned_connections(512 * mib, 0, Some(2), StorageKind::Unknown),
        2
    );
    assert_eq!(
        super::super::planned_connections(512 * mib, 0, Some(4), StorageKind::Unknown),
        4
    );
    assert_eq!(
        super::super::planned_connections(4 * mib, 0, None, StorageKind::Unknown),
        1
    );
    assert_eq!(
        super::super::planned_connections(16 * mib, 0, Some(2), StorageKind::Rotational),
        2
    );
    assert_eq!(
        super::super::planned_connections(16 * mib, 0, None, StorageKind::Unknown),
        4
    );
    assert_eq!(
        super::super::planned_connections(16 * mib, 1, None, StorageKind::Rotational),
        1
    );
    assert_eq!(
        super::super::planned_connections(16 * mib, 4, None, StorageKind::Rotational),
        4
    );
}
