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

## D15 · 队列跨重启持久化恢复（QC08）

边界：仅 `src/transfers.rs`、`src/transfer_exec/{mod,operations,persistence_tests}.rs`、`src/transfer_host.rs`、`src/main.rs` 与自测 `tests/queue_persistence/`。未改 `integration_jobs` 存储格式、旧版 `cli.py`、config 结构、裁判期望与其他分支。CLI `download` 仍用内存队列（`transfer_host::scheduler`），仅 Web 宿主改用 `transfer_host::persistent_scheduler`，CLI 语义不变。

**存储位置与格式**：默认与 `config.json` 同目录的 `transfer_queue.json`（可用顶层 `transfer_queue_file` 覆盖），与 `integration_jobs.json`、`config.json` 互不覆盖。顶层 `version:1`、`seq`、`protected`、`managed`、`delivered`（交付回执）、`publishing`（发布意向）、`tasks`。任务字段走白名单，**不写 signedURL、令牌、原始下载错误**（只存 `hasError` 标记）与瞬时速度；`seq` 跨重启递增，taskId 不重复。

**原子写**：每次状态迁移（入队、`getting_url`、`downloading`、完成/失败/取消、重试、批量、删除/清理、交付回执）在队列锁内序列化全量快照，写同目录唯一 `.transfer_queue.<nonce>.tmp`（Unix 0600）→ `write_all` → `sync_all` → 原子替换（Windows `MoveFileExW` REPLACE|WRITE_THROUGH，Unix `rename`）→ Unix 目录 fsync。下载进度回调不落盘。写入前比对上次读取的字节：若磁盘被外部改写或损坏，置只读、**不再覆盖证据**。

**启动恢复**：`TransferQueue::open` 解析并校验版本、任务结构、`taskId` 键一致、状态枚举、`path == join_path(targetDir, fileName)`、`seq` 高水位；任一不符即判损坏，队列以空内存态运行且存储保持只读（不截断、不迁移、不把损坏当空库）。逐项恢复：
- `completed`：仅当交付回执（长度 + 修改时间 + 卷/文件 ID）仍与目标文件一致时保持 `completed` 并恢复回执；文件缺失/被替换则降级为 `failed`（明确错误、percent < 100、可手动重试），**不误报完成**。
- `publishing` 意向（发布前持久化的暂存文件身份）：若目标路径文件的身份与意向回执完全一致，证明 rename/link 已在崩溃前落地，恢复为 `completed` 并保留回执；否则按中断处理。
- `pending` / `getting_url` / `downloading`：一律恢复为 `failed`（“上次运行中断，需手动重试”），percent 截到 ≤99、清空 finishTime；**启动不自动调度、不重放下载或云端写操作**，只有显式 `retry` 才重新鉴权与解析。
- `failed` / `cancelled`：保留终态；失败只保留“需重试”标记，不保留原始错误。

**去重语义**：非终态沿用 `(fileId,fileName,targetDir)` 复用同一 taskId；终态仅当 `completed` 且交付回执此刻仍匹配目标文件时才复用（QC08 重启后重复入队不重下、不重复交付）。回执失效的 completed 不会被复用，重复入队会新建任务重新下载。`retry` 仍仅允许 `failed`/`cancelled`，`managed`（联动）任务不可由队列重试；`remove`/`clear-completed` 仍只删除经回执核验的交付文件，并同步持久化。

**验证（Windows debug / offline）**：
- 先红：`cargo test --bin guangyapan-rs persistence_tests` 5/6 断言失败（存储未落地、重启快照为空、无发布意向/恢复），实现后 6/6 通过；连同既有用例 `cargo test --offline` 二进制 64 通过、库通过。
- `cargo fmt --check`、`cargo clippy --offline --all-targets -- -D warnings` 通过。
- HTTP 级隔离自测（`tests/queue_persistence/test_queue_restart.py`，真实 Rust 二进制 + `tests/parity/mock_cloud.FakeCloud` 回环 TLS 夹具与真实 `CloudClient`，无真实云/NAS）：3/3 通过——完成→终止进程→重启后快照仍含该 taskId 且 `completed`、重复入队同 taskId 且 `download_requests` 不增加、目录仅 `keep.bin`；写入 `downloading` 中断项与目标被移走的 completed 项后重启均为 `failed`、无额外下载、无“启动自动重放”；损坏库保留原始字节且服务健康。
- B11 裁判 `tests/queue_exec_parity/audit_queue_contract.py`（只读导出自 ed41489，临时副本仅把 Rust 目标指向带回环 TLS 夹具的独立启动器，未改裁判断言）：Rust 目标 QC01–QC09 全部通过，其中 **QC08 通过**（重启后快照含原 taskId 且 completed、重复入队同 taskId、/file GET 计数 0 增量、目录仅 `keep.bin`）；QC10 未计入——临时副本未导出旧版 Python 树，基线启动器缺 `guangyapan` 模块（与本模块无关）。
- 既有契约回归（Rust 目标）：`tests/parity/test_transfers.py`、`test_recovery.py`、`test_startup_config.py` 23 项通过（3 项 Windows 平台跳过）；`tests.test_integration_jobs` 14 项通过；默认旧版目标 `tests.parity.test_integration_http` 10 项通过。

