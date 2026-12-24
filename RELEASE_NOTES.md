## 发布规则（每次发布必读）

- 每次修改交付对外发布前，必须先在 `packaging/rust/manifest` 递增版本号（例如 `1.3.4` → `1.3.5`），同步更新 `packaging/rust/ui/config`、本文件对应版本小节与产物名（`guangyapan-<version>-x86_64.fpk`、`guangyapan-<version>-arm.fpk`），并创建新的 tag 与 GitHub Release。
- 禁止复用或移动已发布 tag，禁止覆盖/刷新已有 Release 的资产或正文；`.github/workflows/release.yml` 在合并到 `main` 后自动触发发布：manifest 版本已递增且目标 tag/Release 不存在时自动创建新 tag/Release（Latest，含 x86_64 + arm FPK 与 `SHA256SUMS.txt`）；若该版本 Release 已存在或 manifest 版本未高于现有最新发布，则自动跳过并成功结束（普通未递增推送不失败）；若 tag 已存在但缺少对应 Release，则明确失败并提示人工处理。手动 `workflow_dispatch` 仍严格校验新版本，已有 tag/Release 或未递增时直接失败并提示递增版本号。
- 应用内「检查更新」基于 GitHub `/releases/latest` 与当前版本号比较，只有递增版本号并发布新 Release 才能让已安装旧版发现更新。

## 光鸭网盘 fnOS 原生适配版 v1.3.5（Rust 正式版）

`v1.3.5` 是光鸭网盘 fnOS 原生适配版的当前正式版本，延续 Rust 正式版全部能力：以单一 Rust 二进制 `guangyapan-rs` 交付，套件标识 `guangyapan-rust`，默认端口 `8999`，面向 Debian 12（GLIBC <= 2.36）构建，支持 x86_64 与 ARM/ARM64（RK3588 / RK3568 / 斐讯 N1 等）双架构。

### 🆕 v1.3.5 更新内容

- **修复应用内更新版本比较错误**：`download_and_verify` 此前把目标版本 `release.version` 误当作当前版本传入 `validate_manifest_for_update`，导致设备已是目标版本时点击「立即更新」会在下载校验阶段报「更新包版本 1.3.4 不高于当前版本 1.3.4，拒绝降级/重复安装」；现由 `run_prepare` 传入实际运行版本 `runtime_profile_version()` 参与比较，并同时校验更新包 manifest 版本与目标版本一致，新增当前 `1.3.2` 接收 `1.3.4` 更新包、当前 `1.3.4` 拒绝的回归断言。
- **对齐 fnOS 应用中心暂存与校验 RPC**：`download/status` 成功数据要求 `appName=guangyapan-rust`、`version=目标版本`、`packageType` 非空且 `installed==true`（缺失或 false 时中止并提示「应用中心没有将更新目标识别为已安装应用，已中止升级」）；安装向导检测同时检查 `wizardInfo.hasWizard` 与 `wizard.hasWizard`；`packageVerification` 同时识别 `status=="verified"` 与 `verified==true`，`requiresConfirmation` 缺失按需要确认处理：校验通过且不需要确认时自动提交，否则在校验指纹有效时进入确认流程。
- **对齐 fnOS 应用中心更新任务载荷与状态处理**：`update/task` 请求体对齐参考结构：`appName`、`updateVersion`、`packageType`、`language`、`systemParameters`（`agreedToProtocol`、`installVolumeID`、`dataVolumeId`、`immediateStart`、`signatureConfirmation`）与 `customParameters: []`，移除参考载荷中不存在的 `downloadTaskId`；`common/status` 将 `status=1` 作为运行中，`status=2` 作为成功并校验已安装 manifest 版本等于目标版本，`status=5` 在已安装版本等于目标版本时按成功处理否则返回未知结果并提示前往应用中心确认，其他数字状态按失败处理并读取 `message` 或 `outputText`；确认前复核同步采用相同的向导与校验判定。
- **版本递增与身份同步**：`packaging/rust/manifest` 版本递增为 `1.3.5`（`appname="guangyapan-rust"`、`service_port="8999"` 保持不变），同步 README、RELEASE_NOTES、CI 说明与产物名 `guangyapan-1.3.5-x86_64.fpk` / `guangyapan-1.3.5-arm.fpk`；二进制通过 `GYP_RUNTIME_VERSION=1.3.5` 注入，`--version`、启动日志、`/api/settings.version`、版本检查与联动健康检查统一显示 `1.3.5`。
- **既有能力延续**：完整保留合并到 `main` 自动触发 Release 与防覆盖规则、服务端全盘搜索（`POST /userres/v1/file/search_files`，防抖/类型筛选/加载更多/竞态取消）、账号权益完整展示（`get_assets` + `get_user_rights` 合并）、D58 暂停/继续与公平限速、多连接 Range 分片与断点续传、STRM 302 网关、回收站/云添加闭环、Web 访问密码与日志中心等既有能力。

### ⚡ Rust 版相比旧版 Python 的核心优势

