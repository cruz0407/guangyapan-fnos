use super::*;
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
