# 光鸭网盘 fnOS 飞牛私有云原生适配版（Rust 1.4.2）

<p align="center">
  <img src="ui/images/icon_256.png" width="128" height="128" alt="光鸭网盘 fnOS" style="border-radius: 24px;">
</p>

<p align="center">
  <b>专为飞牛私有云 (fnOS) 打造的光鸭网盘原生套件与 Web 管理端</b><br>
  Rust 单二进制 · 官方 Skill 协议上传下载 · 多连接 Range 断点续传 · 批量下载/删除 · 云离线 · STRM 302 网关 · 外部调度器联动接口
</p>

## 版本与发布

| 项目 | 值 |
| --- | --- |
| 当前版本 | **1.4.2** |
| 应用标识 (appid) | `guangyapan-rust` |
| 默认端口 | `8999`（监听 `0.0.0.0`） |
| 运行形态 | Rust 单二进制 `guangyapan-rs` + FPK 原生套件 |
| 支持架构 | `x86_64`（Intel / AMD）、`arm`（ARM64 / aarch64，如 RK3588 / RK3568 / 斐讯 N1） |
| 安装包 | `guangyapan-1.4.2-x86_64.fpk`、`guangyapan-1.4.2-arm.fpk` |
| 校验文件 | `SHA256SUMS.txt` |
| GitHub Releases | [https://github.com/cruz0407/guangyapan-fnos/releases](https://github.com/cruz0407/guangyapan-fnos/releases) |
| 发布说明 | [RELEASE_NOTES.md](RELEASE_NOTES.md) |

> 📦 **发布规则**：每次对外发布必须先在 `packaging/rust/manifest` 递增版本号（如 `1.4.1` → `1.4.2`），同步更新 `packaging/rust/ui/config`、`RELEASE_NOTES.md` 与产物名（`guangyapan-<version>-x86_64.fpk` / `guangyapan-<version>-arm.fpk`），并创建新的 tag/Release；禁止复用或移动已发布 tag，禁止覆盖已有 Release 的资产或正文。`.github/workflows/release.yml` 在 push 到 `main` 时自动判定：manifest 版本严格高于现有最新发布且对应 tag/Release 不存在时自动构建并创建新 tag/Release；若该版本 Release 已存在或 manifest 版本未递增则自动跳过并成功结束（普通未递增推送不会失败）；若 tag 已存在但缺少对应 Release 则明确失败并提示人工处理；手动 `workflow_dispatch` 仍严格校验新版本（已有 tag/Release 或未递增直接失败）。应用内「检查更新」基于 GitHub `/releases/latest` 的版本号比较，因此递增版本号并发布新 Release 是更新提示生效的前提。

> 🌐 **访问地址**
> - 飞牛桌面：安装套件后在 fnOS 桌面点击「光鸭网盘」图标打开微应用窗口。
> - 浏览器直连：`http://<NAS_IP>:8999`
> - STRM 302 串流网关：`http://<NAS_IP>:8999/strm/<fileId>/<filename>`

---

## 🧾 更新日志

### v1.4.2 · 身份验证门黑屏与二次确认弹窗修复、旧版前端全量审计补齐

- 修复 fnOS 桌面窗口与浏览器访问时身份验证门长时间停留在未样式化「正在验证账号身份…」黑屏的问题：为 Web 访问状态、账号身份核验、身份世代读取与访问密码解锁增加统一 15 秒超时与明确超时提示，请求挂起、宿主中断、401 与畸形响应都会进入可重试的错误界面而不是无限等待；加载、错误、超时与访问密码锁屏统一为品牌化卡片式界面并提供重试/重新验证入口，旧版 WebView 缺失 `AbortSignal.any`/`AbortSignal.timeout` 时自动降级，已保存的深浅主题在门控前就生效；新增全局错误横幅，前端异常只上报固定分类与行列号并做去重，不携带账号或文件信息。
- 修复清空已完成与历史记录、删除下载/离线任务、回收站还原与清空、日志清空、上传取消、重复文件、更新指纹确认等全部二次确认弹窗出现的双 footer、空框与按钮错位：统一弹窗 footer/action/宽度/写入中锁定契约，恢复旧版 `.modal-footer` 与红色 `.btn-danger` 危险按钮及按钮顺序、点击命中与移动端布局。
- 按旧版前端全量审计补齐迁移缺口：`Ctrl/Cmd+A` 选中当前页、NAS 目录行双击进入与立即选择、文本预览在 `pagehide` 关闭并清空、宿主 WebView 重复媒体断点与懒加载样式的缩放补偿、传输与上传行的旧版结构与图标、错误横幅等。
- 保留 v1.4.1 的全部界面/交互、React + 严格 TypeScript + Vite 工程与单 Rust 二进制/FPK 嵌入、根 `/` 新版入口、`/next/` 别名、`/legacy/` 隐藏回退、身份世代与跨标签同步；机械盘自动单流、有界四读窗口、5 秒显示速度与 ETA、断点续传、GCRA 限速、删除任务清理 NAS 文件、STRM 默认关闭与应用内更新等既有行为保持不变。

### v1.4.1 · Web 管理端完整对齐旧版官方界面与交互

- Web 管理端完整对齐旧版官方界面与交互：品牌 Logo、顶栏、侧栏、文件页完整工具栏（上传文件/上传文件夹、新建文件夹、云添加、生成 STRM、批量下载、整理与详情、转存分享、创建分享、批量移动与批量删除）、搜索与类型筛选、列表/缩略图双视图、分类栏与分页、完整行操作与移动端 `•••` 折叠菜单、传输与上传、云添加、STRM、日志中心、回收站、设置以及 12 个弹窗均沿用旧版官方 CSS、SVG 图标、响应式断点与深浅主题；顶栏不再展示旧版入口，`/legacy/` 仅作隐藏回退（界面不展示入口）。
- 修复移动端文件行 `•••` 展开后的操作按钮溢出容器与点击命中失效、登录弹窗扫码/短信/Token 三标签面板互斥显示与焦点隔离、网格卡片与文件名排版（包含长文件名与后缀保持），以及搜索登录失效时改用新版登录弹窗；同步收紧旧版/新版双向控件数量、可见性、禁用状态、内层裁剪、弹窗对比与动画完成后截图回归。
- 保留 v1.4.0 的 React + 严格 TypeScript + Vite 工程与单 Rust 二进制/FPK 嵌入、根 `/` 新版入口、`/next/` 别名、`/legacy/` 隐藏回退、本地身份世代与跨标签账号同步；机械盘自动单流、有界四读窗口、5 秒显示速度与 ETA、断点续传、GCRA 限速、删除任务清理 NAS 文件、STRM 默认关闭与应用内更新等既有行为保持不变。

### v1.4.0 · React + TypeScript Web 管理端、根入口切换与身份世代同步

- Web 管理端迁移到 React + 严格 TypeScript + Vite 工程并嵌入单个 Rust 二进制与 FPK，不新增外部运行时、CDN 或字体；完整保留文件管理、整理/分享/回收站、下载与上传传输、云添加、STRM 302 网关、日志中心、账号与设置、联动接口、应用内更新、响应式布局、昼夜主题与键盘/焦点可访问性等既有功能及 API/权限/登录语义。
- 根 `/` 与 `/index.html` 统一为新版入口，`/next/` 与 `/next/index.html` 保留别名；`/legacy/` 与 `/legacy/index.html` 固定提供旧版原始页面字节和旧缓存行为作为可逆回退，新版资源缺失或懒加载失败时仅提供手动返回 `/legacy/` 的入口，不自动刷新或重放写入。新版入口保持同源 CSP、`no-store` 与 `no-referrer`，哈希资源使用不可变缓存。
- 新增本地只读 `GET /api/account/identity-generation` 身份世代：稳态仅检查本地世代，不再周期性拉取完整云端账号资料与权益；身份复核前后配对世代，慢响应期间的连续账号切换也不会遗漏，跨标签页通过无秘密广播标记同步账号变化，旧版 `/legacy/` 的登录、退出与切号同样触发新版清理与复核。共享轮询组、缓存/草稿隔离与页面交互优化减少重复请求并保持状态一致。机械盘自动单流、有界四读窗口、5 秒滑动窗显示速度与 ETA、断点续传、GCRA 限速、删除任务清理 NAS 文件、STRM 默认关闭与应用内更新逻辑保持不变。

### v1.3.42 · 新下载文件夹首次探测按最近已存在祖先判定存储类型

- 修复目标文件夹尚不存在时（新下载目录的首次任务）存储类型被判定为 `unknown`、自动任务仍按 4 路分段下载的问题：现在从目标目录向上找到最近的已存在祖先目录，用该祖先路径做 `/proc/self/mountinfo` 最长挂载点匹配与 `/sys/dev/block` 块设备判定，单块机械硬盘卷上的新文件夹按机械盘识别，SSD 卷仍按 SSD 识别。
- 探测保持只读（`canonicalize` / `symlink_metadata`），不创建任何目录，目标目录仍由下载写入阶段创建；目标文件夹已存在时的判定与之前一致。
- 保守回退：只能解析到文件系统根 `/`、祖先组件为悬空或成环符号链接、以及非 Linux 仍返回 `unknown`，保持原有自动多路区间调度；手动 1–16 连接、SSD 与未知介质的策略不变。
- 保留 v1.3.41 的机械盘有界四读顺序写窗口：自动任务默认仍先走顺序单流，仅在响应头低延迟、连续两个稳态窗口实测写速受限、写盘与内存余量足够且相邻 2 MiB 试读达到 1.30 倍配对增益时，才把本次任务升为有界四读单写者窗口，条件变差即按序排空并用精确 Range 回到单流尾部；`GUANGYAPAN_HDD_ORDERED=0/1` 覆盖开关、手动 1–16 连接、SSD 与未知介质、GCRA 严格总限速、断点续传与 v2 段表、5 秒显示平滑、有序多读自动判定、删除任务文件清理与默认关闭的诊断日志均保持不变。

### v1.3.41 · 机械盘自动判定下的有界四读顺序写窗口

- 自动连接（`download_connections=0`）在确认目标目录位于单块机械硬盘后仍先走 v1.3.40 的顺序单流，只在证据齐备时才把本次任务升级为有界四读单写者窗口：已知 ≥256 MiB 的新任务、未处于来源拒绝恢复期、已配置 8–128 MiB/s 限速（不限速不探测）、200 响应长度匹配且具备强 ETag 或调用方保证最终 MD5，成功 GET 发出到响应头 ≤35 ms，首批 ≤300 ms。
- 升级需连续两个 ≥1 s 观察窗口的实际写速度都达到 5 MiB/s 且不超过限速的 70%、两窗速度差不超过首窗 20%、写入与 `sync_data` 折算能力 ≥ 目标速率 1.25 倍且单次 ≤80 ms、剩余 ≥64 MiB、写批上限 ≤2 MiB、拿到进程窗口票且非阻塞同步 ≤80 ms；随后在保留原 200 流的同时只发一个相邻 2 MiB 精确 Range 试读，扣除已缓存字节后两路合计须 ≥ 单流第二窗的 1.30 倍。任一条不满足就继续原单流，不新增请求也不重写已写字节。
- 四读窗口最多四个在途读块加一个排写块，每块 ≤2 MiB，应用正文 ≤10 MiB/进程票、进程两票；全部写入仍由原文件句柄的单一写入者执行并共用原 GCRA 令牌桶，预读另有共享日历，不预分配、不新建 sidecar、不复制历史字节，成功写前缀与最终同步、MD5 校验、原子发布规则不变。
- 运行中一旦响应头 >35 ms、限速变更、单次写服务 >80 ms、每 ≥1.5 s 窗口增益不足 12%、写服务占比 >85%，或出现 429/503 拒绝、无效 206、短正文、错误长度，即停止补货、按偏移顺序排空已分配块，再用一个精确 Range 回到单流尾部，本次不再升级；无收据、身份或长度不符的响应不拼接，I/O 失败不把未确认落盘的数据当作断点。
- 高延迟来源、快源、慢盘与限速接近单流上限的大文件保持单流或安全回退；手动 1–16 连接、SSD 与未知介质、谨慎来源提示 2 路、小文件、断点续传、5 秒显示平滑、删除任务文件清理与默认关闭的诊断日志均不变。调度器构造时读环境变量 `GUANGYAPAN_HDD_ORDERED`：`0` 强制关闭该窗口（即 v1.3.40 行为）、`1` 强制开启、未设置或其他值按上述证据自动判定，改值后重启生效。下载诊断开启时 `orderedReadersPeak` 表示已验证响应头的并行正文峰值（1 也可能只是试读），不能当作 TCP 连接总数。

[查看当前版本发布说明](RELEASE_NOTES.md)

---

## ⚡ Rust 版相比旧版 Python 的优势

- **性能与资源占用**：`guangyapan-rs` 是单一原生二进制，无需 Python 运行时或 `pip` / `oss2` / `aria2c` 等外部依赖，无 GIL；毫秒级冷启动到 HTTP ready 中位 0.005450 s（旧版 0.163163 s，约 30x 更快），就绪 RSS 8.26 MiB、空闲 RSS 7.99 MiB（旧版 41.79 / 41.71 MiB，约 1/5），CLI `--help` 0.002398 s（旧版 0.171656 s，约 71.6x 更快）；原生哈希吞吐与 HTTP 并发吞吐同 runner 实测相对旧版领先（详见下表）。
- **并发与下载传输**：基于 Tokio 异步运行时，多任务下载与多连接 Range 分片并发执行（`download_connections`：`0` 自动，默认 4 路并按来源响应与已写吞吐自适应 1–6 路、限速时不超过 4 路，`1` 单连接，`2..16` 手动）；同一调度器下的任务和连接共享下载额度，按 FIFO 预约、以定点虚拟时间计费。运行中提速只重算剩余等待量；大幅降速时保留已获额度，将剩余数据分片写入，避免进度卡在原有大批次；`max_concurrent_downloads` 动态并发槽保存后即时补位；0.8 秒采样与 5 秒滑动时间窗平滑的显示速度（任务卡、顶栏合计与 ETA 同一口径，`smoothedSpeedBytes` 仅作 4 秒 EMA 兼容遥测）；队列持久化 `transfer_queue.json`、断点续传（`.part` + `.segmeta`，分段落盘由单写者串行合并、分段记录在数据落盘后合并提交，远端 408/429/502/503/504 拒绝按来源退避并保留已验证进度）、原子发布与大小/MD5 校验、HTTP 200 或非法 Range 自动回退单流。相比旧版 Python 限速时切换单流、依赖外部 `aria2c` 且限速无法统一覆盖 `aria2c` 多连接，Rust 版的并发、分片与全局限速在同一引擎内统一生效。
- **上传、可靠性与安全**：官方 Skill 协议上传与 STS 签名 OSS 直传支持迅雷哈希秒传、整对象/分片上传、断点续传、取消 `abort` 与云端回执确认；生产请求直连 HTTPS 并保持严格 TLS 校验，下载直链进行 host 校验；Web 访问密码采用 `PBKDF2-HMAC-SHA256` + HMAC 会话 + 按来源 IP 限流；结构化日志覆盖下载/云端/STRM/系统事件并做敏感信息脱敏，同时提供权限修复与目录探测；前端采用 React 19 + 严格 TypeScript + Vite 构建并嵌入单个 Rust 二进制，使用 TanStack Query 缓存、共享轮询组与 keyed 增量无感更新（云添加、文件、回收站、传输/上传队列、日志、STRM 均只更新变化节点），避免旧版整表重建造成的闪烁与滚动/勾选状态丢失。
- **兼容与部署**：完整保留旧版 STRM 影视库与 302 网关、云离线任务、回收站、Web 密码、日志中心及通用联动下载接口（外部调度器）；使用独立应用标识 `guangyapan-rust` 与默认端口 `8999`，可与旧版 Python 套件 `guangyapan`（端口 `8998`）在同一台 fnOS 并存、数据目录互不覆盖；单二进制 FPK 提供 `x86_64` 与 `arm` 双架构，面向 Debian 12（GLIBC <= 2.36）构建，部署无需 Python 环境。

### 📊 同 runner 实测对比（Benchmark CI run 51236697565）

环境：GitHub Actions `ubuntu26` 同一 Linux x86_64 runner，AMD EPYC 7763（4 vCPU，约 16 GiB 内存），Python 3.14.4 vs rustc 1.97.1，旧版 Python `a422a06` vs Rust `5659db2`，串行交替重复采样中位数。

| 指标 | 旧版 Python a422a06 | Rust 5659db2 | 对比 |
| --- | ---: | ---: | --- |
| 冷启动到 HTTP ready（中位数） | 0.163163 s | 0.005450 s | 约 30x 更快 |
| 就绪时 RSS（中位数） | 41.79 MiB | 8.26 MiB | 约 1/5 |
| 空闲 RSS（中位数） | 41.71 MiB | 7.99 MiB | 约 1/5 |
| CLI `--help` 延迟（中位数） | 0.171656 s | 0.002398 s | 约 71.6x 更快 |

| 同机 HTTP API 并发负载（3 轮中位数） | 旧版 req/s | Rust req/s | 说明 |
| --- | ---: | ---: | --- |
| 1 并发 / 20 请求 | 1703.881 | 2464.178 | Rust 约 1.45x |
| 4 并发 / 40 请求 | 2077.697 | 3026.655 | Rust 约 1.46x |
| 8 并发 / 80 请求 | 78.157 | 3001.010 | Rust 约 38.4x，旧版高并发明显退化 |
| 负载期间峰值 RSS（最大） | 41.90 MiB | 8.38 MiB | Rust 约 1/5 |

| 64 MiB 哈希吞吐（5 次中位数） | 旧版 MiB/s | Rust MiB/s | 提升 | 结果 |
| --- | ---: | ---: | ---: | --- |
| all（MD5+GCID+CID） | 441.337 | 461.661 | 1.046x | 完全一致 |
| gcid_cid（GCID/CID） | 440.571 | 461.394 | 1.047x | 完全一致 |
| md5（仅 MD5） | 636.290 | 668.072 | 1.050x | 完全一致 |

结论：同一 runner 上 Rust 版冷启动约快 30 倍、就绪/空闲常驻内存约为旧版 1/5，高并发 HTTP API 吞吐显著领先且无旧版 8 并发退化，64 MiB 哈希吞吐提升约 4.6%–5.0% 且结果完全一致，CLI `--help` 延迟约快 71.6 倍。

---

## 🌟 核心特性

### 📥 上传与下载
- **官方 Skill 协议对齐**：下载按官方 Skill 协议携带 `downloadRequestId`（`requestId`）获取直链，支持 `Range` 续传与 `Content-Range` 严格校验、确定性 `.part` 临时文件与身份校验、下载大小与 MD5 校验、硬链接/排他复制原子发布；上传支持迅雷哈希（GCID/CID）秒传，秒传未命中时经 STS 签名直传 OSS（整对象 PUT / 分片上传 / abort / 云端 `fileId` 回执确认）。
- **多连接 Range 分片下载**：设置项 `download_connections` 支持 `0` 自动（≥8 MiB 文件默认 4 连接；≥256 MiB 的大文件按 16 个对齐区间自适应调度 1–6 路，限速时不超过 4 路）、`1` 单连接、`2..16` 手动连接数；对支持 Range 的大文件按段并发下载，断点元数据保存在 `.part.segmeta`，可只补缺失区间继续下载；异常响应自动回退单流并清理临时文件。自动模式在能证明目标目录位于单块机械硬盘时改用与手动 1 相同的顺序单流下载，SSD、未知介质与非 Linux 保持原有多路区间调度；机械盘上已有的分段断点按文件偏移顺序单路续传。机械盘自动任务在响应头低延迟、连续两窗实测写速受限、写盘与内存余量足够且相邻 2 MiB 试读达到 1.30 倍配对增益时，会把本次任务升级为有界四读单写者窗口（每块 ≤2 MiB、正文 ≤10 MiB/进程票、共用原限速器），条件变差即以精确 Range 回到单流尾部；`GUANGYAPAN_HDD_ORDERED=0/1` 可强制关闭或开启，未设置时为自动判定。
- **断点续传与冲突策略**：网络中断保留已验证前缀与断点，显式重试继续下载；下载任务持久化到 `transfer_queue.json`，服务重启后保留已完成回执并校验目标文件，中断任务标记为可重试。
- **任务暂停/继续**：下载任务支持单任务暂停/继续（`/api/transfers/pause`、`/api/transfers/resume`）及全部暂停/继续，`paused` 状态保留 `.part`/`.segmeta` 与分片元数据，恢复后仅补缺失区间继续下载，取消始终优先于暂停。
- **全局限速**：下载 / 上传独立共享令牌桶（单位 KB/s，`0` 为不限速），下载按预约顺序控制长期合计速率，允许 16 KiB 至 1 MiB 的初始突发，不保证任意短时间窗或任务均分。等待时约每 250 ms 读取设置；限速下载按批写入磁盘，上传在限速时自动采用顺序分片上传。
- **动态并发**：同时下载数 `max_concurrent_downloads`（1..16，默认 3）保存后立即重排队列补位，调小不中断进行中的任务；同时上传数 `max_concurrent_uploads` 独立配置。
- **下载缓冲上限**：`download_buffer_kb`（64 KiB..8 MiB，默认 512 KiB）设定限速下载的读取批量目标，分片时按连接分摊。每条连接可能额外读入一个完整 HTTP 数据块，不代表实际内存上限。保存后影响后续批次。
- **任务速度与 ETA**：任务与顶栏合计速度统一按 5 秒滑动时间窗平滑（0.8 秒采样），预计剩余时间使用同一平滑速度，支持取消、重试、删除任务及同步清理本地已下载文件。
- **删除任务并清理 NAS 文件**：删除下载任务时可勾选同时删除 NAS 文件，清理任务自有的临时分片与校验过的已交付目标；活动、暂停与失败任务不会盲删从未发布的已存在目标，同路径仍有其他活动任务时保留共享临时文件，并发取消与部分清理分别返回状态与中文原因，传输页同步提示清理结果。

### 📁 网盘与云添加
- **官方登录**：OAuth Device Authorization Grant 扫码登录、短信登录、Token 导入与一键登出；登录态与配置持久化保存在 `@appdata/guangyapan-rust/config.json`。
- **文件管理**：分类筛选、搜索、分页浏览、新建文件夹、移动、单条/批量删除、回收站恢复/彻底删除/清空；支持 NAS 本地目录树选择与下载落地目录配置。
- **文本预览**：在文件列表（手机点「•••」）、网格或多选后点「预览」/「预览文本」，直接阅读 UTF-8 日志、配置、Markdown、JSON、XML 等原文，不保存到下载目录。每批最多 10 项，单项和整批均限 1 MiB、20 万个 UTF-16 代码单元。[接口和限制](docs/cloud-web-routes.md#文本预览)
- **批量下载与批量删除**：勾选多个文件/文件夹递归批量下载并保留子目录结构；支持批量移动与批量删除。
- **[分享与转存](docs/shares.md)**：勾选文件创建分享，或粘贴分享链接查看根目录、搜索并转存所选内容。查询中断后可继续查询原任务。
- **整理与详情**：列表、网格或搜索结果中打开「整理与详情」，可对单项或勾选的多项修改名称、复制到指定目录、查看文件 ID 和云端属性。复制会逐项显示任务状态；停止查询不会取消云端复制。
- **云添加（离线任务）**：磁链 `magnet:`、本地 `.torrent` 种子与 HTTP 直链云端离线，支持解析勾选文件、同名文件夹、暂停/继续/重试/删除与一键清理已完成/失败记录。
- **上传方式**：NAS 磁盘文件/文件夹直传、浏览器本机文件/文件夹流式上传、文件夹递归建目录与同名同大小文件跳过；浏览器上传经 NAS 暂存并在入库后清理。
- **后端联动下载接口（外部调度器）**：`/api/integration/*` 作业接口默认关闭；设置页「🔗 联动授权」新增启用开关，开启后即可配对，无需修改配置重启，关闭时保留已连接绑定与作业数据；使用外部配对授权、设置页管理员确认唯一联动目录、`X-Integration-Token` 配对凭据、作业持久化、幂等提交、失败重试、半成品隔离与重启对账；创建/重试/查询作业使用已登录光鸭账号云通道（与云添加共用账号客户端及官方 `cloudcollection` 接口，任务在「云添加」列表可见），无需配置隔离代理，未登录返回明确登录提示；新增 `POST /api/integration/resolve` 资源解析（返回与云添加解析一致的 success 负载及 `selected` 选择），作业未提供 selection 时默认采用解析选中项；`cloud_parent_id` 为空时按手动云添加规则在账号根目录复用名称包含「来自：云添加」/「来自: 云添加」或等于「云添加」的文件夹，缺失时创建「来自：云添加」并持久化真实父目录 id 供重试/重启复用，显式非空 `cloud_parent_id` 优先且查找/创建失败返回脱敏 502 不回退根目录；并支持 `wrap_folder_name` 同名文件夹：在解析出的父文件夹（`cloud_parent_id` 或默认父文件夹）下创建/复用同名文件夹，本地落盘到 `<approved_target>/<wrap_folder_name>`，包含名称安全校验、目录占用冲突拒绝、取消/失败隔离与本作业重试恢复、默认幂等键纳入 wrap 且兼容旧默认键（无子文件或仅选 1 项时允许）；详见 [docs/integration-api.md](docs/integration-api.md)。

### 🎬 STRM 与 302 网关
- **STRM 影视库同步**：默认关闭，可在 STRM 页面打开开关开启，开关状态会持久化并在重启后保持；已有配置显式 `enabled: true` 的用户保持开启。开启后扫描网盘目录在 NAS 本地生成 `.strm` 映射文件，可选同步外挂字幕与元数据，支持目录/单文件快捷生成、全量同步、增量联动与孤儿清理；关闭时不会启动同步，也不会删除已生成的 `.strm` 文件。
- **302 动态直连网关**：默认关闭时 `/strm/...` 返回 403；开启后 `/strm/<fileId>/<filename>` 动态 302 重定向并缓存直链，支持飞牛影视、Emby、Jellyfin、Infuse、PotPlayer 等播放器直接播放与拖拽；支持清理已生成的 `.strm` 文件。
- **定时与调度**：仅在 STRM 开启后按配置定时同步，离线下载完成后自动联动生成 STRM；关闭时后台调度不会触发同步。

### 🔒 Web 安全、日志与 CLI
- **Web 入口与回退**：`/` 与 `/index.html` 统一为新版 React 管理端，`/next/`、`/next/index.html` 保留为新版别名；`/legacy/`、`/legacy/index.html` 固定提供旧版原始页面作为隐藏的可逆回退（界面不展示旧版入口）。新版入口使用同源 CSP、`no-store` 与 `no-referrer`，哈希资源按不可变缓存下发；旧版静态资源字节与既有 API/权限/登录行为不变。
- **身份世代与跨标签同步**：新增本地只读 `GET /api/account/identity-generation` 身份世代标识，壳层稳态仅检查本地世代，身份复核前后配对世代，慢响应期间的连续账号切换也会触发重新复核；跨标签页通过无秘密广播标记同步云账号变化，旧版 `/legacy/` 的登录、退出与切号同样会触发新版清理与复核。
- **Web 访问密码**：设置页开启/修改/关闭访问密码，`PBKDF2-HMAC-SHA256` 加盐哈希 + HMAC 无状态会话 + Cookie/Header 双轨认证 + 登录失败限流；STRM 播放链路保持免密访问。
- **日志中心**：下载传输、云端离线、STRM 同步、系统服务等分类记录，支持级别筛选、关键词搜索、终端跟随、清空与导出 TXT，日志文件自动轮转。设置页可手动开启「下载详情诊断日志（调试）」（默认关闭）：开启后为进行中的下载任务约每秒追加一条脱敏诊断，并在限速变化、暂停、继续、完成、失败与取消时追加事件汇总，便于定位限速与速度波动，不记录下载地址与凭据；关闭时只保留普通下载基础事件日志。
- **设置页**：下载目录、每页显示数量、最大并发下载/上传、下载连接数、下载缓冲上限、下载/上传限速、下载详情诊断日志开关、STRM 映射与网关地址、Web 访问密码、应用信息与版本检查。
- **CLI 工具**：`guangyapan-rs` 内置 `server`（默认）、`list`、`return-text`、`download`、`magnet`、`torrent`、`tasks`、`upload`、`mkdir`、`rename`、`copy`、`copy-status`、`detail`、`share` 等命令，详见 [docs/rust-cli.md](docs/rust-cli.md)。
- **界面体验**：React Web 管理端完整对齐旧版官方界面与交互（品牌 Logo、顶栏、侧栏、文件/传输/云添加/STRM/日志/回收站/设置页面与 12 个弹窗，旧版官方 CSS、SVG 图标与响应式断点），支持昼夜双主题切换、飞牛手机 APP 响应式布局（含移动端行 `•••` 折叠操作与 44px 触控目标）、桌面微应用窗口适配、键盘/焦点可访问性与弹窗回焦；共享轮询组在页面隐藏时中止请求并在恢复可见时立即刷新。

---

## 🚀 安装与升级

### fnOS 手动安装
1. 从 [GitHub Releases](https://github.com/cruz0407/guangyapan-fnos/releases) 下载对应架构安装包：
   - `guangyapan-1.4.2-x86_64.fpk`（Intel / AMD）
   - `guangyapan-1.4.2-arm.fpk`（ARM / ARM64）
   - `SHA256SUMS.txt`（可选校验）
2. 打开飞牛 NAS 桌面 → **应用中心** → **手动安装**，选择对应 `.fpk` 文件并确认。
3. 安装完成后桌面出现「光鸭网盘 (Rust 版)」图标；点击打开微应用窗口，或浏览器访问 `http://<NAS_IP>:8999`。

### 应用内自动更新
- 设置页「应用介绍与更新检查」在检测到新版本后提供 **立即更新**（保留 **立即获取最新包** 手动入口）：后端独立 `update-worker` 进程通过 GitHub 固定仓库下载对应架构 FPK，校验 GitHub asset digest、`SHA256SUMS.txt` 与本地 SHA-256，并验证 FPK manifest（`appname=guangyapan-rust`、版本严格大于当前版本、`service_port=8999`）后，经 fnOS 应用中心本机 Unix socket 暂存与安装。
- 版本检查保持 4 秒快速失败超时；大安装包与 `SHA256SUMS.txt` 下载使用独立客户端（连接 10 秒、读 60 秒、总超时 15 分钟），仍强制 HTTPS、固定仓库与官方资产重定向主机校验、`HTTPS_PROXY`/`SSL_CERT_FILE` 与证书校验；下载失败清理 `.part` 并有界重试一次。已安装 v1.3.7 及更早版本的应用首次需手动安装 1.3.8 或更高版本包，之后自动更新才会使用新的下载逻辑。
- 未签名/应用中心要求确认的安装包会弹出风险确认（显示包指纹与手动下载备选），确认后才提交 `signatureConfirmation`；非 fnOS、缺少应用中心 socket 或 `systemd-run` 时说明原因并回退手动下载。
- 更新过程显示下载/校验/暂存/安装/重启进度；任务状态原子持久化并加锁防重复提交，Web 重启后可恢复轮询；结果未知时提示前往应用中心确认、请勿重复提交。

### 升级与数据目录
- 新版本通过应用中心 **更新** 流程安装（覆盖安装由 fnOS 走 update 流程）；升级前 `upgrade_init` 自动备份配置，`@appdata/guangyapan-rust` 下的 `config.json`、`transfer_queue.json`、`integration_jobs.json` 与日志自动保留。
- 应用标识固定为 `guangyapan-rust`，与旧版 Python 套件 `guangyapan` 使用独立的应用目录、数据目录和端口，互不覆盖。

### 路径与默认端口

| 项目 | 路径 / 值 |
| --- | --- |
| 安装目录 | `/vol1/@appcenter/guangyapan-rust`（按存储卷解析） |
| 数据目录 | `/vol1/@appdata/guangyapan-rust` |
| 配置文件 | `/vol1/@appdata/guangyapan-rust/config.json`（0600） |
| 下载队列持久化 | `/vol1/@appdata/guangyapan-rust/transfer_queue.json` |
| 联动作业持久化 | `/vol1/@appdata/guangyapan-rust/integration_jobs.json` |
| 运行日志 | `/vol1/@appdata/guangyapan-rust/app.log`、`info.log` |
| 默认端口 | `8999`（可用 `BIND_ADDR=127.0.0.1` 覆盖监听地址） |
| 运行用户 | `guangyapan-rust`（套件以 root 生命周期脚本安装与启停） |

---

## 🛠️ 构建与打包

环境要求：Rust 1.97.1、Linux（推荐 `ubuntu-22.04`，GLIBC <= 2.36 兼容 Debian 12）、交叉编译 arm64 需 `gcc-aarch64-linux-gnu` 与 `cmake`。

```bash
# 可选：校验前端源码与受控构建快照（仅开发/CI 使用 Node）
cd frontend && npm ci --no-audit --no-fund && npm run verify && cd ..

# 编译 Rust 服务二进制（注入 packaging/rust/manifest 版本 1.4.2）
./packaging/build_fpk.sh build-rust --offline

# 编译指定目标平台
./packaging/build_fpk.sh build-rust --target x86_64-unknown-linux-gnu
./packaging/build_fpk.sh build-rust --target aarch64-unknown-linux-gnu

# 使用零依赖 Rust 打包器生成 FPK
mkdir -p dist
./packaging/build_fpk.sh build --repo . --profile rust --arch x86_64 \
  --binary target/x86_64-unknown-linux-gnu/release/guangyapan-rs \
  --scripts packaging/rust/cmd --out-dir dist
./packaging/build_fpk.sh build --repo . --profile rust --arch arm \
  --binary target/aarch64-unknown-linux-gnu/release/guangyapan-rs \
  --scripts packaging/rust/cmd --out-dir dist
```

- **CI 校验**（`.github/workflows/packaging-ci.yml`）：在 `ubuntu-22.04` 构建 x86_64 / arm64 二进制，检查 GLIBC 符号版本 <= 2.36，验证 FPK 布局/权限/manifest/入口与运行版本，并在 `debian:12` 容器（arm64 经 QEMU）执行二进制与 FPK 启停冒烟。
- **正式发布**（`.github/workflows/release.yml`）：合并到 `main` 后自动触发 Release，同时保留手动 `workflow_dispatch`。工作流先运行只读校验任务 `.github/scripts/check_release_version.py` 读取 `packaging/rust/manifest` 版本（当前 `v1.4.2`）：push 到 `main` 时，若 manifest 版本已递增且对应 tag/Release 不存在，则依次执行快速 `web-contract`（仅 `npm ci` + `npm run verify` 校验同 SHA 提交快照，完整前端与 Rust 契约测试由 PR CI 及 main 的 Web next CI、Rust CI 守门，不在发布流程重复）、`build`（x86_64 与 arm 双架构矩阵并行编译、检查 GLIBC <= 2.36 与 FPK 布局/运行版本，并各自上传 FPK artifact）与 `publish`（下载两份 FPK、生成 `SHA256SUMS.txt`、从 `RELEASE_NOTES.md` 提取对应版本说明并**仅创建新 tag/Release（Latest）**）；若该版本 Release 已存在或版本未递增，则跳过构建发布并成功结束（普通未递增推送不会失败）；若 tag 已存在但没有对应 Release，则明确失败并提示人工处理。手动 `workflow_dispatch` 仍严格校验，已有 tag/Release 或版本未递增时直接失败。每次发布前必须递增 manifest 版本并更新 `packaging/rust/ui/config`、`RELEASE_NOTES.md` 与产物名；禁止复用/移动已发布 tag 或覆盖已有 Release 资产/正文。
- **本地开发/测试（Windows）**：`guangyapan-rs` 为兼容 fnOS 局域网访问默认监听 `0.0.0.0`；测试与基准脚本启动的本地进程已统一注入 `BIND_ADDR=127.0.0.1` 仅监听本机，避免 Windows 防火墙对每个新构建路径弹出网络授权提示。D64 起 `cargo test` 在 Windows 上也不再真正绑定 `0.0.0.0`：默认监听地址仅做纯函数断言，`0.0.0.0` 监听/接受本机地址测试仅在非 Windows（Linux CI/fnOS）编译运行；`detect_local_ip()` 在 Windows 仅走主机名解析与 `127.0.0.1` 回退，不创建 UDP 套接字。手动本地调试也可先设置 `BIND_ADDR=127.0.0.1`（PowerShell：`$env:BIND_ADDR="127.0.0.1"`）；该参数只影响本地进程，正式 fnOS 包与 `packaging/rust/cmd/main` 默认监听 `0.0.0.0`、Linux/fnOS 的 UDP 探测逻辑均保持不变。
- 打包器说明见 [packaging/README.md](packaging/README.md) 与 [packaging/CI.md](packaging/CI.md)，部署细节见 [docs/部署说明.md](docs/部署说明.md)。

---

## 📂 项目结构

```text
guangyapan-fnos/
├── Cargo.toml / Cargo.lock          # Rust 服务 crate（guangyapan-rs）
├── src/
│   ├── main.rs                      # 服务入口、监听与信号处理
│   ├── web.rs / lib.rs              # Web 宿主、新版根入口/回退、身份世代等路由与共享状态
│   ├── auth.rs / crypto.rs          # Web 密码、会话与加密工具
│   ├── config.rs / host_env.rs      # 配置持久化与 fnOS 路径解析
│   ├── cli.rs / cli/dispatch.rs     # CLI 命令解析与分发
│   ├── cloud/                       # 官方 API 客户端、登录与云添加/文件路由
│   ├── download/                    # 官方 Skill 协议下载、Range 分片与断点
│   ├── upload/                      # 迅雷哈希秒传、OSS STS 物理上传
│   ├── hash/                        # MD5 / SHA1 / GCID / CID 哈希实现
│   ├── transfer_exec/               # 下载执行调度、发布与队列持久化
│   ├── transfer_routes.rs / transfers.rs
│   ├── strm/ / strm_routes.rs       # STRM 扫描、同步与 302 网关
│   ├── integration/ / integration_http.rs  # 联动下载接口
│   ├── local_admin/                 # 日志中心与 NAS 目录浏览
│   ├── static_assets.rs / static_assets_next.rs  # 内嵌旧版/新版 Web 资源
│   └── version_routes.rs            # 版本检查接口
├── frontend/                        # React + 严格 TypeScript + Vite 前端源码与测试
├── assets/web/                      # 旧版 Web 前端页面与静态资源（/legacy/ 隐藏回退）
├── assets/web-next/                 # 新版前端受控构建快照
├── packaging/
│   ├── build_fpk.sh                 # 零依赖 FPK 打包入口
│   ├── fpk-packager/                # Rust FPK 打包器 crate
│   ├── rust/                        # Rust 套件 manifest、ui/config、生命周期脚本
│   ├── README.md / CI.md / VERIFICATION.md
├── ui/                              # 图标与桌面元数据资源
├── tests/                           # Rust/Python 回归、打包与审计测试
├── docs/                            # 部署说明、CLI、联动接口等文档
├── .github/workflows/               # packaging-ci / rust-ci / release 等工作流
├── RELEASE_NOTES.md
├── config.example.json
├── manifest                         # 旧版 Python 套件元数据（归档保留）
└── README.md
```

---

## 🛠️ 命令行 (CLI) 常用指令

服务二进制 `guangyapan-rs`（`target/release/guangyapan-rs` 或安装目录下）提供以下命令：

```bash
# 启动 Web 服务（无命令默认等价 server，默认端口 8999/8998 按环境选择）
./guangyapan-rs server -p 8999

# 列出网盘文件
./guangyapan-rs list [parent_id]

# 下载网盘文件至指定目录
./guangyapan-rs download <FILE_ID> -o /vol1/1000/Downloads

# 云添加磁力链接 / 本地 BT 种子
./guangyapan-rs magnet "magnet:?xt=urn:btih:..." -d /网盘目录
./guangyapan-rs torrent /path/to/file.torrent -d /网盘目录

# 查看云离线任务
./guangyapan-rs tasks

# 上传本地文件到网盘（支持秒传与分片直传）
./guangyapan-rs upload /path/to/local/file.mp4 -d /网盘目录

# 新建网盘文件夹
./guangyapan-rs mkdir "新建文件夹" -d /网盘目录

# 查看版本
./guangyapan-rs --version
```

---

## 📚 相关文档

- [RELEASE_NOTES.md](RELEASE_NOTES.md)：版本发布说明
- [docs/部署说明.md](docs/部署说明.md)：fnOS 部署、端口、升级与配置说明
- [docs/guangyapan-api-skill-reference.md](docs/guangyapan-api-skill-reference.md)：光鸭云盘协议参考手册（官方 OpenAPI 手册 + 官方 Skill 1.0.3，协议任务开工前必读）
- [docs/integration-api.md](docs/integration-api.md)：联动下载接口（外部调度器）
- [docs/rust-cli.md](docs/rust-cli.md)：Rust CLI 命令说明
- [packaging/README.md](packaging/README.md)：FPK 打包器与契约
- [packaging/CI.md](packaging/CI.md)：打包 CI 门禁说明

---

## 👤 作者与维护者

- **开发者 / 适配维护者**: chaos
- **项目仓库**: [https://github.com/cruz0407/guangyapan-fnos](https://github.com/cruz0407/guangyapan-fnos)

## 📄 许可证

本项目基于 [MIT License](LICENSE) 开源。
Copyright (c) 2026 chaos.
