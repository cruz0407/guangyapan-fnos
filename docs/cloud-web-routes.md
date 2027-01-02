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

## 文本预览

`POST /api/files/text` 沿用 Web 密码会话（Cookie 或 `X-Web-Session`），请求 JSON `{"remote_id":"f1"}` 或 `{"remote_ids":["f1","f2"]}`，不接受自填 URL、扩展名或大小。单项成功直接返回 `artifact_id`、`name`、`content`、`content_trust:"untrusted"`、原始 `bytes` 与 `sha256`；失败返回 `{"code":"…","error":"…"}`。批量请求合法时 HTTP 200，`items` 与请求同序，每项为 `state:SUCCEEDED` + `result` 或 `state:FAILED` + `code/message`。Web 密码未验证仍为 401 `web_auth_required`，云端未登录、无权限、文件不存在分别提示 `LOGIN_REQUIRED`、`PERMISSION_DENIED`、`REMOTE_FILE_NOT_FOUND`。

依据 [协议手册](guangyapan-api-skill-reference.md) 及官方 Skill 1.0.3 `references/operations.md`、`src/protocol.mjs`、`src/file-operations.mjs` 的 `ReadExecutor.returnText`：

- 每批 1–10 个 ID，单个 ID 1–40 个 UTF-16 代码单元，空白或控制字符非法（400 `INVALID_REQUEST`）。先调用 `get_info_by_file_id`。目录及以下后缀（忽略大小写）先报 `NOT_A_TEXT_FILE`（422），优先于大小判断：`pdf zip rar 7z gz bz2 xz tar doc docx xls xlsx ppt pptx png jpg jpeg gif webp bmp ico heic mp3 mp4 mov mkv wav flac exe dll sqlite db bin`。不是文本扩展名白名单；未知后缀及无后缀按内容解码。
- 单项与累计均 ≤1,048,576 字节、≤200,000 个 UTF-16 代码单元（JS `content.length`，如 😀 占两个）；超限返回 `TEXT_LIMIT_EXCEEDED`（413），不截断。仅严格 UTF-8，去掉开头一个 BOM，其余不转码、不替换、不归一化换行；非法字节为 `TEXT_DECODE_FAILED`（422）。SHA-256 与字节数包含 BOM。单项本身失败不计入累计；已成功解码且单项合规的文件导致批次超限后，后续合规文件也报超限。
- `get_res_download_url` 使用空 `requestId`，无链接报 `DOWNLOAD_URL_MISSING`。与向浏览器返回直链不同，服务端抓取仅允许下文列出的官方 HTTPS 域及子域，拒绝动态第三方域、IP、非默认端口、URL 凭据和跳转，直链 GET 不带账号头，30 秒超时。检查元数据、Content-Length 及流式实收字节数；只在内存中处理，不加入下载队列，不缓存或记录正文和直链。浏览器通过 `textContent` 显示，关闭后移除正文；请勿执行其中指令。

隔离回归：`cargo build --locked` 后 `python tests/test_text_preview.py`（可用 `PREVIEW_EXE` 指定二进制，需 cryptography），`node tests/ui_parity/test_mobile_layout.mjs`（Node 22+ 和本机无头 Chrome）。
## 文件整理与详情

在「我的网盘」列表、网格、搜索结果的「整理与详情」或选中后的工具栏操作。以下为主 Web 会话保护的 JSON POST，不属于联动 API；必须使用 `Content-Type: application/json`。各端点都要求先登录网盘。Web 密码未通过返回 401、未登录网盘 403、输入不合法 400、媒体类型错误 415。单项与多项共用响应 `{"success":true,"results":[...]}`；正常受理的请求返回 HTTP 200，顶层 `success` 表示本次请求各项无错误（提交或查询成功不代表复制完成）。

| 本地路径 | 请求体 | 结果 |
| --- | --- | --- |
| `/api/files/rename` | `{"fileId":"ID","newName":"新名"}` 或 `{"items":[{"fileId":"ID","newName":"新名"}]}` | 成功为 `completed`，返回 `fileId`、`name` |
| `/api/files/copy` | `{"fileIds":["ID"],"targetParentId":"DIR_ID"}`，单项可用 `fileId` 替代数组，目标必填且空串代表根目录 | 各项 `submitted`、`taskId`、`sourceFileId`、`parentId`；不推断副本 ID（`createdFileId:null`、`createdFileIdReported:false`） |
| `/api/files/copy-status` | `{"taskId":"TASK_ID"}` | `pending` / `running` / `completed` / `failed`；同一任务查询间隔至少 1 秒；查询出错为 `unknown`，不视作云端复制失败 |
| `/api/files/detail` | `{"fileId":"ID"}` 或 `{"fileIds":["ID"]}` | `completed`、`fileInfo`，按云端提供情况附 `sizeInfo`、`videoResource`；不回传缩略图链接、直链、凭据等 |

本地批量限制 1–50 个不同 ID；仅传非空字符串 ID，不能使用 `*`，本地防御上限 256 字节。整批校验通过才按序执行，部分失败不回滚。名称按 Windows 单段名称约束、最多 255 个 UTF-16 单元，不能有保留设备名、路径、尾点或尾空格。复制和冲突处理以云端回执为准，不覆盖式重试；`failed` / `unknown` 带 `code` 和安全的 `error`，如 `REMOTE_TARGET_CONFLICT`、`REMOTE_FILE_NOT_FOUND`。网络中断、无法确认提交、缺少任务 ID 时先核对目录，勿重复写入。Web 最多自动查询 60 轮，可停止或继续本地查询，关闭后可用任务 ID 从 CLI/API 复查；不会取消云端任务。日志只记操作与数量。

依据 [协议手册](guangyapan-api-skill-reference.md) B.4–5、B.10 §7.2/7.8/7.10、C.5–7、C.11、D/E/F：沿用 Cloud Web POST 和 Skill 设备头，`/userres/v1/file/rename` 传 `fileId,newName`，`/userres/v1/file/copy_file` 按项传 `fileIds:[ID],parentId`，`/userres/v1/get_task_status` 传 `taskId`。详情使用 C.7 SDK `GET_FILE_DETAIL` 常量 `/userres/v1/file/get_file_detail`，以 B.10 `fileId` 和 `data.fileInfo` 字段投影并核对 ID；该 Web 组合只经回环验证，非 Skill 独立命令，生产兼容性待授权实测。进程内按端点限制普通请求 2 次/秒，状态请求 5 次/秒；复制限速为本地保守策略，非官方公布值。

