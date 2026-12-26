use super::*;

#[tokio::test]
async fn d87_missing_sidecar_refetches_sparse_file() {
    const N: usize = 8 * 1024 * 1024;
    let dir = tempfile::tempdir().unwrap();
    let source = d58_source(N, 65536, 2).await;
    for connections in [1, 4] {
        let q = Arc::new(TransferQueue::new());
        let url = source.url.clone();
        let exec = Scheduler::new(q.clone(), 1, move |_| {
            let url = url.clone();
            async move { Some(url) }
        })
        .with_download_connections_provider(move || connections);
        let name = format!("file-{connections}");
        let id = q.enqueue("fid", &name, dir.path().to_str().unwrap(), N as i64);
        let path = dir.path().join(name);
        let part = part_path(&path, &id, "fid");
        fs::File::create(&part).unwrap().set_len(N as u64).unwrap();
        exec.lock().tasks[&id]["partIdentity"] = receipt_json(&part);
        assert!(exec.pause(&id));
        source.clear_log();
        assert!(exec.resume(&id));
        wait(&q, &id, "completed").await;
        assert!(!source.requests().is_empty());
        assert!(fs::read(path).unwrap() == *source.body);
        assert!(!part.exists());
    }
}

#[tokio::test]
async fn d87_lost_map_after_real_pause_cancel_retry() {
    const N: usize = 8 * 1024 * 1024;
    let dir = tempfile::tempdir().unwrap();
    let source = d58_source(N, 65536, 12).await;
    let q = Arc::new(TransferQueue::new());
    let url = source.url.clone();
    let exec = Scheduler::new(q.clone(), 1, move |_| {
        let url = url.clone();
        async move { Some(url) }
    })
    .with_download_connections_provider(|| 4);
    let id = exec.enqueue("f", "video", dir.path().to_str().unwrap(), N as i64);
    let path = dir.path().join("video");
    let part = part_path(&path, &id, "f");
    timeout(Duration::from_secs(10), async {
        while source.requests().len() < 4 {
            sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    assert!(exec.pause(&id));
    d58_wait_inactive(&exec).await;
    assert_eq!(segment_state(&part), SegmentState::Incomplete);
    fs::remove_file(meta_path(&part)).unwrap();
    source.clear_log();
    assert!(exec.resume(&id));
    timeout(Duration::from_secs(10), async {
        while source.requests().is_empty() {
            sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    assert!(exec.cancel(&id));
    d58_wait_inactive(&exec).await;
    assert!(!path.exists() && !part.exists() && !meta_path(&part).exists());
    assert!(exec.retry(&id));
    wait(&q, &id, "completed").await;
    assert!(fs::read(path).unwrap() == *source.body);
}

#[tokio::test]
async fn d87_growth_after_crash_and_unknown_pause() {
    prefix(false).await;
}

#[tokio::test]
async fn d87_restart_rejects_replacement_truncation_and_oversize() {
    for mode in ["replace", "truncate", "oversize"] {
        let dir = tempfile::tempdir().unwrap();
        let store = dir.path().join("queue.json");
        let q = Arc::new(TransferQueue::open(store.clone()));
        let id = q.enqueue("f", "file", dir.path().to_str().unwrap(), 8);
        let path = dir.path().join("file");
        let part = part_path(&path, &id, "f");
        fs::write(&part, b"1234").unwrap();
        let scheduler = Scheduler::unavailable(q, 1);
        {
            let mut s = scheduler.lock();
            s.tasks[&id]["partIdentity"] = receipt_json(&part);
            s.tasks[&id]["status"] = json!("downloading");
            assert!(s.commit());
        }
        if mode == "replace" {
            fs::rename(&part, dir.path().join("old")).unwrap();
        }
        let content = match mode {
            "replace" => "12345",
            "truncate" => "12",
            _ => "123456789",
        };
        fs::write(&part, content).unwrap();
        let reopened = Arc::new(TransferQueue::open(store));
        let scheduler = Scheduler::new(reopened.clone(), 1, |_| async { None });
        assert!(scheduler.retry(&id));
        d58_wait_inactive(&scheduler).await;
        assert_eq!(reopened.snapshot()[&id]["errorCode"], "LOCAL_TEMP_CONFLICT");
        assert_eq!(fs::read_to_string(&part).unwrap(), content);
        assert!(!path.exists());
    }
}

#[tokio::test]
async fn d87_deep_error_and_bounds_precede_commit() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().to_str().unwrap();
    let q = Arc::new(TransferQueue::new());
    let exec = Scheduler::unavailable(q.clone(), 1).with_folder_lister(|id| async move {
        let n = id.parse::<usize>().unwrap();
        if n == 8 {
            return Err("private detail".into());
        }
        Ok(vec![
            cloud_child("file", "file", 1),
            cloud_child(&(n + 1).to_string(), "next", 2),
        ])
    });
    for input in [
        vec![batch_item("0", "root", 2)],
        vec![batch_item("0", "root", 2); 10001],
        vec![batch_item("0", "../bad", 2)],
    ] {
        let result = exec.batch_download(&input, base, "skip").await;
        assert!(!result.unwrap_err().contains("private detail"));
        assert_eq!(exec.cancel_all(), 0);
        assert_eq!(q.snapshot(), json!({}));
    }
}
#[tokio::test]
async fn d87_unknown_range() {
    prefix(true).await;
}
#[tokio::test]
async fn d87_unknown_full_prefix_416_does_not_prove_completion() {
    let dir = tempfile::tempdir().unwrap();
    let part = dir.path().join("part");
    fs::write(&part, b"xxxx").unwrap();
    let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", server.local_addr().unwrap());
    let handle = tokio::spawn(async move {
        for response in [
            "416 Range Not Satisfiable\r\nContent-Range: bytes */4\r\nContent-Length: 0\r\n\r\n",
            "200 OK\r\nContent-Length: 4\r\n\r\ndata",
        ] {
            let (mut socket, _) = server.accept().await.unwrap();
            let mut buf = [0u8; 1024];
            assert!(socket.read(&mut buf).await.unwrap() > 0);
            socket
                .write_all(format!("HTTP/1.1 {response}").as_bytes())
                .await
                .unwrap();
        }
    });
    assert_eq!(
        download::fetch_to_part(
            &url,
            &part,
            4,
            Default::default(),
            CancellationToken::new(),
            Duration::from_secs(4),
            |_| {}
        )
        .await
        .unwrap(),
        4
    );
    handle.await.unwrap();
    assert_eq!(fs::read(part).unwrap(), b"data");
}

#[tokio::test]
async fn d87_unknown_range_requires_exact_tail_and_eof() {
    for (headers, body) in [
        ("Content-Range: bytes 2-3/5\r\nContent-Length: 2", "cd"),
        ("Content-Range: bytes 2-4/5\r\nContent-Length: 2", "cd"),
        (
            "Content-Range: bytes 2-4/5\r\nTransfer-Encoding: chunked",
            "2\r\ncd\r\n0\r\n\r\n",
        ),
        (
            "Content-Range: bytes 2-4/5\r\nTransfer-Encoding: chunked",
            "4\r\ncdef\r\n0\r\n\r\n",
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let part = dir.path().join("file.part");
        fs::write(&part, b"ab").unwrap();
        let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", server.local_addr().unwrap());
        let handle = tokio::spawn(async move {
            let (mut socket, _) = server.accept().await.unwrap();
            let mut buf = [0u8; 1024];
            assert!(socket.read(&mut buf).await.unwrap() > 0);
            socket.write_all(format!("HTTP/1.1 206 Partial Content\r\n{headers}\r\nConnection: close\r\n\r\n{body}").as_bytes()).await.unwrap();
        });
        let result = download::fetch_to_part(
            &url,
            &part,
            2,
            Default::default(),
            CancellationToken::new(),
            Duration::from_secs(4),
            |_| {},
        )
        .await;
        handle.await.unwrap();
        assert!(matches!(
            result,
            Err(download::DownloadError::Range | download::DownloadError::Length { .. })
        ));
        assert!(fs::read(&part).unwrap().starts_with(b"ab"));
    }
}

async fn prefix(unknown: bool) {
    const N: usize = 1024 * 1024;
    let dir = tempfile::tempdir().unwrap();
    let source = d58_source(N, 65536, 1).await;
    let store = dir.path().join("queue.json");
    let q = Arc::new(TransferQueue::open(store.clone()));
    let id = q.enqueue(
        "fid",
        "file",
        dir.path().to_str().unwrap(),
        if unknown { 0 } else { N as i64 },
    );
    let path = dir.path().join("file");
    let part = part_path(&path, &id, "fid");
    fs::write(&part, &source.body[..65536]).unwrap();
    let exec = Scheduler::unavailable(q.clone(), 1);
    {
        let mut s = exec.lock();
        s.tasks[&id]["partIdentity"] = receipt_json(&part);
        s.tasks[&id]["status"] = json!(if unknown { "paused" } else { "downloading" });
        s.commit();
    }
    if !unknown {
        fs::write(&part, &source.body[..131072]).unwrap();
    }
    let offset = fs::metadata(&part).unwrap().len();
    let reopened = Arc::new(TransferQueue::open(store));
    let url = source.url.clone();
    let scheduler = Scheduler::new(reopened.clone(), 1, move |_| {
        let url = url.clone();
        async move { Some(url) }
    });
    assert!(if unknown {
        scheduler.resume(&id)
    } else {
        scheduler.retry(&id)
    });
    d58_wait_inactive(&scheduler).await;
    let t = reopened.snapshot()[&id].clone();
    assert_eq!(t["status"], "completed", "{t}");
    assert_eq!(
        d58_range(&source.requests()[0].to_lowercase()),
        Some((offset, None))
    );
    assert!(fs::read(path).unwrap() == *source.body);
    assert_eq!(t["fileSize"], N);
}

#[tokio::test]
async fn d87_batch_error_atomic() {
    for error in ["云端客户端不可用", "network"] {
        let dir = tempfile::tempdir().unwrap();
        let q = Arc::new(TransferQueue::new());
        let exec = Scheduler::unavailable(q.clone(), 1)
            .with_folder_lister(move |_| async move { Err(error.to_owned()) });
        let r = exec
            .batch_download(
                &[batch_item("a", "a", 1), batch_item("d", "d", 2)],
                dir.path().to_str().unwrap(),
                "skip",
            )
            .await;
        assert!(r.is_err());
        exec.schedule();
        assert_eq!(q.snapshot(), json!({}));
    }
}
#[tokio::test]
async fn d87_duplicate_md5_is_immutable() {
    let q = Arc::new(TransferQueue::new());
    let exec = Scheduler::new(q.clone(), 1, |_| std::future::pending());
    for original in [None, Some("00000000000000000000000000000000")] {
        let name = if original.is_some() { "a" } else { "b" };
        let id = exec.enqueue_with_md5(name, name, ".", 8, original);
        for next in [original, Some("11111111111111111111111111111111")] {
            assert_eq!(id, exec.enqueue_with_md5(name, name, ".", 8, next));
            assert_eq!(q.snapshot()[&id]["md5"], json!(original));
            assert_eq!(exec.submission_result(&id, next).is_ok(), original == next);
        }
    }
}
#[tokio::test]
async fn d87_legacy_rejects_ambiguous_control() {
    let dir = tempfile::tempdir().unwrap();
    let q = Arc::new(TransferQueue::new());
    let exec = Scheduler::unavailable(q.clone(), 1);
    fs::write(dir.path().join("b"), b"x").unwrap();
    fs::write(dir.path().join("b.aria2"), b"ctrl").unwrap();
    for policy in ["skip", "rename"] {
        assert!(
            exec.batch_download(
                &[batch_item("a", "a", 1), batch_item("b", "b", 1)],
                dir.path().to_str().unwrap(),
                policy
            )
            .await
            .is_err()
        );
        assert_eq!(q.snapshot(), json!({}));
        assert_eq!(fs::read(dir.path().join("b")).unwrap(), b"x");
    }
}
#[tokio::test]
async fn d87_publish_requires_durable_intent() {
    let dir = tempfile::tempdir().unwrap();
    let store = dir.path().join("queue.json");
    let queue = Arc::new(TransferQueue::open(store.clone()));
    let source = d58_source(65536, 65536, 1).await;
    let url = source.url.clone();
    let target = dir.path().join("out");
    let external = store.clone();
    let scheduler = Scheduler::new(queue.clone(), 1, move |_| {
        let url = url.clone();
        let external = external.clone();
        async move {
            // Emulate a competing writer after dispatch but before publish intent.
            fs::write(external, b"changed").unwrap();
            Some(url)
        }
    });
    let id = scheduler.enqueue("f", "out", dir.path().to_str().unwrap(), 65536);
    d58_wait_inactive(&scheduler).await;
    assert_eq!(source.requests().len(), 1);
    assert_eq!(queue.snapshot()[&id]["errorCode"], "QUEUE_PERSIST_FAILED");
    assert!(!target.exists());
    assert_eq!(fs::read(store).unwrap(), b"changed");
}

#[tokio::test]
async fn d87_store_failure_blocks_publish_and_recovers() {
    let dir = tempfile::tempdir().unwrap();
    let parent = dir.path().join("state");
    let store = parent.join("queue.json");
    let q = Arc::new(TransferQueue::open(store.clone()));
    fs::write(&parent, b"blocked").unwrap();
    let source = d58_source(65536, 65536, 1).await;
    let url = source.url.clone();
    let exec = Scheduler::new(q.clone(), 1, move |_| {
        let url = url.clone();
        async move { Some(url) }
    });
    let id = exec.enqueue("a", "a", dir.path().to_str().unwrap(), 65536);
    d58_wait_inactive(&exec).await;
    assert_eq!(q.snapshot()[&id]["errorCode"], "QUEUE_PERSIST_FAILED");
    assert!(!dir.path().join("a").exists());
    assert!(!exec.retry(&id));
    assert!(source.requests().is_empty());
    fs::remove_file(&parent).unwrap();
    fs::create_dir(&parent).unwrap();
    assert!(exec.retry(&id));
    wait(&q, &id, "completed").await;
    assert_eq!(
        TransferQueue::open(store).snapshot()[&id]["status"],
        "completed"
    );
}

impl Scheduler {
    pub(crate) fn d87_reserve_slot(&self) {
        self.lock()
            .active
            .insert("fixture".into(), CancellationToken::new());
    }
    pub(crate) fn d87_managed(&self, id: &str, completed: bool) {
        let mut s = self.lock();
        s.managed.insert(id.into());
        if completed {
            let path = PathBuf::from(s.tasks[id]["path"].as_str().unwrap());
            fs::write(&path, b"data").unwrap();
            s.tasks[id]["status"] = json!("completed");
            s.delivered
                .insert(id.into(), Receipt::capture(&path).unwrap());
        }
        s.commit();
    }
}
