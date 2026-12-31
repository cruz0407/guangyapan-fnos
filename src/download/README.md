# C7 下载适配与隔离验证

基线 molly `8a4327f`。未改主 crate、队列、CLI 或裁判。Rust ≥1.89；在临时 crate `c7`（edition 2024）的 `src/lib.rs` 中声明 `pub mod download;`，复制 `mod.rs` 与 `tests.rs` 到 `src/download/`，仅测试时将 `probe.rs` 复制为 `src/main.rs`。依赖：

```toml
[dependencies]
gosh-dl = { version = "=0.7.0", default-features = false, features = ["http"] }
tokio = { version = "1", features = ["full"] }
tokio-util = "0.7"
thiserror = "2"
tempfile = "3"
serde_json = "1" # 仅探针
```

`download` 默认不覆盖；`run` 提供 Options。新下载使用 gosh-dl 0.7.0 的 ConnectionPool 客户端和 acquire_download，直接 GET，不探测或主动重试。仅接受无 Content-Range 的 200，按块写入并核对长度；未知长度仍需正常 EOF。只有已验证的非空前缀续传使用 HttpDownloader（保留其 HEAD/Range 探测行为，关闭内部重试）。两条路径都使用 reqwest/rustls 并校验证书。目标同目录私有暂存，成功后再核对引擎长度及可选外部长度，最后 persist；未知/零长度不产生百分比。进度在发布前最多 99%，不把带签名 URL 的引擎错误直接传给 UI。不要在生产开启含 URL 的上游 trace。超时/取消丢弃传输 future，临时目录析构清理；异常断电后的残留清理由宿主补充，当前启动扫描不保证覆盖随机暂存目录。

## C13 回环复测（b1c39cb）

- 无 HEAD/Range 源，原版记录 HEAD 405 → GET bytes=0-0 → 普通 GET。修复后完整响应、500、短流、意外 206 均仅一次普通 GET，后三者失败不发布。已有 524288 字节可信前缀时，支持 Range 的源仅一次 GET 从 524288 开始取后半，最终 1 MiB 逐字节一致。
- 临时复制 B11 回环宿主（核对 transfer_exec 源码同 23eb802），替换下载模块；`cargo test --offline --lib download` 10/10，`cargo clippy --offline --lib -- -D warnings` 通过。依 B11.md 选 Rust 运行 QC04、QC07，分别记录 `/flaky` 三轮共 3 GET、`/file` 重复入队共 1 GET，均无 Range，2/2 通过。
- 原样复跑 17bae8c E/R 共 11 项，原始三处失败与下方 C7 记录相同：E04/E07 启动前 cwd 不存在，按原独立启动器补目录后 2/2 通过；E-R2 仅 legacy-builtin 失败，Rust 子项无失败。自签 HTTPS 拒绝及旧文件保护通过。未跑全量 Rust 队列或可信 TLS 正例。

## 宿主边界

队列持有目标路径独占权、并发槽、任务取消令牌、重试次数和冲突决策。每次尝试重新解析 signedURL，传可信长度、限速和截止时长，进度回调只做轻量状态更新；仅 Ok 才 completed，Cancelled 单独归类，其他错误 failed。全局共享限速尚未接线，目前限速按单次调用。替换须显式 replace；仅在已验证相同对象版本和前缀时同时开启 resume_verified_prefix，否则从头取。探针按裁判 resume 输入信任种子，不可用作生产入口；普通已有文件并非可信断点。还需队列层持久化版本验证信息及处理取消与发布竞争。测试桥无跨进程取消。

封存 `a422a06:cli.py` 八命令：无命令或 server 进入 Web 宿主；list 调 list_files；download 调 get_download_url 后与 Web 共用上述任务执行器，进度转终端输出，退出码区分失败/取消；magnet、torrent 分别调用 cloud_add_magnet、cloud_add_torrent（读取本地种子）；tasks 调 list_cloud_tasks，非本地队列；upload 调 upload_file 并桥接进度；mkdir 调 create_folder。尚需共享配置/登录上下文、命令参数及输出适配、云 API 绑定、任务取消与退出码映射，不另造下载器。