**未验**：真实断电/掉盘（仅做进程终止与落盘文件模拟）、真实云/CDN/NAS、HTTPS 生产链路、Windows 以外的权限位实测；Rust 目标直跑 `tests/queue_exec_parity` 裁判仍需其隔离云夹具（B11-C13 同款启动器），本模块未内置生产 mock 或后门。

## 下载列表快照 `GET /api/transfers/summary?downloads=1`

- 本地下载页每 1.5 秒请求一次，响应在原九个字段的基础上增加 `downloads` 任务表。顶栏与列表共同使用这份响应；序号较小的迟到响应不会覆盖它。其他视图沿用独立的摘要轮询。
- `downloadedBytes` 是实际写入的累计字节（包括已恢复的分段），与 `downloaded` 显示文本、`percent` 进度条来自同一事件。旧任务缺少该字段时才按百分比估算；分段预分配长度不计入进度。
- 下载速度使用共享的 5 秒滑动时间窗（`src/speed.rs`）平滑：任务每 800 ms 采样一次，写入 `speedBytes` 的是窗口内字节 / 窗口时长，而不是最近一次 800 ms 增量；下载/上传任务卡与顶栏合计同口径。限速值按每秒 1024 字节为一单位，50000 对应界面 48.8 MB/s，是所有下载任务共享的上限。
- 快照中的 `eta` 按任务剩余字节与当前平滑速度计算；`etaSeconds`、`etaText` 按所有传输的剩余量和合计平滑速度计算。未知大小或无有效速度时不估算时间。`smoothedSpeedBytes` 保留旧版四秒 EMA 仅作兼容遥测，不再作为快照 ETA 除数。

## D29 · `GET /api/transfers/summary`（顶栏速度 / ETA）

- 旧版基线 `a422a06`：`guangyapan/web_server.py::get_global_speeds`（1625-1651）、`_format_eta`（1653-1667）、`get_transfer_eta`（1722-1806）、路由（12241-12250）与 `guangyapan/downloader.py::format_speed/format_size`；前端轮询见 `assets/web/index.html::updateGlobalSpeed`（每 1200ms 读取 `downloadSpeed` / `uploadSpeed` / `etaText`，三字段均由本接口提供）。
- 响应逐字段复刻：`downloadBytes`、`uploadBytes`、`downloadSpeed`、`uploadSpeed`、`remainingBytes`、`remainingText`、`etaSeconds`、`etaText`、`smoothedSpeedBytes`（共 9 字段）；沿用 `is_authenticated`（`X-Web-Session` / Cookie / `?web_session=`）与 `401 {"error":"需要验证 Web 访问密码","web_auth_required":true}`，成功响应 `Cache-Control: no-store`。
- 汇总口径：下载 `downloading` 计速度、`downloading/pending/getting_url` 计剩余；单文件上传 `running/pending` 计速度与剩余（`totalBytes` 缺失时回退 `fileSize`）；文件夹上传仅 `running` 计入（NAS 与浏览器文件夹），剩余 = `totalBytes - finishedBytes - currentFileUploaded`；终态（completed/failed/cancelled/partially_failed）与非 running 的 scanning 不参与。下载/上传/文件夹速度采样补充旧版阈值（文件/浏览器文件夹 0.8s、NAS 文件夹 1.0s；完成时单文件清零）。
- 平滑与 ETA：下载与上传（文件/文件夹）均在采样源写入 5 秒时间窗平滑值；顶栏 `downloadSpeed`/`uploadSpeed` 为活动任务 `speedBytes` 之和，`etaSeconds`/`etaText` 使用同一合计平滑速度；`smoothedSpeedBytes` 仍按旧版约 4s 时间常数 `alpha = 1 - exp(-dt/4)`（`dt >= 0.5s` 才更新）计算以兼容旧客户端，`< 1` 归零。暂停/排队/完成/失败/取消立即将任务速度清零并清空窗口样本，恢复/重试重新起算；空/终态队列显示「当前无进行中的任务」且不伪造速度或 ETA。重启后中断任务由队列恢复为 `failed`，平滑状态随宿主重建，不会携带上次进程速度。
- 自测（`cargo test --offline`）：`speed::tests` 覆盖稳定速率、周期性尖峰/归零压制、窗口阶跃收敛与空闲衰减、长空窗/计数重置与有界缓冲；`transfers::tests` 覆盖空队列、下载中、排队/上传/文件夹部分进度混合、完成/取消/失败/scanning 排除、多任务加入/退出合计、ETA 使用平滑速度、旧 EMA 遥测、`>7天` 边界、`format_speed/format_eta/format_size` 边界；`web::cloud_routes::tests` 覆盖上传平滑窗口、状态重置与内部字段过滤；`web::tests::transfers_summary_route_matches_legacy_shape_auth_and_queue_state` 覆盖 HTTP 鉴权、`no-store`、9 字段、排队任务与取消后空队列。

