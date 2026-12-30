# 自动下载：静态区间与运行时调度计划

最初基线 `e3dafb2`，开发中快进到已发布 `v1.3.37` / `6ef0961`。完整链路仍走 `Scheduler::stage` 的回执、MD5、发布意图和排他发布；D91 默认关闭，不用日志启用与否驱动策略。初始同步、真实前缀快照、末尾模板验证、取消 join 和写者封闭顺序不变。

1. **先测再改**：在相同回环源比较整文件、固定慢连接、慢写、低速整形和多文件争用；同一探针同时用于旧/新，检查最终字节、HTTP 峰值、写次数、sidecar 字节、RSS、稳态与尾部，不把模拟故障当成 NAS 结果。
2. **区间与并发解耦**：只为足够大的自动任务生成更多可恢复区间，仍在旧格式 16 项内。只领取无人拥有的区间，优先处理大缺口，同长按偏移；限制同时领取量而不是把每片都变成一条长驻连接。新档位从有效 HTTP 响应获得扩容证据。小文件、手动 1–16、已落盘布局不重切。对照 Gopeed v1.9.3 `onConnectSuccess`、`commitBatch`、`helpOtherConnection` 及实验 `limited`；不模仿在途对半切，避免越界、重复限速和迟到写。
3. **反压与容量**：沿用 48+16 全局池和 408/429/503 冷却，给自动请求增加同源预算；不占着全局许可等待来源。依据整形允许的短时字节量及写者实际服务时间收紧后续领取，恢复后逐级探测。参考 libtorrent `peer_connection::update_desired_queue_size`、aria2 `RequestGroupMan::optimizeConcurrentDownloads` 对速度上界与迟滞的处理，不把队列级公式直接用于单文件。保留独立 GCRA FIFO，既不提前发信用也不重复扣账。
4. **写盘与恢复**：限制逻辑批及缓冲扩容，保留按位置单写、对齐与每段精确计数。借鉴 rclone `WriteChunk`、grab `copyFile`/`checksumFile`、gosh-dl `segment.rs` 等的分阶段校验与拒绝处理。不中途更改文件布局、不提前发布、不依靠路径猜测盘型、不引入其他运行时或外部引擎。
5. **整合门禁**：fetch 最新主线并保留 1.3.37 的 C7、文档、版本与静态资源；运行 fmt、严格 Clippy、离线 Rust、UI、打包 parity/audit/CI、隔离 C7 和版本检查；记录收益与退化，另列经授权才可执行的真机验收。仅本地提交，不发布。

## 实现、边界与证据

- `segments/dispatch.rs` 不改公开 `plan_segments` 的 4 路含义。仅当大文件自动档（≥256 MiB）新建普通计划时，先把整 MiB 均摊成 16 段，最后一段吸收不足 MiB 的余数；与旧 v2 解析器完全同构。小文件、手动值和已有区间不重排边界，断点缺口按剩余量降序、同量按偏移处理。每个描述符至多领取一次；只有在准备时间 ≥40 ms 且正文耗时 ≤2 倍准备时间时，后续 GET 才能顺带领取最多两个相邻、完整未写、未分配描述符，仍逐段分开写入和记账。准备耗时包括本地准入，不能当成精确网络 RTT。
- 先放 2 条（低限速时可 1 条），均通过 206、唯一范围、长度和表示检查后才放至 4；连续慢样本从 2 路谨慎探测。写完成驱动 ≥500 ms 的采样，两个窗口均值为基准，每次加一，增益不足 8% 回收该探针并冷却 8 秒。不限速最多 6 条；低于 1 MiB/s 回落至最多 2 条。已有写服务占到窗口 80% 时减半、通常保留两路供读写流水，以 4 秒静默抑制振荡。网络低速不是盘慢，服务计时排除 GCRA 和排队；刷盘阻塞若没有延长写服务，不会被错误地作为单独的盘慢证据。计时来自用户态，并非设备利用率。收缩只影响新工作，不强制中止大段；极大文件和最后一片长尾仍可能迟于政策变化。
- 整形以 250 ms 预算和每路 256 KiB 目标量估算宽度，夹在 1–4；若新限速时仍有 5–6 路在排空，后续 GCRA 前缀按较宽的在途数切片。保留原始 burst、FIFO 和热更新。`pressure.rs` 为同源自动 Range 提供 12 个 FIFO 许可，手动不受这个额外上限影响。退避前释放许可。408/429/503 额外将当前计划的目标收至 1；502/504 也只重试未接受正文的 GET，但不把网关异常当成长期来源并发拒绝。保留原来暂停、删除、超时和控制器生命周期，不引入独立后台重试任务。
- 通过零复制保留一个 HTTP chunk 的剩余切片，`reserve_exact` 只按批窗口扩展待写 Vec。动态档最多 6 个 × 1 MiB 的应用写缓冲；手动/静态档稳定时 ≤8 MiB/文件（未整形 ≤4 MiB），另计每路至多一块传输层引用、HTTP/TLS 内部缓存、分配器余量、系统页缓存；不是全进程 RSS 保证。按页对齐和早先的单写者、周期数据屏障、Windows 稀疏分配及轮换保持不变。不能把 sidecar 字节当作物理写放大。
- `transfer_exec/adaptive.rs` 只对成功、未整形、非续传的自动任务使用 60 秒、最多 32 来源的反馈。首批耗时 ≥40 ms 且大于按平均吞吐折算的一段时间，就让下个新任务试 4 个长请求，再回自动探测。用户手动 4 是固定回退。`autoTarget/autoPeak/autoPending/autoProbes/autoReductions/autoGrouped` 只在原来可选的 D90 采样中出现；峰值是已通过头部验证的并发，不是 TCP 数，`activeSegments` 仍为写进展差分。
- `segments.rs` 在同一尝试内比较强 ETag 并拒绝非 identity 编码；不把弱 ETag 当证明，不跨尝试持久化认证 URL 或 ETag，不宣称能发现没有验证器的同长替换。恢复仍需原有文件回执、可信区间和配置要求的完整 MD5。没有为追求吞吐加入第二个下载内核、FTP/BT/插件、绕开授权的地址轮换、跳过刷盘的磁盘预留或仅抽样校验。

