use super::*;
#[path = "d87_tests.rs"]
mod d87_tests;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    time::{sleep, timeout},
};

async fn wait(q: &TransferQueue, id: &str, status: &str) -> Value {
    // CI runners can stall the loopback short/range/resume + fsync path under
    // disk/CPU contention; 30s gives headroom without changing any assertion.
    timeout(Duration::from_secs(30), async {
        loop {
            let t = q.snapshot()[id].clone();
            if t["status"] == status {
                return t;
            }
            sleep(Duration::from_millis(10)).await
        }
    })
    .await
    .expect("status timeout")
}
async fn source() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut request = vec![];
                let mut buf = [0; 512];
                while !request.ends_with(b"\r\n\r\n") {
                    let Ok(n) = socket.read(&mut buf).await else {
                        return;
                    };
                    if n == 0 {
                        return;
                    }
                    request.extend_from_slice(&buf[..n]);
                }
                let s = String::from_utf8(request).unwrap();
                let status = if s.contains("/fail ") { 500 } else { 200 };
                let header = format!(
                    "HTTP/1.1 {status} Test\r\nContent-Length: 1048576\r\nConnection: close\r\n\r\n"
                );
                if socket.write_all(header.as_bytes()).await.is_err()
                    || s.starts_with("HEAD ")
                    || status == 500
                {
                    return;
                }
                for i in 0..16 {
                    if i == 8 && s.contains("/short ") {
                        return;
                    }
                    if socket.write_all(&vec![7; 65536]).await.is_err() {
                        return;
                    }
                    sleep(Duration::from_millis(35)).await;
                }
            });
        }
    });
    url
}
#[tokio::test]
async fn slots_dedupe_pending_and_active_cancel() {
    let q = Arc::new(TransferQueue::new());
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_str().unwrap();
    let url = source().await;
    let calls = Arc::new(Mutex::new(Vec::new()));
    let log = calls.clone();
    let exec = Scheduler::new(q.clone(), 1, move |id| {
        log.lock().unwrap().push(id);
        let u = url.clone();
        async move { Some(u) }
    });
    let a = exec.enqueue("a", "a", path, 0);
    assert_eq!(a, exec.enqueue("a", "a", path, 0));
    let b = exec.enqueue("b", "b", path, 0);
    wait(&q, &a, "downloading").await;
    assert_eq!(q.snapshot()[&b]["status"], "pending");
    assert!(exec.cancel(&b));
    assert!(exec.cancel(&a));
    assert_eq!(exec.cancel_all(), 0);
    assert_eq!(calls.lock().unwrap().len(), 1);
    let c = exec.enqueue("c", "c", path, 0);
    let d = exec.enqueue("d", "d", path, 0);
    wait(&q, &c, "downloading").await;
    assert_eq!(exec.cancel_all(), 2);
    for id in [a, b, c, d] {
        wait(&q, &id, "cancelled").await;
    }
    timeout(Duration::from_secs(3), async {
        while dir.path().read_dir().unwrap().count() != 0 {
            sleep(Duration::from_millis(15)).await
        }
    })
    .await
    .unwrap();
}
#[tokio::test]
async fn two_slots_four_exact_files_and_cancelled_retry() {
    let q = Arc::new(TransferQueue::new());
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_str().unwrap();
    let url = source().await;
    let exec = Scheduler::new(q.clone(), 2, move |_| {
        let url = url.clone();
        async move { Some(url) }
    });
    let ids: Vec<_> = ["one", "two", "three", "four"]
        .iter()
        .map(|name| exec.enqueue(name, name, path, 0))
        .collect();
    let initial = q.snapshot();
    assert_eq!(initial[&ids[2]]["status"], "pending");
    assert_eq!(initial[&ids[3]]["status"], "pending");
    assert!(exec.cancel(&ids[0]));
    assert!(exec.retry(&ids[0]));
    timeout(Duration::from_secs(10), async {
        loop {
            let snapshot = q.snapshot();
            let rows = snapshot.as_object().unwrap();
            assert!(
                rows.values()
                    .filter(|t| matches!(t["status"].as_str(), Some("getting_url" | "downloading")))
                    .count()
                    <= 2
            );
            if rows.values().all(|t| t["status"] == "completed") {
                break;
            }
            sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .unwrap();
    for name in ["one", "two", "three", "four"] {
        assert_eq!(fs::read(dir.path().join(name)).unwrap(), vec![7; 1048576]);
    }
    assert_eq!(dir.path().read_dir().unwrap().count(), 4);
}
#[tokio::test]
async fn short_and_http_failure_preserve_good_retry_publishes_once() {
    let q = Arc::new(TransferQueue::new());
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("movie");
    fs::write(&path, b"GOOD").unwrap();
    let url = source().await;
    let mut_routes = Mutex::new(vec!["ok", "short", "fail"]);
    let exec = Scheduler::new(q.clone(), 1, move |_| {
        let u = format!("{url}/{}", mut_routes.lock().unwrap().pop().unwrap());
        async move { Some(u) }
    });
    let id = exec.enqueue("f", "movie", dir.path().to_str().unwrap(), 1048576);
    let failed = wait(&q, &id, "failed").await;
    assert!(failed["error"].as_str().unwrap().contains("500"));
    assert!(!exec.retry("missing"));
    assert!(exec.retry(&id));
    let short = wait(&q, &id, "failed").await;
    assert_ne!(short["percent"], 100);
    assert!(short["finishTime"].is_null());
    assert_eq!(fs::read(&path).unwrap(), b"GOOD");
    // A short body keeps its verified .part prefix for a Range resume; the
    // existing GOOD target is untouched.
    assert_eq!(dir.path().read_dir().unwrap().count(), 2);
    let part = dir
        .path()
        .read_dir()
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.extension().is_some_and(|ext| ext == "part"))
        .expect("resumable part");
    assert_eq!(fs::metadata(&part).unwrap().len(), 524288);
    assert_eq!(short["errorCode"], json!("DOWNLOAD_FAILED"));
    assert!(exec.retry(&id));
    wait(&q, &id, "downloading").await;
    sleep(Duration::from_millis(350)).await;
    let mid = q.snapshot();
    assert!(mid[&id]["percent"].as_u64().unwrap() > 0);
    assert_eq!(fs::read(&path).unwrap(), b"GOOD");
    let t = wait(&q, &id, "completed").await;
    assert_eq!(t["percent"], 100);
    assert_eq!(t["total"], "1.0 MB");
    assert_eq!(t["downloaded"], t["total"]);
    assert_eq!(t["eta"], "0s");
    assert!(t["finishTime"].is_f64());
    assert!(t["seq"].as_u64() > failed["seq"].as_u64());
    assert_eq!(fs::read(&path).unwrap(), vec![7; 1048576]);
    assert!(!exec.cancel(&id));
    assert_eq!(dir.path().read_dir().unwrap().count(), 1);
}

const PART_BYTES: usize = 1024 * 1024;
fn part_payload() -> Vec<u8> {
    (0..PART_BYTES)
        .map(|i| ((i * 13 + 5) % 251) as u8)
        .collect()
}

struct RangeSource {
    url: String,
    log: Arc<Mutex<Vec<String>>>,
}

/// Loopback source with scripted per-request modes: full, short, slow, range,
/// wrong-range, ignore-range. Modes are consumed in order (default full).
async fn range_source(modes: Vec<&'static str>) -> RangeSource {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let log = Arc::new(Mutex::new(Vec::new()));
    let requests = log.clone();
    let modes: Arc<Mutex<Vec<&'static str>>> = Arc::new(Mutex::new(modes));
    let body: Arc<Vec<u8>> = Arc::new(part_payload());
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let requests = requests.clone();
            let modes = modes.clone();
            let body = body.clone();
            tokio::spawn(async move {
                let mut head = Vec::new();
                let mut buf = [0; 1024];
                while !head.ends_with(b"\r\n\r\n") && head.len() < 16384 {
                    match socket.read(&mut buf).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => head.extend_from_slice(&buf[..n]),
                    }
                }
                let text = String::from_utf8_lossy(&head).to_ascii_lowercase();
                requests.lock().unwrap().push(text.clone());
                if text.starts_with("head ") {
                    let _ = socket
                        .write_all(
                            b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                        )
                        .await;
                    return;
                }
                let mode = {
                    let mut pending = modes.lock().unwrap();
                    if pending.is_empty() {
                        "full"
                    } else {
                        pending.remove(0)
                    }
                };
                let start = text
                    .lines()
                    .find_map(|line| line.strip_prefix("range: bytes="))
                    .and_then(|value| value.trim().trim_end_matches('-').parse::<usize>().ok());
                let total = body.len();
                match mode {
                    "short" => {
                        let header = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {total}\r\nConnection: close\r\n\r\n"
                        );
                        let _ = socket.write_all(header.as_bytes()).await;
                        let _ = socket.write_all(&body[..total / 2]).await;
                    }
                    "slow" => {
                        let header = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {total}\r\nConnection: close\r\n\r\n"
                        );
                        let _ = socket.write_all(header.as_bytes()).await;
                        let _ = socket.write_all(&body[..1024]).await;
                        sleep(Duration::from_millis(400)).await;
                        let _ = socket.write_all(&body[1024..]).await;
                    }
                    "range" if start.is_some() => {
                        let start = start.unwrap();
                        let header = format!(
                            "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {}-{}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            start,
                            total - 1,
                            total,
                            total - start
                        );
                        let _ = socket.write_all(header.as_bytes()).await;
                        let _ = socket.write_all(&body[start..]).await;
                    }
                    "wrong-range" => {
                        let header = format!(
                            "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-{}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            total - 1,
                            total,
                            total
                        );
                        let _ = socket.write_all(header.as_bytes()).await;
                        let _ = socket.write_all(&body).await;
                    }
                    _ => {
                        let header = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {total}\r\nConnection: close\r\n\r\n"
                        );
                        let _ = socket.write_all(header.as_bytes()).await;
                        let _ = socket.write_all(&body).await;
                    }
                }
            });
        }
    });
    RangeSource { url, log }
}

fn part_files(dir: &Path) -> Vec<std::path::PathBuf> {
    fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "part"))
        .collect()
}

#[tokio::test]
async fn request_id_and_range_resume_validate_206() {
    let q = Arc::new(TransferQueue::new());
    let dir = tempfile::tempdir().unwrap();
    let source = range_source(vec!["short", "range"]).await;
    let url = source.url.clone();
    type ResolveCalls = Arc<Mutex<Vec<(String, Option<String>)>>>;
    let calls: ResolveCalls = Arc::new(Mutex::new(Vec::new()));
    let log = calls.clone();
    let exec = Scheduler::new_with_source(q.clone(), 1, move |id, request_id| {
        log.lock().unwrap().push((id, request_id));
        let url = url.clone();
        async move {
            Some(DownloadSource {
                url,
                request_id: Some("srv-request-42".into()),
            })
        }
    });
    let id = exec.enqueue(
        "f1",
        "movie.bin",
        dir.path().to_str().unwrap(),
        PART_BYTES as i64,
    );
    let failed = wait(&q, &id, "failed").await;
    assert_eq!(failed["errorCode"], json!("DOWNLOAD_FAILED"));
    assert_eq!(failed["downloadRequestId"], json!("srv-request-42"));
    assert_eq!(part_files(dir.path()).len(), 1);
    assert_eq!(
        fs::metadata(&part_files(dir.path())[0]).unwrap().len(),
        524288
    );
    assert!(!dir.path().join("movie.bin").exists());

    assert!(exec.retry(&id));
    let done = wait(&q, &id, "completed").await;
    assert_eq!(done["errorCode"], Value::Null);
    assert_eq!(
        fs::read(dir.path().join("movie.bin")).unwrap(),
        part_payload()
    );
    {
        let calls = calls.lock().unwrap();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].0, "f1");
        assert_eq!(calls[0].1, None);
        assert_eq!(calls[1].1.as_deref(), Some("srv-request-42"));
    }
    {
        let requests = source.log.lock().unwrap();
        assert_eq!(requests.len(), 2);
        assert!(
            requests[1].contains("range: bytes=524288-"),
            "second attempt must resume with Range: {:?}",
            requests[1]
        );
    }
    assert_eq!(dir.path().read_dir().unwrap().count(), 1);
}

#[tokio::test]
async fn wrong_content_range_fails_and_200_resets_part() {
    let q = Arc::new(TransferQueue::new());
    let dir = tempfile::tempdir().unwrap();
    let source = range_source(vec!["short", "wrong-range", "ignore-range"]).await;
    let url = source.url.clone();
    let exec = Scheduler::new(q.clone(), 1, move |_| {
        let url = url.clone();
        async move { Some(url) }
    });
    let id = exec.enqueue(
        "f2",
        "movie.bin",
        dir.path().to_str().unwrap(),
        PART_BYTES as i64,
    );
    wait(&q, &id, "failed").await;
    assert!(exec.retry(&id));
    let bad = wait(&q, &id, "failed").await;
    assert_eq!(bad["errorCode"], json!("DOWNLOAD_RANGE_MISMATCH"));
    assert!(!dir.path().join("movie.bin").exists());
    assert_eq!(
        part_files(dir.path()).len(),
        1,
        "prefix stays for another retry"
    );
    assert!(exec.retry(&id));
    wait(&q, &id, "completed").await;
    assert_eq!(
        fs::read(dir.path().join("movie.bin")).unwrap(),
        part_payload()
    );
    assert_eq!(dir.path().read_dir().unwrap().count(), 1);
}

#[tokio::test]
async fn md5_mismatch_discards_part_and_never_publishes() {
    let q = Arc::new(TransferQueue::new());
    let dir = tempfile::tempdir().unwrap();
    let source = range_source(vec!["full"]).await;
    let url = source.url.clone();
    let exec = Scheduler::new(q.clone(), 1, move |_| {
        let url = url.clone();
        async move { Some(url) }
    });
    let id = exec.enqueue_with_md5(
        "f3",
        "movie.bin",
        dir.path().to_str().unwrap(),
        PART_BYTES as i64,
        Some("00000000000000000000000000000000"),
    );
    let failed = wait(&q, &id, "failed").await;
    assert_eq!(failed["errorCode"], json!("DOWNLOAD_HASH_MISMATCH"));
    assert!(!dir.path().join("movie.bin").exists());
    assert!(
        part_files(dir.path()).is_empty(),
        "hash failure discards temp"
    );
}

#[tokio::test]
async fn protected_publish_conflict_keeps_existing_and_temp_identity_is_checked() {
    let q = Arc::new(TransferQueue::new());
    let dir = tempfile::tempdir().unwrap();
    let source = range_source(vec!["slow", "short"]).await;
    let url = source.url.clone();
    let exec = Scheduler::new(q.clone(), 1, move |_| {
        let url = url.clone();
        async move { Some(url) }
    });
    let dir_text = dir.path().to_str().unwrap().to_owned();
    let queued = exec
        .batch(
            &[("f4".into(), "movie.bin".into(), PART_BYTES as i64)],
            &dir_text,
            "rename",
        )
        .unwrap();
    let id = queued["taskIds"][0].as_str().unwrap().to_owned();
    timeout(Duration::from_secs(5), async {
        loop {
            if q.snapshot()[&id]["status"] == "downloading" {
                return;
            }
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let target = dir.path().join("movie.bin");
    fs::write(&target, b"GOOD").unwrap();
    let conflict = wait(&q, &id, "failed").await;
    assert_eq!(conflict["errorCode"], json!("LOCAL_TARGET_CONFLICT"));
    assert!(
        conflict["error"]
            .as_str()
            .unwrap()
            .contains("目标文件已存在")
    );
    assert_eq!(fs::read(&target).unwrap(), b"GOOD");
    let parts = part_files(dir.path());
    assert_eq!(parts.len(), 1, "verified part stays for explicit retry");
    assert_eq!(fs::read(&target).unwrap(), b"GOOD");

    // Temp identity is part of the resume contract: replacing the `.part`
    // out of band must stop the retry before any write or publish.
    fs::write(&parts[0], b"tampered").unwrap();
    fs::remove_file(&target).unwrap();
    assert!(exec.retry(&id));
    let tampered = wait(&q, &id, "failed").await;
    assert_eq!(tampered["errorCode"], json!("LOCAL_TEMP_CONFLICT"));
    assert!(!target.exists());
}

#[test]
fn no_link_publication_preserves_intent_identity_without_overwrite() {
    let dir = tempfile::tempdir().unwrap();
    let part = dir.path().join("part");
    let target = dir.path().join("target");
    fs::write(&part, b"verified").unwrap();
    let receipt = Receipt::capture(&part).unwrap();
    fs::write(&target, b"competitor").unwrap();
    assert_eq!(
        move_exclusive(&part, &target).unwrap_err().kind(),
        io::ErrorKind::AlreadyExists
    );
    assert_eq!(fs::read(&target).unwrap(), b"competitor");
    assert!(receipt.matches(&part));
    fs::remove_file(&target).unwrap();
    move_exclusive(&part, &target).unwrap();
    assert!(
        receipt.matches(&target),
        "publish intent must identify the delivered inode"
    );
}

#[test]
fn cancel_serializes_only_changed_queue_rows_and_restores_exact_snapshot() {
    let dir = tempfile::tempdir().unwrap();
    let store = dir.path().join("queue.json");
    let q = Arc::new(TransferQueue::open(store.clone()));
    let exec = Scheduler::unavailable(q.clone(), 1);
    exec.lock()
        .active
        .insert("occupied".into(), CancellationToken::new());
    let items: Vec<_> = (0..100)
        .map(|i| (i.to_string(), format!("{i}.bin"), 1))
        .collect();
    exec.batch(&items, dir.path().to_str().unwrap(), "rename")
        .unwrap();
    let id = exec.lock().tasks.keys().next().unwrap().clone();
    crate::transfers::ENCODED_ROWS.with(|n| n.set(0));
    assert!(exec.cancel(&id));
    assert_eq!(crate::transfers::ENCODED_ROWS.with(|n| n.get()), 1);
    let cached: Value = serde_json::from_slice(&fs::read(&store).unwrap()).unwrap();
    assert!(exec.lock().commit());
    assert_eq!(
        cached,
        serde_json::from_slice::<Value>(&fs::read(&store).unwrap()).unwrap()
    );
    assert_eq!(
        TransferQueue::open(store).snapshot()[&id]["status"],
        "cancelled"
    );
}

#[test]
#[ignore = "isolated durable batch timing"]
fn measure_batch_index_and_store() {
    for n in [100, 1000, 10000] {
        for same in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let store = dir.path().join("queue.json");
            let q = Arc::new(TransferQueue::open(store.clone()));
            let exec = Scheduler::unavailable(q.clone(), 1);
            // Keep all dispatch slots busy to isolate reservations and one durable commit.
            exec.lock()
                .active
                .insert("occupied".into(), CancellationToken::new());
            let items: Vec<_> = (0..n)
                .map(|i| {
                    (
                        i.to_string(),
                        if same {
                            "same.bin".into()
                        } else {
                            format!("{i}.bin")
                        },
                        1,
                    )
                })
                .collect();
            let start = std::time::Instant::now();
            let out = exec
                .batch(&items, dir.path().to_str().unwrap(), "rename")
                .unwrap();
            let elapsed = start.elapsed();
            let bytes = fs::metadata(&store).unwrap().len();
            eprintln!("n={n} same={same} elapsed={elapsed:?} store_bytes={bytes}");
            assert_eq!(out["queuedCount"], n);
            assert_eq!(q.snapshot().as_object().unwrap().len(), n as usize);
            assert!(
                !fs::read(&store).unwrap().contains(&b'\n'),
                "pretty snapshot amplifies commits"
            );
        }
    }
}

#[test]
#[ignore = "isolated concurrent durable queue latency probe"]
fn measure_concurrent_cancel_and_summary() {
    for (n, delay_ms) in [(100, 0), (1000, 0), (10000, 0), (10000, 20)] {
        crate::transfers::SYNC_DELAY.with(|v| v.set(Duration::from_millis(delay_ms)));
        let dir = tempfile::tempdir().unwrap();
        let store = dir.path().join("queue.json");
        let q = Arc::new(TransferQueue::open(store.clone()));
        let exec = Scheduler::unavailable(q, 1);
        exec.lock()
            .active
            .insert("occupied".into(), CancellationToken::new());
        let items: Vec<_> = (0..n)
            .map(|i| (i.to_string(), format!("{i}.bin"), 1))
            .collect();
        exec.batch(&items, dir.path().to_str().unwrap(), "rename")
            .unwrap();
        let raw: Value = serde_json::from_slice(&fs::read(&store).unwrap()).unwrap();
        let pretty = serde_json::to_vec_pretty(&raw).unwrap().len();
        let ids: Vec<_> = exec.lock().tasks.keys().take(100).cloned().collect();
        let reader = exec.clone();
        let handle = std::thread::spawn(move || {
            let mut latencies = Vec::new();
            for _ in 0..100 {
                let start = Instant::now();
                let _ = reader.badge_summary(&Map::new(), &Map::new(), 1.0);
                latencies.push(start.elapsed());
                std::thread::yield_now();
            }
            latencies.sort_unstable();
            latencies[98]
        });
        let mut latency = Vec::new();
        let mut written = 0;
        let start = Instant::now();
        for id in &ids {
            let at = Instant::now();
            assert!(exec.cancel(id));
            latency.push(at.elapsed());
            written += fs::metadata(&store).unwrap().len();
        }
        let seconds = start.elapsed().as_secs_f64();
        let summary = handle.join().unwrap();
        latency.sort_unstable();
        eprintln!(
            "n={n} delay_ms={delay_ms} cancel_p99={:?} summary_p99={summary:?} commits_per_s={:.2} mean_bytes={} pretty={pretty}",
            latency[98],
            100.0 / seconds,
            written / 100
        );
        let restored = TransferQueue::open(store).snapshot();
        assert!(ids.iter().all(|id| restored[id]["status"] == "cancelled"));
        crate::transfers::SYNC_DELAY.with(|v| v.set(Duration::ZERO));
    }
}

fn batch_item(fid: &str, name: &str, res_type: i64) -> BatchItem {
    BatchItem {
        file_id: fid.into(),
        file_name: name.into(),
        res_type,
        file_size: 8,
    }
}

fn cloud_child(fid: &str, name: &str, res_type: i64) -> Value {
    json!({"fileId": fid, "fileName": name, "resType": res_type, "fileSize": 8})
}

fn fake_lister(
    folders: std::collections::HashMap<String, Vec<Value>>,
    calls: Arc<Mutex<Vec<String>>>,
) -> impl Fn(String) -> std::future::Ready<Result<Vec<Value>, String>> + Send + Sync + 'static {
    move |folder_id: String| {
        calls.lock().unwrap().push(folder_id.clone());
        std::future::ready(Ok(folders.get(&folder_id).cloned().unwrap_or_default()))
    }
}

fn task_paths(queue: &TransferQueue) -> Vec<String> {
    let snapshot = queue.snapshot();
    let mut paths: Vec<String> = snapshot
        .as_object()
        .unwrap()
        .values()
        .filter_map(|task| task["path"].as_str().map(str::to_owned))
        .collect();
    paths.sort();
    paths
}

#[tokio::test]
async fn batch_folder_single_mixed_and_nested_builds_relative_paths() {
    let queue = Arc::new(TransferQueue::new());
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().to_str().unwrap().replace('\\', "/");
    let calls = Arc::new(Mutex::new(Vec::new()));
    let mut folders = std::collections::HashMap::new();
    folders.insert(
        "dir-1".to_owned(),
        vec![
            cloud_child("f-a", "a.bin", 1),
            cloud_child("sub-1", "Sub", 2),
            cloud_child("safe-1", "保险箱", 2),
        ],
    );
    folders.insert("sub-1".to_owned(), vec![cloud_child("f-b", "b.bin", 1)]);
    let exec = Scheduler::unavailable(queue.clone(), 2)
        .with_folder_lister(fake_lister(folders, calls.clone()));
    let result = exec
        .batch_download(
            &[
                batch_item("dir-1", "Movies:2024", 2),
                batch_item("direct-1", "top.bin", 1),
                batch_item("safe-root", "保险箱", 2),
            ],
            &base,
            "overwrite",
        )
        .await
        .unwrap();
    assert_eq!(result["success"], json!(true));
    assert_eq!(result["queuedCount"], json!(3));
    assert_eq!(result["skippedCount"], json!(0));
    assert_eq!(result["expandingFolders"], json!(false));
    assert_eq!(result["taskIds"].as_array().unwrap().len(), 3);
    assert_eq!(
        *calls.lock().unwrap(),
        vec!["dir-1".to_owned(), "sub-1".to_owned()],
        "保险箱 must never be listed"
    );
    assert_eq!(
        task_paths(&queue),
        vec![
            format!("{base}/Movies_2024/Sub/b.bin"),
            format!("{base}/Movies_2024/a.bin"),
            format!("{base}/top.bin"),
        ]
    );
}

#[tokio::test]
async fn batch_folder_empty_and_illegal_names_never_escape_target() {
    let queue = Arc::new(TransferQueue::new());
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().to_str().unwrap().replace('\\', "/");
    let calls = Arc::new(Mutex::new(Vec::new()));
    let mut folders = std::collections::HashMap::new();
    folders.insert(
        "dir-1".to_owned(),
        vec![
            cloud_child("e1", "", 1),
            cloud_child("e2", "   ", 1),
            cloud_child("e3", "..", 1),
            cloud_child("e4", "../escape.bin", 1),
            cloud_child("e5", "a/b.bin", 1),
            cloud_child("d1", ".", 2),
            cloud_child("d2", "..", 2),
            cloud_child("d3", "bad/sub", 2),
            cloud_child("ok", "good.bin", 1),
            cloud_child("safe", "保险箱", 2),
            cloud_child("weird", "剧集:2024", 2),
        ],
    );
    folders.insert("weird".to_owned(), vec![cloud_child("w1", "inside.mkv", 1)]);
    let exec =
        Scheduler::unavailable(queue.clone(), 2).with_folder_lister(fake_lister(folders, calls));
    let result = exec
        .batch_download(&[batch_item("dir-1", "Root", 2)], &base, "overwrite")
        .await
        .unwrap();
    assert_eq!(result["queuedCount"], json!(2));
    assert_eq!(
        task_paths(&queue),
        vec![
            format!("{base}/Root/good.bin"),
            format!("{base}/Root/剧集_2024/inside.mkv"),
        ]
    );
    for path in task_paths(&queue) {
        assert!(path.starts_with(&format!("{base}/Root/")));
        assert!(!path.contains("/../") && !path.contains("escape"));
    }

    // An empty selected folder queues nothing and is not reported as expanding.
    let empty_queue = Arc::new(TransferQueue::new());
    let calls = Arc::new(Mutex::new(Vec::new()));
    let exec = Scheduler::unavailable(empty_queue.clone(), 1)
        .with_folder_lister(fake_lister(std::collections::HashMap::new(), calls));
    let empty = exec
        .batch_download(&[batch_item("empty", "Empty", 2)], &base, "skip")
        .await
        .unwrap();
    assert_eq!(
        empty,
        json!({
            "success": true,
            "queuedCount": 0,
            "skippedCount": 0,
            "taskIds": [],
            "expandingFolders": false
        })
    );
    assert!(empty_queue.snapshot().as_object().unwrap().is_empty());
}

#[tokio::test]
async fn batch_folder_conflict_policies_apply_skip_rename_overwrite_and_protection() {
    for (policy, expect_queued, expect_skipped, expect_name, expect_protected) in [
        ("skip", 0, 1, "", false),
        ("rename", 1, 0, "exists (1).bin", true),
        ("overwrite", 1, 0, "exists.bin", false),
    ] {
        let queue = Arc::new(TransferQueue::new());
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().to_str().unwrap().replace('\\', "/");
        let root = dir.path().join("Root");
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("exists.bin"), b"old-content").unwrap();
        let calls = Arc::new(Mutex::new(Vec::new()));
        let mut folders = std::collections::HashMap::new();
        folders.insert("dir-1".to_owned(), vec![cloud_child("f1", "exists.bin", 1)]);
        let exec = Scheduler::unavailable(queue.clone(), 1)
            .with_folder_lister(fake_lister(folders, calls));
        let result = exec
            .batch_download(&[batch_item("dir-1", "Root", 2)], &base, policy)
            .await
            .unwrap();
        assert_eq!(
            result["queuedCount"],
            json!(expect_queued),
            "policy {policy}"
        );
        assert_eq!(
            result["skippedCount"],
            json!(expect_skipped),
            "policy {policy}"
        );
        assert_eq!(fs::read(root.join("exists.bin")).unwrap(), b"old-content");
        if expect_name.is_empty() {
            assert_eq!(result["taskIds"], json!([]));
            assert!(queue.snapshot().as_object().unwrap().is_empty());
            continue;
        }
        let id = result["taskIds"][0].as_str().unwrap().to_owned();
        let snapshot = queue.snapshot();
        assert_eq!(
            snapshot[&id]["fileName"],
            json!(expect_name),
            "policy {policy}"
        );
        assert_eq!(
            snapshot[&id]["path"],
            json!(format!("{base}/Root/{expect_name}"))
        );
        let state = queue.state.lock().unwrap();
        assert_eq!(
            state.protected.contains(&id),
            expect_protected,
            "policy {policy}"
        );
    }
}