## D48 Web 队列下载限速（下载限速不生效修复）

- 根因：`stage` 调用 `download::fetch_to_part` 时把 `PartOptions.rate_bps` 硬编码为 `None`，配置 `download_limit_kbps` 从未传入下载引擎，用户设置 4.9 MB/s 实测仍为 61.4 MB/s。
- `Scheduler` 持有进程/队列内共享的 `Arc<download::RateLimiter>`（`Scheduler` clone 共享同一实例），新增 `with_download_limit_provider(F)`；`transfer_host::build` 注入读取 `ConfigStore::download_limit_kbps`（KB/s → `kbps * 1024` bytes/s；0/缺失 = 不限速）的 provider，构造时设置一次、每次下载开始前及下载进行中每 ≤250ms/每 chunk 刷新 `set_limit`。`Scheduler::unavailable` 也同样接线，覆盖仅联动下载场景。
- 并发任务共用同一 limiter，因此两并发任务合计不超限，而非各自限速；上传限速不在本次范围。
- 单测（`cargo test --offline --bin guangyapan-rs transfers::exec::tests`）：`download_limit_provider_limits_single_task_and_zero_lifts_mid_run`、`download_limit_provider_lowering_mid_run_slows_active_task`、`download_limit_provider_is_shared_across_concurrent_tasks`、`cancel_while_waiting_for_download_limit_is_prompt`；`transfer_host::tests::download_limit_kbps_uses_shared_aggregate_bytes_per_second` 覆盖 0/缺失/5000 KB/s/字符串/上限钳制换算。
- 既有 D37 下载/续传/队列/持久化回归与 `cargo fmt --check`、`cargo clippy --offline --all-targets -- -D warnings` 通过；未验证真实云直链与 NAS 真机。

## D49 任务速度显示与限速刷新（基线 2ff999f / D48）

- 根因：`stage` 的进度回调把速度算成 `p.downloaded / start.elapsed()`（任务开始以来的累计平均），运行中把限速从 5 MB 调到 50 MB 后，任务卡与 `/api/transfers/summary`（按 `speedBytes` 合计）会长时间停留在旧平均值（截图 24.3/24.6 MB/s）。
- 现改为共享的均衡平滑层（`src/speed.rs`）：下载任务复用 `SpeedMeter` 在 0.8 s 采样节奏上维护一个有界 5 s 时间窗，窗口内字节 / 窗口时长写入 `speedBytes` 与 `speed`；上传任务在进度回调中用同一窗口与 0.8/1.0 s 门限写入 `speedBytes`，内部样本数组以 `_speed_samples` 保存并在 API 输出时过滤。以任务开始（续传时为 `resume_from` 前缀）为基线，首包/暂停恢复/续传初始不虚高；暂停/完成/取消/失败/重试会清零并清空样本；空闲样本在窗口内衰减至 0。
- 汇总接口口径：`downloadSpeed`/`uploadSpeed` 为活动任务平滑 `speedBytes` 之和，任务卡 `speed`/`eta` 与顶栏合计/ETA 使用同一平滑速度；4s EMA 的 `smoothedSpeedBytes` 仅作为旧客户端兼容遥测保留。
- `transfer_host::download_limit_bps` 改用 `web::download_limit_kbps` 轻量读取（见 `src/download/README.md` D49），去掉每 chunk 的 `settings_payload` + 目录探测热点。
- 单测：`speed_meter_window_smooths_deltas_and_never_inflates_resume`、`speed::tests::*`（稳定速率/尖峰压制/阶跃收敛/空闲衰减/重置/有界缓冲/周期噪声）、`d49_task_speed_follows_raised_limit_instead_of_cumulative_average`（回环 32 MiB：256 KiB/s 运行 4s 后提升到 4 MiB/s，5s 窗口内 `speedBytes` 达到 ≥3 MiB/s；旧累计平均在同样时刻只有约 2.3 MiB/s）、`d76_task_speed_follows_raised_limit_and_stays_stable`（5 → 16 MB/s 抬速后在稳定窗口内均值/波动带验收）、`download_limit_bps_matches_settings_payload_for_edge_values`、`download_limit_bps_reads_are_cheap_enough_for_per_chunk_refresh`（2000 次读取 <500ms，旧实现 2.59s）。
- 未验证：真实云直链与 NAS 真机（回环与单测全部离线完成）。