### 具体源码阅读线索

- Gopeed `v1.9.3/internal/protocol/http/fetcher.go`（慢启动批次与偷活）、`3fe364910e08/.../adaptive.go`（`tick`/`limited`/`park`）；只借用反馈思路，不在途切分。
- libtorrent `d63bed82c411/src/peer_connection.cpp` 的 `update_desired_queue_size`；aria2 `9e7273583f83/src/{OptionHandlerFactory,FileEntry,RequestGroup,RequestGroupMan,WrDiskCache}.cc` 的最小分段、来源上限和缓存总量；本实现把 BDP 近似值用在整形目标，不照搬 BT 块请求或 aria2 文件级公式。
- rclone `b4c8d8d09880/fs/operations/multithread.go` 的 `copyChunk` 和 `WriteChunk`；gosh-dl `94b7f7eb0dee/src/http/{segment,connection}.rs` 的错误状态及退避处理。
- FortoGraphy/prism-download-manager `fadc7723eb1b` 的 `hostlimits.rs`/`backoff.rs`，anefzaoui/misterdownloadmanager `d891c222688a` 的 `disk.rs`/`kept.rs`，zerx-lab/FluxDown `c8ec06b7ebce` 的 `http_resume.rs` 和 `download_manager/retry_state.rs`。独立实现：反馈失效、来源许可、响应一致性与有限重试；旧版已有的稀疏分配、同步和最终校验不重复造轮子。

### 同机对照（引擎 `029a834`）

Windows debug 回环，旧→新、新→旧、旧→新，独立进程，以下均为 3 次中位。256 MiB + 13 B，整形行 640 MiB + 13 B；完整库调用含落盘，不含宿主调度、最终 MD5 和事后逐字节核对。峰值工作集包含回环服务。不是实际 NAS 性能。

|场景|MiB/s 旧→新|工作集 MiB|进程 CPU 秒|写次数|最大写间隔 ms|
|---|---:|---:|---:|---:|---:|
|不限速|802.06→964.28|25.20→24.64|0.422→0.453|260→257|44→36|
|每路 100 ms/MiB|39.69→46.10|26.91→27.28|0.703→0.766|281→286|107→107|
|首区间 130、其他 16 ms/MiB|30.60→118.84|24.62→24.75|0.703→0.469|276→261|111→108|
|每写 10 ms|87.23→88.71|24.66→24.96|0.547→0.609|260→257|13→13|
|每请求 70 ms|695.64→574.35|24.66→24.22|0.391→0.516|260→257|29→48|
|45000 KiB/s + 每保存 120 ms|43.748→43.705|22.85→22.00|1.906→1.391|2564→2561|18→18|

单路受限峰值从 4 到 6，首段慢峰值 5。高建连开销首轮吞吐下降 17.4%，合并不能消除慢启动和多批 GET；单独注入 `AUTO_HINT=4` 的后续计划为 736.00 MiB/s，不能承诺每个来源都能命中。整形剔除首尾秒窗后每轮均值的中位 43.942→43.962、CV 中位 0.778%→0.584%；保存同为 6 次，JSON 1980→5651 B，增加 3671 B（有效负载的 0.00055%），不是降低介质写放大。整形新组三次 43.705/43.767/43.698，另一次独立门禁测到 43.435，不能保证每次完整调用达到 99%。

16 个 16 MiB 文件同源并发，自动/手动 4/手动 16/单流峰值 12/48/48/16，首写 p95 310/164/227/53 ms，Jain 0.8378/0.8524/0.9229/0.9900。来源准入有排队代价；此矩阵覆盖静态小计划，不等同于 16 个大计划同时扩宽。FIFO 不能保证每文件等吞吐。

### 复核命令与实机计划

`cargo test --offline --locked --lib dispatch`；单独运行 `cargo test --offline --locked --lib auto_dispatch_probe -- --ignored --nocapture`，可设 `AUTO_MIB=256`、`AUTO_PACE=100`（每 MiB 毫秒）、`AUTO_FIRST=130`（首区间）、`AUTO_RTT=70`、`AUTO_WRITE=10`、`AUTO_LANES=0`。整形设 `AUTO_MIB=640 AUTO_KIB=45000 AUTO_SYNC=120`。对比时每一轮启动新进程，避免计数污染；另外运行 `range_pressure_matrix`、`d76_probe_benchmarks`、`checkpoint_probe`。

获授权后仅在独立测试目录复测同卷、同源 ≥8 GiB、自动与手动 1/2/4/6/16、限速和不限速，每组至少 180 秒稳态。示例只读采样：`iostat -dxm 1 200`、`pidstat -dur -p "$PID" 1 200`、`watch -n 1 'grep . /proc/pressure/io /proc/pressure/memory'`、`ss -tin`、`btrfs filesystem usage "$TEST_DIR"`，下载前后读取 `/sys/class/block/$DEV/stat` 并扣除并行负载，按设备实际写扇区 ×512 / 有效字节计算；不要公开地址或日志令牌。记录首写、连续秒窗、尾段、最终校验、发布、Jain、RSS、设备等待、Recv-Q、恢复后缺口和成品 `md5sum`。429/503/换实体仅在受控服务模拟；掉电仅在授权可丢弃环境中验证。
