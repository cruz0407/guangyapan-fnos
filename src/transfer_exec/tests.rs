use super::*;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    time::{sleep, timeout},
};

async fn wait(q: &TransferQueue, id: &str, status: &str) -> Value {
    timeout(Duration::from_secs(8), async {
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
    assert_eq!(dir.path().read_dir().unwrap().count(), 1);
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