- **性能与资源**：单二进制 `guangyapan-rs` 无 Python 运行时、无 GIL，也无需 `pip` / `oss2` / `aria2c` 等外部组件；毫秒级冷启动到 HTTP ready 中位 0.005450 s（旧版 0.163163 s，约 30x 更快），就绪 RSS 8.26 MiB、空闲 RSS 7.99 MiB（旧版 41.79 / 41.71 MiB，约 1/5），CLI `--help` 0.002398 s（旧版 0.171656 s，约 71.6x 更快）；原生哈希吞吐与 HTTP 并发吞吐同 runner 实测相对旧版领先（详见下表）。
- **并发与传输**：Tokio 异步运行时支持多并发任务与多连接 Range 分片（`download_connections`：`0` 自动 / `1` 单连接 / `2..16` 手动）；所有任务与连接共享全局限速器，配合批量令牌桶与 `download_buffer_kb` 缓冲上限、`max_concurrent_downloads` 动态并发槽即时补位、0.8 秒短窗口瞬时速度与约 4 秒 EMA ETA、持久化队列与断点续传（`.part` + `.segmeta`）、原子发布与大小/MD5 校验，以及 HTTP 200/非法 Range 回退单流。旧版 Python 限速时切换单流、依赖外部 `aria2c`，且限速无法统一覆盖 `aria2c` 多连接；Rust 版在同一引擎内统一并发、分片与全局限速。
- **上传、可靠性与安全**：官方 Skill 协议上传与 OSS STS 直传支持迅雷哈希秒传、整对象/分片上传、断点续传、取消 `abort` 与云端回执确认；严格 TLS 校验与下载 host 校验；`PBKDF2-HMAC-SHA256` + HMAC 会话 + 按来源 IP 限流的 Web 访问密码；结构化日志、敏感信息脱敏、权限修复与目录探测；前端 keyed 增量无感更新（云添加、文件、回收站、队列、日志、STRM），消除整表重建闪烁与状态丢失。
- **兼容与部署**：保留旧版 STRM 与 302 网关、云离线、回收站、Web 密码、日志中心及通用联动下载接口（外部调度器）；独立 `guangyapan-rust` / 端口 `8999` 与旧版 `guangyapan` / `8998` 并存，数据目录独立；单二进制 FPK 覆盖 `x86_64` 与 `arm`，面向 Debian 12（GLIBC <= 2.36），无需 Python 运行时。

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

### 核心特性

- **网盘浏览与管理**：官方 OAuth 设备扫码登录、短信登录、Token 导入与登出；文件/文件夹分页浏览、分类筛选与真正的服务端全盘搜索（关键词/文件类型/分页加载更多）、新建文件夹、移动、删除、回收站恢复/彻底删除/清空、账号权益完整展示（空间/上传流量/高速下载流量/会员/能力）、云添加磁链/BT `.torrent`/HTTP 直链与离线任务暂停/继续/重试/清理记录。
- **官方 Skill 协议上传下载**：下载携带 `requestId` 获取直链，支持 `Range` 断点续传、`Content-Range` 严格校验、`.part` 临时文件与身份校验、大小/MD5 校验以及硬链接/排他复制原子发布；上传支持迅雷哈希秒传与 STS 签名 OSS 物理上传（整对象 PUT / 分片上传 / abort / 云端确认）。
- **多连接 Range 分片下载**：`download_connections` 支持 `0` 自动（大文件默认 4 连接）、`1` 单连接、`2..16` 手动连接数；实测分段并发、缺失区间续传与损坏 `.segmeta` 安全回退。
- **任务暂停/继续与公平限速**：下载任务支持单个/全部暂停与继续（`paused` 状态），暂停保留 `.part`/`.segmeta` 与分片元数据、恢复后按 Range 仅补缺失区间；共享下载限速器改为 FIFO 公平队列，多任务按到达顺序公平分配令牌、合计不超限且避免长任务独占。
- **全局限速与动态并发**：下载/上传独立共享令牌桶，所有并发任务合计限速、运行中调整即时生效；`max_concurrent_downloads`（1..16）保存后立即调度补位；`download_buffer_kb`（64 KiB..8 MiB，默认 512 KiB）控制限速下载单批缓冲上限。
- **批量下载与批量删除**：多选文件/文件夹递归批量下载并保留目录结构，下载任务支持取消、重试、删除与同步清理本地文件；批量删除/移动与回收站管理。
- **STRM 影视库与 302 直连网关**：扫描网盘目录生成 `.strm` 映射、同步外挂字幕/元数据，动态 302 重定向网关与直链缓存，支持定时/增量同步、总开关与清理已生成 STRM，适配飞牛影视、Emby、Jellyfin、Infuse、PotPlayer。
- **通用联动下载接口（外部调度器）**：`/api/integration/*` 作业接口默认关闭，独立 `X-Integration-Token`、令牌哈希、目录白名单、持久化作业、幂等提交、失败重试、半成品隔离与重启对账。
- **Web 访问密码与安全**：`PBKDF2-HMAC-SHA256` 加盐密码哈希、HMAC 会话、Cookie/Header 双轨认证、登录暴破限流；STRM 播放链路保持免密直连。
- **日志中心与设置**：下载传输、云端离线、STRM 同步、系统服务等分类日志、级别筛选、关键词搜索、导出 TXT 与轮转归档；设置页集中管理下载目录、并发数、连接数、限速、缓冲、STRM 与 Web 密码。
- **CLI 工具**：`guangyapan-rs` 提供 `server`（默认）、`list`、`download`、`magnet`、`torrent`、`tasks`、`upload`、`mkdir` 命令。

- **项目仓库**: [https://github.com/cruz0407/guangyapan-fnos](https://github.com/cruz0407/guangyapan-fnos)

### 📦 安装包

- **Intel / AMD x86_64**: `guangyapan-1.3.5-x86_64.fpk`
- **ARM / ARM64 (斐讯 N1 / RK3588 / RK3568 等)**: `guangyapan-1.3.5-arm.fpk`
- **校验文件**: `SHA256SUMS.txt`

安装后可在飞牛桌面图标打开微应用窗口，或在浏览器访问 `http://<NAS_IP>:8999`。数据与配置保存在 `/vol1/@appdata/guangyapan-rust/config.json`（升级自动保留）。
