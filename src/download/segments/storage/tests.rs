use super::*;
use std::sync::{
    Barrier,
    atomic::{AtomicUsize, Ordering},
};

fn fixture() -> (tempfile::TempDir, Arc<Shared>) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("checkpoint.part");
    let file = File::create_new(&path).unwrap();
    let total = MIN_MULTI_TOTAL;
    file.set_len(total).unwrap();
    file.sync_data().unwrap();
    let meta = SegmentMeta {
        part: part_identity(&path).unwrap(),
        total,
        segments: plan_segments(total, 4).unwrap(),
        legacy: false,
    };
    save_meta(&path, &meta, || {}).unwrap();
    (dir, Arc::new(Shared::new(path, file, &meta, true)))
}

#[test]
fn checkpoint_window_alignment_keeps_tails_and_limits() {
    for lanes in 1..=16 {
        let window = write_window(None, DEFAULT_BUFFER_CAP, lanes);
        assert!(window <= 1 << 20 && window * lanes <= 4 << 20);
        for start in [0, 1, 4095, 4096, 1 << 34] {
            let n = aligned_take(start, window, window + 7);
            assert!(n <= window && n > window - 4096);
            assert_eq!((start + n as u64) % 4096, 0);
            assert_eq!(aligned_take(start, window, 7), 7);
            assert_eq!(aligned_take(start, 1, 3), 1);
        }
    }
}

#[test]
fn checkpoint_concurrent_saves_and_finish_only_sync_once() {
    let (_dir, shared) = fixture();
    let count = AtomicUsize::new(0);
    let start = Barrier::new(8);
    shared.append(0, b"good").unwrap();
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| {
                start.wait();
                assert_eq!(
                    shared
                        .commit_with(Commit::Periodic, |file| {
                            count.fetch_add(1, Ordering::Relaxed);
                            file.sync_data()
                        })
                        .unwrap(),
                    4
                );
            });
        }
    });
    assert_eq!(count.load(Ordering::Relaxed), 1);
    shared.append(1, b"new").unwrap();
    shared
        .commit_with(Commit::Bytes, |_| panic!("stale byte signal"))
        .unwrap();
    assert_eq!(segment_progress(&shared.part), Some(4));
    shared.commit(Commit::Periodic).unwrap();
    shared
        .commit_with(Commit::Finish, |_| panic!("duplicate final sync"))
        .unwrap();
    assert_eq!(segment_progress(&shared.part), Some(7));
}

#[test]
fn checkpoint_failed_data_sync_never_advances_or_retries_from_drop() {
    let (_dir, shared) = fixture();
    shared.append(0, b"good").unwrap();
    shared.commit(Commit::Periodic).unwrap();
    shared.append(0, b"lost").unwrap();
    assert!(
        shared
            .commit_with(Commit::Periodic, |_| Err(io::Error::other("writeback EIO")))
            .is_err()
    );
    drop(PersistGuard(Some(shared.clone())));
    assert_eq!(segment_progress(&shared.part), Some(4));
    assert!(shared.append(0, b"late").is_err());
}

#[test]
fn checkpoint_short_write_then_enospc_keeps_prior_map() {
    let (_dir, shared) = fixture();
    shared.append(0, b"good").unwrap();
    shared.commit(Commit::Periodic).unwrap();
    let error = shared
        .append_with(0, b"incomplete", |file, bytes, offset| {
            write_at(file, &bytes[..3], offset)?;
            Err(io::Error::from(io::ErrorKind::StorageFull))
        })
        .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::StorageFull);
    assert!(shared.commit(Commit::Finish).is_err());
    assert_eq!(segment_progress(&shared.part), Some(4));
}