离线验证：`cargo build --offline --bin guangyapan-rs` 后运行 `python -m unittest tests.test_file_organize -v`（隔离 TLS FakeCloud + 真实 Rust Web/CLI）及 `node tests/ui_parity/test_file_organize.mjs`（嵌入页面函数与合成 DOM）。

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

## D45 审计修复（D43/D44 云/账号/上传/批量删除与云侧日志）

- **`POST /api/delete-file`（D44 P1 + G-06）**：`fileId` 兼容字符串/数组，并兼容 `fileIds` 别名；去重/去空白后空列表仍返回 `400 {"error":"请提供 fileId"}`；批量 ID 全部提交到 `/userres/v1/file/delete_file` 的 `fileIds` 数组；成功响应按旧版 `{status:"success",msg:"删除成功",**reply}` 展开（云端同名键覆盖）；云业务 `code != 0` 返回 HTTP 400，文案优先 `msg`、缺失回退 `删除失败 (错误码: N)`；传输/任务轮询失败仍为 500。
- **G-09 磁链 `fileIndexes`**：移植旧版 `_resolved_subfiles_cache`（512 条 LRU，进程内共享；按 URL、btih、infoHash 大写记录）；`cloud_add_magnet` 在带 `fileIndexes` 时先查缓存、未命中调用 `resolve_res`，解析结果无子文件时丢弃 `fileIndexes`，解析失败时保留（旧版语义）。`cloud_add_torrent` 继续按种子解析结果直接构造 `create_task`（不经过磁链缓存，避免短 infoHash/未预热缓存误丢选择）。
- **G-11 请求体分层上限**：JSON 云路由 10 MiB、`init-browser` 32 MiB、`/api/cloud-add/resolve` 与 `/api/cloud-add/torrent` 的种子 multipart 50 MiB 特判；上传 multipart 路由保持既有 60 MiB 内存安全上限（JSON 分支内部仍按 10 MiB 校验）。超限 JSON 返回旧版风格 `400 {"error":"请求格式无效: JSON 请求体超出限制 (N bytes)"}`（`N` 取 `Content-Length`，缺失时省略），种子超限返回 `400 {"error":"种子文件大小超出上限 (50MB)"}`，上传 multipart 超 60 MiB 返回 `413 {"error":"请求体超出限制 (最大 60MB)"}`。
- **G-16 `init-browser` 计数**：`totalFiles` 缺省回到旧版 `0`（即便 `files` 非空），`totalBytes` 同规则；布尔/数字（截断）/整数字符串接受，`null`/数组/对象/非整数字符串返回 `400 {"error":"请求格式无效: 字段 totalFiles 必须是整数"}`（负数沿用非负钳制为 0）。
- **G-21 `deleteFile` 真值语义**：`/api/cloud-add/delete` 按 Python 真值转换（`"false"`/非空字符串/非零数/非空容器/true 为 true；`""`/0/false/null/空容器为 false）后再发上游布尔值。`src/transfer_routes.rs` 的同类 `deleteFile` 处理不在 D45 可写边界，保持原样。
- **G-23 `/api/files/move`**：保留并文档化 Rust 行为——字符串 `fileIds` 视为单个 ID（旧版按字符拆分是缺陷）；响应 `success/moved` 以本地计数为准，不被云端同名键覆盖。
- **G-26 `/api/upload/folder/browser-file`**：保留并文档化健壮兜底——缺 `relPath` 时取上传文件名，缺 `parentId` 时按 `relPath` 目录从任务 `_dir_map` 推导父目录（回退根目录）；响应仍返回 `fileName/relPath`。
- **G-10/G-19 已批准差异**：非对象 JSON 仍 400 `{"error":"请求格式无效"}`；`/api/logs/report`、`/api/fs/mkdir` 等字段类型收紧不变，补契约测试登记。
- **云侧日志（D44 P2）**：宿主在 `src/web.rs::routes()` 给已合并路由统一加一行 `.layer(axum::Extension(admin.logs.clone()))`（经协调者批准的唯一边界外 hunk）；`src/cloud/logging.rs` 提供安全脱敏与分类写入，覆盖账号（设备码/扫码/短信/Token/退出）、文件（新建/移动/删除/回收站）、上传（单文件/NAS 文件夹/浏览器文件夹初始化/完成/失败/取消/清理）、云添加（resolve/magnet/torrent/暂停/重试/删除/清理/同名包裹目录）。日志不记录 token/密码/验证码/签名 URL/did/smid/凭据，手机号按旧版掩码（`138****8000`），详情按控制字符/URL/凭据关键字脱敏并限长。下载/传输任务日志属 `src/transfer*` 边界，D45 未改。

## 分享与转存

`POST /api/share/{action}` 支持创建分享、读取根项、分享内搜索、转存和查询任务。参见[分享协议与操作指南](shares.md)。

## D69 服务端全盘搜索与账号权益完整展示（对齐 Skill `search` / `account_rights`）

依据 `docs/guangyapan-api-skill-reference.md` C.5/C.6/D.2/D.4（Skill 1.0.3），在保留既有本地目录浏览、分类筛选、STRM/回收站/云添加/日志本地搜索、删除/限速/持久化等能力的前提下补齐两项协议缺口：

