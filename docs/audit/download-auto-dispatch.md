# 自动下载：静态区间与运行时调度计划

最初基线 `e3dafb2`，开发中快进到已发布 `v1.3.37` / `6ef0961`。完整链路仍走 `Scheduler::stage` 的回执、MD5、发布意图和排他发布；D91 默认关闭，不用日志启用与否驱动策略。初始同步、真实前缀快照、末尾模板验证、取消 join 和写者封闭顺序不变。

1. **先测再改**：在相同回环源比较整文件、固定慢连接、慢写、低速整形和多文件争用；同一探针同时用于旧/新，检查最终字节、HTTP 峰值、写次数、sidecar 字节、RSS、稳态与尾部，不把模拟故障当成 NAS 结果。
2. **区间与并发解耦**：只为足够大的自动任务生成更多可恢复区间，仍在旧格式 16 项内。只领取无人拥有的区间，优先处理大缺口，同长按偏移；限制同时领取量而不是把每片都变成一条长驻连接。新档位从有效 HTTP 响应获得扩容证据。小文件、手动 1–16、已落盘布局不重切。对照 Gopeed v1.9.3 `onConnectSuccess`、`commitBatch`、`helpOtherConnection` 及实验 `limited`；不模仿在途对半切，避免越界、重复限速和迟到写。
3. **反压与容量**：沿用 48+16 全局池和 408/429/503 冷却，给自动请求增加同源预算；不占着全局许可等待来源。依据整形允许的短时字节量及写者实际服务时间收紧后续领取，恢复后逐级探测。参考 libtorrent `peer_connection::update_desired_queue_size`、aria2 `RequestGroupMan::optimizeConcurrentDownloads` 对速度上界与迟滞的处理，不把队列级公式直接用于单文件。保留独立 GCRA FIFO，既不提前发信用也不重复扣账。
4. **写盘与恢复**：限制逻辑批及缓冲扩容，保留按位置单写、对齐与每段精确计数。借鉴 rclone `WriteChunk`、grab `copyFile`/`checksumFile`、gosh-dl `segment.rs` 等的分阶段校验与拒绝处理。不中途更改文件布局、不提前发布、不依靠路径猜测盘型、不引入其他运行时或外部引擎。
5. **整合门禁**：fetch 最新主线并保留 1.3.37 的 C7、文档、版本与静态资源；运行 fmt、严格 Clippy、离线 Rust、UI、打包 parity/audit/CI、隔离 C7 和版本检查；记录收益与退化，另列经授权才可执行的真机验收。仅本地提交，不发布。

## 实现、边界与证据