## D50 下载缓冲上限接线（`download_buffer_kb`）

- `Scheduler` 新增 `download_buffer_cap_provider` 与 `with_download_buffer_cap_provider(F)`，`stage` 将其传入 `download::PartOptions.buffer_cap_provider`；`transfer_host::build` 对 `scheduler`/`persistent_scheduler*`/`Scheduler::unavailable` 全部接线，读取 `web::download_buffer_kb(store.data()) * 1024`（默认 512 KiB，64 KiB..=8 MiB，缺失/0/非法回落 512）。
- 该上限只影响限速时的批量（`min(cap, max(16 KiB, rate/4))`），D49 的 0.8s 瞬时速度、共享限速器、多任务合计限速、取消响应与 D37 断点/Range/206/MD5/原子发布路径均未改变；并发峰值内存约为 `并发任务数 × download_buffer_kb`。
- 单测：`d50_buffer_cap_provider_is_wired_live_and_keeps_limit_and_content`（运行中 8 MiB → 64 KiB cap，限速与内容校验不变）、`d50_cancel_while_waiting_with_buffer_cap_provider_is_prompt`；`web::tests::d50_settings_route_exposes_and_persists_download_buffer_kb` 覆盖 `/api/settings` GET/POST 回显与落盘。

## D52 修改“同时下载数”后动态生效（并发槽位接线）

- 根因：`Scheduler` 的 `slots` 在构造时固定为 `usize`；`POST /api/settings` 修改 `max_concurrent_downloads` 只写入配置并记日志，既没有更新当前 `AppState.transfers` 的槽位，也没有调用 `schedule()`，因此队列里已存在的 `pending` 任务在活跃任务结束后仍按旧上限（截图 5）运行，界面显示新值 9 却不会补位。
- 改法：`Scheduler.slots` 改为跨所有 clone 共享的 `Arc<AtomicUsize>`（worker 完成时调用的 `schedule()` 也读取同一个实时值），构造/更新统一 clamp 到 `1..=16`；新增 `max_concurrent()`、`set_max_concurrent(usize)`（写入后立即 `reschedule()`）与 `reschedule()`，`schedule()` 在队列锁内读取当前上限。调大立即按 FIFO、去重、同路径串行规则补满空槽；调小不取消/不杀活跃任务，仅限制后续启动，任务完成后再按新上限补位；重复保存、重复调度是幂等的。`web.rs::post_settings` 在保存后把归一化后的 `max_concurrent_downloads` 推给 `state.transfers.set_max_concurrent(...)`；启动/重启/持久化队列恢复仍由 `transfer_host::build` 读取最新配置初始化，CLI 启动配置走同一 `build`。设置页、传输页输入与 HTTP 路由都复用同一个 `/api/settings` 入口，未修改前端资源。
- 测试：`transfers::exec::tests` 覆盖槽位 1..=16 clamp、初始 2 槽入队 5 个只启动 2 个、运行中调 5 立即补起 3 个、重复 save/reschedule 不重复任务、调小 3→1 不杀活跃任务且完成后始终只补 1 个、取消/重试/限速/D49/D50 既有回归全部通过；`transfer_host::tests` 覆盖启动/重启读取最新配置并夹取越界值；`web::tests::d52_settings_post_updates_live_scheduler_slots_and_refills_pending` 覆盖 HTTP `POST /api/settings` 2→4 立即补位、持久化及 4→1 不杀活跃且保持最后 1 个 pending。`cargo fmt --check`、`cargo clippy --offline --locked --all-targets -- -D warnings`、`cargo test --offline --locked`（库 140 + 二进制 167 + 集成 1）、`tests/queue_persistence` 3/3、`tests/auth_parity` 契约 11/11、`tests/cli_d21` 4/4、`tests/packaging_parity` 12/12 通过；`tests/remaining_parity/test_local_http_contract.py` 9/10 通过（唯一失败为该文件已记录的批准差异 HTTP-11 非 dict JSON 400 vs 200，与本次无关），其中设置/并发钳制 `CFG-13/RATE-09/10/11` 通过。未修改 assets、旧版、CI、归档或断言；未访问真实云/CDN/NAS，未推送或部署。