- **`CloudClient::search_files(keyword, parent_id, page, page_size, file_types)`**：`POST /userres/v1/file/search_files`（`api.guangyapan.com`），复用现有 Bearer/设备头/`clean` 脱敏/`receive` 传输与错误映射。请求体 `name`（关键词去空白后必填）、`parentId`（仅非空字符串时携带；省略=全盘搜索）、`page`（0 起）、`pageSize`（1–100，越界钳制）、`fileTypes`（整数数组，省略/空=全部；仅接受 Skill 类型码 1–11，`0` 明确拒绝而非当作全部；去重后最多 20 项，当前 11 类上限自然满足）。响应兼容缺省/`null`/`false`/`"0"` 业务码与 `data.data` 嵌套形状：`items` 映射 `id`/`name`/`type=file|directory`/`size`/`parent_id`，分页 `page`/`page_size`/`total`（缺失保持 `null`）/`has_more`（显式值优先，否则按 `total` 或本页数量推断）。业务错误只保留 `clean` 后的安全消息（最多 256 字符），不泄露原始响应/凭据/URL。
- **`GET /api/files/search`**：沿用 `is_authenticated` Web 访问鉴权（未授权 401 `{"error":"需要验证 Web 访问密码","web_auth_required":true}`）。查询参数：`keyword` 必填去空白非空、≤200 字符；`parentId` 可选、≤128 字符、空=全盘；`page` 非负整数（默认 0）；`pageSize` 1–100（默认 100）；`fileTypes` 逗号分隔整数（仅 1–11）。非法/越界参数统一 400 `{"error":"..."}`。成功返回 `keyword`、`items`（同时含 Skill 字段 `id/name/type/size/parent_id` 与 UI 兼容字段 `fileId/fileName/resType/fileSize/parentId`）、分页 `page/page_size/total/has_more` 及 UI 别名 `pageSize/hasMore`；云端 401 映射为 401 `{"error":"登录状态已失效，请重新登录","code":401}`。现有 `GET /api/files` 契约不变。
- **前端文件页搜索**：搜索框输入 300ms 防抖后调用 `/api/files/search`（默认全盘，不传 `parentId`），支持 `#fileSearchTypeSelect` 文件类型筛选与「加载更多搜索结果」分页追加；使用递增序号 + `AbortController` 丢弃过期响应，清空搜索时中止请求并重新加载当前目录、恢复分页栏与分类栏；结果对象映射为现有文件行结构，打开文件夹/下载/移动/删除沿用既有动作（删除/移动继续 D50 原地增量更新）；加载中、空结果、错误、登录失效分别提示；STRM/回收站/云添加/日志搜索未被改动。
- **`CloudClient::get_user_assets` / `get_user_rights` / `get_account_rights`**：`get_assets` 请求体改为 Skill 的 `{needRights:true, needTrafficData:true}`（错误容忍不变）；新增 `POST /nd.bizassets.s/v1/get_user_rights`（`{}`）。`get_account_rights` 并发调用两接口，兼容缺省/`null`/假值码与嵌套 `data`，合并返回 Skill 字段 `space`、`upload_traffic`、`high_speed_download_traffic`、`membership`、`capabilities`（权益字段优先，缺失时回退 `get_assets` 兼容字段如 `totalSpaceSize/usedSpaceSize/vipStatus/vipExpireTime`）。`reported=false`/`null` 保持未知（输出 `null`），绝不补 0；空间/流量数值统一转为十进制字符串（含大整数精确十进制减法计算 `remaining`，不经过 `f64`）；同时附带状态 `status`（`ok`/`partial`/`unavailable`/`unauthorized`）、`reported`、`assets_status`、`user_rights_status` 与安全 `error` 文本，单接口失败或未登录/401 不伪造权益。
- **`GET /api/account/rights`**：沿用 Web 访问鉴权；无账号配置时返回 200 `{status:"not_logged_in", is_logged_in:false, reported:false, space:null, upload_traffic:null, high_speed_download_traffic:null, membership:null, capabilities:null, error:"未登录光鸭网盘账号"}`；已登录时返回合并权益（去除内部兼容 `assets` 字段）。`GET /api/user` 继续兼容原有 `assets` 字段，并在已登录时附带去除 `assets` 后的 `rights` 对象；`get_account_rights` 失败时 `/api/user` 仍正常返回账号资料。
- **设置页权益展示**：账号卡片新增存储空间/上传流量/高速下载流量/会员/能力状态及「刷新权益」按钮（调用 `/api/account/rights`）；未知/`reported=false`/`null`/未登录/部分不可用统一显示「未提供」，大整数字节额度保留完整十进制字符串显示；不展示凭据或原始响应，不改动现有布局与 D50 增量更新逻辑。

## 1.3.35 超大文件云添加任务列表修复（云任务卡 0% 无反应）

- **现场只读证据（v1.3.34，`GET http://192.168.5.250:8999/api/cloud-add/tasks`）**：云端对 `POST /cloudcollection/v1/list_task` 的 `data` 只返回
  `{"statusCounts":[{},{"status":1},{"status":2},{"status":3},{"status":1},{"status":5}]}`（无 `list` 键；空账号时 Go `omitempty` 风格省略），
  而 `CloudClient::list_cloud_tasks` 把 `data` 原样透传；前端 `loadCloudTasks` 的 `if (!Array.isArray(json.list)) return;` 直接返回，
  提交时插入的 `_optimistic`「下载中 0%」临时卡片不会过期也不会被真实列表替换（SNOS-334 24.47 GB / taskId `1985040382926712915`）。
- **同时确认的相关缺陷**：`/api/cloud-add/clear-finished` 原先把 `truthy(fileId)` 也当作「已完成」，而云端在任务刚开始下载时就会创建目标占位文件
  （SNOS-334 提交 3 秒后云端文件夹已出现 26,242,646,022 字节占位文件 `fileId=1985040393043357778`），导致运行中的任务记录被清理、
  之后列表更永久为空；前端 `isDone = status===2 || !!fileId`、STRM 离线联动 `observe_offline_tasks`、联动 `apply_task` 同样把占位 `fileId` 误判为完成。
- **协议依据**：官方 Skill 1.0.3（`src/cloud-collection.mjs::normalizeCloudTask`）读取 `data.list` 任务项
  `taskId/status/progress/fileName/totalSize/fileId/isDir/errCode/errMsg/files`，状态码 `0 PENDING / 1 RUNNING / 2 COMPLETED / 3 FAILED / 5 PARTIAL_COMPLETED`，
  并校验 `total/hasMore/cursor`；`listCloudCollectionTasks` 请求体为 `{cursor:"",pageSize:1-100,taskIds}`。
  实测旧版列表请求体 `{page,pageSize,type}` 仍能返回任务（清理接口曾列出 3 条），因此列表请求保持旧字段不变（既有 parity 契约），
  仅在响应出现 `hasMore`/`cursor` 时按 cursor 续页（后续页回传 `cursor`，仍保留 `page`）。
