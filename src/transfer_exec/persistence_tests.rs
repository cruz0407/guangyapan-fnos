//! D15 red-first tests: queue durability, restart recovery and corruption isolation.
use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    time::{sleep, timeout},
};

const VERSION: u64 = 1;

struct Source {
    url: String,
    requests: Arc<AtomicUsize>,
    bytes: Vec<u8>,
}

async fn source(len: usize, seed: u8) -> Source {
    let bytes: Vec<u8> = (0..len).map(|i| seed.wrapping_add(i as u8)).collect();
    let requests = Arc::new(AtomicUsize::new(0));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/file", listener.local_addr().unwrap());
    let counter = requests.clone();
    let payload = bytes.clone();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let counter = counter.clone();
            let payload = payload.clone();
            tokio::spawn(async move {
                let mut head = Vec::new();
                let mut buf = [0u8; 1024];
                while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                    let Ok(n) = socket.read(&mut buf).await else {
                        return;
                    };
                    if n == 0 {
                        return;
                    }
                    head.extend_from_slice(&buf[..n]);
                    if head.len() > 16384 {
                        return;
                    }
                }
                let text = String::from_utf8_lossy(&head);
                let first = text.lines().next().unwrap_or_default().to_string();
                counter.fetch_add(1, Ordering::SeqCst);
                let header = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    payload.len()
                );
                if socket.write_all(header.as_bytes()).await.is_err() {
                    return;
                }
                if first.starts_with("HEAD ") {
                    return;
                }
                let _ = socket.write_all(&payload).await;
            });
        }
    });
    Source {
        url,
        requests,
        bytes,
    }
}

async fn wait_status(q: &TransferQueue, id: &str, status: &str) -> Value {
    timeout(Duration::from_secs(10), async {
        loop {
            let snapshot = q.snapshot();
            if snapshot[id]["status"] == status {
                return snapshot[id].clone();
            }
            sleep(Duration::from_millis(10)).await
        }
    })
    .await
    .unwrap_or_else(|_| panic!("status {status} timeout for {id}"))
}

fn resolved_scheduler(
    q: Arc<TransferQueue>,
    url: String,
    resolve_calls: Arc<AtomicUsize>,
) -> Scheduler {
    Scheduler::new(q, 2, move |_| {
        let url = url.clone();
        let calls = resolve_calls.clone();
        async move {
            calls.fetch_add(1, Ordering::SeqCst);
            Some(url)
        }
    })
}

fn write_store(path: &Path, value: &Value) {
    fs::write(path, serde_json::to_vec_pretty(value).unwrap()).unwrap();
}

fn task_entry(id: &str, fid: &str, name: &str, dir: &str, status: &str, percent: u64) -> Value {
    let path = format!("{dir}/{name}");
    json!({
        "taskId": id,
        "seq": 1,
        "fileId": fid,
        "fileName": name,
        "status": status,
        "percent": percent,
        "fileSize": 16,
        "downloaded": "--",
        "total": "16 B",
        "path": path,
        "targetDir": dir,
        "startTime": 1700000000.0,
        "finishTime": null,
        "hasError": status == "failed",
    })
}

fn temp_root(name: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let _ = fs::remove_dir_all(dir.path().join(name));
    dir
}