#[test]
fn checkpoint_stalled_sync_allows_writes_but_commits_only_pre_sync_prefix() {
    let (_dir, shared) = fixture();
    shared.append(0, b"first").unwrap();
    let (ready, release) = std::sync::mpsc::channel();
    let (blocked, started) = std::sync::mpsc::channel();
    let worker = shared.clone();
    let job = std::thread::spawn(move || {
        worker.commit_with(Commit::Periodic, |file| {
            file.sync_data()?;
            blocked.send(()).unwrap();
            release.recv_timeout(Duration::from_secs(5)).unwrap();
            Ok(())
        })
    });
    started.recv_timeout(Duration::from_secs(5)).unwrap();
    shared.append(1, b"next").unwrap();
    assert_eq!(segment_progress(&shared.part), Some(0));
    ready.send(()).unwrap();
    assert_eq!(job.join().unwrap().unwrap(), 5);
    assert_eq!(segment_progress(&shared.part), Some(5));
    drop(PersistGuard(Some(shared.clone())));
    assert_eq!(segment_progress(&shared.part), Some(9));
    // Model host deletion followed by an old queued blocking job.
    remove_segment_metadata(&shared.part);
    std::fs::remove_file(&shared.part).unwrap();
    assert!(shared.append(0, b"late").is_err());
    shared.commit(Commit::Periodic).unwrap();
    assert!(!meta_path(&shared.part).exists());
}

#[test]
fn checkpoint_finish_rechecks_identity_even_when_clean() {
    let (dir, shared) = fixture();
    shared.append(0, b"good").unwrap();
    shared.commit(Commit::Periodic).unwrap();
    std::fs::rename(&shared.part, dir.path().join("moved")).unwrap();
    File::create_new(&shared.part)
        .unwrap()
        .set_len(MIN_MULTI_TOTAL)
        .unwrap();
    assert!(shared.commit(Commit::Finish).is_err());
    assert_eq!(segment_state(&shared.part), SegmentState::Invalid);
}

#[tokio::test]
async fn checkpoint_cancel_waiting_for_writer_does_not_enqueue_late_io() {
    let (_dir, shared) = fixture();
    let held = shared.turn.lock().await;
    let token = CancellationToken::new();
    let waiting = shared.write(0, vec![7; 16], 0..16, &token);
    tokio::pin!(waiting);
    tokio::select! {
        biased;
        _ = &mut waiting => panic!("write bypassed FIFO"),
        _ = tokio::task::yield_now() => token.cancel(),
    }
    assert!(matches!(
        tokio::time::timeout(Duration::from_secs(1), waiting)
            .await
            .unwrap(),
        Err(DownloadError::Cancelled)
    ));
    drop(held);
    assert_eq!(shared.commit(Commit::Finish).unwrap(), 0);
}

#[test]
fn checkpoint_slow_writer_finishes_before_drop_then_delete() {
    let (_dir, shared) = fixture();
    let (start, started) = std::sync::mpsc::channel();
    let (release, wait) = std::sync::mpsc::channel();
    let worker = shared.clone();
    let job = std::thread::spawn(move || {
        worker.append_with(0, b"prefix", |file, bytes, offset| {
            start.send(()).unwrap();
            wait.recv_timeout(Duration::from_secs(5)).unwrap();
            write_at(file, bytes, offset)
        })
    });
    started.recv_timeout(Duration::from_secs(5)).unwrap();
    let guard = PersistGuard(Some(shared.clone()));
    let closing = std::thread::spawn(move || drop(guard));
    assert_eq!(segment_progress(&shared.part), Some(0));
    release.send(()).unwrap();
    closing.join().unwrap();
    assert_eq!(job.join().unwrap().unwrap(), 6);
    assert_eq!(segment_progress(&shared.part), Some(6));
    remove_segment_metadata(&shared.part);
    std::fs::remove_file(&shared.part).unwrap();
    assert!(shared.append(0, b"late").is_err());
    assert!(!meta_path(&shared.part).exists());
}

#[test]
fn checkpoint_metadata_failure_preserves_last_durable_map() {
    let (_dir, shared) = fixture();
    shared.append(0, b"ok").unwrap();
    shared.commit(Commit::Periodic).unwrap();
    shared.append(0, b"new").unwrap();
    let tmp = shared.part.with_extension("part.segmeta.tmp");
    std::fs::create_dir(&tmp).unwrap();
    assert!(shared.commit(Commit::Periodic).is_err());
    std::fs::remove_dir(tmp).unwrap();
    assert!(shared.commit(Commit::Finish).is_err());
    assert_eq!(segment_progress(&shared.part), Some(2));
}