- **修复**：
  - 新增 `src/cloud/tasks.rs`（`integer/size/progress/status/error_code/completed/failed/finished/succeeded/task_id/list_of/normalize_list/stringify_ids/continuation`）：
    `list_task` 响应始终规范化出 `list` 数组（`list`/`tasks`/`items`，缺失或空账号时 `[]`，**不**把 `statusCounts` 伪造为任务）；
    状态码为准，只有缺 `status` 的旧响应才回退 `fileId`/`errCode`；`errCode:"0"` 不算失败；大整数 id 无损转十进制字符串、数字字符串尺寸/进度转数字。
  - `CloudClient::list_cloud_tasks_after`（cursor 续页）与 `list_cloud_tasks_by_ids`（Skill `{cursor:"",pageSize,taskIds}` 查询）；
    `cloud_add_magnet/cloud_add_torrent` 与 `/api/cloud-add/{magnet,torrent}` 响应把 64 位 `taskId/fileId` 转字符串，避免 JS 精度丢失。
  - `clear_cloud_task_records` 只清理终态（2/3/5），按 id 去重并跟随 cursor；`observe_offline_tasks`、联动 `scan`（缺 `list` 视为空页而非上游错误、cursor 续页）与
    `apply_task`（状态 2/5 才算成功）同步修正；CLI `tasks` 按状态码判定（`status=2` 无 `progress` 显示 `100%`/`已完成`）。
  - 前端 `loadCloudTasks` 接受空账号 `statusCounts` 响应与 `tasks`/`items` 别名，非法响应抛错并显示可重试错误条（`#offlineLoadError` + `#offlineLoadRetryBtn`）；
    `_optimistic` 卡片保留上限 20 秒（轮询失败分支同样过期移除并提示），`normalizeOfflineTask/offlineTaskView` 统一数值/状态/速度/大小视图：
    占位 `fileId` 的运行任务仍显示「下载中 x%」而非「已完成」，24 GB+ 字符串尺寸、未知大小、部分完成（5）、失败原因均正确展示。

## 1.3.35 下载诊断日志（`src/transfer_exec/diagnostics.rs`）

- **采样**：仅当一个任务处于 `downloading` 时，采样器才约每 `1000 ms`（`DIAG_SAMPLE_INTERVAL`）写一条 `INFO download` 记录，
  标题为 `📊 下载诊断: <fileName> (ID: <taskId>)`；暂停、待机、终态或任务已从队列消失时立即退出循环，因此不会为静止任务刷屏。
  未安装日志中心（`LogStore`）时根本不启动采样器：`spawn_diag_sampler` 与各处事件汇总都以 `self.logs.is_some()` 为前提。
- **字段**：详情为 `key=value` 以 ` | ` 连接的扁平串，`schema=d90v1`、`event=sample`，其后是任务状态（`taskId`/`fileName`/`status`/`taskStatus`/
  `downloadedBytes`/`totalBytes`/`percent`/`remainingBytes`/`taskSpeedBytes`/`taskSpeed`/`eta`）、区间测速（`elapsedMs`/`intervalMs`/`intervalBytes`/
  `intervalBytesPerSec`/`attemptWrittenBytes`/`avgBytesPerSec`）、限速与设置（`limitMode`/`limitKib`/`limitBps`，以及仅在限速器与设置不一致时出现的
  `limiterLimitKib`、`connections=auto|single|N`/`effectiveConnections`/`bufferKib`）、分段与队列（`segments`/`segmentBytes` 等分段字段、
  `activeSegments`、`activeTasks`/`activeSlots`/`slots`/`queueDownloading`/`queuePending`/`queuePaused`/`unknownSize`/`queueLockWaitUs`）与
  顶部汇总（`topSpeedBytes`/`summaryDownloadBytes`/`summarySmoothedBytes`/`summaryRemainingBytes`/`etaSeconds`）。
  `attemptWrittenBytes` 只统计本次尝试真实写入的字节数（Range 续传收到 200 而从零重下时也按新增量累加），不受历史累计影响。
- **事件汇总**：`event=start`（开始下载，附带设置与分段基线）、`event=limit_change`（配置限速变化，含 `oldLimitMode/oldLimitKib/newLimitMode/newLimitKib`）、
  `event=pause`、`event=resume`、以及完成/失败/取消/暂停/重新排队时的 `event=done|failed|cancelled|paused|pending` 汇总（`📊 下载诊断汇总: …`，
  结束前抓取分段 sidecar 快照，`writtenBytes` 为本次尝试写入量，`elapsedMs` 为本次尝试耗时）。
- **脱敏**：所有名称/ID/状态经 `diag_token` 处理——控制字符、换行、`|`、`=` 替换为 `_`，超过 160 字符截断并补 `…`，含 `http://`/`https://` 的
  值整体替换为 `<redacted>`；详情不写签名 URL、token、Cookie 或任何凭据，也不写绝对下载路径（只用分段序号与字节数）。
- **无锁阻塞**：采样器只用 `diag_queue_snapshot` 短时读队列状态、`diag_written` 独立互斥量取本次尝试写入量，读取分段 sidecar 与拼接字段全部在
  队列锁之外完成，格式化与写日志不在临界区内。

## 1.3.36 下载诊断开关、活动任务删除与分段断点保存