#[tokio::test]
async fn restart_restores_completed_snapshot_and_skips_redownload() {
    let root = temp_root("restart");
    let store = root.path().join("transfer_queue.json");
    let out = root.path().join("out");
    fs::create_dir_all(&out).unwrap();
    let out_dir = out.to_str().unwrap().replace('\\', "/");
    let source = source(200_000, 3).await;

    let queue = Arc::new(TransferQueue::open(store.clone()));
    let resolve_calls = Arc::new(AtomicUsize::new(0));
    let exec = resolved_scheduler(queue.clone(), source.url.clone(), resolve_calls.clone());
    let id = exec.enqueue("f1", "keep.bin", &out_dir, source.bytes.len() as i64);
    let done = wait_status(&queue, &id, "completed").await;
    assert_eq!(done["percent"], json!(100));
    assert_eq!(fs::read(out.join("keep.bin")).unwrap(), source.bytes);
    assert_eq!(source.requests.load(Ordering::SeqCst), 1);
    drop(exec);
    drop(queue);

    // Simulated restart: a brand new queue opens the same store path.
    let queue = Arc::new(TransferQueue::open(store.clone()));
    let snapshot = queue.snapshot();
    assert_eq!(
        snapshot[&id]["status"],
        json!("completed"),
        "completed task must survive restart: {snapshot}"
    );
    assert_eq!(snapshot[&id]["percent"], json!(100));
    assert_eq!(snapshot[&id]["fileName"], json!("keep.bin"));
    assert_eq!(snapshot[&id]["path"], json!(format!("{out_dir}/keep.bin")));

    let before = source.requests.load(Ordering::SeqCst);
    let resolve_before = resolve_calls.load(Ordering::SeqCst);
    let exec = resolved_scheduler(queue.clone(), source.url.clone(), resolve_calls.clone());
    let again = exec.enqueue("f1", "keep.bin", &out_dir, source.bytes.len() as i64);
    assert_eq!(
        again, id,
        "re-enqueue must reuse the restored idempotent task"
    );
    sleep(Duration::from_millis(200)).await;
    assert_eq!(queue.snapshot()[&id]["status"], json!("completed"));
    assert_eq!(
        source.requests.load(Ordering::SeqCst),
        before,
        "post-restart enqueue must not download again"
    );
    assert_eq!(
        resolve_calls.load(Ordering::SeqCst),
        resolve_before,
        "post-restart enqueue must not resolve a fresh URL"
    );
    assert_eq!(fs::read(out.join("keep.bin")).unwrap(), source.bytes);
    let mut entries: Vec<String> = fs::read_dir(&out)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    entries.sort();
    assert_eq!(entries, vec!["keep.bin".to_owned()]);
}

#[tokio::test]
async fn recovered_interrupted_pending_failed_and_unverified_states_never_replay() {
    let root = temp_root("recover");
    let store = root.path().join("transfer_queue.json");
    let out = root.path().join("out");
    fs::create_dir_all(&out).unwrap();
    let out_dir = out.to_str().unwrap().replace('\\', "/");
    let good = out.join("good.bin");
    fs::write(&good, b"delivered-bytes").unwrap();
    let gone = out.join("gone.bin");
    fs::write(&gone, b"vanished-bytes").unwrap();
    let good_receipt = Receipt::capture(&good).unwrap().to_json().unwrap();
    let gone_receipt = Receipt::capture(&gone).unwrap().to_json().unwrap();
    fs::remove_file(&gone).unwrap();

    let persisted = json!({
        "version": VERSION,
        "seq": 9,
        "protected": [],
        "managed": [],
        "publishing": {},
        "delivered": {"t_good": good_receipt, "t_missing": gone_receipt},
        "tasks": {
            "t_down": task_entry("t_down", "f-down", "down.bin", &out_dir, "downloading", 40),
            "t_url": task_entry("t_url", "f-url", "url.bin", &out_dir, "getting_url", 0),
            "t_pending": task_entry("t_pending", "f-pending", "pending.bin", &out_dir, "pending", 0),
            "t_failed": task_entry("t_failed", "f-failed", "failed.bin", &out_dir, "failed", 10),
            "t_cancelled": task_entry("t_cancelled", "f-cancel", "cancel.bin", &out_dir, "cancelled", 0),
            "t_good": task_entry("t_good", "f-good", "good.bin", &out_dir, "completed", 100),
            "t_missing": task_entry("t_missing", "f-missing", "gone.bin", &out_dir, "completed", 100),
        }
    });
    write_store(&store, &persisted);

    let source = source(1024, 7).await;
    let queue = Arc::new(TransferQueue::open(store.clone()));
    let resolve_calls = Arc::new(AtomicUsize::new(0));
    let exec = resolved_scheduler(queue.clone(), source.url.clone(), resolve_calls.clone());
    // Recovery alone must never start a transfer.
    exec.schedule();
    sleep(Duration::from_millis(150)).await;
    let snapshot = queue.snapshot();

    for id in ["t_down", "t_url", "t_pending"] {
        assert_eq!(
            snapshot[id]["status"],
            json!("failed"),
            "interrupted task {id} must not stay live or complete: {snapshot}"
        );
        assert_ne!(snapshot[id]["percent"], json!(100), "{id} percent");
        assert!(
            snapshot[id]["error"]
                .as_str()
                .is_some_and(|e| !e.is_empty()),
            "interrupted task {id} must explain why it stopped"
        );
        assert!(snapshot[id]["finishTime"].is_null(), "{id} finishTime");
    }
    assert_eq!(snapshot["t_failed"]["status"], json!("failed"));
    assert!(
        snapshot["t_failed"]["error"]
            .as_str()
            .is_some_and(|e| !e.is_empty()),
        "recovered failure keeps an error marker"
    );
    assert_eq!(snapshot["t_cancelled"]["status"], json!("cancelled"));
    assert!(snapshot["t_cancelled"]["error"].is_null());
    assert_eq!(snapshot["t_good"]["status"], json!("completed"));
    assert_eq!(snapshot["t_good"]["percent"], json!(100));
    assert!(snapshot["t_good"]["finishTime"].is_f64());
    assert_eq!(snapshot["t_missing"]["status"], json!("failed"));
    assert!(
        snapshot["t_missing"]["error"]
            .as_str()
            .is_some_and(|e| !e.is_empty()),
        "a completed task whose receipt no longer matches must not report completion"
    );
    assert_ne!(snapshot["t_missing"]["percent"], json!(100));
    assert_eq!(
        resolve_calls.load(Ordering::SeqCst),
        0,
        "no URL resolution on recovery"
    );
    assert_eq!(
        source.requests.load(Ordering::SeqCst),
        0,
        "no download on recovery"
    );

    // Durable dedupe: verified completed task is reused, unverified is not.
    assert_eq!(
        exec.enqueue("f-good", "good.bin", &out_dir, 16),
        "t_good",
        "verified completed task satisfies the idempotent enqueue"
    );
    let requeued = exec.enqueue("f-missing", "gone.bin", &out_dir, 16);
    assert_ne!(
        requeued, "t_missing",
        "unverified completion must not be reused"
    );
    let recovered = wait_status(&queue, &requeued, "failed").await;
    assert!(recovered["error"].as_str().is_some_and(|e| !e.is_empty()));
}