- `segments/dispatch.rs` 不改公开 `plan_segments` 的 4 路含义。仅当大文件自动档（≥256 MiB）新建普通计划时，先把整 MiB 均摊成 16 段，最后一段吸收不足 MiB 的余数；与旧 v2 解析器完全同构。小文件、手动值和已有区间不重排边界，断点缺口按剩余量降序、同量按偏移处理。每个描述符至多领取一次，组合请求只包含相邻、完整未写、未分配描述符，仍逐段分开写入和记账。常规复用条件是 GET 头部准备 ≥40 ms 且正文耗时 ≤2 倍准备时间；测量从实际发送到收到响应头，排除本地许可等待、被拒尝试与重试睡眠，不代表纯网络 RTT。
- 健康自动档直接并行放 4 条，无须等前两条响应。低限速仍可 1 条，连续慢样本从 2 路谨慎探测。跨文件慢源判断扣除首个进度前的等待；当前文件达到基准有效响应数时重新起算速度，迟到的 206 不得覆盖之前的拒绝降档。
- 对未写、未整形、非慢源的 16 片自动布局，若每片不超过 32 MiB，首波取 1、3、3、3 片，让短请求完成时仍有三路正文可传；留下 6 片供调度。全部四次头部准备都 ≥40 ms 时，每两条独立连接首批在 20 ms 内成功写入至少 256 KiB 且写服务 <10 ms，允许提前发一个补充请求，最多两次，余下按两片一组。只在仍有工作、未降档且未整形时生效，仍占来源和全局许可。不会重叠领取或截断在途响应。代价是非首路若突然变慢，最多要排空三片；大块、限速、已写断点和已知慢来源不使用这种预分组。
- 写完成驱动 ≥500 ms 的采样，两个窗口均值为基准，每次加一，增益不足 8% 回收该探针并冷却 8 秒。不限速最多 6 条；低于 1 MiB/s 回落至最多 2 条。已有写服务占到窗口 80% 时减半、通常保留两路供读写流水，以 4 秒静默抑制振荡。网络低速不是盘慢，服务计时排除 GCRA 和排队；刷盘阻塞若没有延长写服务，不会被错误地作为单独的盘慢证据。计时来自用户态，并非设备利用率。收缩只影响新工作，不强制中止大段；极大文件和最后一片长尾仍可能迟于政策变化。
- 整形以 250 ms 预算和每路 256 KiB 目标量估算宽度，夹在 1–4；若新限速时仍有 5–6 路在排空，后续 GCRA 前缀按较宽的在途数切片。保留原始 burst、FIFO 和热更新。`pressure.rs` 为同源自动 Range 提供 12 个 FIFO 许可，手动不受这个额外上限影响。退避前释放许可。408/429/503 额外将当前计划的目标收至 1；502/504 也只重试未接受正文的 GET，但不把网关异常当成长期来源并发拒绝。保留原来暂停、删除、超时和控制器生命周期，不引入独立后台重试任务。
- 通过零复制保留一个 HTTP chunk 的剩余切片，`reserve_exact` 只按批窗口扩展待写 Vec。动态档最多 6 个 × 1 MiB 的应用写缓冲；手动/静态档稳定时 ≤8 MiB/文件（未整形 ≤4 MiB），另计每路至多一块传输层引用、HTTP/TLS 内部缓存、分配器余量、系统页缓存；不是全进程 RSS 保证。按页对齐和早先的单写者、周期数据屏障、Windows 稀疏分配及轮换保持不变。不能把 sidecar 字节当作物理写放大。
- `transfer_exec/adaptive.rs` 只对成功、未整形、非续传的自动任务使用 60 秒、最多 32 来源的反馈。首批耗时 ≥40 ms 且大于按平均吞吐折算的一段时间，就让下个新任务试 4 个长请求，再回自动探测。用户手动 4 是固定回退。`autoTarget/autoPeak/autoPending/autoProbes/autoReductions/autoGrouped` 只在原来可选的 D90 采样中出现；峰值是已通过头部验证的并发，不是 TCP 数，`activeSegments` 仍为写进展差分。
- `segments.rs` 在同一尝试内比较强 ETag 并拒绝非 identity 编码；不把弱 ETag 当证明，不跨尝试持久化认证 URL 或 ETag，不宣称能发现没有验证器的同长替换。恢复仍需原有文件回执、可信区间和配置要求的完整 MD5。没有为追求吞吐加入第二个下载内核、FTP/BT/插件、绕开授权的地址轮换、跳过刷盘的磁盘预留或仅抽样校验。

### 具体源码阅读线索

- Gopeed `v1.9.3/internal/protocol/http/fetcher.go`（慢启动批次与偷活）、`3fe364910e08/.../adaptive.go`（`tick`/`limited`/`park`）；只借用反馈思路，不在途切分。
- libtorrent `d63bed82c411/src/peer_connection.cpp` 的 `update_desired_queue_size`；aria2 `9e7273583f83/src/{OptionHandlerFactory,FileEntry,RequestGroup,RequestGroupMan,WrDiskCache}.cc` 的最小分段、来源上限和缓存总量；本实现把 BDP 近似值用在整形目标，不照搬 BT 块请求或 aria2 文件级公式。
- rclone `b4c8d8d09880/fs/operations/multithread.go` 的 `copyChunk` 和 `WriteChunk`；gosh-dl `94b7f7eb0dee/src/http/{segment,connection}.rs` 的错误状态及退避处理。
- FortoGraphy/prism-download-manager `fadc7723eb1b` 的 `hostlimits.rs`/`backoff.rs`，anefzaoui/misterdownloadmanager `d891c222688a` 的 `disk.rs`/`kept.rs`，zerx-lab/FluxDown `c8ec06b7ebce` 的 `http_resume.rs` 和 `download_manager/retry_state.rs`。独立实现：反馈失效、来源许可、响应一致性与有限重试；旧版已有的稀疏分配、同步和最终校验不重复造轮子。