- **诊断开关**：`src/web.rs` 新增 Rust-only 设置 `download_diagnostics_enabled`（默认 `false`，`/api/settings` GET 回显 / POST 归一化为 JSON 布尔并持久化；`true/1/"true"/"1"/"on"` 为真，其余非法值回落 `false`）。`transfer_host` 把它注入 `Scheduler::with_download_diagnostics_provider`，`Scheduler::diagnostics_enabled()` 在每次采样 tick 与开始/限速变化/暂停/继续/完成/失败/取消汇总前实时读取。关闭时不写 `schema=d90v1` 采样与任何 `[DL_DIAG]` 汇总，只保留普通开始/暂停/继续/完成/取消基础日志；设置页开关 `#settingDownloadDiagnosticsInput` 保存失败回滚，不改变既有 12 个设置字段契约。
- **活动任务删除**：`Scheduler::remove(Some(id))` 在队列锁内取消该任务的活动令牌并移除任务行，再清理该任务自身的确定性 `.part` 与 `.segmeta`（`deleteFile` 为真时）及无其他活动同路径任务时的旧控制文件；不删除未发布的目标路径，不影响同路径其他任务或联动任务，`remove(None)`（clear-completed）仍只选择终态任务。取消后迟到的下载线程不会写回队列，删除结果会持久化提交，重启后不恢复；删除不存在的 id 不写空名称日志。
- **分段断点保存**：`src/download/segments/storage.rs` 为每个分段文件提供单写者串行写入与合并提交：写锁内只取已完成写入的连续前缀，释放写锁后 `sync_data`，复核 `.part` 身份，再以同目录临时文件 `sync_all` + rename 原子替换 `.segmeta`；协调器约每 3 秒或新增约 128 MiB 触发提交，最后 8 MiB 只由时间与退出触发。诊断采样在开启时从本次尝试的内存副本（`PartOptions.segment_observer`）计算秒级分段进度，不复用延后的 sidecar 作为进度或恢复依据；`.segmeta` `version=2` 不再把 v1 前缀提升为 v2，v1 仅在存在强制最终 MD5 校验时按缺口续传，否则按段起点重取。
- **失败边界**：`resumable_failure` 仅在 `ENOSPC`/配额耗尽、任务拥有目标且原有可信分段记录确有推进时保留分片文件，其他清理与回退单流规则不变；写入或同步失败后不再以重试同一 fsync 作为成功依据。

## 1.3.37 下载来源退避、尾部分段与完成链（Rust 调度契约）

- **来源退避控制器**：`src/download/pressure.rs` 按初始 URL 的 origin（scheme、规范化 host、port）在进程内共享退避状态，不保留完整 URL、凭据、查询串、响应头或正文，不按重定向后的 CDN 归组，空闲项淘汰上限 32 且不淘汰活跃/排队项；状态仅存内存，重启后不保留。
- **拒绝信号**：仅队列 `fetch_to_part` 的单流、续传、Range 与回退 GET 在收到 408 / 429 / 503 且尚未接收任何正文时进入退避，原样重发该 GET 最多两次；错误响应与全局 Range/单流许可在退避前释放，已部分消费的正文不重放，403 / 416 / 普通 500、协议或身份错误、取消与写失败不走该路径。
- **等待与恢复**：`Retry-After` 支持秒数与 HTTP 日期，取服务端提示与本地 500/1000 ms 递增间隔（另加 0–100 ms 抖动）中较大者，只延长不缩短已有冷却；超过 30 秒的提示不截短而是直接返回原状态，最多记忆 1 小时。冷却结束后至 60 秒安静期结束前，只有当前无同源在途请求时才放行一个新请求，且等待者不持有全局许可；新拒绝重新计时。文件尝试超时与取消覆盖全部等待，排队等待不延长原 deadline。
- **进度保留**：调度器只在回执与该次尝试的非空未完成区间有效、或原单流前缀身份未变时保存可重用进度；重试仍重新解析直链并校验 206 / 唯一 Content-Range / 范围与长度，保留 200 从零回退、最终校验、意图落盘与排他发布；诊断与日志开关不参与限速决策。
- **完成阶段写入**：分段写入继续由 `src/download/segments/storage.rs` 的单写者串行合并落盘，同步句柄在每个断点提交边界刷新；尾部区间在最终写者之下独立暂存后覆盖写入，避免重复写与空洞补零；进度只按已写入的连续前缀计算。

## 1.3.38 自适应 Range 自动调度（Rust 调度契约）

- **计划与布局**：`src/download/segments.rs` 不改公开 `plan_segments` 的 4 路含义。仅当大文件自动档（≥256 MiB）新建普通计划时，把整 MiB 均摊成 16 段、最后一段吸收不足 MiB 的余数，与旧 v2 解析器完全同构；小文件（<8 MiB）、手动 1–16 路与已有断点段表不重排边界。缺口按剩余量降序、同量按偏移领取，每个描述符至多领取一次。
- **并发调度**：`src/download/segments/dispatch.rs` 在自动档按写入完成驱动的 ≥500 ms 采样在 1–6 路之间调整活跃请求（每次加一、增益不足 8% 回收并冷却 8 秒），限速时按 250 ms 预算与每路 256 KiB 目标估算宽度并夹在 1–4；低于 1 MiB/s 回落至最多 2 路；写服务占到采样窗口 80% 时减半并通常保留两路。收缩只影响新领取，不中止在途大段。
- **组合请求与慢源**：仅对未写、未整形、非慢源的 16 片自动布局（每片 ≤32 MiB）在首批短请求完成时，对尚未领取的相邻完整未写描述符发一次组合 GET（最多两次），仍逐段写入与记账；已知建连成本较高的来源通过 `src/transfer_exec/adaptive.rs` 的 60 秒、最多 32 来源反馈在下个新任务试用 4 个长区间。跨文件慢源判断扣除首个进度前的等待，当前文件达到基准有效响应数时重新起算。
- **来源准入与拒绝**：`src/download/pressure.rs` 为同源自动 Range 增加 12 个 FIFO 许可（手动不受该上限影响），退避前释放；408 / 429 / 502 / 503 / 504 在未接收正文时原样重试且当前计划目标收至 1，其中 502 / 504 只做 2 秒串行恢复，不长期收紧文件目标；502 / 504 不当作长期来源并发拒绝，403 / 416 / 普通 500、取消与写失败不走重试。
- **身份与校验**：同一次分段尝试内比较强 ETag 并拒绝非 identity 编码，冲突时按安全回退从头取完整表示；弱 ETag 不作为证明，不跨尝试持久化认证 URL 或 ETag，恢复仍需原有文件回执、可信区间与配置要求的完整 MD5。

## 1.3.39 显示速度的 5 秒滑动窗平滑（Rust 契约）