#[tokio::test]
async fn batch_folder_deep_tree_atomic_one_visit_per_folder() {
    let queue = Arc::new(TransferQueue::new());
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().to_str().unwrap().replace('\\', "/");
    let calls = Arc::new(Mutex::new(Vec::new()));
    let mut folders = std::collections::HashMap::new();
    let mut root_children = Vec::new();
    for index in 0..6 {
        let folder_id = format!("sub-{index}");
        root_children.push(cloud_child(&folder_id, &format!("Sub{index}"), 2));
        folders.insert(
            folder_id,
            vec![cloud_child(
                &format!("file-{index}"),
                &format!("file{index}.bin"),
                1,
            )],
        );
    }
    // A malformed cloud listing that points back at its own root must not loop.
    folders
        .get_mut("sub-5")
        .unwrap()
        .push(cloud_child("root", "Root", 2));
    folders.insert("root".to_owned(), root_children);
    let exec = Scheduler::unavailable(queue.clone(), 1)
        .with_folder_lister(fake_lister(folders, calls.clone()));
    let result = exec
        .batch_download(&[batch_item("root", "Root", 2)], &base, "overwrite")
        .await
        .unwrap();
    // D87-6: all six are committed before returning, not four plus a detached producer.
    assert_eq!(result["expandingFolders"], json!(false));
    assert_eq!(result["queuedCount"], json!(6));
    assert_eq!(queue.snapshot().as_object().unwrap().len(), 6);
    timeout(Duration::from_secs(3), async {
        loop {
            if queue.snapshot().as_object().unwrap().len() == 6 {
                return;
            }
            sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    let snapshot = queue.snapshot();
    let names: std::collections::HashSet<String> = snapshot
        .as_object()
        .unwrap()
        .values()
        .map(|task| task["fileName"].as_str().unwrap().to_owned())
        .collect();
    for index in 0..6 {
        assert!(names.contains(&format!("file{index}.bin")));
    }
    let paths = task_paths(&queue);
    assert!(paths.contains(&format!("{base}/Root/Sub4/file4.bin")));
    assert!(paths.contains(&format!("{base}/Root/Sub5/file5.bin")));
    assert_eq!(
        calls
            .lock()
            .unwrap()
            .iter()
            .filter(|id| *id == "root")
            .count(),
        1,
        "root folder is listed exactly once even with a cycle back to it"
    );
    assert_eq!(
        calls
            .lock()
            .unwrap()
            .iter()
            .filter(|id| *id == "sub-5")
            .count(),
        1
    );
}

#[tokio::test]
async fn batch_folder_errors_duplicates_and_missing_lister_are_explicit() {
    // Duplicate selections and repeated folder listings reuse the live task.
    let queue = Arc::new(TransferQueue::new());
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().to_str().unwrap().replace('\\', "/");
    let calls = Arc::new(Mutex::new(Vec::new()));
    let mut folders = std::collections::HashMap::new();
    folders.insert("folder".to_owned(), vec![cloud_child("f1", "one.bin", 1)]);
    let exec = Scheduler::new(queue.clone(), 1, |_| async {
        std::future::pending::<Option<String>>().await
    })
    .with_folder_lister(fake_lister(folders, calls));
    let first = exec
        .batch_download(&[batch_item("folder", "Pack", 2)], &base, "overwrite")
        .await
        .unwrap();
    let second = exec
        .batch_download(&[batch_item("folder", "Pack", 2)], &base, "overwrite")
        .await
        .unwrap();
    assert_eq!(first["taskIds"], second["taskIds"]);
    assert_eq!(queue.snapshot().as_object().unwrap().len(), 1);

    // D87-6: listing failure must reject the entire batch instead of false success.
    let valid = exec;
    let queue = Arc::new(TransferQueue::new());
    let exec = Scheduler::unavailable(queue.clone(), 1)
        .with_folder_lister(|_| async { Err("listing failed".to_owned()) });
    let failed = exec
        .batch_download(&[batch_item("bad", "Bad", 2)], &base, "skip")
        .await;
    assert_eq!(failed, Err("列举下载目录失败，整批未提交"));
    assert!(queue.snapshot().as_object().unwrap().is_empty());

    // Folder items without an authenticated cloud client fail explicitly,
    // while the single-file path remains unchanged.
    let no_client = Scheduler::unavailable(Arc::new(TransferQueue::new()), 1);
    assert_eq!(
        no_client
            .batch_download(&[batch_item("folder", "Pack", 2)], &base, "skip")
            .await,
        Err("云端客户端不可用")
    );
    let files_only = no_client
        .batch_download(&[batch_item("f1", "one.bin", 1)], &base, "overwrite")
        .await
        .unwrap();
    assert_eq!(files_only["queuedCount"], json!(1));
    assert_eq!(files_only["expandingFolders"], json!(false));
    // D46/G-03R: an unknown conflict policy behaves like `overwrite`.
    assert!(
        valid
            .batch_download(&[batch_item("folder", "Pack", 2)], &base, "bogus")
            .await
            .is_ok()
    );
}

#[tokio::test]
async fn batch_folder_tasks_download_and_persist_in_nested_dirs() {
    let dir = tempfile::tempdir().unwrap();
    let store = dir.path().join("transfer_queue.json");
    let out = dir.path().join("downloads");
    fs::create_dir_all(&out).unwrap();
    let out_text = out.to_str().unwrap().replace('\\', "/");
    let url = source().await;
    let queue = Arc::new(TransferQueue::open(store.clone()));
    let calls = Arc::new(Mutex::new(Vec::new()));
    let mut folders = std::collections::HashMap::new();
    folders.insert(
        "folder".to_owned(),
        vec![cloud_child("f1", "nested.bin", 1)],
    );
    folders.get_mut("folder").unwrap()[0]["fileSize"] = json!(1048576);
    let resolve_url = url.clone();
    let exec = Scheduler::new(queue.clone(), 1, move |_| {
        let url = resolve_url.clone();
        async move { Some(url) }
    })
    .with_folder_lister(fake_lister(folders, calls));
    let result = exec
        .batch_download(&[batch_item("folder", "Pack", 2)], &out_text, "overwrite")
        .await
        .unwrap();
    let id = result["taskIds"][0].as_str().unwrap().to_owned();
    let completed = wait(&queue, &id, "completed").await;
    assert_eq!(completed["percent"], json!(100));
    assert_eq!(
        completed["path"],
        json!(format!("{out_text}/Pack/nested.bin"))
    );
    assert_eq!(
        fs::metadata(out.join("Pack").join("nested.bin"))
            .unwrap()
            .len(),
        1048576
    );
    let persisted = fs::read_to_string(&store).unwrap();
    assert!(persisted.contains(&id));

    // Reopening the durable store keeps the completed delivery (receipt still matches).
    let reopened = TransferQueue::open(store);
    assert_eq!(reopened.snapshot()[&id]["status"], json!("completed"));
    assert_eq!(reopened.snapshot()[&id]["path"], completed["path"]);
}

#[tokio::test]
async fn d46_terminal_clear_retry_delete_boundaries_and_aria2_rename() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().to_str().unwrap().replace('\\', "/");
    let queue = Arc::new(TransferQueue::new());
    // Cancelled via legacy-style cancel-all.
    let cancelled = queue.enqueue("c1", "cancel.bin", &base, 1);
    let exec = Scheduler::unavailable(queue.clone(), 1);
    assert_eq!(exec.cancel_all(), 1);

    // Failed tasks (no cloud resolver) plus a pre-existing target and its
    // `.aria2` control file to prove the delete boundary.
    let target = dir.path().join("half.bin");
    fs::write(&target, b"KEEP").unwrap();
    fs::write(dir.path().join("half.bin.aria2"), b"ctrl").unwrap();
    let failed = exec.enqueue("f1", "half.bin", &base, 1);
    let failed2 = exec.enqueue("f2", "second.bin", &base, 1);
    for _ in 0..200 {
        let snap = queue.snapshot();
        if snap[&failed]["status"] == "failed" && snap[&failed2]["status"] == "failed" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(queue.snapshot()[&cancelled]["status"], json!("cancelled"));
    assert_eq!(queue.snapshot()[&failed]["status"], json!("failed"));

    // G-08: retry accepts terminal failed/cancelled tasks, not unknown ids.
    assert!(!exec.retry("missing"));
    assert!(exec.retry(&cancelled));
    // Wait for the retry to fail again (no cloud resolver available).
    for _ in 0..200 {
        if queue.snapshot()[&cancelled]["status"] == "failed" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(queue.snapshot()[&cancelled]["status"], json!("failed"));

    // G-07: failed task with deleteFile removes only managed artifacts, never
    // the pre-existing target.
    let removed = exec.remove(Some(&failed), true);
    assert_eq!(removed["deleted"], json!(true));
    assert_eq!(removed["fileDeleted"], json!(true), "{removed}");
    assert!(!dir.path().join("half.bin.aria2").exists());
    assert!(target.exists(), "pre-existing target must be preserved");

    // G-04: clear-completed removes failed + cancelled too.
    let cleared = exec.remove(None, false);
    assert_eq!(cleared["cleared"], json!(2), "{cleared}");
    assert!(queue.snapshot().as_object().unwrap().is_empty());

    // D91: an explicit delete can remove a queued/getting_url/downloading task;
    // clear-completed (id None) still never selects an active task.
    let queue2 = Arc::new(TransferQueue::new());
    let active = queue2.enqueue("a1", "active.bin", &base, 1);
    let live = Scheduler::new(queue2.clone(), 1, |_| async {
        std::future::pending::<Option<String>>().await
    });
    assert_eq!(
        live.remove(None, false)["cleared"],
        json!(0),
        "clear-completed must not select an active task"
    );
    let removed = live.remove(Some(&active), false);
    assert_eq!(removed["success"], json!(true));
    assert_eq!(removed["deleted"], json!(true));
    assert_eq!(removed["cleared"], json!(1), "{removed}");
    assert!(queue2.snapshot().get(active.as_str()).is_none());
    d58_wait_inactive(&live).await;
}

#[tokio::test]
async fn d46_batch_rename_uses_splitext_and_rejects_unverified_aria2() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().to_str().unwrap().replace('\\', "/");
    fs::write(dir.path().join("a.tar.gz"), b"x").unwrap();
    let queue = Arc::new(TransferQueue::new());
    let exec = Scheduler::unavailable(queue.clone(), 1);
    let out = exec
        .batch_download(&[batch_item("id1", "a.tar.gz", 1)], &base, "rename")
        .await
        .unwrap();
    assert_eq!(out["queuedCount"], json!(1));
    let id = out["taskIds"][0].as_str().unwrap();
    assert_eq!(
        queue.snapshot()[id]["fileName"],
        json!("a.tar (1).gz"),
        "python os.path.splitext separates only the last extension"
    );

    // D87-8: a fake control file cannot grant overwrite permission.
    fs::write(dir.path().join("b.bin"), b"x").unwrap();
    fs::write(dir.path().join("b.bin.aria2"), b"ctrl").unwrap();
    let out = exec
        .batch_download(&[batch_item("id2", "b.bin", 1)], &base, "skip")
        .await;
    assert!(out.unwrap_err().contains(".aria2"));
    assert_eq!(queue.snapshot().as_object().unwrap().len(), 1);
    assert_eq!(fs::read(dir.path().join("b.bin")).unwrap(), b"x");

    // Without the control file the same skip policy skips.
    fs::write(dir.path().join("c.bin"), b"x").unwrap();
    let out = exec
        .batch_download(&[batch_item("id3", "c.bin", 1)], &base, "skip")
        .await
        .unwrap();
    assert_eq!(out["queuedCount"], json!(0), "{out}");
    assert_eq!(out["skippedCount"], json!(1), "{out}");
}

#[tokio::test]
async fn d46_download_and_transfer_events_are_logged() {
    let dir = tempfile::tempdir().unwrap();
    let logs = guangyapan_hash::local_admin::LogStore::new();
    let queue = Arc::new(TransferQueue::new());
    let exec = Scheduler::new(queue.clone(), 1, |_| async {
        std::future::pending::<Option<String>>().await
    })
    .with_logs(logs.clone());
    let base = dir.path().to_str().unwrap().replace('\\', "/");
    let id = exec.enqueue("f1", "movie.bin", &base, 1);
    let _ = exec.cancel(&id);
    assert!(exec.retry(&id), "cancelled terminal tasks are retryable");
    let entries = logs.get_logs(Some("download"), None, None, 100, 0);
    let messages: Vec<String> = entries["logs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["message"].as_str().unwrap().to_string())
        .collect();
    assert!(
        messages
            .iter()
            .any(|m| m.contains("开始下载任务") || m.contains("添加")),
        "{messages:?}"
    );
    assert!(messages.iter().any(|m| m.contains("取消")), "{messages:?}");
    assert!(
        messages.iter().any(|m| m.contains("重试下载任务")),
        "{messages:?}"
    );
    // Never log secrets or signed URLs.
    let exported = logs.export_text();
    assert!(!exported.contains("http://"));
    assert!(!exported.contains("access_token"));
}

#[tokio::test]
async fn download_limit_provider_limits_single_task_and_zero_lifts_mid_run() {
    use std::sync::atomic::{AtomicU64, Ordering};
    let q = Arc::new(TransferQueue::new());
    let dir = tempfile::tempdir().unwrap();
    let url = source().await;
    let kbps = Arc::new(AtomicU64::new(64));
    let read = kbps.clone();
    let exec = Scheduler::new(q.clone(), 1, move |_| {
        let url = url.clone();
        async move { Some(url) }
    })
    .with_download_limit_provider(move || {
        let value = read.load(Ordering::Relaxed);
        (value > 0).then_some(value * 1024)
    });
    let start = std::time::Instant::now();
    let id = exec.enqueue("f", "movie", dir.path().to_str().unwrap(), 1048576);
    wait(&q, &id, "downloading").await;
    sleep(Duration::from_millis(350)).await;
    // 64 KiB/s would need ~15s; saving 0 must lift the shared limiter promptly.
    kbps.store(0, Ordering::Relaxed);
    let done = wait(&q, &id, "completed").await;
    assert_eq!(done["percent"], 100);
    assert!(
        start.elapsed() < Duration::from_secs(4),
        "setting limit to 0 did not apply promptly: {:?}",
        start.elapsed()
    );
    assert_eq!(
        fs::read(dir.path().join("movie")).unwrap(),
        vec![7; 1048576]
    );
}

#[tokio::test]
async fn download_limit_provider_lowering_mid_run_slows_active_task() {
    use std::sync::atomic::{AtomicU64, Ordering};
    let q = Arc::new(TransferQueue::new());
    let dir = tempfile::tempdir().unwrap();
    let url = source().await;
    let kbps = Arc::new(AtomicU64::new(0));
    let read = kbps.clone();
    let exec = Scheduler::new(q.clone(), 1, move |_| {
        let url = url.clone();
        async move { Some(url) }
    })
    .with_download_limit_provider(move || {
        let value = read.load(Ordering::Relaxed);
        (value > 0).then_some(value * 1024)
    });
    let start = std::time::Instant::now();
    let id = exec.enqueue("f", "movie", dir.path().to_str().unwrap(), 1048576);
    wait(&q, &id, "downloading").await;
    sleep(Duration::from_millis(150)).await;
    kbps.store(256, Ordering::Relaxed); // lower to 256 KiB/s mid-transfer
    let done = wait(&q, &id, "completed").await;
    assert_eq!(done["percent"], 100);
    assert!(
        start.elapsed() >= Duration::from_millis(1200),
        "lowered limit was not applied to running task: {:?}",
        start.elapsed()
    );
    assert_eq!(
        fs::read(dir.path().join("movie")).unwrap(),
        vec![7; 1048576]
    );
}

#[tokio::test]
async fn download_limit_provider_is_shared_across_concurrent_tasks() {
    use std::sync::atomic::{AtomicU64, Ordering};
    let q = Arc::new(TransferQueue::new());
    let dir = tempfile::tempdir().unwrap();
    let url = source().await;
    let kbps = Arc::new(AtomicU64::new(512)); // 512 KiB/s total across tasks
    let read = kbps.clone();
    let exec = Scheduler::new(q.clone(), 2, move |_| {
        let url = url.clone();
        async move { Some(url) }
    })
    .with_download_limit_provider(move || {
        let value = read.load(Ordering::Relaxed);
        (value > 0).then_some(value * 1024)
    });
    let start = std::time::Instant::now();
    let a = exec.enqueue("a", "a", dir.path().to_str().unwrap(), 1048576);
    let b = exec.enqueue("b", "b", dir.path().to_str().unwrap(), 1048576);
    wait(&q, &a, "completed").await;
    wait(&q, &b, "completed").await;
    assert!(
        start.elapsed() >= Duration::from_secs(2),
        "concurrent tasks were not capped by the shared aggregate limit: {:?}",
        start.elapsed()
    );
    assert_eq!(fs::read(dir.path().join("a")).unwrap(), vec![7; 1048576]);
    assert_eq!(fs::read(dir.path().join("b")).unwrap(), vec![7; 1048576]);
}

#[tokio::test]
async fn cancel_while_waiting_for_download_limit_is_prompt() {
    use std::sync::atomic::{AtomicU64, Ordering};
    let q = Arc::new(TransferQueue::new());
    let dir = tempfile::tempdir().unwrap();
    let url = source().await;
    let kbps = Arc::new(AtomicU64::new(16)); // 16 KiB/s
    let read = kbps.clone();
    let exec = Scheduler::new(q.clone(), 1, move |_| {
        let url = url.clone();
        async move { Some(url) }
    })
    .with_download_limit_provider(move || {
        let value = read.load(Ordering::Relaxed);
        (value > 0).then_some(value * 1024)
    });
    let id = exec.enqueue("f", "movie", dir.path().to_str().unwrap(), 1048576);
    wait(&q, &id, "downloading").await;
    sleep(Duration::from_millis(250)).await;
    let cancelled_at = std::time::Instant::now();
    assert!(exec.cancel(&id));
    timeout(Duration::from_secs(2), async {
        loop {
            if exec.lock().active.is_empty() {
                break;
            }
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("download worker stayed stuck behind limiter after cancel");
    assert!(cancelled_at.elapsed() < Duration::from_secs(1));
    assert_eq!(q.snapshot()[&id]["status"], "cancelled");
    assert_eq!(dir.path().read_dir().unwrap().count(), 0);
}

/// Fast loopback source with a configurable size (no artificial pacing); the
/// kernel socket buffers provide backpressure like a real CDN.
async fn fast_source(total: usize) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut request = vec![];
                let mut buf = [0; 512];
                while !request.ends_with(b"\r\n\r\n") {
                    let Ok(n) = socket.read(&mut buf).await else {
                        return;
                    };
                    if n == 0 {
                        return;
                    }
                    request.extend_from_slice(&buf[..n]);
                }
                let s = String::from_utf8(request).unwrap();
                if s.starts_with("HEAD ") {
                    let _ = socket
                        .write_all(b"HTTP/1.1 405 Nope\r\nConnection: close\r\n\r\n")
                        .await;
                    return;
                }
                let header = format!(
                    "HTTP/1.1 200 Test\r\nContent-Length: {total}\r\nConnection: close\r\n\r\n"
                );
                if socket.write_all(header.as_bytes()).await.is_err() {
                    return;
                }
                let block = vec![7u8; 65536];
                let mut sent = 0;
                while sent < total {
                    let n = (total - sent).min(block.len());
                    if socket.write_all(&block[..n]).await.is_err() {
                        return;
                    }
                    sent += n;
                }
            });
        }
    });
    url
}

#[test]
fn speed_meter_window_smooths_deltas_and_never_inflates_resume() {
    let base = Instant::now();
    let resume_from = 100 * 1024 * 1024;
    let mut meter = SpeedMeter::new(resume_from);
    // Nothing is reported before the 0.8 s sample window is due.
    assert_eq!(
        meter.sample_at(resume_from + 4096, base + Duration::from_millis(200)),
        None
    );
    // A resumed prefix is never counted as fresh throughput.
    let first = meter
        .sample_at(resume_from + 500 * 1024, base + Duration::from_secs(1))
        .expect("sample due");
    assert!((first - 500.0 * 1024.0).abs() < 1024.0, "{first}");
    // A short interval keeps the previous value instead of dividing by ~0 s.
    assert_eq!(
        meter.sample_at(resume_from + 900 * 1024, base + Duration::from_millis(1200)),
        None
    );
    // The displayed speed is the sliding-window average, not the latest 1 s
    // delta: (0.5 MiB + 8 MiB) over 2 s = 4.25 MiB/s.
    let second = meter
        .sample_at(
            resume_from + 500 * 1024 + 8 * 1024 * 1024,
            base + Duration::from_secs(2),
        )
        .expect("sample due");
    let expected = (0.5 * 1024.0 * 1024.0 + 8.0 * 1024.0 * 1024.0) / 2.0;
    assert!(
        (second - expected).abs() < 8.0 * 1024.0,
        "{second} vs {expected}"
    );
    // Continuing at the new rate converges to it once older window bytes age out.
    let steady = 8.0 * 1024.0 * 1024.0;
    let mut downloaded = resume_from + 500 * 1024 + 8 * 1024 * 1024;
    let mut last = second;
    for step in 0..10 {
        let at = base + Duration::from_millis(2800 + step * 800);
        downloaded += (steady * 0.8) as u64;
        if let Some(speed) = meter.sample_at(downloaded, at) {
            last = speed;
        }
    }
    assert!(
        (last - steady).abs() < steady * 0.05,
        "window did not converge to the new rate: {last}"
    );
}

#[tokio::test]
async fn d49_task_speed_follows_raised_limit_instead_of_cumulative_average() {
    use std::sync::atomic::{AtomicU64, Ordering};
    // The 5 s smoothing window needs enough runway after the raise to flush
    // the old limit and then show the new rate.
    const TOTAL: i64 = 32 * 1024 * 1024;
    let q = Arc::new(TransferQueue::new());
    let dir = tempfile::tempdir().unwrap();
    let url = fast_source(TOTAL as usize).await;
    let kbps = Arc::new(AtomicU64::new(256)); // 256 KiB/s
    let read = kbps.clone();
    let exec = Scheduler::new(q.clone(), 1, move |_| {
        let url = url.clone();
        async move { Some(url) }
    })
    .with_download_limit_provider(move || {
        let value = read.load(Ordering::Relaxed);
        (value > 0).then_some(value * 1024)
    });
    let id = exec.enqueue("f", "movie", dir.path().to_str().unwrap(), TOTAL);
    wait(&q, &id, "downloading").await;
    sleep(Duration::from_millis(4000)).await;
    let before = q.snapshot()[&id]["speedBytes"].as_f64().unwrap_or(0.0);
    assert!(
        before > 0.0 && before <= 1024.0 * 1024.0,
        "old limit speed was not sampled before raise: {before} B/s"
    );
    let raised_at = std::time::Instant::now();
    kbps.store(4096, Ordering::Relaxed); // 4 MiB/s
    // Poll instead of sampling one instant: CI runners share the loopback and
    // CPU with the rest of the suite. A cumulative average would only show
    // ~2.3 MiB/s here (every byte ever downloaded / ~9 s task lifetime), while
    // the 5 s sliding window converges to the new 4 MiB/s within one window.
    let mut after = 0.0;
    while raised_at.elapsed() < Duration::from_secs(7) {
        let snap = q.snapshot()[&id].clone();
        let speed = snap["speedBytes"].as_f64().unwrap_or(0.0);
        assert!(
            speed <= 64.0 * 1024.0 * 1024.0,
            "task speed implausibly high (first packet/resume inflation): {speed} B/s"
        );
        if speed > after {
            after = speed;
        }
        if after >= 3.0 * 1024.0 * 1024.0 {
            assert!(
                snap["speed"]
                    .as_str()
                    .is_some_and(|text| text.ends_with("/s")),
                "task speed text not updated with the sample: {snap}"
            );
            break;
        }
        sleep(Duration::from_millis(50)).await;
    }
    assert!(
        after >= 3.0 * 1024.0 * 1024.0,
        "task speed lagged after raising the limit: {after} B/s in {:?}",
        raised_at.elapsed()
    );
    let done = wait(&q, &id, "completed").await;
    assert_eq!(done["percent"], 100);
    assert_eq!(done["speed"], json!("完成"));
    assert_eq!(done["speedBytes"], json!(0.0));
    assert_eq!(
        fs::read(dir.path().join("movie")).unwrap(),
        vec![7; TOTAL as usize]
    );
}

#[tokio::test]
async fn d76_task_speed_follows_raised_limit_and_stays_stable() {
    use std::sync::atomic::{AtomicU64, Ordering};
    // D76: a running task limited to 5 MB/s that is raised while running must
    // report the new rate within one 5 s smoothing window, never inflate above
    // the limit and keep the displayed samples tight instead of swinging.
    // 16 MB/s stays far below loopback capacity, so the assertion measures the
    // speed feedback rather than CI CPU contention (the exact 5 -> 50 MB/s
    // throughput contract is covered by `download::d76_tests`). The payload is
    // large enough to flush the old window and still collect steady samples.
    const TOTAL: i64 = 192 * 1024 * 1024;
    const LOW_KBPS: u64 = 5 * 1024;
    const HIGH_KBPS: u64 = 16 * 1024;
    // One full smoothing window plus margin for sampling alignment.
    const SETTLE_SECS: f64 = 6.5;
    let q = Arc::new(TransferQueue::new());
    let dir = tempfile::tempdir().unwrap();
    let url = fast_source(TOTAL as usize).await;
    let kbps = Arc::new(AtomicU64::new(LOW_KBPS));
    let read = kbps.clone();
    let exec = Scheduler::new(q.clone(), 1, move |_| {
        let url = url.clone();
        async move { Some(url) }
    })
    .with_download_limit_provider(move || {
        let value = read.load(Ordering::Relaxed);
        (value > 0).then_some(value * 1024)
    });
    let id = exec.enqueue("f", "movie", dir.path().to_str().unwrap(), TOTAL);
    wait(&q, &id, "downloading").await;
    // Old rate steady: let the full window cover only limited traffic.
    sleep(Duration::from_millis(6000)).await;
    let before = q.snapshot()[&id]["speedBytes"].as_f64().unwrap_or(0.0);
    let low = LOW_KBPS as f64 * 1024.0;
    assert!(
        before >= low * 0.85 && before <= low * 1.10,
        "5 MB/s sample did not hold the low limit: {before} B/s"
    );
    let raised_at = std::time::Instant::now();
    kbps.store(HIGH_KBPS, Ordering::Relaxed);
    let high = HIGH_KBPS as f64 * 1024.0;
    let mut samples: Vec<(f64, f64)> = Vec::new();
    let mut steady_since: Option<f64> = None;
    loop {
        let snap = q.snapshot()[&id].clone();
        let at = raised_at.elapsed().as_secs_f64();
        let speed = snap["speedBytes"].as_f64().unwrap_or(0.0);
        let status = snap["status"].as_str().unwrap_or_default().to_owned();
        if status == "downloading" && speed > 0.0 {
            assert!(
                speed <= high * 1.10,
                "displayed speed {speed} B/s exceeded the configured limit"
            );
            assert_eq!(
                snap["speed"].as_str().unwrap_or_default(),
                crate::transfers::format_speed(speed),
                "speed text and speedBytes diverged: {snap}"
            );
            samples.push((at, speed));
        }
        if status == "completed" {
            steady_since.get_or_insert(at);
            break;
        }
        if at > 25.0 {
            panic!("task did not finish after raising the limit");
        }
        sleep(Duration::from_millis(50)).await;
    }
    let done = wait(&q, &id, "completed").await;
    assert_eq!(done["speed"], json!("完成"));
    assert_eq!(done["speedBytes"], json!(0.0));
    assert_eq!(
        fs::metadata(dir.path().join("movie")).unwrap().len(),
        TOTAL as u64
    );
    // Keep one sample per ~0.8 s update, then ignore the transition window
    // that still contains bytes from the old 5 MB/s limit.
    let mut window_values: Vec<(f64, f64)> = Vec::new();
    let mut prev = 0.0;
    for &(at, speed) in &samples {
        if at - prev >= 0.75 {
            window_values.push((at, speed));
            prev = at;
        }
    }
    let steady: Vec<f64> = window_values
        .iter()
        .filter(|(at, _)| *at >= SETTLE_SECS)
        .map(|&(_, speed)| speed)
        .filter(|speed| *speed > 0.0)
        .collect();
    assert!(
        !steady.is_empty(),
        "no steady post-raise speed sample collected: {window_values:?}"
    );
    let mean = steady.iter().sum::<f64>() / steady.len() as f64;
    assert!(
        (0.93..=1.05).contains(&(mean / high)),
        "post-raise speed mean {mean} B/s is {:.3}x of {high} B/s: {steady:?}",
        mean / high
    );
    let min = steady.iter().copied().fold(f64::INFINITY, f64::min);
    let max = steady.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    assert!(
        min >= high * 0.88 && max <= high * 1.08,
        "post-raise speed samples left the limit band: {steady:?}"
    );
    assert!(
        max - min <= high * 0.15,
        "post-raise speed samples swung by {} B/s: {steady:?}",
        max - min
    );
}

#[tokio::test]
async fn d50_buffer_cap_provider_is_wired_live_and_keeps_limit_and_content() {
    use std::sync::atomic::{AtomicU64, Ordering};
    let q = Arc::new(TransferQueue::new());
    let dir = tempfile::tempdir().unwrap();
    let url = source().await; // 1 MiB in 16 x 64 KiB chunks
    let kbps = Arc::new(AtomicU64::new(512)); // 512 KiB/s
    let read = kbps.clone();
    let cap_kb = Arc::new(AtomicU64::new(8192)); // 8 MiB cap
    let cap_read = cap_kb.clone();
    let exec = Scheduler::new(q.clone(), 1, move |_| {
        let url = url.clone();
        async move { Some(url) }
    })
    .with_download_limit_provider(move || {
        let value = read.load(Ordering::Relaxed);
        (value > 0).then_some(value * 1024)
    })
    .with_download_buffer_cap_provider(move || Some(cap_read.load(Ordering::Relaxed) * 1024));
    let start = std::time::Instant::now();
    let id = exec.enqueue("f", "movie", dir.path().to_str().unwrap(), 1048576);
    wait(&q, &id, "downloading").await;
    sleep(Duration::from_millis(200)).await;
    cap_kb.store(64, Ordering::Relaxed); // shrink the batch cap mid-run
    let done = wait(&q, &id, "completed").await;
    assert_eq!(done["percent"], 100);
    assert!(
        start.elapsed() >= Duration::from_millis(600),
        "buffer cap wiring regressed the shared download limit: {:?}",
        start.elapsed()
    );
    assert_eq!(
        fs::read(dir.path().join("movie")).unwrap(),
        vec![7; 1048576]
    );
}

#[tokio::test]
async fn d50_cancel_while_waiting_with_buffer_cap_provider_is_prompt() {
    use std::sync::atomic::{AtomicU64, Ordering};
    let q = Arc::new(TransferQueue::new());
    let dir = tempfile::tempdir().unwrap();
    let url = source().await;
    let kbps = Arc::new(AtomicU64::new(16)); // 16 KiB/s
    let read = kbps.clone();
    let exec = Scheduler::new(q.clone(), 1, move |_| {
        let url = url.clone();
        async move { Some(url) }
    })
    .with_download_limit_provider(move || {
        let value = read.load(Ordering::Relaxed);
        (value > 0).then_some(value * 1024)
    })
    .with_download_buffer_cap_provider(|| Some(64 * 1024));
    let id = exec.enqueue("f", "movie", dir.path().to_str().unwrap(), 1048576);
    wait(&q, &id, "downloading").await;
    sleep(Duration::from_millis(250)).await;
    let cancelled_at = std::time::Instant::now();
    assert!(exec.cancel(&id));
    timeout(Duration::from_secs(2), async {
        loop {
            if exec.lock().active.is_empty() {
                break;
            }
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("download worker stayed stuck behind limiter after cancel");
    assert!(cancelled_at.elapsed() < Duration::from_secs(1));
    assert_eq!(q.snapshot()[&id]["status"], "cancelled");
    assert_eq!(dir.path().read_dir().unwrap().count(), 0);
}

/// D52 helper: a resolver that only hands out a signed URL after one permit
/// from `gate`, so tests can hold tasks in `getting_url` deterministically.
#[tokio::test]
async fn mixed_batch_short_lane_is_bounded_and_keeps_long_work_running() {
    let dir = tempfile::tempdir().unwrap();
    let q = Arc::new(TransferQueue::new());
    let (exec, _gate, _) = d52_gated_scheduler(q.clone(), 3, source().await);
    let mut items: Vec<_> = (0..3)
        .map(|i| (format!("large{i}"), format!("large{i}"), 1 << 30))
        .collect();
    items.extend((0..150).map(|i| (format!("small{i}"), format!("small{i}"), 1024)));
    let batch = exec
        .batch(&items, dir.path().to_str().unwrap(), "overwrite")
        .unwrap();
    let ids = batch["taskIds"].as_array().unwrap();
    let snap = q.snapshot();
    let started = |i: usize| snap[ids[i].as_str().unwrap()]["status"] != "pending";
    assert!(started(0) && started(1) && !started(2) && started(3));
    // Model a saturated short lane by retiring one reservation at a time.
    for id in ids.iter().take(131).skip(3) {
        exec.lock().active.remove(id.as_str().unwrap());
        exec.schedule();
    }
    assert_eq!(
        exec.lock().tasks[ids[2].as_str().unwrap()]["status"],
        "getting_url"
    );
}

fn d52_gated_scheduler(
    q: Arc<TransferQueue>,
    slots: usize,
    url: String,
) -> (
    Scheduler,
    Arc<tokio::sync::Semaphore>,
    Arc<std::sync::atomic::AtomicUsize>,
) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    let resolve_gate = gate.clone();
    let resolved = Arc::new(AtomicUsize::new(0));
    let resolve_count = resolved.clone();
    let exec = Scheduler::new(q, slots, move |_| {
        let gate = resolve_gate.clone();
        let url = url.clone();
        let count = resolve_count.clone();
        async move {
            let permit = gate.acquire_owned().await.ok()?;
            permit.forget();
            count.fetch_add(1, Ordering::SeqCst);
            Some(url.clone())
        }
    });
    (exec, gate, resolved)
}

async fn d52_wait_counts(q: &TransferQueue, active: usize, pending: usize) {
    timeout(Duration::from_secs(10), async {
        loop {
            let snapshot = q.snapshot();
            let rows = snapshot.as_object().unwrap();
            let current_active = rows
                .values()
                .filter(|t| matches!(t["status"].as_str(), Some("getting_url" | "downloading")))
                .count();
            let current_pending = rows.values().filter(|t| t["status"] == "pending").count();
            if current_active == active && current_pending == pending {
                return;
            }
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| {
        panic!(
            "expected active={active} pending={pending}, snapshot={}",
            q.snapshot()
        )
    });
}

#[test]
fn d52_dynamic_slots_clamp_to_configured_range() {
    let exec = Scheduler::unavailable(Arc::new(TransferQueue::new()), 0);
    assert_eq!(exec.max_concurrent(), 1);
    assert_eq!(exec.set_max_concurrent(999), 16);
    assert_eq!(exec.max_concurrent(), 16);
    assert_eq!(exec.set_max_concurrent(0), 1);
    assert_eq!(exec.max_concurrent(), 1);
}

#[tokio::test]
async fn d52_raise_slots_refills_fifo_immediately_and_repeated_updates_are_idempotent() {
    use std::sync::atomic::Ordering;
    let q = Arc::new(TransferQueue::new());
    let dir = tempfile::tempdir().unwrap();
    let url = fast_source(8).await;
    let (exec, gate, resolved) = d52_gated_scheduler(q.clone(), 2, url);
    assert_eq!(exec.max_concurrent(), 2);
    let ids: Vec<_> = (0..5)
        .map(|i| {
            exec.enqueue(
                &format!("f{i}"),
                &format!("f{i}"),
                dir.path().to_str().unwrap(),
                8,
            )
        })
        .collect();
    d52_wait_counts(&q, 2, 3).await;
    let snapshot = q.snapshot();
    assert_eq!(snapshot[&ids[0]]["status"], json!("getting_url"));
    assert_eq!(snapshot[&ids[1]]["status"], json!("getting_url"));
    assert_eq!(snapshot[&ids[2]]["status"], json!("pending"));
    assert_eq!(resolved.load(Ordering::SeqCst), 0);

    // Screenshot scenario: settings raised 2 -> 5 while tasks wait in FIFO.
    assert_eq!(exec.set_max_concurrent(5), 5);
    d52_wait_counts(&q, 5, 0).await;
    assert_eq!(q.snapshot().as_object().unwrap().len(), 5);

    // Repeated updates and an explicit reschedule never duplicate tasks/starts.
    exec.set_max_concurrent(5);
    exec.reschedule();
    exec.set_max_concurrent(5);
    sleep(Duration::from_millis(80)).await;
    assert_eq!(q.snapshot().as_object().unwrap().len(), 5);
    assert_eq!(resolved.load(Ordering::SeqCst), 0);
    d52_wait_counts(&q, 5, 0).await;

    // Lowering the limit keeps every active task alive.
    assert_eq!(exec.set_max_concurrent(2), 2);
    sleep(Duration::from_millis(50)).await;
    for id in &ids {
        let status = q.snapshot()[id]["status"].as_str().unwrap().to_owned();
        assert!(
            matches!(status.as_str(), "getting_url" | "downloading"),
            "lowering slots changed active task {id} to {status}"
        );
    }
    d52_wait_counts(&q, 5, 0).await;

    gate.add_permits(5);
    for id in &ids {
        wait(&q, id, "completed").await;
    }
    for i in 0..5 {
        assert_eq!(
            fs::read(dir.path().join(format!("f{i}"))).unwrap(),
            vec![7; 8]
        );
    }
}

#[tokio::test]
async fn d52_lower_slots_keeps_active_tasks_and_caps_followup_starts() {
    let q = Arc::new(TransferQueue::new());
    let dir = tempfile::tempdir().unwrap();
    let url = fast_source(8).await;
    let (exec, gate, _) = d52_gated_scheduler(q.clone(), 3, url);
    let ids: Vec<_> = (0..6)
        .map(|i| {
            exec.enqueue(
                &format!("f{i}"),
                &format!("f{i}"),
                dir.path().to_str().unwrap(),
                8,
            )
        })
        .collect();
    d52_wait_counts(&q, 3, 3).await;

    // Lower 3 -> 1: three active tasks stay untouched, three stay pending.
    exec.set_max_concurrent(1);
    sleep(Duration::from_millis(50)).await;
    d52_wait_counts(&q, 3, 3).await;

    // Let the first wave finish; only one pending task may take the new slot.
    gate.add_permits(3);
    d52_wait_counts(&q, 1, 2).await;
    let snapshot = q.snapshot();
    for id in &ids[..3] {
        assert_eq!(snapshot[id]["status"], json!("completed"));
    }
    assert_eq!(snapshot[&ids[3]]["status"], json!("getting_url"));
    assert_eq!(snapshot[&ids[4]]["status"], json!("pending"));
    assert_eq!(snapshot[&ids[5]]["status"], json!("pending"));

    // Every completion refills one slot, never exceeding the lowered limit.
    gate.add_permits(1);
    d52_wait_counts(&q, 1, 1).await;
    assert_eq!(q.snapshot()[&ids[3]]["status"], json!("completed"));
    assert_eq!(q.snapshot()[&ids[4]]["status"], json!("getting_url"));
    assert_eq!(q.snapshot()[&ids[5]]["status"], json!("pending"));

    gate.add_permits(1);
    d52_wait_counts(&q, 1, 0).await;
    assert_eq!(q.snapshot()[&ids[4]]["status"], json!("completed"));
    assert_eq!(q.snapshot()[&ids[5]]["status"], json!("getting_url"));

    gate.add_permits(1);
    for id in &ids {
        wait(&q, id, "completed").await;
    }
    for i in 0..6 {
        assert_eq!(
            fs::read(dir.path().join(format!("f{i}"))).unwrap(),
            vec![7; 8]
        );
    }
}

// ---------------------------------------------------------------------------
// D53: multi-connection Range wiring through the scheduler
// ---------------------------------------------------------------------------

use std::sync::atomic::{AtomicUsize, Ordering};

const D53_TOTAL: usize = 9 * 1024 * 1024;
const D53_CUT: usize = 512 * 1024;

fn d53_payload(total: usize) -> Vec<u8> {
    (0..total).map(|i| ((i * 17 + 3) % 251) as u8).collect()
}

#[derive(Clone, Copy)]
enum D53Mode {
    Normal,
    BusyTail,
    BadRange,
    Truncate(usize),
}

struct D53Source {
    url: String,
    log: Arc<Mutex<Vec<String>>>,
    mode: Arc<Mutex<D53Mode>>,
    max_active: Arc<AtomicUsize>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for D53Source {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl D53Source {
    fn set_mode(&self, mode: D53Mode) {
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

fn d53_req_range(request_lower: &str) -> Option<(u64, u64)> {
    request_lower.lines().find_map(|line| {
        let value = line.strip_prefix("range: bytes=")?;
        let (start, end) = value.trim().split_once('-')?;
        Some((start.parse().ok()?, end.parse().ok()?))
    })
}

async fn d53_source(total: usize, mode: D53Mode, delay_ms: u64) -> D53Source {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/multi", listener.local_addr().unwrap());
    let log = Arc::new(Mutex::new(Vec::new()));
    let shared_mode = Arc::new(Mutex::new(mode));
    let max_active = Arc::new(AtomicUsize::new(0));
    let active = Arc::new(AtomicUsize::new(0));
    let body: Arc<Vec<u8>> = Arc::new(d53_payload(total));
    let spawn_log = log.clone();
    let spawn_mode = shared_mode.clone();
    let spawn_max = max_active.clone();
    let spawn_active = active.clone();
    let task = tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let log = spawn_log.clone();
            let mode = spawn_mode.clone();
            let max_active = spawn_max.clone();
            let active = spawn_active.clone();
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
                let range = d53_req_range(&text);
                let total = body.len();
                let now = active.fetch_add(1, Ordering::SeqCst) + 1;
                max_active.fetch_max(now, Ordering::SeqCst);
                struct Guard(Arc<AtomicUsize>);
                impl Drop for Guard {
                    fn drop(&mut self) {
                        self.0.fetch_sub(1, Ordering::SeqCst);
                    }
                }
                let _guard = Guard(active);
                match mode {
                    D53Mode::BadRange => {
                        let header = format!(
                            "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-{}/{total}\r\nContent-Length: {total}\r\nConnection: close\r\n\r\n",
                            total - 1
                        );
                        let _ = socket.write_all(header.as_bytes()).await;
                        let _ = socket.write_all(&body).await;
                    }
                    D53Mode::BusyTail if range.is_some_and(|(_, end)| end + 1 == total as u64) => {
                        sleep(Duration::from_millis(250)).await;
                        let _=socket.write_all(b"HTTP/1.1 429 Too Many Requests\r\nRetry-After: 180\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
                    }
                    D53Mode::BusyTail | D53Mode::Normal | D53Mode::Truncate(_) => {
                        let (slice, header) = match range {
                            Some((start, end)) if start <= end && end < total as u64 => {
                                let len = end - start + 1;
                                (
                                    &body[start as usize..=end as usize],
                                    format!(
                                        "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{end}/{total}\r\nContent-Length: {len}\r\nConnection: close\r\n\r\n"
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
                            D53Mode::Truncate(cut) => cut.min(slice.len()),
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
    D53Source {
        url,
        log,
        mode: shared_mode,
        max_active,
        task,
    }
}

#[tokio::test]
async fn busy_origin_keeps_durable_ranges_across_queue_restart_and_refreshed_url() {
    let dir = tempfile::tempdir().unwrap();
    let queue = dir.path().join("tasks.json");
    let q = Arc::new(TransferQueue::open(queue.clone()));
    let busy = d53_source(D53_TOTAL, D53Mode::BusyTail, 0).await;
    let url = busy.url.clone();
    let exec = Scheduler::new(q.clone(), 1, move |_| {
        let url = url.clone();
        async move { Some(url) }
    });
    let name = "busy.bin";
    let id = exec.enqueue("busy", name, dir.path().to_str().unwrap(), D53_TOTAL as i64);
    let failed = wait(&q, &id, "failed").await;
    let path = dir.path().join(name);
    let part = part_path(&path, &id, "busy");
    assert!(!path.exists());
    assert_eq!(busy.requests().len(), 4);
    assert!(failed["partIdentity"].is_object(), "{failed}");
    let covered = download::segments::segment_progress(&part).unwrap();
    assert!(covered > 0 && covered < D53_TOTAL as u64);
    drop(exec);
    drop(q);
    let ready = d53_source(D53_TOTAL, D53Mode::Normal, 0).await;
    let url = ready.url.clone();
    let q = Arc::new(TransferQueue::open(queue));
    let exec = Scheduler::new(q.clone(), 1, move |_| {
        let url = url.clone();
        async move { Some(url) }
    });
    assert!(exec.retry(&id));
    wait(&q, &id, "completed").await;
    let requested: u64 = ready
        .requests()
        .iter()
        .map(|r| {
            let (a, b) = d53_req_range(r).unwrap();
            b - a + 1
        })
        .sum();
    assert_eq!(requested + covered, D53_TOTAL as u64);
    assert_eq!(fs::read(path).unwrap(), d53_payload(D53_TOTAL));
}

#[tokio::test]
async fn d53_scheduler_connections_provider_runs_parallel_range_and_publishes() {
    let q = Arc::new(TransferQueue::new());
    let dir = tempfile::tempdir().unwrap();
    // Small per-chunk delay makes the 4 parallel Range connections overlap
    // observably even on fast loopback (max_active >= 2); content/ranges are
    // unchanged.
    let source = d53_source(D53_TOTAL, D53Mode::Normal, 10).await;
    let url = source.url.clone();
    let exec = Scheduler::new(q.clone(), 1, move |_| {
        let url = url.clone();
        async move { Some(url) }
    })
    .with_download_connections_provider(|| 4);
    let id = exec.enqueue(
        "f-d53",
        "movie.bin",
        dir.path().to_str().unwrap(),
        D53_TOTAL as i64,
    );
    let done = wait(&q, &id, "completed").await;
    assert_eq!(done["percent"], 100);
    assert_eq!(done["errorCode"], Value::Null);
    assert_eq!(
        fs::read(dir.path().join("movie.bin")).unwrap(),
        d53_payload(D53_TOTAL)
    );
    assert_eq!(dir.path().read_dir().unwrap().count(), 1);
    let mut ranges: Vec<(u64, u64)> = source
        .requests()
        .iter()
        .filter_map(|request| d53_req_range(request))
        .collect();
    assert_eq!(ranges.len(), 4, "provider must enable 4 Range segments");
    ranges.sort();
    let mut cursor = 0u64;
    for (start, end) in ranges {
        assert_eq!(start, cursor);
        cursor = end + 1;
    }
    assert_eq!(cursor, D53_TOTAL as u64);
    assert!(
        source.max_active() >= 2,
        "scheduler segments must overlap: max_active={}",
        source.max_active()
    );
}

#[test]
fn later_range_refusal_can_only_keep_the_exact_advanced_prefix() {
    use std::io::Write;
    let dir = tempfile::tempdir().unwrap();
    let part = dir.path().join("prefix.part");
    fs::write(&part, b"abc").unwrap();
    let old = Receipt::capture(&part).unwrap();
    fs::OpenOptions::new()
        .append(true)
        .open(&part)
        .unwrap()
        .write_all(b"de")
        .unwrap();
    assert!(synced_prefix(&part, Some(9), Some(&old), 5).is_some());
    for reported in [0, 3, 4, 6] {
        assert!(synced_prefix(&part, Some(9), Some(&old), reported).is_none());
    }
    fs::rename(&part, dir.path().join("old")).unwrap();
    fs::write(&part, b"abcde").unwrap();
    assert!(synced_prefix(&part, Some(9), Some(&old), 5).is_none());
}

#[tokio::test]
#[ignore = "isolated low-latency adaptive HDD scheduler and recovery probe"]
async fn adaptive_hdd_queue_recovers_refusal_then_checks_digest_and_deletes_active() {
    let total = download::segments::AUTO_DISPATCH_MIN;
    let dir = tempfile::tempdir().unwrap();
    let queue = dir.path().join("queue.json");
    let path = dir.path().join("ordered.bin");
    let mut previous: Option<(String, u64)> = None;
    for stage in 0..3 {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/object", listener.local_addr().unwrap());
        let hits = Arc::new(AtomicUsize::new(0));
        let count = hits.clone();
        let resumed = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let seen = resumed.clone();
        let server = tokio::spawn(async move {
            let mut tasks = tokio::task::JoinSet::new();
            while let Ok((mut socket, _)) = listener.accept().await {
                let index = count.fetch_add(1, Ordering::SeqCst);
                let seen = seen.clone();
                tasks.spawn(async move {
                    let mut req=vec![];
                    while !req.ends_with(b"\r\n\r\n") {
                        let mut buf=[0;1024];
                        let Ok(n)=socket.read(&mut buf).await else{return};
                        if n==0{return;}
                        req.extend_from_slice(&buf[..n]);
                    }
                    let head=String::from_utf8_lossy(&req).to_ascii_lowercase();
                    let mut a=0;
                    let mut b=total-1;
                    let status=if let Some(value)=head.lines().find_map(|s|s.strip_prefix("range: bytes=")) {
                        let (start,end)=value.split_once('-').unwrap();
                        a=start.parse().unwrap();
                        if end.is_empty(){seen.store(a,Ordering::SeqCst);}else{b=end.parse().unwrap();}
                        format!("206 Partial Content\r\nContent-Range: bytes {a}-{b}/{total}")
                    }else{"200 OK".to_string()};
                    if stage==0 && index==7 {
                        let _=socket.write_all(b"HTTP/1.1 429 Busy\r\nRetry-After: 120\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
                        return;
                    }
                    let len=b-a+1;
                    let header=format!("HTTP/1.1 {status}\r\nContent-Length: {len}\r\nConnection: close\r\n\r\n");
                    if socket.write_all(header.as_bytes()).await.is_err(){return;}
                    let chunk=vec![9;256<<10];
                    let began=tokio::time::Instant::now();
                    for at in (0..len).step_by(chunk.len()) {
                        let n=(len-at).min(chunk.len() as u64);
                        if stage!=1 {tokio::time::sleep_until(began+Duration::from_secs_f64((at+n) as f64/(20<<20) as f64)).await;}
                        if socket.write_all(&chunk[..n as usize]).await.is_err(){return;}
                    }
                });
            }
        });
        let q = Arc::new(TransferQueue::open(queue.clone()));
        let mut exec = Scheduler::new(q.clone(), 1, move |_| {
            let url = url.clone();
            async move { Some(url) }
        })
        .with_download_storage_kind(download::StorageKind::Rotational)
        .with_download_limit_provider(|| Some(45000 * 1024));
        exec.ordered_reads = None;
        if stage == 1 {
            let (id, saved) = previous.take().unwrap();
            assert!(exec.retry(&id));
            let failed = wait(&q, &id, "failed").await;
            assert_eq!(resumed.load(Ordering::SeqCst), saved);
            assert_eq!(failed["errorCode"], json!("DOWNLOAD_HASH_MISMATCH"));
            assert!(!part_path(&path, &id, "adaptive").exists());
        } else {
            let key = if stage == 0 { "adaptive" } else { "delete" };
            let id = exec.enqueue_with_md5(
                key,
                "ordered.bin",
                dir.path().to_str().unwrap(),
                total as i64,
                Some("00000000000000000000000000000000"),
            );
            let part = part_path(&path, &id, key);
            if stage == 0 {
                let failed = wait(&q, &id, "failed").await;
                assert!(failed["partIdentity"].is_object(), "{failed}");
                assert!(hits.load(Ordering::SeqCst) >= 8);
                let saved = fs::metadata(&part).unwrap().len();
                assert!(saved > 0 && saved < total);
                previous = Some((id, saved));
            } else {
                timeout(Duration::from_secs(10), async {
                    while hits.load(Ordering::SeqCst) < 7 {
                        sleep(Duration::from_millis(20)).await;
                    }
                })
                .await
                .unwrap();
                exec.remove(Some(&id), true);
                timeout(Duration::from_secs(5), async {
                    while part.exists() {
                        sleep(Duration::from_millis(20)).await;
                    }
                })
                .await
                .unwrap();
                assert!(q.snapshot().get(&id).is_none());
            }
        }
        assert!(!path.exists());
        server.abort();
    }
}

#[tokio::test]
async fn ordered_hdd_bad_digest_never_publishes_and_cleans_sidecar() {
    // Stream a large synthetic representation without retaining a 256 MiB
    // fixture. A non-Range request would fail this test, not mask the route.
    let total = download::segments::AUTO_DISPATCH_MIN;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/data", listener.local_addr().unwrap());
    let count = Arc::new(AtomicUsize::new(0));
    let hits = count.clone();
    let server = tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let hits = hits.clone();
            tokio::spawn(async move {
                let mut buf = vec![];
                while !buf.ends_with(b"\r\n\r\n") {
                    let mut chunk = [0; 1024];
                    let Ok(n) = socket.read(&mut chunk).await else {
                        return;
                    };
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                }
                let (a, b) =
                    d53_req_range(&String::from_utf8_lossy(&buf).to_ascii_lowercase()).unwrap();
                hits.fetch_add(1, Ordering::Relaxed);
                let mut left = (b - a + 1) as usize;
                let header = format!(
                    "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {a}-{b}/{total}\r\nContent-Length: {left}\r\nConnection: close\r\n\r\n"
                );
                socket.write_all(header.as_bytes()).await.unwrap();
                let chunk = vec![7; 65536];
                while left > 0 {
                    let n = left.min(chunk.len());
                    socket.write_all(&chunk[..n]).await.unwrap();
                    left -= n;
                }
            });
        }
    });
    let q = Arc::new(TransferQueue::new());
    let dir = tempfile::tempdir().unwrap();
    let mut exec = Scheduler::new(q.clone(), 1, move |_| {
        let url = url.clone();
        async move { Some(url) }
    })
    .with_download_storage_kind(download::StorageKind::Rotational);
    exec.ordered_reads = Some(true);
    let id = exec.enqueue_with_md5(
        "wrong",
        "movie.bin",
        dir.path().to_str().unwrap(),
        total as i64,
        Some("00000000000000000000000000000000"),
    );
    let failed = wait(&q, &id, "failed").await;
    server.abort();
    assert_eq!(failed["errorCode"], json!("DOWNLOAD_HASH_MISMATCH"));
    assert!(count.load(Ordering::Relaxed) > 16);
    assert_eq!(dir.path().read_dir().unwrap().count(), 0);
}

#[tokio::test]
async fn d53_scheduler_multi_md5_mismatch_discards_part_and_segmeta() {
    let q = Arc::new(TransferQueue::new());
    let dir = tempfile::tempdir().unwrap();
    let source = d53_source(D53_TOTAL, D53Mode::Normal, 0).await;
    let url = source.url.clone();
    let exec = Scheduler::new(q.clone(), 1, move |_| {
        let url = url.clone();
        async move { Some(url) }
    })
    .with_download_connections_provider(|| 4);
    let id = exec.enqueue_with_md5(
        "f-d53-md5",
        "movie.bin",
        dir.path().to_str().unwrap(),
        D53_TOTAL as i64,
        Some("00000000000000000000000000000000"),
    );
    let failed = wait(&q, &id, "failed").await;
    assert_eq!(failed["errorCode"], json!("DOWNLOAD_HASH_MISMATCH"));
    assert!(!dir.path().join("movie.bin").exists());
    assert_eq!(
        dir.path().read_dir().unwrap().count(),
        0,
        "MD5 failure must remove both .part and .segmeta"
    );
}

#[tokio::test]
async fn d53_scheduler_multi_cancel_cleans_part_and_segmeta() {
    let q = Arc::new(TransferQueue::new());
    let dir = tempfile::tempdir().unwrap();
    let source = d53_source(D53_TOTAL, D53Mode::Normal, 30).await;
    let url = source.url.clone();
    let exec = Scheduler::new(q.clone(), 1, move |_| {
        let url = url.clone();
        async move { Some(url) }
    })
    .with_download_connections_provider(|| 4);
    let id = exec.enqueue(
        "f-d53-cancel",
        "movie.bin",
        dir.path().to_str().unwrap(),
        D53_TOTAL as i64,
    );
    wait(&q, &id, "downloading").await;
    sleep(Duration::from_millis(200)).await;
    assert!(exec.cancel(&id));
    let cancelled = wait(&q, &id, "cancelled").await;
    assert_eq!(cancelled["errorCode"], json!("USER_STOPPED"));
    assert!(!dir.path().join("movie.bin").exists());
    timeout(Duration::from_secs(3), async {
        while dir.path().read_dir().unwrap().count() != 0 {
            sleep(Duration::from_millis(15)).await
        }
    })
    .await
    .expect("cancelled multi download left part or segmeta behind");
}

#[tokio::test]
async fn d53_scheduler_multi_interrupted_retry_resumes_missing_ranges_and_publishes() {
    let q = Arc::new(TransferQueue::new());
    let dir = tempfile::tempdir().unwrap();
    let source = d53_source(D53_TOTAL, D53Mode::Truncate(D53_CUT), 1).await;
    let url = source.url.clone();
    let exec = Scheduler::new(q.clone(), 1, move |_| {
        let url = url.clone();
        async move { Some(url) }
    })
    .with_download_connections_provider(|| 4);
    let id = exec.enqueue(
        "f-d53-resume",
        "movie.bin",
        dir.path().to_str().unwrap(),
        D53_TOTAL as i64,
    );
    let failed = wait(&q, &id, "failed").await;
    assert_eq!(failed["errorCode"], json!("DOWNLOAD_FAILED"));
    assert!(!dir.path().join("movie.bin").exists());
    let parts = part_files(dir.path());
    assert_eq!(parts.len(), 1, "resumable .part expected");
    let part = parts[0].clone();
    assert!(
        download::segments::meta_path(&part).exists(),
        "resumable .segmeta expected"
    );
    let written_before = download::segments::segment_progress(&part).unwrap();
    assert!(written_before > 0 && written_before < D53_TOTAL as u64);
    let full = download::DownloadError::Io(std::io::ErrorKind::StorageFull.into());
    let receipt = Receipt::capture(&part);
    let total = Some(D53_TOTAL as u64);
    assert!(resumable_failure(&full, &part, total, receipt.as_ref()));
    assert!(!resumable_failure(&full, &part, total, None));
    assert!(!resumable_failure(&full, &part, Some(1), receipt.as_ref()));
    assert_eq!(
        download::segments::segment_state(&part),
        download::segments::SegmentState::Incomplete
    );
    assert_eq!(dir.path().read_dir().unwrap().count(), 2);
    source.clear_log();
    source.set_mode(D53Mode::Normal);
    assert!(exec.retry(&id));
    let done = wait(&q, &id, "completed").await;
    assert_eq!(done["errorCode"], Value::Null);
    assert_eq!(
        fs::read(dir.path().join("movie.bin")).unwrap(),
        d53_payload(D53_TOTAL)
    );
    assert_eq!(dir.path().read_dir().unwrap().count(), 1);
    let mut resumed: Vec<(u64, u64)> = source
        .requests()
        .iter()
        .filter_map(|request| d53_req_range(request))
        .collect();
    assert_eq!(resumed.len(), 4, "retry must request only missing ranges");
    resumed.sort();
    let requested: u64 = resumed.iter().map(|(start, end)| end - start + 1).sum();
    assert_eq!(requested, D53_TOTAL as u64 - written_before);
    assert!(
        source.requests().iter().all(|r| d53_req_range(r).is_some()),
        "retry must stay on the segmented path"
    );
}

#[tokio::test]
async fn d53_scheduler_multi_wrong_content_range_never_publishes() {
    let q = Arc::new(TransferQueue::new());
    let dir = tempfile::tempdir().unwrap();
    let source = d53_source(D53_TOTAL, D53Mode::BadRange, 0).await;
    let url = source.url.clone();
    let exec = Scheduler::new(q.clone(), 1, move |_| {
        let url = url.clone();
        async move { Some(url) }
    })
    .with_download_connections_provider(|| 4);
    let id = exec.enqueue(
        "f-d53-bad-range",
        "movie.bin",
        dir.path().to_str().unwrap(),
        D53_TOTAL as i64,
    );
    let failed = wait(&q, &id, "failed").await;
    assert!(!dir.path().join("movie.bin").exists());
    assert_eq!(
        dir.path().read_dir().unwrap().count(),
        0,
        "invalid range responses must not leave a part or metadata"
    );
    assert_eq!(failed["errorCode"], json!("DOWNLOAD_FAILED"));
}

// ---------------------------------------------------------------------------
// D58: download pause/resume + fair limiter verification (loopback only)
// ---------------------------------------------------------------------------

use guangyapan_hash::download::segments::{
    SegmentState, meta_path, segment_progress, segment_state,
};

struct D58Source {
    url: String,
    log: Arc<Mutex<Vec<String>>>,
    body: Arc<Vec<u8>>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for D58Source {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl D58Source {
    fn requests(&self) -> Vec<String> {
        self.log.lock().unwrap().clone()
    }

    fn clear_log(&self) {
        self.log.lock().unwrap().clear();
    }
}

fn d58_payload(total: usize) -> Vec<u8> {
    (0..total).map(|i| ((i * 13 + 7) % 251) as u8).collect()
}

/// `bytes=start-end` or the open-ended `bytes=start-` used by single-stream
/// resumes (the end defaults to the last byte).
fn d58_range(request_lower: &str) -> Option<(u64, Option<u64>)> {
    request_lower.lines().find_map(|line| {
        let value = line.strip_prefix("range: bytes=")?;
        let (start, end) = value.trim().split_once('-')?;
        let start = start.parse().ok()?;
        let end = (!end.is_empty()).then(|| end.parse().ok()).flatten();
        Some((start, end))
    })
}

async fn d58_source(total: usize, chunk_size: usize, delay_ms: u64) -> D58Source {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/file", listener.local_addr().unwrap());
    let log = Arc::new(Mutex::new(Vec::new()));
    let body: Arc<Vec<u8>> = Arc::new(d58_payload(total));
    let spawn_log = log.clone();
    let spawn_body = body.clone();
    let task = tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let log = spawn_log.clone();
            let body = spawn_body.clone();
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
                let len = body.len();
                let (slice, header) = match d58_range(&text) {
                    Some((start, end)) if start < len as u64 => {
                        let end = end.unwrap_or(len as u64 - 1).min(len as u64 - 1);
                        if end < start {
                            let _ = socket
                                .write_all(
                                    b"HTTP/1.1 416 Range Not Satisfiable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                                )
                                .await;
                            return;
                        }
                        let count = (end - start + 1) as usize;
                        (
                            body[start as usize..=end as usize].to_vec(),
                            format!(
                                "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{end}/{len}\r\nContent-Length: {count}\r\nConnection: close\r\n\r\n"
                            ),
                        )
                    }
                    _ => (
                        body.as_ref().clone(),
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {len}\r\nConnection: close\r\n\r\n"
                        ),
                    ),
                };
                if socket.write_all(header.as_bytes()).await.is_err() {
                    return;
                }
                for chunk in slice.chunks(chunk_size.max(1)) {
                    if socket.write_all(chunk).await.is_err() {
                        return;
                    }
                    if delay_ms > 0 {
                        sleep(Duration::from_millis(delay_ms)).await;
                    }
                }
            });
        }
    });
    D58Source {
        url,
        log,
        body,
        task,
    }
}

#[test]
fn pending_short_work_bounds_only_large_read_quanta_until_cancellation() {
    let queue = Arc::new(TransferQueue::new());
    let exec = Scheduler::unavailable(queue.clone(), 3);
    let custom: download::LimitProvider = Arc::new(|| Some(64 << 10));
    let cap = exec.lock().ready.batch_cap(Some(8 << 20), None).unwrap();
    let low = exec
        .lock()
        .ready
        .batch_cap(Some(8 << 20), Some(custom))
        .unwrap();
    assert!(cap().is_none());
    let dir = tempfile::tempdir().unwrap();
    let id = queue.enqueue(
        "small",
        "short.bin",
        dir.path().to_str().unwrap(),
        128 << 10,
    );
    assert_eq!(cap(), Some(128 << 10));
    assert_eq!(low(), Some(64 << 10));
    assert!(exec.cancel(&id));
    assert!(cap().is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "isolated mixed queue service probe"]
async fn mixed_service_probe() {
    const LARGE: usize = 8 << 20;
    const SMALL: usize = 128 << 10;
    const COUNT: usize = 24;
    let large = d58_source(LARGE, 128 << 10, 0).await;
    let small = d58_source(SMALL, SMALL, 0).await;
    let dir = tempfile::tempdir().unwrap();
    let q = Arc::new(TransferQueue::new());
    let urls = [large.url.clone(), small.url.clone()];
    let exec = Scheduler::new(q.clone(), 3, move |id| {
        let url = urls[usize::from(id.starts_with('s'))].clone();
        async move { Some(url) }
    })
    .with_download_connections_provider(|| 1)
    .with_download_limit_provider(|| Some(8 << 20));
    let mut items: Vec<_> = (0..3)
        .map(|i| (format!("l{i}"), format!("l{i}"), LARGE as i64))
        .collect();
    items.extend((0..COUNT).map(|i| (format!("s{i}"), format!("s{i}"), SMALL as i64)));
    let start = Instant::now();
    exec.batch(&items, dir.path().to_str().unwrap(), "rename")
        .unwrap();
    let mut service = Vec::new();
    let mut published = Vec::new();
    timeout(Duration::from_secs(30), async {
        loop {
            service.resize(small.log.lock().unwrap().len(), start.elapsed());
            let snapshot = q.snapshot();
            let done: Vec<_> = snapshot
                .as_object()
                .unwrap()
                .values()
                .filter(|t| t["status"] == "completed")
                .collect();
            published.resize(
                done.iter().filter(|t| t["fileSize"] == SMALL).count(),
                start.elapsed(),
            );
            if done.len() == items.len() {
                break;
            }
            sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    let elapsed = start.elapsed().as_secs_f64();
    assert_eq!(service.len(), COUNT);
    assert_eq!(published.len(), COUNT);
    eprintln!(
        "small_request_p95={:?} small_publish_p95={:?} files_s={:.2} useful_mib_s={:.3}",
        service[22],
        published[22],
        items.len() as f64 / elapsed,
        27.0 / elapsed
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "manual download snapshot and wall-clock throughput probe"]
async fn download_snapshot_probe() {
    use std::sync::atomic::{AtomicU64, Ordering};
    for (connections, delay) in [(1, 0), (0, 0), (4, 0), (16, 0), (1, 8)] {
        let total = if delay == 0 { 256 << 20 } else { 32 << 20 };
        let src = d58_source(total, if delay == 0 { 256 << 10 } else { 32 << 10 }, delay).await;
        let dir = tempfile::tempdir().unwrap();
        let q = Arc::new(TransferQueue::new());
        let kbps = Arc::new(AtomicU64::new(0));
        let read = kbps.clone();
        let url = src.url.clone();
        let exec = Scheduler::new(q.clone(), 1, move |_| {
            let url = url.clone();
            async move { Some(url) }
        })
        .with_download_connections_provider(move || connections)
        .with_download_limit_provider(move || {
            Some(read.load(Ordering::Relaxed) * 1024).filter(|v| *v > 0)
        });
        let id = exec.enqueue(
            "probe",
            "probe.bin",
            dir.path().to_str().unwrap(),
            total as i64,
        );
        wait(&q, &id, "downloading").await;
        let start = std::time::Instant::now();
        timeout(Duration::from_secs(5), async {
            while q.snapshot()[&id]["downloadedBytes"]
                .as_u64()
                .unwrap_or_default()
                == 0
            {
                sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        kbps.store(50_000, Ordering::Relaxed);
        let mut prev = (
            start.elapsed().as_secs_f64(),
            q.snapshot()[&id]["downloadedBytes"].as_u64().unwrap(),
        );
        for ms in [1500, 3000, 3300, 4500, 6000] {
            sleep(Duration::from_millis(ms).saturating_sub(start.elapsed())).await;
            if ms == 3300 && delay == 0 {
                kbps.store(5120, Ordering::Relaxed);
            }
            let at = start.elapsed().as_secs_f64();
            let top = exec.download_snapshot(&Map::new(), &Map::new(), 1000.0 + at);
            let card = &top["downloads"][&id];
            let done = card["downloadedBytes"].as_u64().unwrap_or_default();
            if ms % 1500 == 0 {
                assert_eq!(top["downloadSpeed"], card["speed"]);
                assert_eq!(top["remainingBytes"], total as u64 - done);
                assert!(
                    top["etaText"]
                        .as_str()
                        .unwrap()
                        .contains(card["eta"].as_str().unwrap())
                );
                eprintln!(
                    "conn={connections} delay={delay} t={at:.2} avg={:.2} top={} card={} left={} eta={} cardEta={} pct={}",
                    done.saturating_sub(prev.1) as f64 / (at - prev.0) / 1048576.0,
                    top["downloadSpeed"],
                    card["speed"],
                    top["remainingBytes"],
                    top["etaSeconds"],
                    card["eta"],
                    card["percent"]
                );
            }
            prev = (at, done);
        }
        assert!(exec.pause(&id));
        d58_wait_inactive(&exec).await;
        let part = d58_part_in(dir.path()).unwrap();
        let covered = download::segments::segment_progress(&part)
            .unwrap_or_else(|| fs::metadata(part).unwrap().len());
        let paused = exec.download_snapshot(&Map::new(), &Map::new(), 1010.0);
        assert_eq!(paused["remainingBytes"], 0);
        assert_eq!(paused["downloadBytes"], 0);
        eprintln!("paused coverage={covered} last snapshot={}", prev.1);
        assert!(exec.resume(&id));
        wait(&q, &id, "downloading").await;
        sleep(Duration::from_millis(1000)).await;
        let resumed = exec.download_snapshot(&Map::new(), &Map::new(), 1011.0);
        assert_eq!(resumed["downloadSpeed"], resumed["downloads"][&id]["speed"]);
        assert!(
            resumed["downloads"][&id]["downloadedBytes"]
                .as_u64()
                .unwrap()
                > covered
        );
        assert!(exec.cancel(&id));
        d58_wait_inactive(&exec).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "manual aggregate snapshot and published file throughput probe"]
async fn download_snapshot_two_tasks_probe() {
    let total = 64 << 20;
    let src = d58_source(total, 256 << 10, 0).await;
    let url = src.url.clone();
    let dir = tempfile::tempdir().unwrap();
    let q = Arc::new(TransferQueue::new());
    let exec = Scheduler::new(q.clone(), 2, move |_| {
        let url = url.clone();
        async move { Some(url) }
    })
    .with_download_connections_provider(|| 4)
    .with_download_limit_provider(|| Some(50_000 * 1024));
    let start = std::time::Instant::now();
    let [a, b] = ["a.bin", "b.bin"]
        .map(|name| exec.enqueue(name, name, dir.path().to_str().unwrap(), total as i64));
    sleep(Duration::from_millis(2000)).await;
    let top = exec.download_snapshot(&Map::new(), &Map::new(), 1002.0);
    let cards = &top["downloads"];
    let sum = cards[&a]["speedBytes"].as_f64().unwrap() + cards[&b]["speedBytes"].as_f64().unwrap();
    assert_eq!(top["downloadBytes"], sum as u64);
    assert_eq!(
        top["remainingBytes"],
        2 * total as u64
            - cards[&a]["downloadedBytes"].as_u64().unwrap()
            - cards[&b]["downloadedBytes"].as_u64().unwrap()
    );
    for id in [&a, &b] {
        wait(&q, id, "completed").await;
    }
    let elapsed = start.elapsed().as_secs_f64();
    let bytes: u64 = ["a.bin", "b.bin"]
        .iter()
        .map(|name| fs::metadata(dir.path().join(name)).unwrap().len())
        .sum();
    assert_eq!(bytes, 2 * total as u64);
    let rate = bytes as f64 / elapsed / 1048576.0;
    eprintln!(
        "published={bytes} elapsed={elapsed:.3}s avg={rate:.2} top={} a={} b={} eta={}",
        top["downloadSpeed"], cards[&a]["speed"], cards[&b]["speed"], top["etaText"]
    );
    assert!(rate <= 50_000.0 / 1024.0 * 1.05);
    let finished = exec.download_snapshot(&Map::new(), &Map::new(), 1004.0);
    assert_eq!(finished["remainingBytes"], 0);
    assert_eq!(finished["downloadBytes"], 0);
    assert!(finished["etaSeconds"].is_null());
}

fn d58_md5(bytes: &[u8]) -> String {
    let mut md5 = guangyapan_hash::Md5::new();
    md5.update(bytes);
    md5.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

fn d58_part_in(dir: &Path) -> Option<PathBuf> {
    fs::read_dir(dir).ok()?.flatten().find_map(|entry| {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        name.ends_with(".part").then(|| entry.path())
    })
}

async fn d58_wait_inactive(exec: &Scheduler) {
    timeout(Duration::from_secs(5), async {
        loop {
            if exec.lock().active.is_empty() {
                break;
            }
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("worker did not unwind promptly");
}

#[tokio::test]
async fn budget_expiry_retains_verified_ranges_and_retry_only_fetches_gaps() {
    for connections in [1, 4] {
        let total = if connections == 1 { 2 << 20 } else { 9 << 20 };
        let source = d58_source(total, 65536, 25).await;
        let url = source.url.clone();
        let q = Arc::new(TransferQueue::new());
        let dir = tempfile::tempdir().unwrap();
        let mut exec = Scheduler::new(q.clone(), 1, move |_| {
            let url = url.clone();
            async move { Some(url) }
        })
        .with_download_connections_provider(move || connections);
        let start = std::time::Instant::now();
        exec = exec.with_download_limit_provider(move || {
            (start.elapsed() > Duration::from_millis(235)).then_some(256 << 10)
        });
        exec.fetch_budget = Duration::from_millis(470);
        let id = exec.enqueue_with_md5(
            "budget",
            "out",
            dir.path().to_str().unwrap(),
            total as i64,
            Some(&d58_md5(&source.body)),
        );
        let failed = wait(&q, &id, "failed").await;
        d58_wait_inactive(&exec).await;
        let part = d58_part_in(dir.path()).expect("deadline deleted prefix");
        assert_eq!(
            failed["partIdentity"],
            Receipt::capture(&part).unwrap().to_json().unwrap()
        );
        let mut starts = if connections == 1 {
            vec![fs::metadata(&part).unwrap().len()]
        } else {
            let meta: Value = serde_json::from_slice(&fs::read(meta_path(&part)).unwrap()).unwrap();
            meta["segments"]
                .as_array()
                .unwrap()
                .iter()
                .map(|s| {
                    assert!(s["written"].as_u64().unwrap() > 0);
                    s["start"].as_u64().unwrap() + s["written"].as_u64().unwrap()
                })
                .collect()
        };
        assert!(starts[0] > 0);
        starts.sort();
        source.clear_log();
        exec = exec.with_download_limit_provider(|| None);
        exec.fetch_budget = Duration::from_secs(10);
        assert!(exec.retry(&id));
        wait(&q, &id, "completed").await;
        let mut actual: Vec<_> = source
            .requests()
            .iter()
            .map(|r| d58_range(&r.to_lowercase()).unwrap().0)
            .collect();
        actual.sort();
        assert_eq!(actual, starts);
        assert_eq!(fs::read(dir.path().join("out")).unwrap(), *source.body);
    }
}

#[tokio::test]
async fn d58_pause_single_stream_keeps_part_identity_and_resume_verifies_md5() {
    const TOTAL: usize = 2 * 1024 * 1024;
    let q = Arc::new(TransferQueue::new());
    let dir = tempfile::tempdir().unwrap();
    let dir_text = dir.path().to_str().unwrap();
    let source = d58_source(TOTAL, 65536, 40).await;
    let md5 = d58_md5(&source.body);
    let url = source.url.clone();
    let exec = Scheduler::new(q.clone(), 1, move |_| {
        let url = url.clone();
        async move { Some(url) }
    });
    let id = exec.enqueue_with_md5(
        "f-d58-single",
        "single.bin",
        dir_text,
        TOTAL as i64,
        Some(&md5),
    );
    wait(&q, &id, "downloading").await;
    sleep(Duration::from_millis(220)).await;

    assert!(exec.pause(&id), "pause must report success");
    assert!(exec.pause(&id), "pause must be idempotent");
    wait(&q, &id, "paused").await;
    d58_wait_inactive(&exec).await;
    let paused = q.snapshot()[&id].clone();
    assert_eq!(paused["status"], json!("paused"));
    assert_eq!(paused["speedBytes"], json!(0.0));
    assert_eq!(paused["speed"], json!("已暂停"));
    assert_eq!(paused["eta"], json!("--"));
    assert_eq!(paused["error"], Value::Null);
    assert_eq!(paused["errorCode"], Value::Null);
    assert!(
        paused["partIdentity"].is_object(),
        "part identity must be kept"
    );

    let part = d58_part_in(dir.path()).expect("paused single-stream part must be kept");
    assert!(
        !dir.path().join("single.bin").exists(),
        "paused task must not publish"
    );
    assert_eq!(segment_state(&part), SegmentState::Absent);
    let len = fs::metadata(&part).unwrap().len();
    assert!(
        len > 0 && len < TOTAL as u64,
        "expected partial prefix, got {len}"
    );
    let bytes = fs::read(&part).unwrap();
    assert_eq!(
        &bytes[..],
        &source.body[..len as usize],
        "kept prefix must be verified bytes"
    );
    assert_eq!(
        paused["partIdentity"],
        Receipt::capture(&part).unwrap().to_json().unwrap(),
        "stored partIdentity must match the flushed part"
    );
    let requests_before = source.requests().len();

    assert!(exec.resume(&id), "resume must report success");
    let done = wait(&q, &id, "completed").await;
    assert_eq!(done["percent"], json!(100));
    assert_eq!(
        fs::read(dir.path().join("single.bin")).unwrap(),
        source.body.as_ref().clone()
    );
    assert!(!part.exists(), "published part must be removed");
    assert!(
        d58_part_in(dir.path()).is_none(),
        "no part/segmeta may remain"
    );
    let requests = source.requests();
    assert!(
        requests.len() > requests_before,
        "resume must re-request the missing suffix"
    );
    assert!(
        requests
            .last()
            .unwrap()
            .contains(&format!("range: bytes={len}-")),
        "resume must request Range from the verified prefix: {:?}",
        requests.last()
    );
}

#[tokio::test]
async fn d58_pause_multi_connection_keeps_segmeta_and_resume_requests_missing_ranges() {
    const TOTAL: usize = 9 * 1024 * 1024;
    let q = Arc::new(TransferQueue::new());
    let dir = tempfile::tempdir().unwrap();
    let dir_text = dir.path().to_str().unwrap();
    let source = d58_source(TOTAL, 65536, 25).await;
    let md5 = d58_md5(&source.body);
    let url = source.url.clone();
    let exec = Scheduler::new(q.clone(), 1, move |_| {
        let url = url.clone();
        async move { Some(url) }
    })
    .with_download_connections_provider(|| 4);
    let id = exec.enqueue_with_md5(
        "f-d58-multi",
        "multi.bin",
        dir_text,
        TOTAL as i64,
        Some(&md5),
    );
    wait(&q, &id, "downloading").await;
    sleep(Duration::from_millis(160)).await;

    assert!(exec.pause(&id));
    wait(&q, &id, "paused").await;
    d58_wait_inactive(&exec).await;
    let paused = q.snapshot()[&id].clone();
    assert_eq!(paused["status"], json!("paused"));
    assert_eq!(paused["speedBytes"], json!(0.0));
    assert_eq!(paused["speed"], json!("已暂停"));

    let part = d58_part_in(dir.path()).expect("paused multi-connection part must be kept");
    let meta = meta_path(&part);
    assert!(
        meta.exists(),
        "segmeta must be kept for a paused multi-connection task"
    );
    assert_eq!(segment_state(&part), SegmentState::Incomplete);
    assert_eq!(fs::metadata(&part).unwrap().len(), TOTAL as u64);
    assert_eq!(
        paused["partIdentity"],
        Receipt::capture(&part).unwrap().to_json().unwrap()
    );
    let written_before = segment_progress(&part).expect("valid sidecar");
    assert!(written_before > 0 && written_before < TOTAL as u64);
    let persisted: Vec<(u64, u64)> = {
        let value: Value = serde_json::from_slice(&fs::read(&meta).unwrap()).unwrap();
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
    assert!(!dir.path().join("multi.bin").exists());

    source.clear_log();
    assert!(exec.resume(&id));
    let done = wait(&q, &id, "completed").await;
    assert_eq!(done["percent"], json!(100));
    assert_eq!(
        fs::read(dir.path().join("multi.bin")).unwrap(),
        source.body.as_ref().clone()
    );
    assert!(
        !part.exists() && !meta.exists(),
        "publish must clear part + segmeta"
    );
    let mut resumed: Vec<(u64, u64)> = source
        .requests()
        .iter()
        .filter_map(|request| {
            let lower = request.to_ascii_lowercase();
            let (start, end) = d58_range(&lower)?;
            Some((start, end.unwrap_or(TOTAL as u64 - 1)))
        })
        .collect();
    assert_eq!(resumed.len(), 4, "each unfinished segment resumes once");
    resumed.sort();
    for (index, (start, _end)) in resumed.iter().enumerate() {
        let (segment_start, written) = persisted[index];
        assert_eq!(
            *start,
            segment_start + written,
            "segment {index} must resume at persisted offset"
        );
    }
    let requested: u64 = resumed.iter().map(|(start, end)| end - start + 1).sum();
    assert_eq!(requested, TOTAL as u64 - written_before);
}

#[tokio::test]
async fn d58_pause_queued_task_releases_slot_and_next_queued_task_runs() {
    const SMALL: usize = 512 * 1024;
    let q = Arc::new(TransferQueue::new());
    let dir = tempfile::tempdir().unwrap();
    let dir_text = dir.path().to_str().unwrap();
    let slow = d58_source(2 * 1024 * 1024, 65536, 45).await;
    let fast_b = d58_source(SMALL, 65536, 0).await;
    let fast_c = d58_source(SMALL, 65536, 0).await;
    let (slow_url, b_url, c_url) = (slow.url.clone(), fast_b.url.clone(), fast_c.url.clone());
    let exec = Scheduler::new(q.clone(), 1, move |id| {
        let url = match id.as_str() {
            "f-slow" => slow_url.clone(),
            "f-b" => b_url.clone(),
            _ => c_url.clone(),
        };
        async move { Some(url) }
    });
    let a = exec.enqueue("f-slow", "a.bin", dir_text, 2 * 1024 * 1024);
    wait(&q, &a, "downloading").await;
    let b = exec.enqueue("f-b", "b.bin", dir_text, SMALL as i64);
    let c = exec.enqueue("f-c", "c.bin", dir_text, SMALL as i64);
    assert_eq!(q.snapshot()[&b]["status"], json!("pending"));
    assert_eq!(q.snapshot()[&c]["status"], json!("pending"));

    // Queued task pauses without ever starting.
    assert!(exec.pause(&b));
    let paused_b = q.snapshot()[&b].clone();
    assert_eq!(paused_b["status"], json!("paused"));
    assert_eq!(paused_b["speed"], json!("已暂停"));
    assert_eq!(paused_b["speedBytes"], json!(0.0));
    assert!(
        fast_b.requests().is_empty(),
        "paused queued task must not be requested"
    );

    // Pausing the running task frees its slot; the next queued task runs.
    assert!(exec.pause(&a));
    wait(&q, &a, "paused").await;
    let done_c = wait(&q, &c, "completed").await;
    assert_eq!(done_c["percent"], json!(100));
    assert_eq!(
        fs::read(dir.path().join("c.bin")).unwrap(),
        fast_c.body.as_ref().clone()
    );
    assert_eq!(q.snapshot()[&b]["status"], json!("paused"));
    assert!(
        fast_b.requests().is_empty(),
        "paused task must still not have started"
    );
    assert!(!dir.path().join("a.bin").exists());

    assert!(exec.resume(&b));
    let done_b = wait(&q, &b, "completed").await;
    assert_eq!(done_b["percent"], json!(100));
    assert_eq!(
        fs::read(dir.path().join("b.bin")).unwrap(),
        fast_b.body.as_ref().clone()
    );

    // Cancelling the paused task removes its part; idempotent API edges.
    assert!(!exec.pause("missing-task"));
    assert!(!exec.resume("missing-task"));
    assert!(exec.cancel(&a));
    wait(&q, &a, "cancelled").await;
    assert!(
        d58_part_in(dir.path()).is_none(),
        "cancel of paused task must clean its part"
    );
    assert!(!exec.pause(&b), "completed task is not pausable");
    assert!(!exec.resume(&b), "completed task is not resumable");
}

#[tokio::test]
async fn d58_paused_status_survives_restart_and_resumes_from_disk_checkpoint() {
    const TOTAL: usize = 2 * 1024 * 1024;
    let dir = tempfile::tempdir().unwrap();
    let dir_text = dir.path().to_str().unwrap();
    let store = dir.path().join("transfer_queue.json");
    let source = d58_source(TOTAL, 65536, 40).await;
    let md5 = d58_md5(&source.body);
    let url = source.url.clone();
    let queue = Arc::new(TransferQueue::open(store.clone()));
    let exec = Scheduler::new(queue.clone(), 1, move |_| {
        let url = url.clone();
        async move { Some(url) }
    });
    let id = exec.enqueue_with_md5(
        "f-restart",
        "restart.bin",
        dir_text,
        TOTAL as i64,
        Some(&md5),
    );
    wait(&queue, &id, "downloading").await;
    sleep(Duration::from_millis(200)).await;
    assert!(exec.pause(&id));
    wait(&queue, &id, "paused").await;
    d58_wait_inactive(&exec).await;
    let paused = queue.snapshot()[&id].clone();
    let identity = paused["partIdentity"].clone();
    assert!(identity.is_object());
    let part = d58_part_in(dir.path()).expect("part kept");
    let prefix_len = fs::metadata(&part).unwrap().len();
    drop(exec);
    drop(queue);

    // Reopen the durable queue like a real host restart: paused must not turn
    // into failed, and the part identity/prefix must remain intact.
    let reopened = Arc::new(TransferQueue::open(store));
    let snapshot = reopened.snapshot();
    assert_eq!(snapshot[&id]["status"], json!("paused"));
    assert_eq!(snapshot[&id]["speed"], json!("已暂停"));
    assert_eq!(snapshot[&id]["speedBytes"], json!(0.0));
    assert_eq!(snapshot[&id]["error"], Value::Null);
    assert_eq!(snapshot[&id]["partIdentity"], identity);
    assert_eq!(fs::metadata(&part).unwrap().len(), prefix_len);
    assert!(reopened.snapshot()[&id]["finishTime"].is_null());

    // A new scheduler resumes the persisted paused task from the prefix.
    let url2 = source.url.clone();
    let restarted = Scheduler::new(reopened.clone(), 1, move |_| {
        let url2 = url2.clone();
        async move { Some(url2) }
    });
    assert!(restarted.resume(&id));
    let done = wait(&reopened, &id, "completed").await;
    assert_eq!(done["percent"], json!(100));
    assert_eq!(
        fs::read(dir.path().join("restart.bin")).unwrap(),
        source.body.as_ref().clone()
    );
    assert!(!part.exists());
}

#[tokio::test]
async fn d58_cancel_and_delete_paused_multi_connection_clean_part_and_segmeta() {
    const TOTAL: usize = 9 * 1024 * 1024;
    let q = Arc::new(TransferQueue::new());
    let dir = tempfile::tempdir().unwrap();
    let dir_text = dir.path().to_str().unwrap();
    let source = d58_source(TOTAL, 65536, 25).await;
    let url = source.url.clone();
    let exec = Scheduler::new(q.clone(), 2, move |_| {
        let url = url.clone();
        async move { Some(url) }
    })
    .with_download_connections_provider(|| 4);
    let first = exec.enqueue("f-cancel", "cancel.bin", dir_text, TOTAL as i64);
    let second = exec.enqueue("f-delete", "delete.bin", dir_text, TOTAL as i64);
    wait(&q, &first, "downloading").await;
    wait(&q, &second, "downloading").await;
    sleep(Duration::from_millis(140)).await;
    assert!(exec.pause(&first));
    assert!(exec.pause(&second));
    wait(&q, &first, "paused").await;
    wait(&q, &second, "paused").await;
    d58_wait_inactive(&exec).await;
    let parts: Vec<PathBuf> = fs::read_dir(dir.path())
        .unwrap()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.to_string_lossy().ends_with(".part"))
        .collect();
    assert_eq!(
        parts.len(),
        2,
        "both paused multi-connection parts kept: {parts:?}"
    );
    for part in &parts {
        assert!(meta_path(part).exists(), "segmeta kept while paused");
        assert_eq!(segment_state(part), SegmentState::Incomplete);
    }

    // Cancel one paused task: part + segmeta must be deleted.
    assert!(exec.cancel(&first));
    wait(&q, &first, "cancelled").await;
    let first_part = parts
        .iter()
        .find(|part| {
            let name = part.file_name().unwrap().to_string_lossy().to_string();
            let _ = name;
            // match through the task's persisted sidecar is not available after
            // cancel, so check which one disappeared.
            !part.exists()
        })
        .cloned();
    assert!(
        first_part.is_some(),
        "cancel must remove one paused part + segmeta"
    );
    let remaining = d58_part_in(dir.path()).expect("deleted task's paused part still present");
    assert!(meta_path(&remaining).exists());

    // Delete the other paused task (deleteFile=false still cleans half-product).
    let removed = exec.remove(Some(&second), false);
    assert_eq!(removed["deleted"], json!(true));
    assert_eq!(removed["fileDeleted"], json!(true), "{removed}");
    assert!(
        d58_part_in(dir.path()).is_none(),
        "delete must remove paused part"
    );
    assert!(
        !meta_path(&remaining).exists(),
        "delete must remove paused segmeta"
    );
    assert!(q.snapshot().get(&second).is_none());
}

#[tokio::test]
async fn d58_two_multi_connection_tasks_share_limit_smoothly_and_balanced() {
    const PER_TASK: usize = 20 * 1024 * 1024;
    const LIMIT_KBPS: u64 = 16 * 1024; // 16 MiB/s total
    let q = Arc::new(TransferQueue::new());
    let dir = tempfile::tempdir().unwrap();
    let dir_text = dir.path().to_str().unwrap();
    let source_a = d58_source(PER_TASK, 65536, 0).await;
    let source_b = d58_source(PER_TASK, 65536, 0).await;
    let (url_a, url_b) = (source_a.url.clone(), source_b.url.clone());
    let exec = Scheduler::new(q.clone(), 2, move |id| {
        let url = if id == "f-a" {
            url_a.clone()
        } else {
            url_b.clone()
        };
        async move { Some(url) }
    })
    .with_download_connections_provider(|| 4)
    .with_download_limit_provider(move || Some(LIMIT_KBPS * 1024));
    let start = std::time::Instant::now();
    let a = exec.enqueue("f-a", "a.bin", dir_text, PER_TASK as i64);
    let b = exec.enqueue("f-b", "b.bin", dir_text, PER_TASK as i64);
    wait(&q, &a, "downloading").await;
    wait(&q, &b, "downloading").await;
    let mut samples: Vec<(f64, f64)> = Vec::new();
    let finishes;
    loop {
        let snap = q.snapshot();
        let sa = snap[&a]["speedBytes"].as_f64().unwrap_or(0.0);
        let sb = snap[&b]["speedBytes"].as_f64().unwrap_or(0.0);
        if snap[&a]["status"] == "downloading" && snap[&b]["status"] == "downloading" {
            samples.push((sa, sb));
        }
        if snap[&a]["status"] == "completed" && snap[&b]["status"] == "completed" {
            finishes = start.elapsed().as_secs_f64();
            break;
        }
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "downloads did not finish"
        );
        sleep(Duration::from_millis(60)).await;
    }
    let limit = (LIMIT_KBPS * 1024) as f64;
    // 5 s style aggregate check (here 40 MiB at 16 MiB/s ≈ 2.5 s with 1 MiB burst).
    let total = (2 * PER_TASK) as f64;
    let average = total / finishes.max(0.001);
    assert!(
        average <= limit * 1.05,
        "aggregate average {average} exceeded 1.05x limit {limit}"
    );
    // Only samples after the first 0.8 s speed window can reflect steady state.
    let steady: Vec<(f64, f64)> = samples
        .into_iter()
        .skip(12)
        .filter(|(sa, sb)| *sa > 0.0 || *sb > 0.0)
        .collect();
    assert!(!steady.is_empty(), "no steady speed samples collected");
    let max_combined = steady.iter().map(|(sa, sb)| sa + sb).fold(0.0f64, f64::max);
    assert!(
        max_combined <= limit * 1.20,
        "0.8 s speed samples spiked: {max_combined} vs limit {limit}"
    );
    let avg_a = steady.iter().map(|(sa, _)| *sa).sum::<f64>() / steady.len() as f64;
    let avg_b = steady.iter().map(|(_, sb)| *sb).sum::<f64>() / steady.len() as f64;
    let (low, high) = if avg_a > avg_b {
        (avg_b, avg_a)
    } else {
        (avg_a, avg_b)
    };
    assert!(low > limit * 0.25, "one task starved: a={avg_a} b={avg_b}");
    assert!(
        high <= low * 1.5,
        "tasks were not served fairly: a={avg_a} b={avg_b}"
    );
    assert_eq!(
        fs::read(dir.path().join("a.bin")).unwrap(),
        source_a.body.as_ref().clone()
    );
    assert_eq!(
        fs::read(dir.path().join("b.bin")).unwrap(),
        source_b.body.as_ref().clone()
    );
    assert!(d58_part_in(dir.path()).is_none());
}

#[tokio::test]
async fn d80_same_path_pending_task_does_not_block_unrelated_queue_head() {
    let q = Arc::new(TransferQueue::new());
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_str().unwrap().to_owned();
    let exec = Scheduler::new(q.clone(), 2, move |id| async move {
        if id == "fa" {
            std::future::pending::<Option<String>>().await
        } else {
            None
        }
    });
    let a = exec.enqueue("fa", "same.bin", &path, 1);
    let b = exec.enqueue("fb", "same.bin", &path, 1);
    let c = exec.enqueue("fc", "other.bin", &path, 1);
    // A occupies slot 1 (getting_url) and reserves same.bin; B is head pending
    // on the same path but must not block C with a different path in slot 2.
    let started = timeout(Duration::from_secs(2), async {
        loop {
            let snap = q.snapshot();
            if snap[&a]["status"] != "pending" && snap[&c]["status"] != "pending" {
                return snap;
            }
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("unrelated pending task was blocked by same-path collision");
    assert_eq!(
        started[&b]["status"], "pending",
        "conflicting path must wait"
    );
    assert_ne!(started[&c]["status"], "pending", "other path must start");
    exec.cancel_all();
}

#[tokio::test]
async fn d90_download_diagnostics_log_fields_stop_when_paused_and_redact() {
    use std::sync::atomic::{AtomicU64, Ordering};
    const TOTAL: i64 = 2 * 1024 * 1024;
    let q = Arc::new(TransferQueue::new());
    let dir = tempfile::tempdir().unwrap();
    let logs = guangyapan_hash::local_admin::LogStore::new();
    let source = d53_source(TOTAL as usize, D53Mode::Normal, 0).await;
    let url = format!("{}?token=SUPERSECRET&sig=HIDDEN", source.url);
    let kbps = Arc::new(AtomicU64::new(512));
    let read = kbps.clone();
    let exec = Scheduler::new(q.clone(), 2, move |_| {
        let url = url.clone();
        async move { Some(url) }
    })
    .with_logs(logs.clone())
    .with_download_diagnostics_provider(|| true)
    .with_download_limit_provider(move || {
        let value = read.load(Ordering::Relaxed);
        (value > 0).then_some(value * 1024)
    })
    .with_download_buffer_cap_provider(|| Some(256 * 1024))
    .with_download_connections_provider(|| 1);
    let id = exec.enqueue(
        "diag-task",
        "限速 测试.bin",
        dir.path().to_str().unwrap().replace('\\', "/").as_str(),
        TOTAL,
    );
    wait(&q, &id, "downloading").await;
    // First 1 s sample + start event details.
    sleep(Duration::from_millis(1300)).await;
    kbps.store(1024, Ordering::Relaxed);
    sleep(Duration::from_millis(1300)).await;
    let samples = |logs: &guangyapan_hash::local_admin::LogStore| -> Vec<(String, String)> {
        logs.get_logs(Some("download"), None, None, 400, 0)["logs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| {
                (
                    entry["message"].as_str().unwrap_or_default().to_owned(),
                    entry["details"].as_str().unwrap_or_default().to_owned(),
                )
            })
            .collect()
    };
    let entries = samples(&logs);
    let diag_messages: Vec<&(String, String)> = entries
        .iter()
        .filter(|(message, _)| message.contains("下载诊断"))
        .collect();
    assert!(
        diag_messages.iter().any(
            |(_, details)| details.contains("event=sample") && details.contains("schema=d90v1")
        ),
        "expected periodic diagnostic sample: {diag_messages:?}"
    );
    assert!(
        diag_messages
            .iter()
            .any(|(message, details)| message.contains("限速变化")
                && details.contains("event=limit_change")
                && details.contains("oldLimitKib=512")
                && details.contains("newLimitKib=1024")),
        "expected limit change event: {diag_messages:?}"
    );
    let sample = diag_messages
        .iter()
        .find(|(_, details)| details.contains("event=sample"))
        .unwrap();
    for field in [
        "schema=d90v1",
        "event=sample",
        "taskId=",
        "fileName=限速 测试.bin",
        "status=downloading",
        "downloadedBytes=",
        "totalBytes=2097152",
        "percent=",
        "remainingBytes=",
        "intervalMs=",
        "intervalBytes=",
        "intervalBytesPerSec=",
        "attemptWrittenBytes=",
        "avgBytesPerSec=",
        "taskSpeedBytes=",
        "limitMode=limited",
        "limitKib=",
        "connections=single",
        "effectiveConnections=1",
        "bufferKib=256",
        "segMode=single",
        "segments=1",
        "segProgress=",
        "slots=2",
        "activeTasks=1",
        "queueDownloading=1",
        "queuePending=0",
        "queuePaused=0",
        "queueLockWaitUs=",
        "topSpeedBytes=",
        "summaryDownloadBytes=",
        "summarySmoothedBytes=",
        "summaryRemainingBytes=",
        "etaSeconds=",
        "activeSegments=",
    ] {
        assert!(
            sample.1.contains(field),
            "missing diagnostic field {field} in: {}",
            sample.1
        );
    }
    assert!(
        entries
            .iter()
            .any(|(message, details)| message.contains("开始下载任务")
                && details.contains("[DL_DIAG]")
                && details.contains("event=start"))
    );
    // Pause: event + summary, then the 1 s sampler must stop completely.
    assert!(exec.pause(&id));
    d58_wait_inactive(&exec).await;
    sleep(Duration::from_millis(400)).await;
    let before_pause_wait = entries.len();
    let pause_entries = samples(&logs);
    assert!(
        pause_entries
            .iter()
            .any(|(message, details)| message.contains("暂停下载任务")
                && details.contains("event=pause")),
        "missing pause event details"
    );
    assert!(
        pause_entries
            .iter()
            .any(|(message, details)| message.contains("下载诊断汇总")
                && details.contains("event=paused")
                && details.contains("finalStatus=paused")
                && details.contains("avgBytesPerSec=")
                && details.contains("elapsedMs=")),
        "missing pause summary: {pause_entries:?}"
    );
    assert!(
        pause_entries
            .iter()
            .any(|(_, details)| details.contains("event=paused")
                && details.contains("writtenBytes=1966080")
                && details.contains("finalBytes=1966080")),
        "pause summary must report bytes written in the attempt: {pause_entries:?}"
    );
    let paused_samples = pause_entries
        .iter()
        .filter(|(_, details)| details.contains("event=sample"))
        .count();
    sleep(Duration::from_millis(1600)).await;
    let after_wait = samples(&logs);
    assert_eq!(
        after_wait
            .iter()
            .filter(|(_, details)| details.contains("event=sample"))
            .count(),
        paused_samples,
        "paused task must not keep emitting periodic samples"
    );
    assert!(
        after_wait.len() >= pause_entries.len() && before_pause_wait <= after_wait.len(),
        "log store should stay append-only during pause"
    );
    // Resume and finish; completion summary includes average rate and elapsed.
    assert!(exec.resume(&id));
    let done = wait(&q, &id, "completed").await;
    assert_eq!(done["downloadedBytes"], json!(TOTAL));
    sleep(Duration::from_millis(1200)).await;
    let finished = samples(&logs);
    assert!(
        finished
            .iter()
            .any(|(message, details)| message.contains("继续下载任务")
                && details.contains("event=resume")),
        "missing resume event details"
    );
    assert!(
        finished
            .iter()
            .any(|(message, details)| message.contains("下载完成")
                && details.contains("[DL_DIAG]")
                && details.contains("event=complete")
                && details.contains("finalStatus=completed")
                && details.contains("elapsedMs=")
                && details.contains("avgBytesPerSec=")
                && details.contains("limitKib=1024")
                && details.contains("connections=single")
                && details.contains("writtenBytes=2097152")
                && details.contains("segMode=")),
        "missing completion summary: {finished:?}"
    );
    let completed_samples = finished
        .iter()
        .filter(|(_, details)| details.contains("event=sample"))
        .count();
    // ~2 s active at 512 KiB/s then ~1 s at 1 MiB/s: bounded, not spam.
    assert!(
        (2..=10).contains(&completed_samples),
        "unexpected periodic sample count {completed_samples}"
    );
    sleep(Duration::from_millis(1300)).await;
    assert_eq!(
        samples(&logs)
            .iter()
            .filter(|(_, details)| details.contains("event=sample"))
            .count(),
        completed_samples,
        "completed task must stop periodic samples"
    );
    // No URL, query token, account or body ever reaches the log export.
    let exported = logs.export_text();
    assert!(!exported.contains("SUPERSECRET"), "secret leaked");
    assert!(!exported.contains("HIDDEN"), "signature leaked");
    assert!(!exported.contains("http://"), "URL leaked");
    assert!(!exported.contains("sig="), "query leaked");
}

#[tokio::test]
async fn d90_diagnostics_report_segmented_progress_fields() {
    use std::sync::atomic::{AtomicU64, Ordering};
    const TOTAL: i64 = 8 * 1024 * 1024;
    let q = Arc::new(TransferQueue::new());
    let dir = tempfile::tempdir().unwrap();
    let logs = guangyapan_hash::local_admin::LogStore::new();
    let source = d53_source(TOTAL as usize, D53Mode::Normal, 0).await;
    let url = source.url.clone();
    let rate = Arc::new(AtomicU64::new(4 * 1024 * 1024));
    let read = rate.clone();
    let exec = Scheduler::new(q.clone(), 1, move |_| {
        let url = url.clone();
        async move { Some(url) }
    })
    .with_logs(logs.clone())
    .with_download_diagnostics_provider(|| true)
    .with_download_limit_provider(move || Some(read.load(Ordering::Relaxed)))
    .with_download_buffer_cap_provider(|| Some(512 * 1024))
    .with_download_connections_provider(|| 4);
    let id = exec.enqueue(
        "seg-diag",
        "segmented.bin",
        dir.path().to_str().unwrap(),
        TOTAL,
    );
    wait(&q, &id, "downloading").await;
    let done = wait(&q, &id, "completed").await;
    assert_eq!(done["downloadedBytes"], json!(TOTAL));
    let entries = logs.get_logs(Some("download"), None, None, 200, 0);
    let messages: Vec<(String, String)> = entries["logs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| {
            (
                entry["message"].as_str().unwrap_or_default().to_owned(),
                entry["details"].as_str().unwrap_or_default().to_owned(),
            )
        })
        .collect();
    let sample = messages
        .iter()
        .find(|(_, details)| details.contains("event=sample"))
        .expect("a 1 s sample while downloading");
    assert!(sample.1.contains("segMode=segmented"), "{}", sample.1);
    assert!(sample.1.contains("segments=4"), "{}", sample.1);
    assert!(sample.1.contains("activeSegments=4"), "{}", sample.1);
    assert!(!sample.1.contains("segWrittenBytes=0 "), "{}", sample.1);
    assert!(
        sample.1.contains("segProgress=") && sample.1.matches('/').count() >= 4,
        "{}",
        sample.1
    );
    assert!(sample.1.contains("connections=4"), "{}", sample.1);
    assert!(sample.1.contains("effectiveConnections=4"), "{}", sample.1);
    let complete = messages
        .iter()
        .find(|(message, details)| {
            message.contains("下载完成") && details.contains("event=complete")
        })
        .expect("completion diagnostics");
    assert!(complete.1.contains("segMode=segmented"), "{}", complete.1);
    assert!(
        complete.1.contains("finalStatus=completed"),
        "{}",
        complete.1
    );
    assert!(complete.1.contains("avgBytesPerSec="), "{}", complete.1);
    assert!(complete.1.contains("elapsedMs="), "{}", complete.1);
}

#[tokio::test]
async fn d91_diagnostics_default_off_keeps_base_events_without_samples() {
    use std::sync::atomic::{AtomicU64, Ordering};
    const TOTAL: i64 = 2 * 1024 * 1024;
    let q = Arc::new(TransferQueue::new());
    let dir = tempfile::tempdir().unwrap();
    let logs = guangyapan_hash::local_admin::LogStore::new();
    let source = d53_source(TOTAL as usize, D53Mode::Normal, 0).await;
    let url = source.url.clone();
    let kbps = Arc::new(AtomicU64::new(512));
    let read = kbps.clone();
    let exec = Scheduler::new(q.clone(), 1, move |_| {
        let url = url.clone();
        async move { Some(url) }
    })
    .with_logs(logs.clone())
    .with_download_limit_provider(move || {
        let value = read.load(Ordering::Relaxed);
        (value > 0).then_some(value * 1024)
    })
    .with_download_connections_provider(|| 1);
    let id = exec.enqueue(
        "diag-off",
        "off.bin",
        dir.path().to_str().unwrap().replace('\\', "/").as_str(),
        TOTAL,
    );
    wait(&q, &id, "downloading").await;
    sleep(Duration::from_millis(1300)).await;
    kbps.store(1024, Ordering::Relaxed);
    sleep(Duration::from_millis(400)).await;
    assert!(exec.pause(&id));
    d58_wait_inactive(&exec).await;
    assert!(exec.resume(&id));
    let done = wait(&q, &id, "completed").await;
    assert_eq!(done["downloadedBytes"], json!(TOTAL));
    let entries: Vec<(String, String)> =
        logs.get_logs(Some("download"), None, None, 400, 0)["logs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| {
                (
                    entry["message"].as_str().unwrap_or_default().to_owned(),
                    entry["details"].as_str().unwrap_or_default().to_owned(),
                )
            })
            .collect();
    assert!(
        entries
            .iter()
            .any(|(message, _)| message.contains("开始下载任务")),
        "base start log must stay: {entries:?}"
    );
    assert!(
        entries
            .iter()
            .any(|(message, _)| message.contains("暂停下载任务")),
        "base pause log must stay: {entries:?}"
    );
    assert!(
        entries
            .iter()
            .any(|(message, _)| message.contains("继续下载任务")),
        "base resume log must stay: {entries:?}"
    );
    assert!(
        entries
            .iter()
            .any(|(message, _)| message.contains("下载完成")),
        "base completion log must stay: {entries:?}"
    );
    for (message, details) in &entries {
        assert!(
            !message.contains("下载诊断"),
            "disabled diagnostics emitted a message: {message} | {details}"
        );
        for forbidden in [
            "[DL_DIAG]",
            "schema=d90v1",
            "event=sample",
            "event=start",
            "event=pause",
            "event=resume",
            "event=complete",
            "event=limit_change",
        ] {
            assert!(
                !details.contains(forbidden),
                "disabled diagnostics emitted {forbidden}: {message} | {details}"
            );
        }
    }
}

#[tokio::test]
async fn d91_diagnostics_toggle_applies_live_on_running_task() {
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    const TOTAL: i64 = 32 * 1024 * 1024;
    let q = Arc::new(TransferQueue::new());
    let dir = tempfile::tempdir().unwrap();
    let logs = guangyapan_hash::local_admin::LogStore::new();
    let source = d53_source(TOTAL as usize, D53Mode::Normal, 0).await;
    let url = source.url.clone();
    let kbps = Arc::new(AtomicU64::new(1024));
    let read = kbps.clone();
    let enabled = Arc::new(AtomicBool::new(false));
    let enabled_read = enabled.clone();
    let exec = Scheduler::new(q.clone(), 1, move |_| {
        let url = url.clone();
        async move { Some(url) }
    })
    .with_logs(logs.clone())
    .with_download_diagnostics_provider(move || enabled_read.load(Ordering::Relaxed))
    .with_download_limit_provider(move || {
        let value = read.load(Ordering::Relaxed);
        (value > 0).then_some(value * 1024)
    })
    .with_download_connections_provider(|| 1);
    let id = exec.enqueue(
        "diag-live",
        "live.bin",
        dir.path().to_str().unwrap().replace('\\', "/").as_str(),
        TOTAL,
    );
    wait(&q, &id, "downloading").await;
    let diag_count = |logs: &guangyapan_hash::local_admin::LogStore| -> usize {
        logs.get_logs(Some("download"), None, None, 400, 0)["logs"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|entry| {
                let message = entry["message"].as_str().unwrap_or_default();
                let details = entry["details"].as_str().unwrap_or_default();
                message.contains("下载诊断") || details.contains("schema=d90v1")
            })
            .count()
    };
    sleep(Duration::from_millis(1300)).await;
    assert_eq!(diag_count(&logs), 0, "off at start emits no diagnostics");
    enabled.store(true, Ordering::Relaxed);
    sleep(Duration::from_millis(1400)).await;
    assert!(
        diag_count(&logs) >= 1,
        "enabling starts the next sample tick"
    );
    kbps.store(2048, Ordering::Relaxed);
    sleep(Duration::from_millis(1300)).await;
    let entries = logs.get_logs(Some("download"), None, None, 400, 0)["logs"]
        .as_array()
        .unwrap()
        .clone();
    assert!(
        entries.iter().any(|entry| {
            entry["details"]
                .as_str()
                .unwrap_or_default()
                .contains("event=limit_change")
        }),
        "enabled diagnostics records limit changes: {entries:?}"
    );
    enabled.store(false, Ordering::Relaxed);
    sleep(Duration::from_millis(150)).await;
    let paused_count = diag_count(&logs);
    sleep(Duration::from_millis(1500)).await;
    assert_eq!(
        diag_count(&logs),
        paused_count,
        "disabling must stop subsequent diagnostics immediately"
    );
    enabled.store(true, Ordering::Relaxed);
    sleep(Duration::from_millis(1400)).await;
    assert!(
        diag_count(&logs) > paused_count,
        "re-enabling resumes diagnostics on the next tick"
    );
    assert!(exec.cancel(&id));
    d58_wait_inactive(&exec).await;
}

#[tokio::test]
async fn d91_remove_active_single_download_cancels_worker_and_keeps_target() {
    const TOTAL: usize = 4 * 1024 * 1024;
    let q = Arc::new(TransferQueue::new());
    let dir = tempfile::tempdir().unwrap();
    let logs = guangyapan_hash::local_admin::LogStore::new();
    let source = d58_source(TOTAL, 65536, 20).await;
    let url = source.url.clone();
    let exec = Scheduler::new(q.clone(), 1, move |_| {
        let url = url.clone();
        async move { Some(url) }
    })
    .with_logs(logs.clone())
    .with_download_connections_provider(|| 1);
    let target = dir.path().join("active.bin");
    fs::write(&target, b"KEEP").unwrap();
    let id = exec.enqueue(
        "active-single",
        "active.bin",
        dir.path().to_str().unwrap().replace('\\', "/").as_str(),
        TOTAL as i64,
    );
    wait(&q, &id, "downloading").await;
    let part = timeout(Duration::from_secs(5), async {
        loop {
            if let Some(part) = d58_part_in(dir.path()) {
                return part;
            }
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("part was never created");
    sleep(Duration::from_millis(80)).await;
    let removed = exec.remove(Some(&id), true);
    assert_eq!(removed["success"], json!(true));
    assert_eq!(removed["deleted"], json!(true));
    assert_eq!(removed["fileDeleted"], json!(true), "{removed}");
    assert_eq!(removed["fileDeleteStatus"], json!("partial"), "{removed}");
    assert!(
        removed["fileDeleteReason"]
            .as_str()
            .is_some_and(|reason| reason.contains("既有文件")),
        "{removed}"
    );
    assert_eq!(removed["cleared"], json!(1), "{removed}");
    assert!(q.snapshot().get(id.as_str()).is_none());
    d58_wait_inactive(&exec).await;
    sleep(Duration::from_millis(100)).await;
    assert!(!part.exists(), "active single part must be cleaned");
    assert!(!meta_path(&part).exists());
    assert_eq!(
        fs::read(&target).unwrap(),
        b"KEEP",
        "deleting an unpublished active task must never delete an existing target"
    );
    assert!(
        q.snapshot().as_object().unwrap().is_empty(),
        "deleted active task must not be resurrected by the late worker exit"
    );
    let entries: Vec<(String, String)> =
        logs.get_logs(Some("download"), None, None, 200, 0)["logs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| {
                (
                    entry["message"].as_str().unwrap_or_default().to_owned(),
                    entry["details"].as_str().unwrap_or_default().to_owned(),
                )
            })
            .collect();
    assert!(
        entries
            .iter()
            .any(|(message, _)| message.contains("移除下载任务") && message.contains("active.bin")),
        "removal log must carry the task name: {entries:?}"
    );
    assert!(
        !entries
            .iter()
            .any(|(message, _)| message.trim_end() == "🗑️ 移除下载任务:"),
        "must not log an empty task name: {entries:?}"
    );
}

#[tokio::test]
async fn d91_remove_active_multi_download_cleans_part_and_segmeta() {
    const TOTAL: usize = 9 * 1024 * 1024;
    let q = Arc::new(TransferQueue::new());
    let dir = tempfile::tempdir().unwrap();
    let source = d58_source(TOTAL, 65536, 8).await;
    let url = source.url.clone();
    let exec = Scheduler::new(q.clone(), 1, move |_| {
        let url = url.clone();
        async move { Some(url) }
    })
    .with_download_connections_provider(|| 4);
    let id = exec.enqueue(
        "active-multi",
        "multi.bin",
        dir.path().to_str().unwrap().replace('\\', "/").as_str(),
        TOTAL as i64,
    );
    wait(&q, &id, "downloading").await;
    let part = timeout(Duration::from_secs(5), async {
        loop {
            if let Some(part) = d58_part_in(dir.path())
                && meta_path(&part).exists()
            {
                return part;
            }
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("multi part sidecar was never created");
    sleep(Duration::from_millis(80)).await;
    let removed = exec.remove(Some(&id), true);
    assert_eq!(removed["deleted"], json!(true), "{removed}");
    assert_eq!(removed["fileDeleted"], json!(true), "{removed}");
    assert_eq!(removed["fileDeleteStatus"], json!("deleted"), "{removed}");
    assert!(
        removed["fileDelete"]["artifactsDeleted"].as_u64().unwrap() >= 2,
        "{removed}"
    );
    assert_eq!(removed["cleared"], json!(1), "{removed}");
    assert!(q.snapshot().get(id.as_str()).is_none());
    d58_wait_inactive(&exec).await;
    sleep(Duration::from_millis(100)).await;
    assert!(!part.exists(), "active multi part must be cleaned");
    assert!(!meta_path(&part).exists(), "active segmeta must be cleaned");
    assert!(!dir.path().join("multi.bin").exists());
    assert!(q.snapshot().as_object().unwrap().is_empty());
}

#[tokio::test]
async fn d91_remove_pending_and_getting_url_tasks_never_start_or_ghost() {
    let q = Arc::new(TransferQueue::new());
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().to_str().unwrap().replace('\\', "/");
    // First task holds the only slot in getting_url; second is pending.
    let first = q.enqueue("slow-first", "first.bin", &base, 1);
    let exec = Scheduler::new(q.clone(), 1, move |_| async {
        std::future::pending::<Option<String>>().await
    });
    exec.schedule();
    wait(&q, &first, "getting_url").await;
    let pending_id = {
        let mut s = exec.lock();
        let second = TransferQueue::insert(&mut s, "pending-second", "second.bin", &base, 1);
        s.mark_ready(&second);
        s.commit();
        second
    };
    assert_eq!(q.snapshot()[&pending_id]["status"], json!("pending"));
    let removed_pending = exec.remove(Some(&pending_id), true);
    assert_eq!(removed_pending["deleted"], json!(true), "{removed_pending}");
    assert!(q.snapshot().get(pending_id.as_str()).is_none());
    // Removing the getting_url task cancels its resolver without a ghost row.
    let removed_active = exec.remove(Some(&first), false);
    assert_eq!(removed_active["deleted"], json!(true), "{removed_active}");
    assert!(q.snapshot().get(first.as_str()).is_none());
    d58_wait_inactive(&exec).await;
    sleep(Duration::from_millis(100)).await;
    assert!(
        q.snapshot().as_object().unwrap().is_empty(),
        "neither removed task may reappear: {:?}",
        q.snapshot()
    );
    // A later enqueue still schedules normally (ready queue did not keep ghosts).
    let third = exec.enqueue("third", "third.bin", &base, 1);
    wait(&q, &third, "getting_url").await;
    assert_eq!(exec.cancel_all(), 1);
    d58_wait_inactive(&exec).await;
}

#[tokio::test]
async fn d91_remove_missing_id_does_not_log_empty_name() {
    let q = Arc::new(TransferQueue::new());
    let dir = tempfile::tempdir().unwrap();
    let logs = guangyapan_hash::local_admin::LogStore::new();
    let exec = Scheduler::unavailable(q.clone(), 1).with_logs(logs.clone());
    let removed = exec.remove(Some("missing-id"), true);
    assert_eq!(removed["success"], json!(true));
    assert_eq!(removed["deleted"], json!(false));
    assert_eq!(removed["cleared"], json!(0));
    let entries = logs.get_logs(Some("download"), None, None, 100, 0)["logs"]
        .as_array()
        .unwrap()
        .clone();
    assert!(
        entries.is_empty(),
        "missing id must not write an empty-name log line: {entries:?}"
    );
    let _ = dir;
}

#[tokio::test]
async fn d91_remove_active_task_does_not_persist_after_restart() {
    let dir = tempfile::tempdir().unwrap();
    let store = dir.path().join("queue.json");
    let queue = Arc::new(TransferQueue::open(store.clone()));
    let base = dir.path().to_str().unwrap().replace('\\', "/");
    let exec = Scheduler::new(queue.clone(), 1, move |_| async {
        std::future::pending::<Option<String>>().await
    });
    let id = exec.enqueue("active-persist", "persist.bin", &base, 1);
    wait(&queue, &id, "getting_url").await;
    let removed = exec.remove(Some(&id), true);
    assert_eq!(removed["deleted"], json!(true), "{removed}");
    assert!(queue.snapshot().get(id.as_str()).is_none());
    d58_wait_inactive(&exec).await;
    drop(exec);
    drop(queue);
    let reopened = TransferQueue::open(store);
    assert!(
        reopened.snapshot().get(id.as_str()).is_none(),
        "removed active task must stay deleted after restart: {:?}",
        reopened.snapshot()
    );
    assert!(reopened.snapshot().as_object().unwrap().is_empty());
}

#[tokio::test]
async fn d91_remove_active_task_keeps_other_same_path_task_running() {
    const SLOW: usize = 4 * 1024 * 1024;
    const FAST: usize = 1024 * 1024;
    let q = Arc::new(TransferQueue::new());
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().to_str().unwrap().replace('\\', "/");
    let slow = d58_source(SLOW, 65536, 20).await;
    let fast = d58_source(FAST, 65536, 0).await;
    let (slow_url, fast_url) = (slow.url.clone(), fast.url.clone());
    let exec = Scheduler::new(q.clone(), 1, move |id| {
        let url = if id == "first" {
            slow_url.clone()
        } else {
            fast_url.clone()
        };
        async move { Some(url) }
    })
    .with_download_connections_provider(|| 1);
    let first = exec.enqueue("first", "same.bin", &base, SLOW as i64);
    let second = exec.enqueue("second", "same.bin", &base, FAST as i64);
    wait(&q, &first, "downloading").await;
    assert_eq!(q.snapshot()[&second]["status"], json!("pending"));
    sleep(Duration::from_millis(120)).await;
    let removed = exec.remove(Some(&first), true);
    assert_eq!(removed["deleted"], json!(true), "{removed}");
    assert!(q.snapshot().get(first.as_str()).is_none());
    // The same-path pending task must still run and deliver its own file.
    let done = wait(&q, &second, "completed").await;
    assert_eq!(done["downloadedBytes"], json!(FAST as u64));
    assert_eq!(
        fs::read(dir.path().join("same.bin")).unwrap(),
        fast.body.as_ref().clone()
    );
    assert!(q.snapshot().get(first.as_str()).is_none());
}

// ---------------------------------------------------------------------------
// deleteFile contract regressions (task-owned artifacts, receipts, reasons)
// ---------------------------------------------------------------------------

fn manual_task(
    q: &TransferQueue,
    file_id: &str,
    name: &str,
    dir: &str,
    size: i64,
) -> (String, PathBuf) {
    let id = q.enqueue(file_id, name, dir, size);
    (id.clone(), Path::new(dir).join(name))
}

fn set_status(exec: &Scheduler, id: &str, status: &str) {
    let mut s = exec.lock();
    if let Some(task) = s.tasks.get_mut(id) {
        task["status"] = json!(status);
    }
}

async fn delayed_header_source(
    total: usize,
) -> (String, Arc<tokio::sync::Notify>, Arc<tokio::sync::Notify>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/delayed", listener.local_addr().unwrap());
    let seen = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let seen_task = seen.clone();
    let release_task = release.clone();
    tokio::spawn(async move {
        let Ok((mut socket, _)) = listener.accept().await else {
            return;
        };
        let mut head = Vec::new();
        let mut buf = [0u8; 1024];
        while !head.ends_with(b"\r\n\r\n") && head.len() < 16384 {
            match socket.read(&mut buf).await {
                Ok(0) | Err(_) => return,
                Ok(n) => head.extend_from_slice(&buf[..n]),
            }
        }
        seen_task.notify_one();
        release_task.notified().await;
        let body = d58_payload(total);
        let header = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        let _ = socket.write_all(header.as_bytes()).await;
        let _ = socket.write_all(&body).await;
    });
    (url, seen, release)
}

#[tokio::test]
async fn delete_file_active_without_target_reports_deleted() {
    const TOTAL: usize = 2 * 1024 * 1024;
    let q = Arc::new(TransferQueue::new());
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().to_str().unwrap().replace('\\', "/");
    let source = d58_source(TOTAL, 65536, 20).await;
    let url = source.url.clone();
    let exec = Scheduler::new(q.clone(), 1, move |_| {
        let url = url.clone();
        async move { Some(url) }
    })
    .with_download_connections_provider(|| 1);
    let id = exec.enqueue("active-plain", "plain.bin", &base, TOTAL as i64);
    wait(&q, &id, "downloading").await;
    let part = timeout(Duration::from_secs(5), async {
        loop {
            if let Some(part) = d58_part_in(dir.path()) {
                return part;
            }
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("part was never created");
    sleep(Duration::from_millis(60)).await;
    let removed = exec.remove(Some(&id), true);
    assert_eq!(removed["fileDeleted"], json!(true), "{removed}");
    assert_eq!(removed["filesDeleted"], json!(1), "{removed}");
    assert_eq!(removed["fileDeleteStatus"], json!("deleted"), "{removed}");
    assert!(
        removed["fileDelete"]["artifactsDeleted"].as_u64().unwrap() >= 1,
        "{removed}"
    );
    assert!(removed.get("error").is_none(), "{removed}");
    d58_wait_inactive(&exec).await;
    sleep(Duration::from_millis(80)).await;
    assert!(!part.exists());
    assert!(!meta_path(&part).exists());
    assert!(!dir.path().join("plain.bin").exists());
}

#[tokio::test]
async fn delete_file_active_part_already_cleaned_reports_cleaned() {
    const TOTAL: usize = 2 * 1024 * 1024;
    let q = Arc::new(TransferQueue::new());
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().to_str().unwrap().replace('\\', "/");
    let source = d58_source(TOTAL, 65536, 20).await;
    let url = source.url.clone();
    let exec = Scheduler::new(q.clone(), 1, move |_| {
        let url = url.clone();
        async move { Some(url) }
    })
    .with_download_connections_provider(|| 1);
    let id = exec.enqueue("active-cleaned", "cleaned.bin", &base, TOTAL as i64);
    wait(&q, &id, "downloading").await;
    // Wait until progress proves the task-owned part existed on disk.
    timeout(Duration::from_secs(5), async {
        loop {
            if q.snapshot()[&id]["downloadedBytes"].as_u64().unwrap_or(0) > 0 {
                break;
            }
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("no progress");
    let part = d58_part_in(dir.path()).expect("part exists");
    // Simulate the cancelled worker winning the cleanup race before remove().
    fs::remove_file(&part).unwrap();
    let removed = exec.remove(Some(&id), true);
    assert_eq!(removed["fileDeleted"], json!(true), "{removed}");
    assert_eq!(removed["filesDeleted"], json!(1), "{removed}");
    assert_eq!(removed["fileDeleteStatus"], json!("cleaned"), "{removed}");
    assert!(removed.get("error").is_none(), "{removed}");
    d58_wait_inactive(&exec).await;
    sleep(Duration::from_millis(80)).await;
    assert!(!part.exists());
    assert!(!meta_path(&part).exists());
}

#[tokio::test]
async fn delete_file_active_before_part_created_reports_none_and_leaves_no_artifacts() {
    const TOTAL: usize = 2 * 1024 * 1024;
    let q = Arc::new(TransferQueue::new());
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().to_str().unwrap().replace('\\', "/");
    let (url, seen, release) = delayed_header_source(TOTAL).await;
    let exec = Scheduler::new(q.clone(), 1, move |_| {
        let url = url.clone();
        async move { Some(url) }
    })
    .with_download_connections_provider(|| 1);
    let id = exec.enqueue("active-race", "race.bin", &base, TOTAL as i64);
    wait(&q, &id, "downloading").await;
    timeout(Duration::from_secs(5), seen.notified())
        .await
        .expect("worker never reached the HTTP request");
    assert!(!dir.path().join("race.bin").exists());
    let removed = exec.remove(Some(&id), true);
    assert_eq!(removed["fileDeleted"], json!(false), "{removed}");
    assert_eq!(removed["filesDeleted"], json!(0), "{removed}");
    assert_eq!(removed["fileDeleteStatus"], json!("none"), "{removed}");
    assert!(
        removed["fileDeleteReason"]
            .as_str()
            .is_some_and(|r| r.contains("未发现可删除的本地文件")),
        "{removed}"
    );
    // Let the cancelled request finish so the worker unwinds.
    release.notify_one();
    d58_wait_inactive(&exec).await;
    sleep(Duration::from_millis(100)).await;
    let leftovers: Vec<String> = fs::read_dir(dir.path())
        .unwrap()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    assert!(
        leftovers.is_empty(),
        "cancelled worker recreated artifacts: {leftovers:?}"
    );
}

#[tokio::test]
async fn delete_file_paused_cleans_part_and_reports_preserved_target() {
    let q = Arc::new(TransferQueue::new());
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().to_str().unwrap().replace('\\', "/");
    let exec = Scheduler::unavailable(q.clone(), 1);
    let (id, target) = manual_task(&q, "p1", "paused.bin", &base, 1024);
    set_status(&exec, &id, "paused");
    fs::write(&target, b"KEEP").unwrap();
    let part = part_path(&target, &id, "p1");
    fs::write(&part, b"half").unwrap();
    fs::write(meta_path(&part), b"{}").unwrap();
    let removed = exec.remove(Some(&id), true);
    assert_eq!(removed["fileDeleted"], json!(true), "{removed}");
    assert_eq!(removed["filesDeleted"], json!(1), "{removed}");
    assert_eq!(removed["fileDeleteStatus"], json!("partial"), "{removed}");
    assert!(
        removed["fileDeleteReason"]
            .as_str()
            .is_some_and(|r| r.contains("未交付的既有文件") && r.contains("未删除")),
        "{removed}"
    );
    assert!(!part.exists());
    assert!(!meta_path(&part).exists());
    assert_eq!(fs::read(&target).unwrap(), b"KEEP");
    assert_eq!(removed["fileDelete"]["artifactsDeleted"], json!(2));
}

#[tokio::test]
async fn delete_file_paused_same_path_other_task_keeps_other_part() {
    let q = Arc::new(TransferQueue::new());
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().to_str().unwrap().replace('\\', "/");
    let exec = Scheduler::unavailable(q.clone(), 1);
    let (first, target) = manual_task(&q, "p1", "shared.bin", &base, 1024);
    let (second, _) = manual_task(&q, "p2", "shared.bin", &base, 1024);
    set_status(&exec, &first, "paused");
    set_status(&exec, &second, "paused");
    let first_part = part_path(&target, &first, "p1");
    let second_part = part_path(&target, &second, "p2");
    fs::write(&first_part, b"one").unwrap();
    fs::write(meta_path(&first_part), b"{}").unwrap();
    fs::write(&second_part, b"two").unwrap();
    fs::write(meta_path(&second_part), b"{}").unwrap();
    let removed = exec.remove(Some(&first), true);
    assert_eq!(removed["fileDeleteStatus"], json!("deleted"), "{removed}");
    assert!(!first_part.exists());
    assert!(!meta_path(&first_part).exists());
    assert!(second_part.exists());
    assert!(meta_path(&second_part).exists());
    assert!(q.snapshot().get(second.as_str()).is_some());
}

#[tokio::test]
async fn delete_file_cancelled_after_progress_reports_cleaned() {
    const TOTAL: usize = 2 * 1024 * 1024;
    let q = Arc::new(TransferQueue::new());
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().to_str().unwrap().replace('\\', "/");
    let source = d58_source(TOTAL, 65536, 20).await;
    let url = source.url.clone();
    let exec = Scheduler::new(q.clone(), 1, move |_| {
        let url = url.clone();
        async move { Some(url) }
    })
    .with_download_connections_provider(|| 1);
    let id = exec.enqueue(
        "cancel-progress",
        "cancel-progress.bin",
        &base,
        TOTAL as i64,
    );
    wait(&q, &id, "downloading").await;
    timeout(Duration::from_secs(5), async {
        loop {
            if q.snapshot()[&id]["downloadedBytes"].as_u64().unwrap_or(0) > 0 {
                break;
            }
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("no progress");
    assert!(exec.cancel(&id));
    wait(&q, &id, "cancelled").await;
    d58_wait_inactive(&exec).await;
    assert!(d58_part_in(dir.path()).is_none());
    let removed = exec.remove(Some(&id), true);
    assert_eq!(removed["fileDeleted"], json!(true), "{removed}");
    assert_eq!(removed["fileDeleteStatus"], json!("cleaned"), "{removed}");
    assert!(removed.get("error").is_none(), "{removed}");
}

#[tokio::test]
async fn delete_file_failed_cleans_artifacts_and_preserves_target() {
    let q = Arc::new(TransferQueue::new());
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().to_str().unwrap().replace('\\', "/");
    let exec = Scheduler::unavailable(q.clone(), 1);
    let (id, target) = manual_task(&q, "f1", "half.bin", &base, 1024);
    set_status(&exec, &id, "failed");
    fs::write(&target, b"KEEP").unwrap();
    let part = part_path(&target, &id, "f1");
    fs::write(&part, b"partial").unwrap();
    fs::write(meta_path(&part), b"{}").unwrap();
    fs::write(dir.path().join("half.bin.aria2"), b"ctrl").unwrap();
    fs::write(dir.path().join("half.bin.tmp"), b"tmp").unwrap();
    let removed = exec.remove(Some(&id), true);
    assert_eq!(removed["fileDeleted"], json!(true), "{removed}");
    assert_eq!(removed["filesDeleted"], json!(1), "{removed}");
    assert_eq!(removed["fileDeleteStatus"], json!("partial"), "{removed}");
    assert_eq!(removed["fileDelete"]["artifactsDeleted"], json!(4));
    assert!(!part.exists());
    assert!(!meta_path(&part).exists());
    assert!(!dir.path().join("half.bin.aria2").exists());
    assert!(!dir.path().join("half.bin.tmp").exists());
    assert_eq!(fs::read(&target).unwrap(), b"KEEP");
    assert!(
        removed["fileDeleteReason"]
            .as_str()
            .is_some_and(|r| r.contains("既有文件")),
        "{removed}"
    );
}

#[tokio::test]
async fn delete_file_failed_pre_existing_target_only_reports_skipped() {
    let q = Arc::new(TransferQueue::new());
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().to_str().unwrap().replace('\\', "/");
    let exec = Scheduler::unavailable(q.clone(), 1);
    let (id, target) = manual_task(&q, "f2", "keep.bin", &base, 1024);
    set_status(&exec, &id, "failed");
    fs::write(&target, b"KEEP").unwrap();
    let removed = exec.remove(Some(&id), true);
    assert_eq!(removed["fileDeleted"], json!(false), "{removed}");
    assert_eq!(removed["filesDeleted"], json!(0), "{removed}");
    assert_eq!(removed["fileDeleteStatus"], json!("skipped"), "{removed}");
    assert!(
        removed["fileDeleteReason"]
            .as_str()
            .is_some_and(|r| r.contains("未交付的既有文件") && r.contains("未删除")),
        "{removed}"
    );
    assert_eq!(removed["error"], removed["fileDeleteReason"]);
    assert_eq!(fs::read(&target).unwrap(), b"KEEP");
}

#[tokio::test]
async fn delete_file_failed_same_path_other_live_preserves_shared_files() {
    let q = Arc::new(TransferQueue::new());
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().to_str().unwrap().replace('\\', "/");
    let exec = Scheduler::unavailable(q.clone(), 1);
    let (failed_id, target) = manual_task(&q, "f3", "same.bin", &base, 1024);
    let (live_id, _) = manual_task(&q, "f4", "same.bin", &base, 1024);
    set_status(&exec, &failed_id, "failed");
    set_status(&exec, &live_id, "paused");
    fs::write(&target, b"KEEP").unwrap();
    let part = part_path(&target, &failed_id, "f3");
    fs::write(&part, b"partial").unwrap();
    fs::write(meta_path(&part), b"{}").unwrap();
    fs::write(dir.path().join("same.bin.aria2"), b"ctrl").unwrap();
    let removed = exec.remove(Some(&failed_id), true);
    assert_eq!(removed["fileDeleted"], json!(true), "{removed}");
    assert_eq!(removed["fileDeleteStatus"], json!("partial"), "{removed}");
    assert!(!part.exists());
    assert!(!meta_path(&part).exists());
    assert!(
        dir.path().join("same.bin.aria2").exists(),
        "another live task owns the shared legacy control file"
    );
    assert_eq!(fs::read(&target).unwrap(), b"KEEP");
    assert!(
        removed["fileDeleteReason"]
            .as_str()
            .is_some_and(|r| r.contains("相同目标路径")),
        "{removed}"
    );
    assert!(q.snapshot().get(live_id.as_str()).is_some());
}

#[tokio::test]
async fn delete_file_completed_deletes_receipt_verified_target_and_legacy() {
    let q = Arc::new(TransferQueue::new());
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().to_str().unwrap().replace('\\', "/");
    let exec = Scheduler::unavailable(q.clone(), 1);
    let (id, target) = manual_task(&q, "c1", "done.bin", &base, 4);
    fs::write(&target, b"done").unwrap();
    let receipt = Receipt::capture(&target).unwrap();
    {
        let mut s = exec.lock();
        s.delivered.insert(id.clone(), receipt);
        s.tasks.get_mut(&id).unwrap()["status"] = json!("completed");
    }
    fs::write(dir.path().join("done.bin.aria2"), b"ctrl").unwrap();
    fs::write(dir.path().join("done.bin.tmp"), b"tmp").unwrap();
    let removed = exec.remove(Some(&id), true);
    assert_eq!(removed["fileDeleted"], json!(true), "{removed}");
    assert_eq!(removed["filesDeleted"], json!(1), "{removed}");
    assert_eq!(removed["fileDeleteStatus"], json!("deleted"), "{removed}");
    assert_eq!(removed["fileDelete"]["targetsDeleted"], json!(1));
    assert_eq!(removed["fileDelete"]["artifactsDeleted"], json!(2));
    assert!(!target.exists());
    assert!(!dir.path().join("done.bin.aria2").exists());
    assert!(!dir.path().join("done.bin.tmp").exists());
}

#[tokio::test]
async fn delete_file_completed_rejects_replaced_target_with_reason() {
    let q = Arc::new(TransferQueue::new());
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().to_str().unwrap().replace('\\', "/");
    let exec = Scheduler::unavailable(q.clone(), 1);
    let (id, target) = manual_task(&q, "c2", "replaced.bin", &base, 4);
    fs::write(&target, b"done").unwrap();
    let receipt = Receipt::capture(&target).unwrap();
    {
        let mut s = exec.lock();
        s.delivered.insert(id.clone(), receipt);
        s.tasks.get_mut(&id).unwrap()["status"] = json!("completed");
    }
    fs::write(&target, b"other-content").unwrap();
    let removed = exec.remove(Some(&id), true);
    assert_eq!(removed["fileDeleted"], json!(false), "{removed}");
    assert_eq!(removed["fileDeleteStatus"], json!("skipped"), "{removed}");
    assert!(
        removed["fileDeleteReason"]
            .as_str()
            .is_some_and(|r| r.contains("修改或替换")),
        "{removed}"
    );
    assert_eq!(fs::read(&target).unwrap(), b"other-content");
}

#[tokio::test]
async fn delete_file_completed_without_receipt_reports_skipped_reason() {
    let q = Arc::new(TransferQueue::new());
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().to_str().unwrap().replace('\\', "/");
    let exec = Scheduler::unavailable(q.clone(), 1);
    let (id, target) = manual_task(&q, "c3", "noreceipt.bin", &base, 4);
    fs::write(&target, b"done").unwrap();
    set_status(&exec, &id, "completed");
    let removed = exec.remove(Some(&id), true);
    assert_eq!(removed["fileDeleted"], json!(false), "{removed}");
    assert_eq!(removed["fileDeleteStatus"], json!("skipped"), "{removed}");
    assert!(
        removed["fileDeleteReason"]
            .as_str()
            .is_some_and(|r| r.contains("校验凭据")),
        "{removed}"
    );
    assert_eq!(fs::read(&target).unwrap(), b"done");
}

#[tokio::test]
async fn delete_file_completed_target_missing_reports_none() {
    let q = Arc::new(TransferQueue::new());
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().to_str().unwrap().replace('\\', "/");
    let exec = Scheduler::unavailable(q.clone(), 1);
    let (id, target) = manual_task(&q, "c4", "gone.bin", &base, 4);
    fs::write(&target, b"done").unwrap();
    let receipt = Receipt::capture(&target).unwrap();
    {
        let mut s = exec.lock();
        s.delivered.insert(id.clone(), receipt);
        s.tasks.get_mut(&id).unwrap()["status"] = json!("completed");
    }
    fs::remove_file(&target).unwrap();
    let removed = exec.remove(Some(&id), true);
    assert_eq!(removed["fileDeleted"], json!(false), "{removed}");
    assert_eq!(removed["fileDeleteStatus"], json!("none"), "{removed}");
    assert!(
        removed["fileDeleteReason"]
            .as_str()
            .is_some_and(|r| r.contains("目标文件已不存在")),
        "{removed}"
    );
}

#[tokio::test]
async fn delete_file_completed_same_path_live_task_blocks_target_delete() {
    let q = Arc::new(TransferQueue::new());
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().to_str().unwrap().replace('\\', "/");
    let exec = Scheduler::unavailable(q.clone(), 1);
    let (done_id, target) = manual_task(&q, "c5", "shared.bin", &base, 4);
    let (live_id, _) = manual_task(&q, "c6", "shared.bin", &base, 4);
    fs::write(&target, b"done").unwrap();
    let receipt = Receipt::capture(&target).unwrap();
    {
        let mut s = exec.lock();
        s.delivered.insert(done_id.clone(), receipt);
        s.tasks.get_mut(&done_id).unwrap()["status"] = json!("completed");
        s.tasks.get_mut(&live_id).unwrap()["status"] = json!("paused");
    }
    let removed = exec.remove(Some(&done_id), true);
    assert_eq!(removed["fileDeleted"], json!(false), "{removed}");
    assert_eq!(removed["fileDeleteStatus"], json!("skipped"), "{removed}");
    assert!(
        removed["fileDeleteReason"]
            .as_str()
            .is_some_and(|r| r.contains("相同目标路径")),
        "{removed}"
    );
    assert_eq!(fs::read(&target).unwrap(), b"done");
    assert!(q.snapshot().get(live_id.as_str()).is_some());
}

#[tokio::test]
async fn delete_file_completed_artifact_error_reports_partial() {
    let q = Arc::new(TransferQueue::new());
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().to_str().unwrap().replace('\\', "/");
    let exec = Scheduler::unavailable(q.clone(), 1);
    let (id, target) = manual_task(&q, "c7", "partial.bin", &base, 4);
    fs::write(&target, b"done").unwrap();
    let receipt = Receipt::capture(&target).unwrap();
    {
        let mut s = exec.lock();
        s.delivered.insert(id.clone(), receipt);
        s.tasks.get_mut(&id).unwrap()["status"] = json!("completed");
    }
    let part = part_path(&target, &id, "c7");
    fs::create_dir(&part).unwrap();
    let removed = exec.remove(Some(&id), true);
    assert_eq!(removed["fileDeleted"], json!(true), "{removed}");
    assert_eq!(removed["fileDeleteStatus"], json!("partial"), "{removed}");
    assert!(!target.exists());
    assert!(part.is_dir(), "non-file artifact path must not be deleted");
    assert!(
        removed["fileDeleteReason"]
            .as_str()
            .is_some_and(|r| r.contains("不是普通文件")),
        "{removed}"
    );
    assert!(
        removed["error"]
            .as_str()
            .is_some_and(|e| e.contains("不是普通文件"))
    );
}

#[tokio::test]
async fn delete_file_failed_non_regular_artifact_reports_failed_reason() {
    let q = Arc::new(TransferQueue::new());
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().to_str().unwrap().replace('\\', "/");
    let exec = Scheduler::unavailable(q.clone(), 1);
    let (id, target) = manual_task(&q, "f5", "blocked.bin", &base, 4);
    set_status(&exec, &id, "failed");
    let part = part_path(&target, &id, "f5");
    fs::create_dir(&part).unwrap();
    let removed = exec.remove(Some(&id), true);
    assert_eq!(removed["fileDeleted"], json!(false), "{removed}");
    assert_eq!(removed["fileDeleteStatus"], json!("failed"), "{removed}");
    assert!(
        removed["fileDeleteReason"]
            .as_str()
            .is_some_and(|r| r.contains("不是普通文件")),
        "{removed}"
    );
    assert!(part.is_dir());
}

#[tokio::test]
async fn delete_file_clear_completed_aggregates_deleted_and_skipped() {
    let q = Arc::new(TransferQueue::new());
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().to_str().unwrap().replace('\\', "/");
    let exec = Scheduler::unavailable(q.clone(), 1);
    let (done_id, done_target) = manual_task(&q, "cl1", "clear-done.bin", &base, 4);
    fs::write(&done_target, b"done").unwrap();
    let receipt = Receipt::capture(&done_target).unwrap();
    let (skip_id, skip_target) = manual_task(&q, "cl2", "clear-skip.bin", &base, 4);
    fs::write(&skip_target, b"KEEP").unwrap();
    {
        let mut s = exec.lock();
        s.delivered.insert(done_id.clone(), receipt);
        s.tasks.get_mut(&done_id).unwrap()["status"] = json!("completed");
        s.tasks.get_mut(&skip_id).unwrap()["status"] = json!("completed");
        // Remove the receipt so the second completed target is unsafe.
        s.delivered.remove(&skip_id);
    }
    let removed = exec.remove(None, true);
    assert_eq!(removed["cleared"], json!(2), "{removed}");
    assert_eq!(removed["fileDeleted"], json!(true), "{removed}");
    assert_eq!(removed["filesDeleted"], json!(1), "{removed}");
    assert_eq!(removed["fileDeleteStatus"], json!("partial"), "{removed}");
    assert!(!done_target.exists());
    assert_eq!(fs::read(&skip_target).unwrap(), b"KEEP");
    assert!(
        removed["fileDeleteReason"]
            .as_str()
            .is_some_and(|r| r.contains("校验凭据")),
        "{removed}"
    );
}

#[tokio::test]
async fn delete_file_completed_unchecked_keeps_target_and_reports_not_requested() {
    let q = Arc::new(TransferQueue::new());
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().to_str().unwrap().replace('\\', "/");
    let exec = Scheduler::unavailable(q.clone(), 1);
    let (id, target) = manual_task(&q, "c8", "keep-completed.bin", &base, 4);
    fs::write(&target, b"done").unwrap();
    let receipt = Receipt::capture(&target).unwrap();
    {
        let mut s = exec.lock();
        s.delivered.insert(id.clone(), receipt);
        s.tasks.get_mut(&id).unwrap()["status"] = json!("completed");
    }
    let removed = exec.remove(Some(&id), false);
    assert_eq!(removed["fileDeleted"], json!(false), "{removed}");
    assert_eq!(
        removed["fileDeleteStatus"],
        json!("not_requested"),
        "{removed}"
    );
    assert_eq!(fs::read(&target).unwrap(), b"done");
}

#[tokio::test]
async fn delete_file_cancelled_zero_byte_part_seen_reports_cleaned() {
    let q = Arc::new(TransferQueue::new());
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().to_str().unwrap().replace('\\', "/");
    let exec = Scheduler::unavailable(q.clone(), 1);
    let (id, target) = manual_task(&q, "z1", "zero.bin", &base, 1024);
    set_status(&exec, &id, "cancelled");
    // The downloader created the task-owned part even though no byte progress
    // was reported; the worker's cancel cleanup already unlinked it.
    exec.lock().part_seen.insert(id.clone());
    let removed = exec.remove(Some(&id), true);
    assert_eq!(removed["fileDeleted"], json!(true), "{removed}");
    assert_eq!(removed["filesDeleted"], json!(1), "{removed}");
    assert_eq!(removed["fileDeleteStatus"], json!("cleaned"), "{removed}");
    assert!(removed.get("error").is_none(), "{removed}");
    assert!(!target.exists());
}

#[tokio::test]
async fn d90_hdd_auto_single_stream_reports_attempt_plan_and_ssd_unknown_keep_ranges() {
    // Rotational automatic plan: single sequential stream, no Range request,
    // and diagnostics report the attempt's own probed storage and plan.
    const HDD_TOTAL: i64 = 16 * 1024 * 1024;
    let q = Arc::new(TransferQueue::new());
    let dir = tempfile::tempdir().unwrap();
    let logs = guangyapan_hash::local_admin::LogStore::new();
    let source = d53_source(HDD_TOTAL as usize, D53Mode::Normal, 0).await;
    let url = source.url.clone();
    let exec = Scheduler::new(q.clone(), 1, move |_| {
        let url = url.clone();
        async move { Some(url) }
    })
    .with_logs(logs.clone())
    .with_download_diagnostics_provider(|| true)
    .with_download_limit_provider(|| Some(12 * 1024 * 1024))
    .with_download_buffer_cap_provider(|| Some(512 * 1024))
    .with_download_connections_provider(|| 0)
    .with_download_storage_kind(download::StorageKind::Rotational);
    let id = exec.enqueue(
        "hdd-auto",
        "hdd.bin",
        dir.path().to_str().unwrap(),
        HDD_TOTAL,
    );
    let done = wait(&q, &id, "completed").await;
    assert_eq!(done["downloadedBytes"], json!(HDD_TOTAL));
    let requests = source.requests();
    assert_eq!(
        requests.len(),
        1,
        "single stream issues one GET: {requests:?}"
    );
    assert!(
        !requests[0].contains("range:"),
        "single stream must not send Range: {requests:?}"
    );
    let entries: Vec<(String, String)> =
        logs.get_logs(Some("download"), None, None, 200, 0)["logs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| {
                (
                    entry["message"].as_str().unwrap_or_default().to_owned(),
                    entry["details"].as_str().unwrap_or_default().to_owned(),
                )
            })
            .collect();
    let start = entries
        .iter()
        .find(|(_, details)| details.contains("event=start"))
        .expect("start diagnostic event");
    for field in [
        "storageKind=rotational",
        "connections=auto",
        "effectiveConnections=1",
    ] {
        assert!(
            start.1.contains(field),
            "start event missing {field}: {}",
            start.1
        );
    }
    let complete = entries
        .iter()
        .find(|(message, details)| {
            message.contains("下载完成") && details.contains("event=complete")
        })
        .expect("completion diagnostics");
    for field in [
        "storageKind=rotational",
        "effectiveConnections=1",
        "segMode=single",
    ] {
        assert!(
            complete.1.contains(field),
            "completion missing {field}: {}",
            complete.1
        );
    }

    // Unknown/SSD automatic plan keeps the existing multi-range behavior and
    // reports the planned four connections.
    const SEG_TOTAL: i64 = 9 * 1024 * 1024;
    let q = Arc::new(TransferQueue::new());
    let dir = tempfile::tempdir().unwrap();
    let logs = guangyapan_hash::local_admin::LogStore::new();
    let source = d53_source(SEG_TOTAL as usize, D53Mode::Normal, 0).await;
    let url = source.url.clone();
    let exec = Scheduler::new(q.clone(), 1, move |_| {
        let url = url.clone();
        async move { Some(url) }
    })
    .with_logs(logs.clone())
    .with_download_diagnostics_provider(|| true)
    .with_download_limit_provider(|| Some(12 * 1024 * 1024))
    .with_download_buffer_cap_provider(|| Some(512 * 1024))
    .with_download_connections_provider(|| 0)
    .with_download_storage_kind(download::StorageKind::Unknown);
    let id = exec.enqueue(
        "unknown-auto",
        "unknown.bin",
        dir.path().to_str().unwrap(),
        SEG_TOTAL,
    );
    let done = wait(&q, &id, "completed").await;
    assert_eq!(done["downloadedBytes"], json!(SEG_TOTAL));
    let ranged = source
        .requests()
        .iter()
        .filter(|head| head.contains("range:"))
        .count();
    assert!(ranged >= 2, "auto Range plan expected: {ranged}");
    let complete = logs.get_logs(Some("download"), None, None, 200, 0)["logs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| {
            (
                entry["message"].as_str().unwrap_or_default().to_owned(),
                entry["details"].as_str().unwrap_or_default().to_owned(),
            )
        })
        .find(|(message, details)| {
            message.contains("下载完成") && details.contains("event=complete")
        })
        .expect("completion diagnostics");
    for field in [
        "storageKind=unknown",
        "connections=auto",
        "effectiveConnections=4",
        "segMode=segmented",
    ] {
        assert!(
            complete.1.contains(field),
            "segmented completion missing {field}: {}",
            complete.1
        );
    }
}