### 历史同机对照（引擎 `029a834`，四路并行起步之前）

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

## HDD 感知：自动在单块机械盘上改为顺序单流（1.3.40）

真机补测（24.44 GB 单任务，NAS `/vol1` 单盘 WD10EZEX 7200rpm → md0 → dm-1 → Btrfs；SSD 对照 `/vol2/test` 为 md1 → dm → sda3 → Btrfs）：v1.3.39 手动 1 连接 + 45000 KiB/s 的日志 90 个 sample 均值 43.53 MiB/s（限速 43.945 的 99%），不限速 67.43 MiB/s；限速开启的自动 4 路（16 段）在 HDD 上 45000/50000 KiB/s 下只有 31–38 MiB/s；同一 v1.3.39 自动 4 路 16 段在 SSD `/vol2/test` 50000 KiB/s 下 interval 均值 47.51 / task 均值 46.85（max 48.82），不限速 70.95 MiB/s，SSD 单流 45000 均值 44.12、50000 均值 47.88。即公共路径在 SSD 上已达限速 97%+，问题特定于单块 HDD 上多个远偏移写交错；不应把 HDD 策略套到 SSD。同源旧 Python 单流 50000 KiB/s 的 48.8 MiB/s 对应的是更高限速设定，**不是** Rust 单流的 10% 损耗（同机隔离复测 50000 KiB/s：手动 1 单流整体 48.05–48.31 MiB/s，逐秒窗 48.0–50.0 MiB/s，均值约 48.75，约 99.8% 上限）。之前 `60c9430` 的 4→6→8 扩容基于被推翻的“源站每连接 9.2 MiB/s”假设，不用于本问题，也不发布。