- **共享平滑器**：`src/speed.rs` 提供有界的累计字节滑动时间窗（`SPEED_WINDOW_SECS = 5.0`，采样节奏 `SPEED_SAMPLE_SECS = 0.8`，内部样本上限 32 个）。窗口输出 = 窗口内字节增量 / 窗口时长；任务年轻于窗口时从任务起点均值，窗口左端以相邻样本线性插值到精确切点。非有限值、早于 0.8 秒节奏的样本被忽略，进度回退（200 从零重下、文件夹计数重置）清空窗口并返回 0。
- **下载任务卡**：`src/transfer_exec/mod.rs` 的 `SpeedMeter` 以 0.8 秒节奏向平滑器采样，写入 `speedBytes`/`speed` 的是窗口均值；续传/恢复以已有前缀为基线（`SpeedSampler::seeded`），不会把启动前已下载的字节算成速度。
- **上传任务卡**：`src/cloud/routes.rs` 的单个文件与文件夹上传在进度回调中沿用 0.8 / 1.0 秒门限，样本数组存在任务内部字段 `_speed_samples`（`[timestamp, cumulative_bytes]`），不属于接口输出；暂停、排队、完成、失败与取消通过 `reset_task_speed` 清零 `speedBytes`/`speed` 并删除样本，恢复或重试重新起算。
- **顶栏合计与 ETA**：`/api/transfers/summary` 的 `downloadSpeed`/`uploadSpeed` 仍为各活动任务 `speedBytes` 之和，因为 `speedBytes` 已是窗口平滑值，任务卡 `speed`/`eta`、合计速度与 `etaSeconds`/`etaText` 共用同一口径；`smoothedSpeedBytes` 继续按旧 4 秒 EMA（`alpha = 1 - exp(-dt/4)`，`dt >= 0.5 s`）输出，仅作旧客户端兼容遥测，不再作为 ETA 除数。未知大小、无有效速度、空或终态队列仍不伪造速度与 ETA。
- **不变边界**：仅影响显示速度及其推导的 ETA；字节记账、下载/上传限速、分片与自适应调度、全局/来源并发、断点续传与发布校验不变；静态前端资源未改动。

## 1.3.40 机械盘自动单流与删除任务清理 NAS 文件（Rust 契约）

- **存储介质判定**：`src/download/device.rs` 只读解析 `/proc/self/mountinfo`（最长挂载点组件匹配、`\040` 等八进制转义）定位目标目录所在文件系统，仅对本地块文件系统白名单（btrfs、ext2/3/4、xfs、f2fs、jfs、reiserfs、nilfs2、bcachefs、vfat/exfat/ntfs 系、hfsplus、udf、iso9660）参与判定；设备号走 `/sys/dev/block/<maj>:<min>`，dm/md 仅沿可见 `slaves/` 递归（不信任 dm/md 自身标志，仅分区才回查父盘 `queue/rotational`），Btrfs 匿名设备号仅在能证明为单设备时使用挂载源块设备。任何读取失败、非法标记、目录项错误、超深（>8）或超扇出（>64 节点）、规范路径重复（symlink 别名或环）、多叶机械盘、混合 HDD+SSD、overlay/fuse/网络或内存文件系统与非 Linux 一律 `unknown`。
- **自动路由**：`fetch_to_part` 仅在自动（`download_connections=0`）且判定为 `rotational`、且非慢源提示（`auto_hint=Some(2)`）时，将新任务改走既有单流 `fetch_body`（顺序批写、无预分配、无 `.segmeta`、无周期整文件同步），与手动 1 同一路径；`ssd` 与 `unknown` 保持 1.3.39 的 16 区间多路自适应调度；建连昂贵提示 `auto_hint=Some(4)` 在机械盘上忽略；慢源提示 2 保留谨慎两路并可按实测增益扩大。手动 1–16、小文件（<8 MiB）、未知大小、HTTP 200/非法 206 回退、429/502/503 退避、GCRA 限速与 5 秒显示平滑均不变。
- **有序续传**：机械盘上已有的自动分段断点保留段表不重切，总是创建有序 `Dispatch`（即使 ≤4 段或小计划），禁用「大缺口优先」排序，按文件偏移递增以 1 路完成；`workers=1`，写入批宽按 `cap` 而非 `cap/N`，不限速恢复时同样使用顺序宽度。不丢进度、不重下已完成字节。
- **诊断字段**：`storageKind`（`rotational`/`ssd`/`unknown`）与本次尝试实际使用的 `effectiveConnections` 写入 D90 的 start / 1 s sample / pause / resume / complete 事件；存储类型每次尝试只探测一次（`spawn_blocking`，仅自动任务或开启诊断时），每采样只读尝试记录，不再重复读挂载与块设备信息。诊断仍默认关闭，`segMode` 仍来自真实 sidecar。
- **删除任务并删 NAS 文件**：`remove(id, deleteFile)` 仅清理该任务自有的临时分片（`.part` 及侧车分段记录）与回执校验通过的已交付目标；先移除 `.part` 再移除分段记录，避免运行中的写入方在清理后重新落盘。活动、暂停与失败任务不会盲删从未发布的已存在目标文件，同路径仍有其他活任务时保留共享临时文件，取消并发删除、已被工作线程清理、部分清理与失败分别归类。结果在保持旧字段（`success`/`deleted`/`cleared`/`fileDeleted`/`filesDeleted`）兼容的前提下新增 `fileDeleteStatus`（`deleted`/`cleaned`/`partial`/`none`/`skipped`/`failed`/`not_requested`）、`fileDeleteReason`、`reason` 与结构化 `fileDelete` 对象（`requested`/`status`/`deletedTasks`/`artifactsDeleted`/`targetsDeleted`/`cleanedTasks`/`missingTasks`/`failedTasks`/`skippedTasks`/`partialTasks`/`reason`/`reasons`/`errors`）；部分、跳过与失败时同步返回中文 `error`。

## 1.3.41 机械盘自动判定下的有界四读顺序写窗口（Rust 契约）

