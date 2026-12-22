//! Single-file FIFO executor; construct one scheduler per queue inside a Tokio runtime.
use super::*;
use guangyapan_hash::download;
use std::{
    future::Future,
    pin::Pin,
    sync::{Arc, MutexGuard},
    time::Instant,
};
use tokio_util::sync::CancellationToken;
mod operations;
pub(super) use operations::Receipt;
#[cfg(test)]
mod persistence_tests;
#[cfg(test)]
mod tests;

type Resolution = Pin<Box<dyn Future<Output = Option<String>> + Send>>;
type Resolver = Arc<dyn Fn(String) -> Resolution + Send + Sync>;
#[derive(Clone)]
pub struct Scheduler {
    queue: Arc<TransferQueue>,
    slots: usize,
    resolve: Option<Resolver>,
    pub(crate) integration_cloud: Option<guangyapan_hash::cloud::CloudClient>,
    summary_ema: Arc<Mutex<EtaState>>,
}
impl Scheduler {
    /// Resolver receives fileId and returns signedURL, never exposed in snapshots.
    pub fn new<F, Fut>(queue: Arc<TransferQueue>, slots: usize, resolve: F) -> Self
    where
        F: Fn(String) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Option<String>> + Send + 'static,
    {
        Self {
            queue,
            slots: slots.max(1),
            resolve: Some(Arc::new(move |id| Box::pin(resolve(id)))),
            integration_cloud: None,
            summary_ema: Arc::new(Mutex::new(EtaState::default())),
        }
    }
    /// Host without a cloud adapter: fail explicitly, never interpret a fileId as a URL.
    pub fn unavailable(queue: Arc<TransferQueue>, slots: usize) -> Self {
        Self {
            queue,
            slots: slots.max(1),
            resolve: None,
            integration_cloud: None,
            summary_ema: Arc::new(Mutex::new(EtaState::default())),
        }
    }
    /// Legacy `/api/transfers/summary`: download queue + upload/folder snapshots
    /// aggregated with the shared 4 s EMA. Pure reads, never invents progress.
    pub fn transfer_summary(
        &self,
        upload_tasks: &Map<String, Value>,
        folder_tasks: &Map<String, Value>,
        now: f64,
    ) -> Value {
        let downloads = self.lock().tasks.clone();
        let mut ema = self
            .summary_ema
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        compute_transfer_summary(&downloads, upload_tasks, folder_tasks, &mut ema, now)
    }
    fn lock(&self) -> MutexGuard<'_, QueueState> {
        self.queue.state.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub fn enqueue(&self, file_id: &str, name: &str, dir: &str, size: i64) -> String {
        let id = self.queue.enqueue(file_id, name, dir, size);
        self.schedule();
        id
    }
    pub(crate) fn enqueue_managed(
        &self,
        file_id: &str,
        name: &str,
        dir: &str,
        size: i64,
    ) -> Option<String> {
        let mut s = self.lock();
        let path = Path::new(dir).join(name);
        if s.tasks.values().any(|t| {
            Path::new(t["path"].as_str().unwrap_or_default()) == path
                && !TERMINAL_STATUSES.contains(&t["status"].as_str().unwrap_or_default())
        }) {
            return None;
        }
        let id = TransferQueue::insert(&mut s, file_id, name, dir, size);
        s.managed.insert(id.clone());
        s.protected.insert(id.clone());
        s.commit();
        drop(s);
        self.schedule();
        Some(id)
    }
    pub(crate) fn managed_status(&self, id: &str) -> Option<String> {
        let s = self.lock();
        if !s.managed.contains(id) {
            return None;
        }
        Some(s.tasks.get(id)?["status"].as_str()?.to_owned())
    }
    pub fn cancel(&self, id: &str) -> bool {
        self.cancel_matching(Some(id)) != 0
    }
    pub fn cancel_all(&self) -> usize {
        self.cancel_matching(None)
    }
    fn cancel_matching(&self, id: Option<&str>) -> usize {
        let mut state = self.lock();
        let mut count = 0;
        {
            let QueueState { tasks, active, .. } = &mut *state;
            for (key, t) in tasks.iter_mut() {
                if id.is_some_and(|id| key != id)
                    || !matches!(
                        t["status"].as_str(),
                        Some("pending" | "getting_url" | "downloading")
                    )
                {
                    continue;
                }
                t["status"] = json!("cancelled");
                t["speed"] = json!("已取消");
                t["speedBytes"] = json!(0.0);
                t["eta"] = json!("--");
                count += 1;
                if let Some(token) = active.get(key) {
                    token.cancel()
                }
            }
        }
        if count > 0 {
            state.commit();
        }
        count
    }
    pub fn retry(&self, id: &str) -> bool {
        {
            let mut s = self.lock();
            if s.managed.contains(id)
                || !matches!(
                    s.tasks.get(id).and_then(|t| t["status"].as_str()),
                    Some("failed" | "cancelled")
                )
            {
                return false;
            }
            if s.tasks.values().any(|other| {
                other["path"] == s.tasks[id]["path"]
                    && other["fileId"] == s.tasks[id]["fileId"]
                    && !TERMINAL_STATUSES.contains(&other["status"].as_str().unwrap_or_default())
            }) {
                return false;
            }
            s.seq += 1;
            let seq = s.seq;
            {
                let t = &mut s.tasks[id];
                t["seq"] = json!(seq);
                t["status"] = json!("pending");
                t["speed"] = json!("排队等待中");
                t["speedBytes"] = json!(0.0);
                t["eta"] = json!("--");
                t["error"] = Value::Null;
                t["finishTime"] = Value::Null;
                t["percent"] = json!(0);
                t["downloaded"] = json!("--");
            }
            s.commit();
        }
        self.schedule();
        true
    }
    /// Also drains pending tasks inserted by TransferQueue::enqueue before startup.
    pub fn schedule(&self) {
        loop {
            let (task, token) = {
                let mut s = self.lock();
                if s.active.len() >= self.slots {
                    return;
                }
                let Some(id) = s
                    .tasks
                    .iter()
                    .filter(|(_, t)| t["status"] == "pending")
                    .min_by_key(|(_, t)| t["seq"].as_u64())
                    .map(|(id, _)| id.clone())
                else {
                    return;
                };
                // Keep the old slot reserved until a cancelled attempt has dropped its staging file.
                if s.active
                    .keys()
                    .any(|k| s.tasks[k]["path"] == s.tasks[&id]["path"])
                {
                    return;
                }
                let token = CancellationToken::new();
                s.active.insert(id.clone(), token.clone());
                let task = {
                    let t = &mut s.tasks[&id];
                    t["status"] = json!("getting_url");
                    t["speed"] = json!("获取直链中...");
                    t.clone()
                };
                s.commit();
                (task, token)
            };
            let worker = self.clone();
            tokio::spawn(async move {
                worker.execute(task, token).await;
            });
        }
    }
    async fn execute(&self, task: Value, token: CancellationToken) {
        let id = task["taskId"].as_str().unwrap();
        let path = Path::new(task["path"].as_str().unwrap());
        let result = self.stage(&task, id, path, &token).await;
        {
            let mut state = self.lock();
            state.active.remove(id);
            // Cancellation and the final rename share one linearization point. A retry
            // queued while this attempt unwinds must not inherit its terminal state.
            if !token.is_cancelled() {
                let published = match result {
                    Ok((dir, n)) => {
                        let payload = dir.path().join("payload");
                        let receipt = Receipt::capture(&payload);
                        if let Some(receipt) = &receipt {
                            // Durable publish intent before the rename/link: a crash
                            // between publish and completion can then tell a landed
                            // payload (identical file identity at the target) from a
                            // half-finished attempt.
                            state.publishing.insert(id.to_owned(), receipt.clone());
                            state.commit();
                        }
                        let outcome = if state.protected.contains(id) {
                            // Atomic create-if-absent; never fall back to replace on unsupported volumes.
                            fs::hard_link(&payload, path)
                        } else {
                            fs::rename(&payload, path)
                        };
                        state.publishing.remove(id);
                        match outcome {
                            Ok(()) => {
                                if let Some(receipt) = receipt {
                                    state.delivered.insert(id.to_owned(), receipt);
                                }
                                Ok(n)
                            }
                            Err(_) => Err("发布文件失败".to_owned()),
                        }
                    }
                    Err(error) => Err(error),
                };
                {
                    let t = &mut state.tasks[id];
                    t["speedBytes"] = json!(0.0);
                    match published {
                        Ok(n) => {
                            t["status"] = json!("completed");
                            t["percent"] = json!(100);
                            t["speed"] = json!("完成");
                            t["eta"] = json!("0s");
                            t["downloaded"] = json!(format_size(n as i64));
                            t["total"] = t["downloaded"].clone();
                            t["finishTime"] = json!(
                                SystemTime::now()
                                    .duration_since(UNIX_EPOCH)
                                    .unwrap_or_default()
                                    .as_secs_f64()
                            );
                            t["error"] = Value::Null;
                        }
                        Err(error) => {
                            t["status"] = json!("failed");
                            t["error"] = json!(error);
                        }
                    }
                }
                state.commit();
            } else {
                state.publishing.remove(id);
                drop(result);
                state.commit();
            }
        }
        self.schedule();
    }
    async fn stage(
        &self,
        task: &Value,
        id: &str,
        path: &Path,
        token: &CancellationToken,
    ) -> Result<(tempfile::TempDir, u64), String> {
        let managed = self.lock().managed.contains(id);
        if !managed && self.resolve.is_none() {
            return Err("未配置云端下载客户端".into());
        }
        let resolve = async {
            let fid = task["fileId"].as_str()?;
            if managed {
                crate::transfer_host::resolve(self.integration_cloud.as_ref()?, fid).await
            } else {
                (self.resolve.as_ref()?)(fid.to_owned()).await
            }
        };
        let url = tokio::select! {
            biased;
            _ = token.cancelled() => return Err("已取消".into()),
            r = tokio::time::timeout(Duration::from_secs(60), resolve) =>
                r.ok().flatten().filter(|s| !s.is_empty())
                    .ok_or("未能获取到下载直链 (请检查网盘账号或文件是否存在)")?,
        };
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        if !managed {
            fs::create_dir_all(parent).map_err(|_| "创建下载目录失败")?;
        }
        let dir = tempfile::tempdir_in(parent).map_err(|_| "创建暂存目录失败")?;
        {
            let mut state = self.lock();
            if token.is_cancelled() {
                return Err("已取消".into());
            }
            {
                let t = &mut state.tasks[id];
                t["status"] = json!("downloading");
                t["speed"] = json!("连接中...");
            }
            state.commit();
        }
        let start = Instant::now();
        let expected = task["fileSize"].as_u64().filter(|s| *s > 0);
        let result = download::run(
            &url,
            &dir.path().join("payload"),
            download::Options {
                expected,
                ..Default::default()
            },
            token.clone(),
            Duration::from_secs(86400),
            |p| {
                let mut state = self.lock();
                if token.is_cancelled() {
                    return;
                }
                let t = &mut state.tasks[id];
                if let Some(percent) = p.percent {
                    t["percent"] = json!(percent.min(99));
                }
                let speed = p.downloaded as f64 / start.elapsed().as_secs_f64().max(0.001);
                t["speedBytes"] = json!(speed);
                t["speed"] = json!(format!("{}/s", format_size(speed as i64)));
                t["downloaded"] = json!(format_size(p.downloaded as i64));
            },
        )
        .await;
        match result {
            Ok(n) => Ok((dir, n)),
            Err(error) => {
                // Dropping a Tokio fs future does not stop its blocking mkdir/write.
                // Keep the private parent alive while outstanding operations drain;
                // otherwise a late mkdir can recreate an already removed tree.
                if token.is_cancelled() || matches!(error, download::DownloadError::Timeout) {
                    tokio::time::sleep(Duration::from_millis(150)).await;
                }
                for _ in 0..20 {
                    if fs::remove_dir_all(dir.path()).is_ok() {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(25)).await;
                }
                Err(error.to_string())
            }
        }
    }
}