## 脱敏验证记录

- 保留原 WIP 单测，临时空模块首次 `cargo test` 红（33 个未定义类型/函数错误），接线后 `cargo fmt --check`、`cargo test`（7/7）、`cargo clippy --all-targets -- -D warnings` 通过。覆盖已知长度短流、坏 chunk、已有 GOOD 保护、无残留、无提前 100、未知长度、取消、超时、错误与重试。
- 临时解出 `17bae8c:tests/download_parity` 和 `a422a06:guangyapan`，`cargo build`，设置 DOWNLOAD_PARITY_ENGINE_CMD 为探针绝对路径；`python -B -m unittest tests.download_parity.test_dlp_http_resume tests.download_parity.audit_engine_http_contract tests.download_parity.test_dlp_queue -v`。原始 19 项、3 个失败：E04/E07 engine-command 均 `ok=False raised=NotADirectoryError(20, ..., None, 267, None) events=0`（adapters.py 启动前 cwd 尚不存在）；E-R2 legacy-builtin `AssertionError: True is not false`，属 LEGACY-DEFECT-01。E01–03、05–06、E-R1 通过，E-R2 的 engine-command 子项无失败；E08–09 仅验证源，Q01–08 仅旧版队列通过，不代表 Rust 队列已接线。
- 获批独立取证启动器仅对 E04/E07 在 subprocess.run 前核验命令及隔离临时目录，执行 `Path(kwargs['cwd']).mkdir(parents=True, exist_ok=True)` 再原样调用，未改裁判或断言。`Ran 2 tests in 4.626s / OK`，待裁判所有者复核。
- `python -B src/download/https_probe.py <探针绝对路径>`（需 openssl）：回环自签 IP SAN，Python 显式信任后读取成功，Rust 默认信任拒绝、原文件不变且无残留。未改系统根证书；Rust 可信证书正向下载仍未验证。未访问真实云或 NAS。

## D37 官方 Skill 下载协议对齐矩阵（仅下载链路，基线 c74cc9b）

| 官方 Skill 行为 | 当前 Rust 处理 | 结论 |
| --- | --- | --- |
| `get_res_download_url` 携带 `requestId`（`downloadRequestId`）并在响应中回读 `requestId` | `CloudClient::get_download_url_with_request` 由传输执行器调用；首次 `""`，续传带持久化值；`/api/download-url` 路由保持仅 `fileId`（旧契约） | 采纳 |
| `Range: bytes=N-` 续传 + `206 Content-Range` 严格校验 | `download::fetch_to_part` 仅在已验证 `.part` 前缀时发 Range；`Content-Range` 必须唯一且为 `bytes N-end/total`、start==N、end+1==total、total 与已知 fileSize 一致或用于学习未知总长，并检查响应长度和正常 EOF | 采纳 |
| 服务器忽略 Range 返回 `200` 时重置临时文件 | `fetch_to_part` 将自有 `.part` 截断为 0 后全量重写，绝不拼接 | 采纳 |
| 确定性 `.part` 临时文件与身份校验 | 任务目标同目录 `.guangyapan-<md5(taskId\0fileId)>.part`；身份（len/mtime/dev/ino 或 Windows file id）随任务持久化，替换/缺失/非普通文件报 `LOCAL_TEMP_CONFLICT` | 采纳 |
| 下载大小与 MD5 校验 | 长度不符 `DOWNLOAD_SIZE_MISMATCH`；云列表提供 32 位 hex MD5 时发布前流式校验，失败丢弃 `.part` 并报 `DOWNLOAD_HASH_MISMATCH`（`/api/download-task` 接受可选 `md5`） | 采纳 |
| 硬链接发布、排他复制回退与目标冲突拒绝 | 受保护目标先 `hard_link`（同卷原子 create-if-absent），链接不可用时 `create_new` 排他复制；`EEXIST` 一律 `LOCAL_TARGET_CONFLICT` 不覆盖；覆盖策略任务仍原子 `rename` | 采纳 |
| 断流保留断点、取消/超时清理、显式重试续传 | 断流/短流保留已验证 `.part` 前缀与身份；取消/超时/哈希失败清理；显式 retry 复用断点；恢复中断任务标记 `WORKER_EXITED` 且不自动重放（D15 语义不变） | 采纳 |
| 错误码（`DOWNLOAD_FAILED` / `DOWNLOAD_RANGE_MISMATCH` / `DOWNLOAD_SIZE_MISMATCH` / `DOWNLOAD_HASH_MISMATCH` / `DOWNLOAD_URL_MISSING` / `LOCAL_TARGET_CONFLICT` / `LOCAL_TEMP_CONFLICT` / `USER_STOPPED`） | 任务快照新增 `errorCode` 字段（持久化白名单，仅安全枚举），原中文 `error` 文案保留兼容 UI/CLI | 采纳 |
| 单文件与目录递归语义 | 单文件由队列任务逐项执行；目录由集成作业 `delivery::expand` 展开子项后逐文件入队，managed 目标拒绝重复/冲突；本轮不新增整目录预检身份记录 | 部分采纳（范围外保留现状） |
| gosh-dl 单 GET 引擎、无 HEAD、断流长度校验、并发/限速/持久化/benchmark 路径 | `download::run` / `Options` / probe JSON 协议保持不变；队列改用 `fetch_to_part`（复用 gosh-dl `ConnectionPool`，由本地共享限速器计费） | 保留 |
| 跟随重定向（Skill 为 `redirect: error`） | 维持现有 HTTP 客户端重定向策略，避免破坏真实 CDN 直链 | 保留（有意差异） |

