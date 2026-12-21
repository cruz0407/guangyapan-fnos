# P0 单文件执行器交接（待 B11 独立验收）

边界：旧版 `a422a06`，清单 `a163bcd`，基线 `6d97a71`，参考 B10 `6f28876`。仅处理 GYP-DL-02/03/07/09/10/11/15/16 中的单文件执行部分，目标为 Q01–03、Q07–08 及已知长度短流保护。B10 的 Q 仅验证旧版，不是 Rust 队列通过证据。行为总数未知，通过数未知，负对照命中数未知；无独立复核，不签等价。

## sweetlips 接线

无需新依赖。二进制模块 `transfers::exec::Scheduler` 使用已有库 `guangyapan_hash::download::run`（gosh-dl http）、tokio、tokio-util、serde_json 和 tempfile。每个宿主只建一个 `Arc<TransferQueue>` 并共享一个 Scheduler，可 clone；在 Tokio 运行时调用：

```rust,ignore
let queue = Arc::new(TransferQueue::new());
let exec = Scheduler::new(queue.clone(), max_concurrent_downloads, move |file_id: String| {
    let client = client.clone();
    async move { client.get_download_url(file_id).await.ok()?.get("signedURL")?.as_str().map(str::to_owned) }
});
let id = exec.enqueue(file_id, file_name, target_dir, file_size);
let snapshot = queue.snapshot();
```

上例云方法为接口示意，非已接通客户端。解析函数要求 `Fn(String) -> Future<Output=Option<String>> + Send + Sync`，future 为 Send + static。封存 `client.py:982` POST `/userres/v1/get_res_download_url`、检查业务码、从 data 取 signedURL。每次尝试重新解析；禁止记录 URL 或原始异常。Web 要把目前直接调用的 queue.enqueue 换成 exec.enqueue；原入口单独调用只登记，需 exec.schedule()。exec.cancel(&id) / retry(&id) 返回 bool，cancel_all() 返回数量。仅 failed/cancelled 可重试；已完成取消返回 false。调用方校验目标路径、权限与可信 file_size（0 表示未知）。

按 seq 分配槽，解析中计入；同路径串行。取消和最终 rename 同锁裁决，未跨 await 持锁。引擎先交付私有目录，成功后才替换原路径并置 completed。Windows 实测取消时 Tokio 后台 mkdir 可在删除后重建目录；取消/超时保留暂存父目录 150ms 并有界重试清理，极端阻塞或崩溃的残留仍需宿主回收。解析 60 秒、下载 24 小时上限；动态调槽、全局限速、断点元数据、权限修复、逐字段 ETA/瞬时速度等仍待验证。上游会探测 HEAD，不能承诺旧版单次请求计数。

旧 CLI 根 `cli.py`：server/默认启动 Web；download 复用相同 exec 与快照，按输出目录或默认 `download_<file_id>` 构造路径；list/list_files、magnet/cloud_add_magnet、torrent/cloud_add_torrent、tasks/list_cloud_tasks、upload/upload_file、mkdir/create_folder 走云客户端，tasks 不是本地队列。未写 CLI 或 HTTP 路由。

## 自测与缺口

Windows 临时导出基线 Cargo.toml、Cargo.lock、assets 和 src，复制本模块，在副本 main.rs 将 `mod transfers;` 暴露为 `pub mod transfers;` 供接线（未接线的私有模块会触发 dead_code）。先红：缺 Scheduler；首次实现取消留目录导致 3s 超时，修复后调度三测追加四轮通过。最终 `cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test -q` 通过（库 20、二进制 52）。定向 `cargo test --bin guangyapan-rs transfers::exec`：回环真实字节、500→短流→完整重试、旧 GOOD 不覆盖、去重、活动/排队/全部取消、双槽四文件和取消后立即重试。未访问真实云/NAS；未运行 B11。

仅列契约：Q04 overwrite/rename/skip 与 `.aria2` 优先；Q05 批量冲突计数、跳过零请求和实际字节；Q06 删除/清理按 delete_file 选择是否删除最终文件及对应 `.aria2`/`.tmp`。等待 B11 公开入口、旧版与负对照证据后独立复测。