#[test]
fn checkpoint_reopens_after_process_exit() {
    const PHASE: &str = "GUANGYAPAN_TEST_CHECKPOINT_EXIT";
    if let Ok(phase) = std::env::var(PHASE) {
        // Child only. Exit without running Drop; unlike a power cut this
        // preserves the OS page cache. The parent must ignore uncommitted data.
        let part = PathBuf::from("checkpoint.part");
        let MetaLoad::Valid(meta) = load_meta(&part) else {
            panic!("missing child fixture")
        };
        let file = OpenOptions::new().write(true).open(&part).unwrap();
        if phase == "initial" {
            remove_segment_metadata(&part);
            let fresh = Shared::new(part, file, &meta, false);
            fresh
                .commit_staged(Commit::Periodic, File::sync_data, || {
                    fresh.append(3, b"not coverage").unwrap();
                    std::process::exit(85);
                })
                .unwrap();
            unreachable!();
        }
        let shared = Arc::new(Shared::new(part, file, &meta, true));
        let _guard = PersistGuard(Some(shared.clone()));
        shared.append(0, b"next").unwrap();
        match phase.as_str() {
            "write" => (),
            "sync" => {
                shared
                    .commit_with(Commit::Periodic, |file| {
                        file.sync_data().unwrap();
                        std::process::exit(85);
                    })
                    .unwrap();
            }
            "rename" => {
                shared.commit(Commit::Periodic).unwrap();
            }
            _ => panic!("invalid phase"),
        }
        std::process::exit(85);
    }
    for phase in ["initial", "write", "sync", "rename"] {
        let (dir, shared) = fixture();
        if phase != "initial" {
            shared.append(0, b"good").unwrap();
        }
        shared.commit(Commit::Finish).unwrap();
        let part = shared.part.clone();
        drop(shared);
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .arg("checkpoint_reopens_after_process_exit")
            .env(PHASE, phase)
            .current_dir(dir.path())
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(85));
        if phase == "initial" {
            // D87 must see an unproven full-length part, not the staged JSON
            // or a sequential prefix. The scheduler refetches this state.
            assert_eq!(std::fs::metadata(&part).unwrap().len(), MIN_MULTI_TOTAL);
            assert!(part.with_extension("part.segmeta.tmp").exists());
            assert_eq!(resume_state(&part, false), (SegmentState::Absent, None));
            continue;
        }
        let MetaLoad::Valid(meta) = load_meta(&part) else {
            panic!("lost map at {phase}")
        };
        let done = meta.segments[0].written;
        assert_eq!(done, if phase == "rename" { 8 } else { 4 });
        let file = OpenOptions::new().write(true).open(&part).unwrap();
        let resumed = Shared::new(part.clone(), file, &meta, true);
        resumed.append(0, &b"goodnext!"[done as usize..]).unwrap();
        assert_eq!(resumed.commit(Commit::Finish).unwrap(), 9);
        let mut prefix = [0; 9];
        io::Read::read_exact(&mut File::open(part).unwrap(), &mut prefix).unwrap();
        assert_eq!(&prefix, b"goodnext!");
    }
}

#[test]
fn checkpoint_legacy_requires_digest_and_never_promotes_unverified_prefixes() {
    let (_dir, shared) = fixture();
    shared.append(0, b"good").unwrap();
    shared.commit(Commit::Finish).unwrap();
    let MetaLoad::Valid(mut meta) = load_meta(&shared.part) else {
        unreachable!()
    };
    meta.legacy = true;
    save_meta(&shared.part, &meta, || {}).unwrap();
    assert_eq!(resume_state(&shared.part, false).1, Some(0));
    assert_eq!(resume_state(&shared.part, true).1, Some(4));
    let MetaLoad::Valid(meta) = load_for_resume(&shared.part, true) else {
        unreachable!()
    };
    let resumed = Shared::new(
        shared.part.clone(),
        shared.file.try_clone().unwrap(),
        &meta,
        true,
    );
    resumed.append(0, b"more").unwrap();
    resumed.commit(Commit::Finish).unwrap();
    assert_eq!(resume_state(&shared.part, true).1, Some(8));
    assert_eq!(resume_state(&shared.part, false).1, Some(0));
}

#[test]
fn checkpoint_discard_fences_old_writer_and_does_not_recreate_sidecar() {
    let (_dir, shared) = fixture();
    shared.append(0, b"discard").unwrap();
    shared.commit(Commit::Discard).unwrap();
    remove_segment_metadata(&shared.part);
    assert!(shared.append(0, b"late").is_err());
    drop(PersistGuard(Some(shared.clone())));
    assert!(!meta_path(&shared.part).exists());
}