验证：`cargo test --offline`（lib 99 + bin 110）、`cargo clippy --offline --all-targets -- -D warnings`、`cargo fmt --check`、`tests.queue_persistence.test_queue_restart`（3/3）、`tests.download_parity`（19 项，仅历史 LEGACY-DEFECT-01 `E-R2 legacy-builtin` 失败，`E-R1` 因未配置 `DOWNLOAD_PARITY_ENGINE_CMD` 跳过）、`tests.cli_audit.test_external`（8/8）。未验证：真实云直链、真实 NAS/fnOS 实机、浏览器下载队列 UI。

## D48 Web 队列下载限速接线（共享合计限速）

- `PartOptions` 新增 `limiter: Option<Arc<RateLimiter>>` 与 `limit_provider: Option<LimitProvider>`；`fetch_to_part` 在共享 limiter 存在时不再使用 `ConnectionPool` 的私有预算，写盘前从同一 `Arc<RateLimiter>` 预约额度，控制同一调度器内所有并发任务的长期合计速率。`limiter`/`rate_bps` 均为 `None` 时保持不限速且行为与旧调用完全一致。
- `limit_provider` 每次读取当前配置（bytes/s；`None`/0 不限速）：收到 chunk 后和写入切片前读取，等待额度时另有 250 ms 定时刷新（跳过错过的 tick）。调度、网络或磁盘阻塞可能延迟采样，并非硬实时推送。
- 限速等待与 `CancellationToken` 用 `select!` 竞争，取消立即返回 `Cancelled`，不会被 limiter 的内部 sleep 拖住；`fetch_to_part` 既有的 Range/206 校验、200 reset、断点、取消/超时清理行为不变。
- 新增单测：`fetch_to_part_default_is_unlimited`、`fetch_to_part_shared_limiter_caps_aggregate_and_cancels_promptly`、`fetch_to_part_limit_provider_applies_live_and_zero_lifts`。

## D49 下载提速滞后与速度统计（基线 2ff999f / D48）