- **默认仍先单流**：`download_connections=0` 且存储判定为 `rotational` 的新任务继续走 v1.3.40 的顺序单流；只有证据齐备时才把本次任务升为有界四读单写者窗口。手动 1–16、SSD 与 `unknown`、谨慎来源提示 2 路的策略不变。
- **观察门槛**：已知长度 ≥256 MiB、无来源提示、已配置 8–128 MiB/s 限速（不限速不探测）、200 响应长度匹配且具备强 ETag 或调用方保证最终 MD5，成功 GET 发出至响应头 ≤35 ms（含服务端处理，不含准入排队与退避），未处于来源拒绝恢复期，首批 ≤300 ms；连续两个 ≥1 s 窗口实际写成功速度均 ≥5 MiB/s 且 ≤限速 70%、两窗速度差 ≤首窗 20%、写盘与 `sync_data` 折算能力 ≥ 目标速率 1.25 倍且单次 ≤80 ms、剩余 ≥64 MiB、写批上限 ≤2 MiB、非阻塞取得进程窗口票且 `flush` + `sync_data` ≤80 ms。任一条不满足即保持单流，不发额外请求。
- **配对试读**：保留原 200 流的同时只发一个相邻 2 MiB 精确 Range，校验唯一 206 / 精确范围 / 长度 / 表示、低延迟与无拒绝压力，扣除已缓存字节后两路合计 ≥ 单流第二窗 1.30 倍才升级；未通过时丢弃试读结果继续原单流，已预取的重叠尾部不重复写。
- **窗口与写入**：四个在途读块 + 一个排写块，每块 ≤2 MiB，应用正文 ≤10 MiB/进程票、进程两票；系统调用仍只有原文件句柄上的单一写入者，每次写入共用原 GCRA 令牌桶，预读另有共享日历；不预分配、不新建或新增持久化格式、不复制历史字节，最终同步、MD5 校验与原子发布语义不变。
- **收口与回退**：响应头 >35 ms、限速变更、单次写服务 >80 ms、每 ≥1.5 s 窗口增益不足 12%、写服务占比 >85%，或收到 429/503 等拒绝、无效 206、短正文与长度不符时停止补货、按偏移顺序排空已分配块，再用一个精确 Range 回到单流尾部，本次不再升级；不拼接无法验证的响应，I/O 失败不把未确认落盘的数据记为断点，只有实际已写连续前缀可恢复。
- **覆盖开关与诊断**：调度器构造时读 `GUANGYAPAN_HDD_ORDERED`，`0` 保持 v1.3.40 行为、`1` 强制开启、未设置或其他值自动判定，改值后重启生效；库调用经 `PartOptions` 注入，低层直接入口同样受窗口准入约束。D90 诊断默认关闭，开启后 `orderedReadersPeak` 为已验证响应头的并行正文峰值（`1` 可能仅为试读），不等同于 TCP 连接总数。

## 1.3.42 新下载文件夹首次探测按最近已存在祖先判定存储类型（Rust 契约）

- **目标目录尚不存在时的判定**：`src/download/device.rs` 的 `classify_target` 不再对目标目录直接 `canonicalize`；改为向上找到**最近的已存在祖先目录**，用该祖先路径做 `/proc/self/mountinfo` 最长挂载点匹配与 `/sys/dev/block` 块设备判定。新下载文件夹的首次任务因此按所在挂载识别（单块机械盘卷 → `rotational`，SSD 卷 → `ssd`），不再因目录未创建而回落 `unknown` 并仍走 4 路分段。
- **只读探测**：祖先查找只用 `canonicalize` / `symlink_metadata`，**不创建任何目录**；目标目录仍由下载写入阶段的 `create_dir_all` 创建，创建时机与失败语义不变。已有目录的判定与之前完全一致。
- **保守回退**：只能解析到文件系统根 `/`（无法证明新目录落在哪个挂载）、祖先组件为悬空或成环符号链接、以及非 Linux 仍返回 `unknown`，保持原有自动多路区间调度；手动 1–16 连接、SSD 与未知介质策略、有序多读自动判定、GCRA 严格总限速、断点续传、5 秒显示平滑与删除任务文件清理均不变。
- **诊断**：`storageKind`/`effectiveConnections`/`segMode` 字段语义不变，新目录首任务开启诊断后可直接核对 `storageKind=rotational`、`effectiveConnections=1`、`segMode=single`。

## 1.4.5 弹窗内部结构旧版还原与上传页操作分组

- 云添加任务解析弹窗（Step1/Step2）与转存分享弹窗恢复旧版 `#cloudAddModal` / `#shareModal` 模板的 DOM 结构、内联尺寸、表格列宽、滚动区与底部操作条；旧版/新版控件相对几何、边界、中心命中与内层 `scrollWidth <= clientWidth` 由浏览器回归断言覆盖。
- 网盘上传页的上传文件/上传文件夹按钮进入 `.transfer-filters` 右侧 `.transfer-controls` 分组，与进行中/历史记录同一行或在手机宽度于筛选栏内换行右对齐；主次按钮在传输页样式下保持可辨识且触控高度不少于 44px。
- 其余旧版弹窗（上传文件/文件夹、NAS 目录与文件选择、网盘目录树、新建文件夹、删除任务、重复文件、下载确认、限速、STRM、登录、更新确认、整理与详情、文本预览）复用旧版类名与内联/样式表规则，不改变后端与写入语义。

## 1.4.4 桌面窗口与后台账号查询

- Web 鉴权与本地只读世代检查各有 4.5 秒上限。通过后挂载独立的会话缓存和应用壳；`GET /api/user` 在后台读取，15 秒超时。首次读取失败可在账号区重试。复核失败、世代不稳定或账号改变会清理旧私有树。
- 可见窗口每 1.5 秒仅查询本地世代，慢账号请求不阻塞检测。切回窗口时比对账号标识，未变化则保留草稿。
- `GET /api/files` 在目录去重前处理嵌套列表和数字 ID，不改变下载遍历。云任务列表兼容嵌套 `data.tasks`。普通页面 JSON 读取最长等待 30 秒；不自动重放写操作。

## 1.4.3 回收站响应解析容错（Rust 契约）