#[tokio::test]
async fn publishing_intent_finalizes_only_when_the_receipt_still_matches() {
    let root = temp_root("publish");
    let store = root.path().join("transfer_queue.json");
    let out = root.path().join("out");
    fs::create_dir_all(&out).unwrap();
    let out_dir = out.to_str().unwrap().replace('\\', "/");
    let landed = out.join("landed.bin");
    fs::write(&landed, b"published-payload").unwrap();
    let receipt = Receipt::capture(&landed).unwrap().to_json().unwrap();
    let stale = out.join("stale.bin");
    fs::write(&stale, b"other-bytes").unwrap();
    let stale_receipt = Receipt::capture(&stale).unwrap().to_json().unwrap();
    fs::write(&stale, b"different-length-payload").unwrap();

    write_store(
        &store,
        &json!({
            "version": VERSION,
            "seq": 4,
            "protected": [],
            "managed": [],
            "delivered": {},
            "publishing": {"t_pub": receipt, "t_stale": stale_receipt},
            "tasks": {
                "t_pub": task_entry("t_pub", "f-pub", "landed.bin", &out_dir, "downloading", 87),
                "t_stale": task_entry("t_stale", "f-stale", "stale.bin", &out_dir, "downloading", 87),
            }
        }),
    );
    let queue = TransferQueue::open(store.clone());
    let snapshot = queue.snapshot();
    assert_eq!(
        snapshot["t_pub"]["status"],
        json!("completed"),
        "a publish intent whose staged identity landed must finalize: {snapshot}"
    );
    assert_eq!(snapshot["t_pub"]["percent"], json!(100));
    assert!(snapshot["t_pub"]["finishTime"].is_f64());
    assert_eq!(snapshot["t_stale"]["status"], json!("failed"));
    assert!(
        snapshot["t_stale"]["error"]
            .as_str()
            .is_some_and(|e| !e.is_empty())
    );
    assert_ne!(snapshot["t_stale"]["percent"], json!(100));

    // The finalized task keeps its delivered receipt, so removal still verifies it.
    let exec = Scheduler::unavailable(Arc::new(queue), 1);
    let removed = exec.remove(Some("t_pub"), true);
    assert_eq!(removed["filesDeleted"], json!(1));
    assert!(!landed.exists());
    drop(exec);
    let reopened = TransferQueue::open(store);
    assert!(reopened.snapshot().get("t_pub").is_none());
}