- 根因一（实际吞吐被配置读取拖住）：D48 的 `download_limit_provider` 每个 chunk（以及 limiter 等待期间的 250ms tick）都会调用 `web::settings_payload`，其中 `effective_download_dir → host_env::detect_default_download_dir` 每次读取 `/proc/mounts`、探测 66 个 `/volN` 目录并构造整份 JSON。回环实测旧实现 2000 次读取耗时 2.59s（Windows 本机，约 1.3ms/次；NAS 更慢），按 8–64 KiB chunk 计算正好把 50 MB/s 拖到 ~24 MB/s。现改为 `web::download_limit_kbps(data)` 只读单个钳制后的字段（`store.data()` 一次加锁 + 一个字段解析，无目录探测、无 JSON 构造），语义与 `settings_payload` 完全一致。
- 根因二（数量级过高的 acquire/timer 开销）：`fetch_body` 逐 chunk `acquire`，50 MB/s 下 8–64 KiB chunk 需要每秒数千次加锁/注册定时器。按旧版 `downloader.py` 的自适应读块思路，改为先按当前 limiter 速率攒批再记账：`batch_budget(rate) = clamp(rate/4, 16 KiB, 512 KiB)`（0.25 s 数据量；不限速时为 1 → 仍逐 chunk 立即落盘），批量 `acquire` → `write_all` → 报进度。这是 D49 的历史读取策略。后续版本允许自定义读取目标，并将读取、计费和写入粒度分开，详见下文。
- 单测：`batch_budget_adapts_to_limit_and_stays_bounded`、`fetch_to_part_raising_limit_mid_run_reaches_new_rate`（回环 16 MiB：512 KiB/s 稳定后运行中提升到 8 MiB/s，尾部 7 MiB 实测 5–11 MiB/s 且 2s 内完成；旧限速残余债务会需要约 30s）。既有 D48 断言（合计限速、调低、设 0、取消）与 D37 Range/206/断点/长度校验均未改动。

## D50 可调下载缓冲上限（Rust-only `download_buffer_kb`）

- 新设置 `download_buffer_kb`（整数 KB，Rust-only，旧版 Python 无此字段）：默认 512，合法范围 clamp 64..=8192；缺失、`0`（视为默认/自动）、负数与非数字回落 512，其余钳制进范围。`GET /api/settings` 与 `POST /api/settings` 均包含该字段（POST 响应同时回显），旧版 11 个字段和语义不变；`apply_settings` 持久化归一化后的数值。
- 有效批量大小（仅限速时）：`min(user_cap_bytes, max(MIN_BATCH 16 KiB, rate/4))`，即上限只做封顶，不会放大低速率 `rate/4` 批次；不限速时单流仍逐 chunk 写，分段使用内部合并窗口；cap 均不参与。默认 512 KiB 与 D49 行为一致；调大只在高速率下减少 acquire 次数，调小影响后续预算，不回收已经读取的字节或分配的容量。
- `PartOptions.buffer_cap_provider`（`Scheduler::with_download_buffer_cap_provider`，`transfer_host` 注入 `web::download_buffer_kb(data) * 1024` 的轻量读取）在每个批次边界读取，运行中保存设置即在下一批生效；与限速 provider 一样只读单个配置字段，不做 `settings_payload`/目录探测。
- 缓冲估算：配置稳定且限速时，单任务逻辑待写量按 `download_buffer_kb` 加每条连接各一个完整 HTTP chunk 估算；多任务分别累加。`Vec` 的容量、客户端、网络栈和文件缓存另计，不是进程内存硬上界。
- 单测：`batch_budget_is_rate_quarter_bounded_by_user_buffer_cap`（默认/上下限 clamp、cap 不放大低速率、高限速下 cap 增大 batch、不限速忽略 cap）、`fetch_to_part_buffer_cap_sizes_batches_and_applies_live`（回环 16 MiB/s：64 KiB cap 起步，运行中提升到 4 MiB cap，批量粒度随之从 ≤1 MiB 变为 ≥3 MiB 且不超 cap）；`transfer_host::tests::download_buffer_cap_defaults_to_512_kib_and_clamps_to_range`；`web::tests::d50_*` 覆盖 GET/POST 与持久化。

## 繁忙来源的准入与恢复

