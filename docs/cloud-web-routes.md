# D17 剩余云端业务 API 与 Web/CLI 接线

基线：`origin/main = e1f0b04`，封存旧版 `a422a06`。分支 `d17-remaining-cloud-api`。仅改 `src/cloud/` 路由/服务模块、`src/web.rs` 的最小 `.merge` 与 `mod` 声明、自测和文档；未改 `AppState`、既有路由/鉴权语义、旧版包、归档、其他分支或 CI；未访问真实云/NAS/OSS/CDN，未关闭 TLS 校验。

## 模块边界

- `src/cloud/business.rs`：在既有 `CloudClient` 上补齐用户资产、分页文件合并、回收站、移动（短路由失败回退 `/nd.bizuserres.s/v1/file/move_file`）、删除/还原/清空、离线任务删除/重试/暂停/清理记录、`resolve_torrent`，以及 `UploadCloud for CloudClient`。全部复用 P0-A 回环 HTTPS CONNECT + 独立 CA 传输；响应经既有 `clean` 脱敏，错误只保留安全文本。
- `src/cloud/routes.rs`：作为 `web` 子模块通过 `#[path = "cloud/routes.rs"]` 合并，接入旧版公开路由：
  - `GET /api/user`、`/api/files`、`/api/trash`、`/api/download-url`、`/api/cloud-add/tasks`
  - `POST /api/cloud-add/resolve`（JSON 与 multipart 种子）、`/magnet`、`/torrent`、`/clear-finished`、`/delete`、`/retry`、`/pause`
  - `POST /api/create-folder`、`/api/files/move`、`/api/delete-file`
  - `POST /api/trash/restore`、`/api/trash/delete`、`/api/trash/clear`
  - 上传任务层：`POST /api/upload`（NAS JSON / multipart 暂存）、`POST /api/upload/folder`（NAS 文件夹树）、`GET /api/upload/status`、`GET /api/upload/folder/status`、`GET /api/transfers/uploads`、`GET /api/upload/tasks`、`POST /api/upload/cancel`、`POST /api/transfers/upload-cancel`、`POST /api/upload/clear-completed`、`POST /api/transfers/upload-clear`
- 所有新路由沿用 `is_authenticated` + `unauthorized_response`；未授权为 `401 {"error":"需要验证 Web 访问密码","web_auth_required":true}`，不触碰配置或云。
- `src/web.rs` 仅增加模块声明与 `.merge(cloud_routes::routes())`。上传任务运行态由该 router 的 `Extension` 持有，不进入 `AppState`。

## 下载直链与 SSRF 边界

`/api/download-url` 按旧契约调用 `CloudClient::get_download_url` 并返回 `signedURL`/`urlDuration`（缺失直链仍为 `{}`），但不做“只允许回环”的 D5 特判：

- `https://` 放行官方域 `guangyapan.com`、`guangyapan.cn`、`aliyuncs.com`、`aliyun.com`、`myqcloud.com`、`qcloud.com`、`myhuaweicloud.com`、`huaweicloud.com`、`volces.com`、`volcengine.com` 及其子域；同时按官方 Skill（`fetch(signedURL,{redirect:"error"})`）接受可信云 API 动态返回的其他公共 HTTPS host：仅默认端口、合法多标签 DNS、非内网/保留后缀（`local/localhost/internal/lan/home/arpa/test/invalid/example`），拒绝 IP 字面量（回环测试夹具除外）、URL 内凭据与内嵌官方域的伪造形状（`myqcloud.com.evil.example`、`evilmyqcloud.com`）。
- `http://` 仅允许显式端口的回环主机，用于隔离假云夹具。
- 其他 scheme、任意外部主机或未通过校验的地址返回 `502 {"error":"下载地址未通过来源校验"}`，不转发/不抓取任何 URL，避免把响应变成任意 URL 透传或 SSRF。
- `get_res_download_url` 响应接受缺省/`null`/空串/数值 0/字符串 `"0"` 成功码（`checked_download`），0 字节文件无直链时仍返回 `{}`；非零业务码只保留安全 `msg`。
- 传输层 `transfer_host::resolve` 仍只从 `CloudClient` 取 `signedURL`；签名 URL 不写入日志/快照。

## 上传任务端口