## D53 多连接 Range 分片下载接线（`download_connections`）

- `Scheduler` 新增 `download_connections_provider` 与 `with_download_connections_provider(F)`；`transfer_host::build` 对 `scheduler`/`persistent_scheduler*`/`Scheduler::unavailable` 全部接线，读取 `web::download_connections(store.data())`（Rust-only 设置，0 自动/1 单流/2..=16 手动，只读单字段）。
- `stage` 将 provider 传入 `download::PartOptions.connections_provider`。`segment_state(part)` 为 `Incomplete`/`Invalid` 时即使预分配 `.part` 长度已等于 `total` 仍保持 `need_fetch=true`，避免未完成稀疏文件被误判完成并发布；续传时 `downloaded` 与 `SpeedMeter` 起点改为 `segment_progress(part)`（各段已写字节之和）。分段中断（`Transfer`/`Length`）时 `resumable_failure` 识别有效 `.segmeta` 的 `Incomplete` 状态，保留 `.part` + `.segmeta` 与 `partIdentity`，显式重试继续只补缺失区间。
- 取消、超时、大小/MD5 校验失败、非可续失败以及成功发布（硬链接/排他复制/rename）均同时清理 `.part.segmeta`；无身份已有 `.part` 的丢弃分支也清理 sidecar。D37 的 receipt/partIdentity、MD5、大小校验、硬链接原子发布与目标冲突语义保持不变；D52 并发槽、D48/D49 共享限速、D50 缓冲上限逻辑未改动。
- 单测（`cargo test --offline --locked --bin guangyapan-rs d53_`）：`transfer_host::tests::d53_download_connections_defaults_clamps_and_reads_cheaply`、`web::tests::d53_*`（GET/POST 与持久化归一化）、`d53_scheduler_connections_provider_runs_parallel_range_and_publishes`（4 段并发、区间完整、发布后无残留）、`d53_scheduler_multi_interrupted_retry_resumes_missing_ranges_and_publishes`（截断后保留 `.part`+`.segmeta`，重试仅请求缺失区间并完成）、`d53_scheduler_multi_cancel_cleans_part_and_segmeta`、`d53_scheduler_multi_md5_mismatch_discards_part_and_segmeta`、`d53_scheduler_multi_wrong_content_range_never_publishes`。

## D88 · 1.3.20 传输契约

- 批量下载在目录列举完成后一次性提交，`expandingFolders=false`。目录列举错误、超过限制或受保护目标存在归属不明的 `.aria2` 冲突时整批失败，不再后台补入。限制与错误处置见 [D87 审计](../../docs/audit/d87-download-audit.md)。
- 重复单文件请求沿用原校验条件；新增或冲突的有效 MD5 返回 409，不更改运行中的任务。队列保存失败记录 `QUEUE_PERSIST_FAILED`；恢复磁盘空间或权限后手动重试，不会自动覆盖损坏或被外部改动的队列。
- 联动任务暂停时等待用户继续，清空传输历史与实际删除文件分别处理。已清理的联动交付以独立标记供对账使用；`deleteFile=true` 仍要求交付回执与当前文件匹配。前端单项取消携带 `reportResult:true`，按实际取消结果提示。

## D58 下载任务级暂停/继续（`paused` 状态）