队列 GET 收到 408、429、502、503、504 时，在接受正文前按 `Retry-After` 和指数退避决定是否原样重试，最多两次。退避不占全局 HTTP 许可；同源在途流继续，冷却后暂时串行探测，安静期结束恢复正常并发。不更改配置、段表或 GCRA；耗尽仍返回原状态，调度器只保留身份验证通过的有效断点。见[实现边界和验证](../../docs/audit/download-origin-pressure.md)。

## D53 可配置多连接 Range 分片下载（Rust-only `download_connections`）

- 新设置 `download_connections`：整数 `0..16`，默认 `0`。`0` = 自动（大文件默认 **4** 连接），`1` = 单连接（走既有 `fetch_body` 单流路径，不发 Range），`2..=16` = 手动连接数；缺失/非数字/负数回落 `0`，`>16` 钳制为 `16`。`GET/POST /api/settings` 读写并回显，`apply_settings` 持久化归一化值；旧版 11 字段与 D49/D50 设置语义不变。`web::download_connections(data)` 只读单字段（不构造 `settings_payload`、不探测目录），`transfer_host` 注入 `Scheduler::with_download_connections_provider`。
- 新建下载文件大小未知、`<8 MiB` 或手动 1 路时走单流；手动 2–16 路每段至少 1 MiB。自动基准为 4，≥256 MiB 的新自动计划一般预分 16 个对齐区间、按响应和已写吞吐调度 1–6 个活跃请求，限速时目标不超过 4；同源自动 Range 共享 12 个许可。**自动模式仅在能证明目标目录位于单块机械盘后才改用与手动 1 相同的单流顺序写入路径：**Linux 读 `/proc/self/mountinfo` 做最长挂载点匹配，只接受已知本地块文件系统白名单；经 `/sys/dev/block/<maj>:<min>` 沿 `slaves/` 解析 dm/md（不信任 dm/md 自身标志，分区才回查父盘），Btrfs 匿名设备只在 `/sys/fs/btrfs/<fsid>/devices/` 证明为单设备时才用挂载源块设备；任何不可读分支、缺失/非法标记、目录项错误、超深/超扇出、symlink 别名或多叶机械盘（多盘 md/RAID、多设备 Btrfs、混合 HDD+SSD）、overlay/fuse/NFS/tmpfs、非 Linux 一律 `unknown` 并保持原多区间计划。** 已有的自动分段断点在机械盘续传时保留段表，并按**文件偏移顺序单路**完成（有序派发，不再按剩余缺口降序）。目标文件夹尚不存在（新下载目录的首次任务）时，探测向上找最近的已存在祖先目录并用其路径做 mountinfo/sysfs 判定（只读，不创建目录；仅能解析到 `/` 或祖先为悬空符号链接时仍为 `unknown`），因此新目录首次下载也能识别 HDD/SSD。慢源提示 2 保留谨慎两路（大文件仍可按实测增益扩大，非固定 2）；建连昂贵提示 4 在机械盘上忽略。慢盘或限速下降只限制新领取，不截断在途正文。**机械盘自动任务默认仍先单流，只有响应头低延迟、连续两个稳态窗口实测写速受限、写盘与内存余量足够且相邻 2 MiB 试读达到 1.30 倍配对增益时，才把本次任务升为有界四读单写者窗口（读块 ≤2 MiB、正文 ≤10 MiB/进程票、进程两票、全部写入共用原 GCRA）；响应头变慢、限速变化、写服务变慢、增益不足或 429/503 拒绝即停补货、按序排空并用精确 Range 回到单流尾部。**`GUANGYAPAN_HDD_ORDERED=0/1` 可强制关/开，未设置时为自动判定，改值后重启生效，详见[有序窗口规则](../../docs/audit/download-ordered-window.md)。昂贵建连时可以合并未领取的相邻区间或在下一次新任务试用 4 个长区间。已有断点保留其段表，切到手动 1 时逐段串行恢复。详见[自动调度策略](../../docs/audit/download-auto-dispatch.md)。
- 同一次分段尝试不拼接相互矛盾的强 ETag 或非 identity 编码。冲突时按既有安全回退从头取完整表示；ETag 不存入日志和断点，不能代替跨尝试身份与最终 MD5 校验。
- 每个分段发 `GET Range: bytes=start-end`，严格校验 `206`、`Content-Range: bytes start-end/total`（start/end/total 与计划完全一致）以及 `Content-Length == end-start+1`；HTTP 客户端沿用 `gosh_dl::ConnectionPool`（`accept_invalid_certs=false`、`max_retries=0`、现有重定向策略），且只接受无凭据的 `http/https` URL。任一返回 `200`（忽略 Range）或 206/Range 头不合规/超长响应时，安全中止并 join 全部段，删除 `.part` 与 sidecar 后回退单流从头重下，绝不发布损坏文件。
- 写入与断点：结果写入既有确定性 `.part`（创建时 `create_new` 并 `set_len(total)` 预留区间；重试/续传先校验 `.segmeta` 中的 part identity 与总大小），所有写入按分段偏移定位，区间不重叠且覆盖完整。sidecar `.part.segmeta` 以 JSON 原子写入（临时文件 `sync_all` + rename），记录 `version/total/part(len+dev/ino 或 Windows file id)/segments[{start,end,written}]`；新建 v2 分段计划由协调器单飞保存，快照先同步 `.part` 数据，再提交 sidecar，Unix 还同步父目录。运行中每 3 秒或新增约 128 MiB 触发，最后 8 MiB 不再按字节触发；暂停、可续错误、完成时收口，未变化不重复提交。同步耗时与在途写入另计，不是重下载量硬上限。v2 重试只请求缺失区间；旧 v1 有强制最终 MD5 校验时保留前缀且保持 v1，无可信摘要时沿用段表从各段起点安全重取。若 `.segmeta` 损坏、身份不匹配或区间校验失败，连同 `.part` 一并丢弃后从头开始，不拼接错位。`transfer_exec` 在取消、MD5 不符或成功发布时删除 `.segmeta`，超时沿用身份验证后的恢复策略；未完成的预分配 `.part` 因 sidecar 仍为 `Incomplete` 不会被当作完成文件发布。
- 限速与内存：所有分段的每个批次都从任务同一个 `Arc<RateLimiter>` 扣令牌，并与 D48/D49 `limit_provider` 的 250ms 刷新及 D50 `buffer_cap_provider` 联动，每连接读取目标 `min(cap/N, max(1, rate/(4N)))`（cap 钳制到 64 KiB..=8 MiB；不限速另取 `min(1 MiB, 4 MiB/N)`，等下一块最多约 100 ms 后写出已读尾巴），允许每连接各一个 HTTP chunk 的余量；取消令牌在请求、chunk、令牌等待与信号量等待处生效。
- 进度：按所有分段已写字节数聚合（续传起点为各段 `written` 之和，而非预分配长度），`downloaded` 单调不减、`percent` 基于 `expected`（发布前最多 99%，完成 100%），`SpeedMeter/speedBytes` 反映多连接合计实际吞吐。
- 单测（`cargo test --offline --locked --lib download`）：计划/自动/手动/`min_segment`/16 上限、每连接批预算、本机服务真实并发段数与区间完整无重叠、共享限速合计与运行中上调、Range 返回 200 与错误 206 回退/拒绝、截断后续传只补缺失区间、损坏 `.segmeta` 安全重来、小文件/未知大小/`connections=1` 单流、取消及时、机械盘判定（mountinfo/sysfs/slaves/混合/分区父盘）与自动路由（rotational 单流、SSD/未知保持区间、慢源提示 2 路、续传单路顺序）。真实云（CDN 返回 200 或忽略 Range）与真机 NAS 的介质判定另由真机验收核对。