- **判定（保守）**：`src/download/device.rs` 只读解析 `/proc/self/mountinfo`（最长组件匹配、`\040` 等八进制转义，保留 fstype）。目标文件夹尚不存在（新下载目录的首次任务）时先向上找最近的已存在祖先目录，用该祖先路径做下面的 mountinfo/sysfs 判定（只用 `canonicalize`/`symlink_metadata`，不创建任何目录；只能解析到 `/` 或祖先是悬空/成环符号链接时仍为 `unknown`）；已存在目录的判定不变。仅 `btrfs/ext2/3/4/xfs/f2fs/jfs/reiserfs/nilfs2/bcachefs/vfat/exfat/ntfs3/ntfs/hfsplus/udf/iso9660` 白名单本地块文件系统参与；overlay/fuse.*/NFS/CIFS/tmpfs 等一律 `unknown`（即使有可 stat 的假块源）。真实块设备号走 `/sys/dev/block/<maj>:<min>`；Btrfs `0:N` 匿名设备仅在 `/sys/fs/btrfs/<fsid>/devices/` 恰好只有一个匹配成员时，才 stat 挂载源取 `rdev` 解析；多设备 Btrfs 返回 `unknown`。dm/md 只沿可见 `slaves/` 递归，空/隐藏 slaves 绝不回退到自身 `queue/rotational`；分区才允许继承父盘（`partition` 标记 + 父盘 queue）。任何读取失败/拒绝访问/非法标记/目录项错误/超深(>8)/超扇出(>64 节点)/canonical 路径重复（symlink/junction 别名或环）都让整体返回 `unknown`。只有**恰好一个**确认 rotational=1 的叶才判 `rotational`；全部叶为 0 判 `ssd`；混合或多叶机械盘（多盘 md/RAID、多设备 Btrfs）为 `unknown`，保持原自动并发（保守，避免误伤高速/混合卷）。非 Linux（Windows）直接 `unknown`。
- **路由**：`fetch_to_part` 仅在自动（`download_connections=0`）且 `rotational`、且不是慢源提示（`auto_hint=Some(2)`）时，把新任务改走既有单流 `fetch_body`（顺序 512 KiB 批、无预分配、无 `.segmeta`、无周期 `sync_data`），与手动 1 完全同路径；SSD/`unknown` 保持原 16 段自动计划；`auto_hint=Some(4)` 在机械盘上被忽略。慢源提示 2 保留谨慎计划：≤4 段时 2 段，大文件为 16 段但派发从 2 路起、仍可按实测增益扩大（`Policy::new(..., conservative=true)` 非固定 2）；`planned_connections` 与之一致（`Some(2)` → 2）。**已有序续传**：机械盘上的自动分段断点保留段表，但总是创建有序 `Dispatch`（即使 ≤4 段/小计划），禁用“大缺口优先”排序，按文件偏移顺序以 1 路完成；`workers=1`，写入批宽按 `cap` 而非 `cap/N`；不限速恢复时 `connections` 使用顺序宽度而非常量 4。不丢进度、不重下。
- **不采用**：不加大 GCRA burst（保留 1 MiB 上限）；不放宽总速率；不删除 `.segmeta`/最终同步/校验/发布语义；不改手动 1–16 的默认与语义；`60c9430` 的限速自动扩容未进入本分支。
- **探测与诊断（D90）**：存储类型每次尝试只探测一次，放在 `spawn_blocking`，且仅自动任务（路由）或启用诊断的任务执行；手动任务未开诊断不做 mountinfo/sysfs I/O；`fetch_to_part` 不再在异步路径同步探测（测试/库调用可用 `storage_kind` 明确注入）。每次尝试的 `storage/configured/auto_hint` 记入 `AttemptMeta`，诊断的 start/1 s sample/pause/resume/complete 全部读取该记录，不再在每秒样本或事件里重复读挂载/设备信息（也不阻塞 Tokio 热路径）。诊断新增 `storageKind=rotational|ssd|unknown`；`effectiveConnections` 由本次尝试实际计划 `planned_connections(total, configured, hint, storage)` 给出（HDD 自动 1、慢源提示 2、SSD/未知 4、手动 1..16 实际值），`segMode` 仍来自真实 sidecar（单流为 `single`），分段派发时 `autoTarget/autoPeak/...` 仍为实际派发计数，不再出现“HDD 自动恒报 1 与实际冲突”。
- **隔离对照（Windows x64，debug 探针，640 MiB + 13 B，独立进程；限速 45000 KiB/s = 43.945 MiB/s）**：手动 1 无注入 50000 KiB/s 稳态 48.75 MiB/s；自动 rotational 50000 稳态 48.75；自动 ssd 45000 4 路 43.94；HDD 模型（seq 70 / jump 34 MiB/s）下旧自动 4 路 34.37、新自动 rotational 单流 44.00、手动 1 43.92。
- **确定性测试**：`device.rs` 10 个（解析/最长挂载点/转义、Btrfs 匿名设备经 dm/md slaves、真机 `/vol1` HDD 与 `/vol2` SSD 链区分、缺失/非法/不可读叶与空 slaves 节点→unknown、fuse.fake/overlay/nfs/tmpfs 假块源→unknown、多设备 Btrfs 与多盘 md/混合/全 SSD、超深/超扇出/symlink-junction 别名去重、分区父盘继承、标签）；`dispatch/tests.rs` 8 个（机械盘新自动单流/SSD 与未知保留 4 段、慢源提示 2 与 setup 提示忽略、既有 16 段断点在机械盘 1 路顺序且无探测/回退、sequential 策略钉住 1 路、顺序派发仅 1 lane、**多缺口与 ≤4 段按文件偏移顺序领取且非顺序仍大缺口优先**、慢源谨慎计划可从 2 增长、`planned_connections` 口径）；宿主 D90 诊断测试覆盖 HDD 自动单流与 unknown 自动 4 段报告字段，全部测试注入存储类型、不依赖运行目录介质。