#[tokio::test]
async fn corrupt_store_is_isolated_read_only_and_never_overwritten() {
    for (name, raw) in [
        ("garbage", b"{not-json".to_vec()),
        ("version", br#"{"version":2,"seq":1,"tasks":{}}"#.to_vec()),
        (
            "bad-task",
            br#"{"version":1,"seq":1,"tasks":{"x":{"taskId":"x","status":"weird"}}}"#.to_vec(),
        ),
        (
            "path-mismatch",
            br#"{"version":1,"seq":1,"tasks":{"x":{"taskId":"x","seq":1,"fileId":"f","fileName":"a.bin","status":"pending","percent":0,"fileSize":0,"downloaded":"--","total":"--","path":"/elsewhere/a.bin","targetDir":"/tmp/out","startTime":0.0,"finishTime":null,"hasError":false}}}"#.to_vec(),
        ),
    ] {
        let root = temp_root(name);
        let store = root.path().join("transfer_queue.json");
        fs::write(&store, &raw).unwrap();
        let queue = Arc::new(TransferQueue::open(store.clone()));
        assert!(
            queue.snapshot().as_object().unwrap().is_empty(),
            "{name}: damaged store must not be interpreted as state"
        );
        let out = root.path().join("out");
        fs::create_dir_all(&out).unwrap();
        let exec = Scheduler::unavailable(queue.clone(), 1);
        let id = exec.enqueue("f1", "a.bin", out.to_str().unwrap(), 4);
        assert!(queue.snapshot().get(id.as_str()).is_some(), "{name}: in-memory task works");
        assert_eq!(
            fs::read(&store).unwrap(),
            raw,
            "{name}: damaged store evidence must be preserved read-only"
        );
        let mut leftovers: Vec<String> = fs::read_dir(root.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with(".transfer_queue"))
            .collect();
        leftovers.sort();
        assert!(leftovers.is_empty(), "{name}: temp leftovers {leftovers:?}");
    }
}

#[tokio::test]
async fn remove_retry_and_concurrent_enqueue_persist_across_restarts() {
    let root = temp_root("remove");
    let store = root.path().join("transfer_queue.json");
    let out = root.path().join("out");
    fs::create_dir_all(&out).unwrap();
    let out_dir = out.to_str().unwrap().replace('\\', "/");
    let source = source(1024, 11).await;

    let queue = Arc::new(TransferQueue::open(store.clone()));
    let resolve_calls = Arc::new(AtomicUsize::new(0));
    let exec = resolved_scheduler(queue.clone(), source.url.clone(), resolve_calls.clone());
    let first = exec.enqueue("f1", "one.bin", &out_dir, 1024);
    let second = exec.enqueue("f2", "two.bin", &out_dir, 1024);
    wait_status(&queue, &first, "completed").await;
    wait_status(&queue, &second, "completed").await;
    drop(exec);
    drop(queue);

    let queue = Arc::new(TransferQueue::open(store.clone()));
    assert_eq!(queue.snapshot().as_object().unwrap().len(), 2);
    let exec = Scheduler::unavailable(queue.clone(), 1);
    let removed = exec.remove(Some(&first), false);
    assert_eq!(removed["cleared"], json!(1));
    drop(exec);
    let queue = Arc::new(TransferQueue::open(store.clone()));
    assert!(queue.snapshot().get(first.as_str()).is_none());
    assert!(queue.snapshot().get(second.as_str()).is_some());
    let exec = Scheduler::unavailable(queue.clone(), 1);
    let deleted = exec.remove(Some(&second), true);
    assert_eq!(
        deleted["filesDeleted"],
        json!(1),
        "restored receipt must authorize delete"
    );
    assert!(!out.join("two.bin").exists());
    assert!(out.join("one.bin").exists());
    drop(exec);
    drop(queue);

    // Recovered failures can still be retried explicitly, and that persists.
    let root2 = temp_root("retry");
    let store2 = root2.path().join("transfer_queue.json");
    let out2 = root2.path().join("out");
    fs::create_dir_all(&out2).unwrap();
    let out2_dir = out2.to_str().unwrap().replace('\\', "/");
    let mut recovered_entry = task_entry(
        "t_old",
        "f-retry",
        "retry.bin",
        &out2_dir,
        "downloading",
        30,
    );
    recovered_entry["fileSize"] = json!(1024);
    recovered_entry["total"] = json!("1.0 KB");
    write_store(
        &store2,
        &json!({
            "version": VERSION,
            "seq": 3,
            "protected": [],
            "managed": [],
            "delivered": {},
            "publishing": {},
            "tasks": {
                "t_old": recovered_entry,
            }
        }),
    );
    let queue2 = Arc::new(TransferQueue::open(store2.clone()));
    assert_eq!(queue2.snapshot()["t_old"]["status"], json!("failed"));
    let exec = resolved_scheduler(queue2.clone(), source.url.clone(), resolve_calls.clone());
    assert!(exec.retry("t_old"));
    wait_status(&queue2, "t_old", "completed").await;
    drop(exec);
    drop(queue2);
    let reopened = TransferQueue::open(store2);
    assert_eq!(reopened.snapshot()["t_old"]["status"], json!("completed"));
    assert!(out2.join("retry.bin").exists());

    // Concurrent enqueue persists every task.
    let root3 = temp_root("concurrent");
    let store3 = root3.path().join("transfer_queue.json");
    let queue3 = Arc::new(TransferQueue::open(store3.clone()));
    let out3 = root3.path().join("out");
    fs::create_dir_all(&out3).unwrap();
    let out3_dir = out3.to_str().unwrap().replace('\\', "/");
    let mut handles = Vec::new();
    for index in 0..8 {
        let queue = queue3.clone();
        let dir = out3_dir.clone();
        handles.push(std::thread::spawn(move || {
            let name = format!("c{index}.bin");
            queue.enqueue(&format!("f{index}"), &name, &dir, 8)
        }));
    }
    let mut ids: Vec<String> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), 8);
    drop(queue3);
    let reopened = TransferQueue::open(store3);
    let snapshot = reopened.snapshot();
    for id in &ids {
        assert!(
            snapshot.get(id.as_str()).is_some(),
            "task {id} was not persisted"
        );
    }
}