- 复用 `src/upload` 的 `UploadCloud` + `upload::upload_file`；`upload_token`/`check_flash`/`uploaded_file` 走共享 `CloudClient` 与轮换持久化。
- 156 秒传由上传模块确认 `data.fileId` 后回调 `FlashHit`，任务才标记 `completed/isInstant=true`；token 失败标记 `failed` 且只保留安全错误前缀；物理传输通过 `upload::wiring::physical_from_config` 注入 D16 `OssHttpProvider`，批量上传也使用该端口，不再以“未注入 provider”占位失败，不伪造成功。
- multipart `/api/upload` 解析文件名/父目录到下载目录 `.upload_tmp_*`，任务结束前先删除临时文件再落终态；NAS 文件夹上传忽略 `.DS_Store`/`@eaDir`/临时文件等，复用 `get_or_create_folder` 建目录树。
- 浏览器文件夹流水线 `/api/upload/folder/init-browser|browser-file|finish-browser` 已接线：初始化创建云端目录树并在返回 `dirMap/skipList` 前跳过同名同大小文件；`browser-file` 逐文件写入临时文件后走共享 `upload_file` 物理上传并更新任务进度/计数；`finish-browser` 落 `completed/partially_failed/cancelled` 终态，缺任务返回 404。仍受 60 MiB 单请求 body 上限约束。
- 物理 OSS 配置见 `src/upload/README.md` 的 D18/D40 节：D40 起缺省无需配置，按 STS `provider` 放行官方 endpoint 域（`aliyuncs.com`/`myqcloud.com`/`myhuaweicloud.com`/`volces.com` 与 `guangyapan.com`），`oss_allowed_hosts` / `GUANGYAPAN_OSS_ALLOWED_HOSTS` 仅作额外精确覆盖，非法项仍报 `missing storage config: allowed hosts`；`upload_limit_kbps` 限速不变。

## 测试矩阵与实际结果（Windows 隔离）

| 验证 | 命令/目标 | 结果 |
| --- | --- | --- |
| Rust 单测（库） | `cargo test --offline --lib` | 66 passed（含新增 float code 与路由辅助测试） |
| Rust 单测（二进制） | `cargo test --offline --bin guangyapan-rs` | 63 passed（含新 routes 5 项） |
| 格式/严格 lint | `cargo fmt --all --check`、`cargo clippy --offline --all-targets -- -D warnings` | 通过 |
| D5 云端契约（Rust 二进制） | `tests/remaining_parity/test_cloud_file_offline_contract.py`，隔离假云 | 4/4 通过（FILE-01..08/12、OFF-01..07/09/10/11） |
| D5 上传任务契约（Rust 二进制） | `tests/remaining_parity/test_version_upload_contract.py` 三个 UP 方法 | 3/3 通过（UP-01/02/06/07/13 覆盖部分） |
| D10 CLI 审计 | `tests/cli_audit/run_audit.py --skip-build` | Rust 23/23、旧版 23/23、负对照 10/10 |
| 集成 HTTP 契约（Rust 目标） | `tests/parity/test_integration_http.py` | 3/10 通过；7 项 502 为既有 `integration/cloud.rs` 依赖 Windows Schannel curl 不能使用 `--cacert` 的既有平台限制，与 D17 新增路由无关（未改该模块） |

关键红绿记录：multipart 上传首轮红测 `400 != 200`，原因为把 `Content-Type` 整体转小写导致大小写敏感 boundary 被改写；修复为仅对小写副本做类型判断、保留原始 boundary 后转绿。下载 URL 校验、multipart 解析、文件夹名清洗、大小格式化、resolve 响应映射均有独立单测；未对旧版或裁判文件做任何修改。

## 未验 / 明确缺口

1. `AUTH-01..04` 设备码/短信/令牌登录仍属后续组，本轮未接线。
2. 浏览器文件夹上传 `UP-03/04/05` 路由已接线但尚无独立端到端裁判；并发上传上限 `UP-11` 与真实公网完成轮询 `UP-12` 未覆盖。
3. `GET /api/version/check` 与 STRM 路由不在 D17 范围，未实现；D5 `HTTP-18` 未验。
4. 真实生产传输：`CloudClient` 仍只接受回环代理 + 独立 CA；真实公网云、真实 CDN/OSS 签名、真实 GitHub、大文件/fnOS 权限未验。
5. D10 既有差异 `NUM-FLOAT-01` 的 CLI 表格比较与 `ERR-DEBUG-01` 文案未改（CLI 代码不在 D17 可写范围）。
6. 真实 NAS/FPK/服务重启与跨重启上传任务恢复未验；上传任务运行态为进程内内存，重启后不恢复（与旧版一致）。D18 已接 D16 物理端口，但真实阿里云 OSS/STS/TLS 与 >60 MiB 浏览器文件夹上传未验。