- 新状态 `paused`（非终态，`KNOWN_STATUSES` 加入，重启恢复保持 `paused`、`errorCode` 清空、`speed` 为「已暂停」、`speedBytes=0.0`、`eta="--"`，不会误判为 `failed` 或完成）。
- `Scheduler` 新增控制：`pause(id)` / `pause_all()` / `resume(id)` / `resume_all()`，均幂等；未知或终态返回 false，已暂停/已活动的暂停或继续返回 true。`TransferQueue` 内部新增 `pausing` 集合区分「暂停导致的取消」与「用户取消」。
  - 运行中任务暂停：状态立即置 `paused`/速度 0，取消 worker token；`stage` 暂停分支保留 `.part`/`.segmeta` 并 `sync_part_file`，`execute` 取消分支在 `pausing` 为真且状态为 `paused`/`pending` 时保留半成品、写入最新 `partIdentity` 后提交；worker 退出释放并发槽，末尾 `schedule()` 立即补位排队任务。
  - 排队中任务暂停：直接置 `paused`，永远不会启动。
  - `resume`：`paused -> pending` 并 `schedule()`，沿用 D37/D53 断点续传（单流 Range 前缀、多连接仅补缺失段、MD5/大小最终校验、原子发布不变）。暂停后立刻继续（worker 尚未回卷）由 `execute` 识别 `status == pending` 保留 `.part` 并重新排队，避免竞争。
  - 取消/删除：`cancel` 覆盖 `paused` 并清理 `.part` + `.segmeta` + 清空 `partIdentity`；`remove(Some(id), deleteFile)` 允许删除 `paused`（非 active）且无论 `deleteFile` 均清理其半成品与 sidecar；活动任务取消仍由 worker 清理；`cancel` 永远优先于暂停（移除 `pausing`）。
- Web 路由（`src/transfer_routes.rs`，沿用 transfers 控制接口鉴权与错误信封）：`POST /api/transfers/pause {taskId}`、`POST /api/transfers/resume {taskId}` 返回 `{"success": bool}`（幂等）；另提供 `POST /api/transfers/pause-all`（`{"success":true,"paused":n}`）与 `POST /api/transfers/resume-all`（`{"success":true,"resumed":n}`）。`/api/transfers/summary` 不计 `paused` 的任务速度与剩余字节。
- 前端（`assets/web/index.html`）：下载中/pending/getting_url 显示「⏸️ 暂停」，`paused` 显示「已暂停」徽标 +「▶️ 继续」，取消/删除仍可用；暂停卡片不显示速度/ETA；`renderTransfers` 将 `paused` 保留在活动页（计数包含），继续使用 D50 keyed 增量补丁（`pauseTransfer`/`resumeTransfer` 先原地更新该卡片再静默刷新）。`static_assets.rs` 钉死新长度 488_665 / sha256 `e9b5b3d1…` 并新增 D58 静态契约测试；`tests/ui_parity/test_d58_pause_resume.mjs` 5 项通过。
- 单测（`cargo test --offline --locked --bin guangyapan-rs d58_`）：单流暂停保留前缀/身份 + 恢复 Range 且 MD5 发布会正确；多连接暂停保留 `.segmeta` + 恢复只请求缺失区间且最终校验发布正确；queued 暂停/恢复与槽位释放后下一任务启动；暂停状态跨重启保持并可续传；取消/删除 paused 清理 `.part`/`.segmeta`；2 任务×4 连接稳态合计平均 ≤ 限速 ×1.05、0.8 s 采样不尖峰且任务均衡；`web::tests::d58_pause_resume_routes_auth_idempotent_and_summary_excludes_paused` 覆盖 HTTP 鉴权/错误信封/幂等/摘要排除 paused。
- 未验证：真实云直链与真实 fnOS/NAS 浏览器暂停/继续交互、断电级持久化（仅进程终止/落盘文件重开模拟）。

## D91 诊断日志开关与活动任务删除

- 详细下载诊断日志由持久化设置 `download_diagnostics_enabled` 控制，默认关闭，设置页开关即时生效/失败回滚；关闭时仅保留普通下载基础事件日志，开启时恢复约每秒脱敏采样与事件汇总。
- 显式 `remove(Some(id))` 可删除活动（排队/获取直链/下载中）、暂停与终态任务：在同一队列锁内取消下载令牌并移除任务行，清理该任务未完成的 `.part`/`.segmeta`/旧控制文件，不删除未发布目标文件、不破坏同路径其他任务；`clear-completed` 仍只选择终态任务；删除不存在的 id 不再写空名称日志，活动任务删除会持久化提交，迟到退出的线程不会将其写回。