#[tokio::test]
async fn queue_store_stays_sibling_of_config_and_leaves_it_untouched() {
    let root = temp_root("siblings");
    let store = root.path().join("transfer_queue.json");
    let config = root.path().join("config.json");
    let jobs = root.path().join("integration_jobs.json");
    fs::write(&config, br#"{"integration":{"enabled":true}}"#).unwrap();
    fs::write(&jobs, br#"{"version":1,"jobs":[]}"#).unwrap();
    let out = root.path().join("out");
    fs::create_dir_all(&out).unwrap();
    let queue = Arc::new(TransferQueue::open(store.clone()));
    let exec = Scheduler::unavailable(queue.clone(), 1);
    exec.enqueue("f1", "a.bin", out.to_str().unwrap(), 4);
    drop(exec);
    drop(queue);
    assert_eq!(
        fs::read(&config).unwrap(),
        br#"{"integration":{"enabled":true}}"#
    );
    assert_eq!(fs::read(&jobs).unwrap(), br#"{"version":1,"jobs":[]}"#);
    let persisted: Value = serde_json::from_slice(&fs::read(&store).unwrap()).unwrap();
    assert_eq!(persisted["version"], json!(VERSION));
    assert_eq!(persisted["tasks"].as_object().unwrap().len(), 1);
    let leftovers: Vec<String> = fs::read_dir(root.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with(".transfer_queue"))
        .collect();
    assert!(leftovers.is_empty(), "temp leftovers {leftovers:?}");
}