## D42 批量下载支持文件夹选择（resType=2 递归展开）

- **根因**：`POST /api/batch-download-task` 原校验 `resType != 1` 直接返回 `400 仅支持带 fileId 和 fileName 的文件`，而文件页勾选文件夹会提交 `resType=2`；旧版 `a422a06:guangyapan/web_server.py::start_batch_download_tasks` 已支持文件夹递归展开并入队。
- **请求校验**：`items` 非空；每项 `fileId`/`fileName` 去空白后非空；`resType` 缺省按 1，仅接受 1（文件）或 2（文件夹），其余返回 `400 仅支持带 fileId 和 fileName 的文件或文件夹`；非法 `conflictPolicy` 仍为 `400 无效冲突策略`。
- **展开语义**：复用 Web 宿主同一个带轮换持久化的 `CloudClient::list_all_files`（多页合并去重）与队列，按旧版 BFS 顺序：顶层文件先入队，文件夹落到 `targetDir/<清洗后的一级目录>/...` 保持相对目录结构；同步最多展开 5 个文件夹后返回，剩余深层队列由 Tokio 后台任务继续展开并入队（不持队列锁跨 `await`）。响应固定含 `success/queuedCount/skippedCount/taskIds/expandingFolders`，与前端提示“深层子目录正在后台持续加入队列”对齐；单文件 `/api/download-task` 与 D37 下载协议/队列持久化格式未变。
- **跳过与安全**：跳过顶层或子级的“保险箱”文件夹（不发起列表请求）、空目录、空 `fileId`/空名称；名称含 `/`、`\`、NUL 或为 `.`/`..` 的非法项直接跳过，其余保留旧版 `sanitize_fs_name`（`:` 等替换为 `_`）；目录访问按 `fileId` 去重，防循环/重复展开。无已登录云客户端时文件夹请求返回 `400 云端客户端不可用`，纯文件批量保持原行为。
- **冲突策略**：沿用现有 Scheduler 逐目录判定 `skip`（计入 `skippedCount`）/`rename`（`name (1).ext`）/`overwrite`；非 `overwrite` 任务继续写入 `protected` 并在发布阶段以硬链接/排他复制拒绝覆盖既有目标，`overwrite` 维持原子替换；重复展开/重复提交命中同路径同 `fileId` 的活跃任务时复用 taskId，不重复入队。
- **验证（Windows 离线/回环）**：`cargo fmt --check`、`cargo clippy --offline --all-targets -- -D warnings`、`cargo test --offline` 通过（二进制 119 项，含新增 6 项文件夹展开/冲突/路径安全/持久化执行单测与 2 项 HTTP 路由单测）；`tests.queue_persistence.test_queue_restart` 3/3、Rust 目标 `tests.parity.test_transfers`+`test_recovery` 6 通过（1 项 POSIX 权限跳过）、`tests.download_parity.test_dlp_queue` 8/8、`tests.auth_parity` 17/17、`tests.cli_audit.test_external` 8/8、`tests.packaging_parity.test_packaging_parity` 12/12；额外用 `tests/parity/mock_cloud.FakeCloud` 回环 TLS 实跑 Rust 二进制：文件夹（含子目录/“保险箱”）经真实 `CloudClient` 展开、下载到 `targetDir/Movies/...`，确认 `safe` 未被列表、文件字节一致、任务持久化。
- **未验与真机复测**：未在真实云账号/fnOS NAS 写文件（按边界仅本地/回环），未做真机 UI 点击；真机复测：部署分支构建产物后，在文件页勾选含子目录的文件夹 → 批量下载 → 选择目标目录与冲突策略 → 确认响应 `queuedCount`/`expandingFolders` 正常、队列任务路径为 `targetDir/一级目录/...`、子目录文件完整落盘、“保险箱”未出现、同名文件按 skip/rename/overwrite 处理且既有文件未被非授权覆盖。
