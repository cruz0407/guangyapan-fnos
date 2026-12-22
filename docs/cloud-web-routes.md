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