- **根因**：`GET /api/trash` 透传云端 `get_file_list(dirType=4)` 的 `data`；云端返回 `data:null` 时 `checked` 输出 `{}`（顶层无 `list`），旧版前端将非数组 `list` 当作空列表，而新版严格 `parseTrashList` 直接抛「回收站数据格式异常」，导致空回收站或特殊响应误报加载失败。
- **前端容错**：`parseTrashList` 兼容缺失/`null`/空对象/非数组 `list`、嵌套 `data.list` 与数组直出响应并按空列表展示正常空态；缺失、字符串、负值 `total` 按列表长度回退；单个畸形条目仅跳过，不丢有效项；沿用旧版 `fileId/fileName/resType/fileSize/utime/leftTime` 与 `id/name/type/size` 及大小写/下划线别名，数字 ID 转字符串。真实 HTTP 500、网络与权限错误仍由传输层抛出并显示「加载回收站失败」与重试。
- **后端规范化**：`CloudClient::get_trash_list` 对空/`null`/非数组列表输出 `list:[]`，提升嵌套 `data.list`/`data` 数组，保留 `total` 等其余字段并对数字 ID 字段无损字符串化；有效列表原样透传，`FILE-03/08` 合约（`dirType=4`/`orderBy=12`/`sortType=1`、分页、`total` 透传、云端错误 500 与还原/彻底删除/清空）保持不变。
- **前端与资产**：仅修改新版回收站解析/页面与前端构建快照（`assets/web-next/` 与 `src/static_assets_next.rs`）；旧版 `assets/web/index.html`、`src/static_assets.rs` 字节不变，既有 API/权限/登录/STRM/404/HEAD/OPTIONS 契约不变。

## 1.4.2 身份验证门与二次确认弹窗修复、旧版前端全量审计补齐（Rust 契约）

- **入口与字节**：`GET /`、`/index.html`、`/next/`、`/next/index.html`、`/legacy/`、`/legacy/index.html` 的路由、缓存头、CSP 与旧版 `assets/web/index.html` / `src/static_assets.rs` 字节均与 1.4.1 保持一致；本版只更新新版前端构建快照（`assets/web-next/` 与 `src/static_assets_next.rs`）。
- **身份验证门**：新版首屏对 `GET /api/web-auth/status`、`GET /api/user`、`GET /api/account/identity-generation` 与 `POST /api/web-auth/login` 统一施加 15 秒总预算，超时返回可重试的明确错误；请求挂起、宿主中断、401 与畸形响应不再停在加载态。加载、超时、错误与访问密码锁屏改为品牌化卡片界面并提供重试入口，旧版 WebView 缺失 `AbortSignal.any`/`AbortSignal.timeout` 时自动降级；接口路径、鉴权语义与响应形状不变。
- **前端错误上报**：新增全局错误横幅，`POST /api/logs/report` 只接收固定分类、级别与数值行列号，按相同内容去重且不包含异常消息、堆栈、URL、账号或文件名；接口契约不变。
- **界面与交互**：统一全部二次确认弹窗的 `.modal-footer`/`.btn-danger`/宽度/写入中锁定结构；补齐 `Ctrl/Cmd+A` 当前页选择、NAS 目录行双击进入与立即选择、文本预览 `pagehide` 清理、宿主 WebView 重复媒体断点与懒加载样式缩放补偿；既有 API/权限/登录、STRM、静态资源哈希与 404/HEAD/OPTIONS 契约不变。

## 1.4.1 Web 管理端旧版界面完整对齐（Rust 契约）

- **入口与字节**：`GET /`、`/index.html`、`/next/`、`/next/index.html`、`/legacy/`、`/legacy/index.html` 的路由、缓存头、CSP 与旧版 `assets/web/index.html` / `src/static_assets.rs` 字节均与 1.4.0 保持一致；本版只更新新版前端构建快照（`assets/web-next/` 与 `src/static_assets_next.rs`）。
- **界面与交互**：Web 管理端完整对齐旧版官方界面与交互（品牌/顶栏/侧栏/文件页完整工具栏与行操作/传输与上传/云添加/STRM/日志/回收站/设置及 12 个弹窗、旧版官方 CSS/SVG/响应式/深浅主题）；修复移动端行 `•••` 操作溢出与命中、登录三标签面板互斥与弹窗层级、网格卡片与文件名排版、搜索登录失效时打开新版登录弹窗。
- **身份世代与接口保持**：`GET /api/account/identity-generation` 的鉴权、本地计算与响应形状不变；跨标签同步、旧版 `/legacy/` 登录/退出/切号触发新版复核的行为不变；既有 API/权限/登录、STRM、静态资源哈希与 404/HEAD/OPTIONS 契约不变。

## 1.4.0 React Web 管理端根入口、回退与身份世代（Rust 契约）

- **入口**：`GET /`、`/index.html`、`/next/`、`/next/index.html` 返回同一新版 HTML（引用 `/ui-v2/assets/...` 前端构建快照），带 `Cache-Control: no-cache, no-store, must-revalidate`、`Referrer-Policy: no-referrer` 与同源 CSP；`HEAD /`、`HEAD /index.html` 返回真实新版长度与一致响应头，`HEAD /next/`、`/next/index.html` 仍按普通路径返回空 200 与 `Content-Length: 0`。
- **旧版回退**：`/legacy/` 与 `/legacy/index.html` 固定返回旧版 `assets/web/index.html` 原始字节（无新版 CSP、旧缓存头），`HEAD` 返回真实旧长度；旧共享图标、QR 与品牌资源地址不变，不设 SPA 通配，未知路径仍返回 404。
- **身份世代**：`GET /api/account/identity-generation` 使用现有 Web 访问鉴权，无缓存返回仅含 `generation` 字段的 64 位十六进制不透明标识；该标识由进程内随机盐、本地会话 epoch、登录态与账号 `sub` 计算 SHA-256，不访问云端、不返回账号名、`sub`、令牌或凭据。前端稳态仅轮询本地世代，身份复核前后配对世代，跨标签页通过无秘密广播标记同步，旧版 `/legacy/` 的登录、退出与切号也会触发新版清理与复核。
- **静态与协议保持**：哈希资源按清单返回正确 MIME、`immutable` 一年与 `nosniff`；普通 GET/HEAD/OPTIONS、STRM、JSON charset 与未知 404 行为保持不变；旧版 `assets/web/index.html` 与 `src/static_assets.rs` 字节不变。