## D88 · 恢复完整性（1.3.20）

队列只把通过身份校验且有完整分段覆盖证明的满长暂存文件直接交给发布检查。满长却没有 `.segmeta` 时重新获取，包括单流在发布前暂停的窄窗口。运行中断后，原文件 ID 未变、时间不倒退且未截断/超长的增长前缀可更新回执；暂停态不放宽身份检查。未知总长的前缀同样使用 Range，完整响应结束后写回实际大小，不能把等长 416 当作完成。详见 [D87 审计](../../docs/audit/d87-download-audit.md)。

## D58 稳定公平的共享下载限速器（`limiter.rs`）与暂停保留断点

- 根因：D48/D49/D53 复用的 `gosh_dl::RateLimiter` 是「立即记债务 + 1 秒突发（`max(rate, 8 KiB)`）」模型且没有公平队列。多任务/多连接会先一起突发掉合计约 1 秒甚至更多的额度，随后各自背负债务互抢，0.8 s 速度采样因此剧烈波动（截图 14.0 + 47.8 = 61.8 MB/s 超限），任务间分配失衡；暂停/取消只能整任务取消重下。
- 新 `src/download/limiter.rs` 保持兼容 API（`new` / `limit` / `set_limit` / `acquire`），`download` 模块、`segments.rs`、`transfer_exec` 不再直接依赖 `gosh_dl::RateLimiter` 类型（`ConnectionPool::with_limits(..., None, ...)` 不再叠加私有 1 秒预算；`run`/`fresh_get` 也走本限速器）。
- 设计参数：
  - **突发与统计**：初始和空闲余额上限 `clamp(rate / 4, 16 KiB, 1 MiB)`。1 KiB/s 时相当于 16 秒，50 MiB/s 时约 20 ms。允许大于突发的预约等待后整笔完成；调度延迟可使多个到期者集中写入。限制的是写入前的累计计费，不是任意滑窗上限、网卡整形或跨进程限速。
  - **FIFO**：按预约顺序分配绝对时间段，不保证完成顺序、连接或任务均分。取消等待时移除未付工作，已付部分按可退余额向后传递；跨满桶空闲期不再抵扣。绝对时间饱和时仍保留各笔未付工作，取消时重建日历。
  - **调速**：有限速率间切换保留各预约已付部分，只按新速率排剩余工作，空闲余额封顶到新桶。仅通知期限提前者；同值刷新仍加锁但不改排期。配置读取在锁外，旧读取不能覆盖已应用的更新。设 0 清队并通知全部，再启用时有新桶；旧等待者若此时才被轮询则重新预约。重启不持久化余额。
  - **写入切片**：`fetch_body` / `run_segment` 以已读数据预约可写前缀。降速后在原位置保留已付字节（不足一字节向上取整），或按 `max(1, rate/(4N))` 预约小片；只写实际获批字节，余量保留在缓冲区，下一片重新参与排队。1 KiB/s 下单流用完初始额度后通常每片 256 B，四连接每片 64 B。公共 `acquire` 仍整笔等待；仅下载写入路径选择自适应前缀。
  - **边界**：定点时间每笔向下截断不足 2⁻⁶⁴ 秒，极高速率的小请求可能有相对误差。定时器最长一次睡眠 3600 秒，到时复查。状态机与本地 HTTP 测试不覆盖跨小时实等、实际云端调度或 NAS 文件系统性能。
- 暂停保留：`fetch_body`/`segments` 的取消路径不删除已验证 `.part`，正常路径等待所有段退出并关闭写者，future 被外层直接 drop 时由 `segments/storage.rs` 的 `PersistGuard` 通过同一个提交门收口、阻止旧代迟到写入；同步失败不重试推进断点。详见[分段存储审计](../../docs/audit/download-segment-checkpoints.md)。`transfer_exec` 在暂停时对 `.part` 做 `sync_all` 并写入 `partIdentity`，恢复时沿用单流 Range 前缀 / 多连接仅补缺失区间 / MD5 与大小最终校验。
- 单测（`cargo test --offline --locked --lib download::`）：burst 上下界、5 秒 2 等待者平均 ≤ 限速 ×1.05 且份额均衡、FIFO 顺序、请求大于突发不死锁、丢弃等待者可放行下一个、上调即时释放/下调生效、同值 `set_limit` 不重置额度；既有 D37/D48/D49/D50/D53 下载回归全部通过。
