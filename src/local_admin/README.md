# D3 剩余非云端 Web 管理接口（local_admin）

基线 `origin/main=11c9b2a`（原 D3 基线 `d031a8f`、封存 `a422a06`），对照封存 `a422a06` 根 `cli.py`（八命令：`server/list/download/magnet/torrent/tasks/upload/mkdir`）、旧 `guangyapan/web_server.py` 与 A 矩阵/裁判口径。本模块只落地**不需要云登录、不发起云/外网请求、且现有 `src/web.rs` 尚未实现**的本地管理端点；D3 交付模块代码，D6 已把 7 个端点正式接入宿主 `src/lib.rs` + `src/web.rs`（见下节“宿主接线状态”），不触碰真实云或 NAS。

## 已实现（7 个端点）

| 旧版入口 | 方法 | 行为/契约 | 旧版源码行（a422a06） |
| --- | --- | --- | --- |
| `/api/logs` | GET | `category`(默认 `all`)、`level`(默认 `ALL`)、`keyword`、`limit`(默认 300，坏值回退 300)、`since_id`；返回 `{logs,total,max_id,categories}`，`categories` 固定含 `all/download/cloud/strm/system`；`limit<=0` 不截断；`since_id>0` 取 `id > since_id`；保留 `last limit` 条 | 12267-12281、227-270 |
| `/api/logs/export` | GET | `200 text/plain; charset=utf-8`，`Content-Disposition: attachment; filename="guangyapan_logs_YYYYmmdd_HHMMSS.txt"`；头部 4 行 + `-`×60 + 空行，每条 `[time] [LEVEL<7] [category<8>] message`，非空 `details` 追加 `\n    详情: ...`；无尾随换行 | 12282-12291、284-300 |
| `/api/logs/clear` | POST | 清空内存日志、截断 `app.log`，随后写入一条 `INFO/system` `🧹 用户清空了系统运行日志`（旧版语义，`max_id` 继续递增）；返回 `{"success":true}`；忽略请求体 | 12607-12613、272-282 |
| `/api/logs/report` | POST | JSON 对象字段 `category`(默认 `system`)、`level`(默认 `ERROR`，大写归一)、`message`(默认 `前端运行异常`)、`details`(默认 `""`)；写入 `🌐 [Web 前端] {message}`；返回 `{"ok":true}` | 12614-12623 |
| `/api/fs/browse` | GET | 无 `path` 返回共享目录 + 存储卷根（fnOS 挂载发现，或回退主目录/根目录）；有 `path` 时列目录，跳过 `.`/`@` 开头条目，`includeFiles`(`1/true/yes`) 才含文件，数字且 ≥1000 的目录名显示为 `用户空间 (N)`；`currentPath/folders/files/freeBytes/totalBytes`；不存在 400、无权限 403、其他 I/O 500 | 12346-12437、79-133 |
| `/api/fs/check-file` | GET | `targetDir` 缺省用下载目录；`fileName` 经旧版 `sanitize_fs_name`（`/ \ : \0`→`_`，空→`unnamed`）；冲突时按 `base (N)ext` 递增求 `suggestedName`；返回 `{exists,path,suggestedName}` | 12445-12467、72-77 |
| `/api/fs/mkdir` | POST | `{path}` 去空白；空/缺失返回 `400 {"error":"Empty path"}`；`create_dir_all` 成功 `{"success":true,"path":"..."}`，I/O 失败 500 `{"error":"..."}` | 12688-12700 |

### 鉴权与错误格式

- 所有 7 个端点都在处理前调用宿主注入的 `AdminAuth` 判定；`AdminAuth::new` 接收与 `web.rs::is_authenticated(&state, headers, query)` 一致的闭包（支持 `X-Web-Session`、`gyp_web_session` Cookie、`?web_session=`；未启用 Web 密码时恒真）。
- 未授权统一返回 `401`，`Content-Type: application/json; charset=utf-8`，`Cache-Control: no-store`，体为旧版/现行一致的 `{"error":"需要验证 Web 访问密码","web_auth_required":true}`，且不产生任何副作用（例如未授权 `mkdir` 不会建目录）。
- 成功 JSON 响应同样带 `Content-Type: application/json; charset=utf-8` 与 `Cache-Control: no-store`；坏 JSON/非对象返回 `400 {"error":"请求格式无效: ..."}`；`fs/mkdir` 非字符串 `path` 返回 `400 {"error":"Invalid path"}`；坏 `limit/since_id` 按旧版回退默认值。

### 与旧版的已知差异（均属收紧或平台限制）

1. ~~`logs` 条目 `time`/导出时间用 **UTC**~~ **（D46/G-12 已修复）**：`logs::format_time`/`format_compact` 改为宿主机本地时区（Unix `localtime_r`，Windows `GetTimeZoneInformation`，失败回退 UTC），导出文件名同步使用本地时间；`src/local_admin/README.md` 与 `tests/local_web_parity/README.md` 中「日志 UTC」条目按 D46 报告登记为已修复。
2. ~~`freeBytes`/`totalBytes` 固定 `0`~~ **（D46/G-15 已修复）**：64 位 Linux（fnOS）用 `statvfs` 读取真实 `freeBytes`/`totalBytes`，其他平台或调用失败时仍回退 `0`（与旧版 `shutil.disk_usage` 异常时一致）；根列表增加 5 秒 TTL 刷新（`FsState::with_ttl`/`refresh_roots`，合成根不触盘）。
3. **已批准安全收紧（D32）**：坏输入仍比旧版严格，不复制旧版崩溃——
   - 非对象 JSON 请求体：旧版 `_read_json_body` 当 `{}` 继续（200），本模块返回 `400 {"error":"请求格式无效: JSON 请求体必须是对象"}`，避免静默伪造默认日志。
   - `/api/logs/report` 的 `category`/`level` 为非字符串真值（如 `123`、`[1]`）或 `level` 为 `null`：旧版抛 `AttributeError`→500，本模块返回 `400`。`category` 的假值（`null/false/0/""/[]/{}`）按旧版 `(category or "system")` 语义回退 `system`（200）。
   - 合法字段类型已恢复旧版兼容（D32）：`message`/`details` 接受数字、布尔、null、数组/对象并按 Python `f-string`/`str()` 语义字符串化（如 `message=123` → `🌐 [Web 前端] 123`，`details=456` → `456`，假值 `details` → `""`）；`message` 缺失默认 `前端运行异常`，`level` 缺失默认 `ERROR`，空字符串 `level` 落为 `INFO`。
4. **（D46/G-05 已修复）** `/api/fs/mkdir` 已接入旧版 `fix_permissions` 等价物（`guangyapan_hash::host_env::fix_permissions`：Linux 按 `/volN/<uid>=1000` 与父目录属主推断并 `chown`，目录 `0775`/文件 `0664`，失败静默，Windows no-op），与下载目录、STRM 输出目录、设置保存调用点一致。
5. **已批准安全收紧（D32）**：`POST /api/fs/mkdir` 拒绝含 NUL 路径（400；旧版 `os.makedirs` 抛异常→500），非字符串 `path`（数字/null/对象）返回 400（旧版 `.strip()` 抛异常→500），空/缺失/纯空白仍按旧版返回 `400 {"error":"Empty path"}`，合法路径按旧版 `strip()` 后创建并幂等返回 200；`fs/browse` 不跟随越界语义变化（仅 `fs::metadata` 跟随符号链接，与旧版 `follow_symlinks=True` 一致）。
6. JSON 响应头已对齐旧版 `application/json; charset=utf-8`（D32）。

## 仅列契约（未实现，不伪造数据）

| 入口 | 未实现原因 / 契约要点 |
| --- | --- |
| `GET /api/user`、`GET /api/files`、`GET /api/trash`、`GET /api/download-url`、`GET /api/cloud-add/tasks`、`POST /api/cloud-add/*`、`POST /api/create-folder`、`POST /api/files/move`、`POST /api/delete-file`、`POST /api/trash/*`、`POST /api/upload*`、`POST /api/auth/*` | 依赖光鸭云登录或云端请求；应交由 `src/cloud`（Wrasse 分支）与传输层接线。错误响应保持 `{"error": ...}`、云端异常 500；登录类未鉴权 401。 |
| `GET /api/version/check` | 需出站访问 GitHub Releases HTTPS；本任务禁止外网/云端请求。契约：`{current_version, latest_version, has_update, release_url, release_title, release_notes, published_at, error, error_hint?}`，失败时保留当前版本与 `release_url` 并附 `error_hint`，缓存 TTL 正常 300s/失败 15s。 |
| `GET /api/transfers/summary` | 核心调度（全局上下行速率/ETA）；契约 `{downloadBytes, uploadBytes, downloadSpeed, uploadSpeed, ...eta}`，待 `transfers` 队列接线后由宿主提供。 |
| `GET /api/transfers/uploads`、`GET /api/upload/status`、`POST /api/upload/cancel`、`POST /api/upload/clear-completed` | 上传任务核心调度；`{"error":"Upload task not found"}` 404 等契约已在旧版。 |
| `GET /api/strm/status`、`POST /api/strm/config|sync|cancel|clear-cache|clear-files`、`/strm/*` | STRM 调度/云扫描/文件清理；属核心调度与云端联动，仅保留契约。 |
| `POST /api/web-auth/*`、`GET/POST /api/settings`、`GET /api/transfers`、`POST /api/download-task`、`/api/integration/*` | 当前主线 `web.rs` 已实现，不重复。 |
| 静态资源 `/`、`/index.html`、图标、`/qrcode.min.js` | 当前主线 `web.rs` + `static_assets.rs` 已实现。 |

## 宿主接线状态（D6）

- `src/lib.rs` 已声明 `pub mod local_admin;`，库宿主可直接使用 `guangyapan_hash::local_admin`，模块自测随 `cargo test` 全量执行。
- `src/web.rs::routes` 在保留原有全部路由与 `not_found` fallback 的前提下，`with_state(state)` 后合并 `local_admin::routes(admin)`；宿主用 `web::effective_download_dir` 生成 `FsState`，用配置目录（与旧版 `AppLogger` 的 `log_dir` 一致）创建 `LogStore::with_log_dir`，并把 `web::is_authenticated(&state, headers, query)` 注入 `AdminAuth`，因此未授权 401、`Cache-Control: no-store`、`{"error":...}` 错误格式与 `X-Web-Session`/Cookie/`?web_session=` 三种鉴权形式均与主站一致。
- 本服务仍由 `main.rs` 绑定 `127.0.0.1` 回环地址；`/api/strm/*`、云端与调度类接口未伪造，继续按旧版返回 404。
- 集成测试位于 `src/web.rs::tests::host_wires_local_admin_routes_with_main_auth_and_legacy_errors`（先红：未接线时 404 vs 401；接线后绿），库宿主暴露与 STRM 路径越界保护断言位于 `src/lib.rs::wiring_tests`。

### 原始接线说明（宿主 integrator，D3 记录）

1. 在 `src/lib.rs`（或二进制 crate 的模块清单）加入 `pub mod local_admin;`。
2. 在 `web.rs::routes` 构建完成后合并：
   ```rust
   let logs = local_admin::LogStore::with_log_dir(log_dir.as_deref()); // 或 LogStore::new()
   let fs = local_admin::FsState::new(local_admin::FsRoots::discover(), &download_dir);
   let admin = Arc::new(local_admin::LocalAdmin::new(
       local_admin::AdminAuth::new({
           let state = state.clone();
           move |headers, query| web::is_authenticated(&state, headers, query)
       }),
       logs,
       fs,
   ));
   router = router.merge(local_admin::routes(admin));
   ```
   需要把 `web::is_authenticated` 对 crate 内可见（`pub(crate)`）或在 `web.rs` 提供一个公开包装；`LogStore` 放在 `Arc<LocalAdmin>` 内共享，启动/上报日志统一走它。
3. `LocalAdmin::routes` 返回 `Router<()>`，不含 fallback，合并后未匹配路径仍落到 `web.rs::not_found`（旧版 404 `{"error":"Not Found"}`）。所有路由均为回环服务设计（`main.rs` 已绑定 `127.0.0.1`）。
4. 生产环境如希望 `app.log` 镜像，传入日志目录（旧版 `log_dir` 对应 `app.log`，超过 5MB 轮转为 `app.log.1`）；内存上限默认 2000。

## 验证记录

- **红测**：先仅创建 `mod.rs` 路由桩（空 `Router`）+ 完整测试，在隔离临时 crate（仅依赖 axum/tokio/serde_json/tempfile，避免根 `gosh-dl` 触发的 `aws-lc-sys` Windows 构建失败）执行 `cargo test --offline`：6 个测试中 5 个失败（4 个 HTTP 断言为 `404 vs 401/200`，1 个旋转/日志断言因测试输入 `warn` 与旧版 `.upper()` 语义不符），1 个纯函数通过。
- **绿测**：实现 `mod.rs` 处理器后重跑：`cargo test --offline` → **6 passed; 0 failed**（覆盖逐端点未授权 401 + `X-Web-Session`/Cookie/query 三种鉴权形式、日志上报/默认值/过滤/`since_id`/坏参数回退/导出头与文本/清空语义、`check-file` 清洗与冲突建议名、`mkdir` 成功与空/缺失/非字符串/坏 JSON 负例、`browse` 根/目录/隐藏过滤/用户空间命名/文件开关/不存在 400/非目录 500、回退根、日志文件持久化轮转与清空、`sanitize_fs_name`）。
- **静态检查**：临时 crate `cargo clippy --offline --all-targets -- -D warnings` 通过。
- **旧版对照**：`PYTHONDONTWRITEBYTECODE=1 python src/local_admin/legacy_probe.py` 在回环端口启动封存 `a422a06` `RequestHandler`（`FakeApp` 合成配置，无云登录/无 NAS），对照返回：`/api/logs` 三分类计数 `all=3/download=1/system=2`、`report` 默认值与 `WARNING/download` 大写归一、`since_id`/`limit`、导出头文本、`clear` 后 `total=1,max_id=4`、`check-file` 清洗/冲突 `a_b_c (2).txt`、`mkdir` 成功/空路径 `400 {"error":"Empty path"}`、`browse` 文件列表与 `用户空间 (1000)` 命名，均与 Rust 测试断言一致（旧版探测脚本归一化了时间与磁盘容量字段；报告见提交说明）。
- **说明**：D3 交付时根项目 `cargo test` 在本机因既有 `gosh-dl` 依赖 `aws-lc-sys` 的 MSVC/NASM 环境无法完成编译，与本模块无关；按仓库 C7/C8 惯例，本模块测试在仅含其所需依赖的临时 crate 中复现（将 `src/local_admin` 复制到临时 crate 并在 `src/lib.rs` 声明 `pub mod local_admin;`）。未修改旧版、CI、其他工作区，未推送。
- **D6 接线复验**：根项目 `cargo test` 在本机可完整构建；接线后库测试 62 项、二进制测试 58 项全部通过（含本模块 6 项、STRM 17 项、宿主接线 1 项、库暴露 1 项），`cargo fmt --check` 与 `cargo clippy --all-targets -- -D warnings` 通过；未访问真实云/NAS，未改旧版/归档与 CI。

## D11 修复（D9 发现的两个 local_admin 差异）

1. **`check-file` 全点文件名建议名**：`fs::split_extension` 改为严格对照 Python `os.path.splitext`：
   最后一个点之前若全是点则无扩展名（`.`/`..`/`...`/`.hidden` 均不拆扩展名），
   `fileName=..` 冲突时生成旧版一致的 `.. (1)`（原为 `. (1).`）。`sanitize_fs_name` 与
   `../escape.txt -> .._escape.txt`、NUL 拒绝等既有规则保持不变，未复刻旧版越界跟随。
2. **POST 请求体上限**：`local_admin::routes` 为本地管理路由单独设置
   `DefaultBodyLimit::max(MAX_BODY_BYTES)`（`MAX_BODY_BYTES = 10 * 1024 * 1024`，对应旧版
   `_read_json_body` 10 MiB 上限），只影响这 7 个本地接口，其余宿主路由仍用 axum 默认限制。
   `logs/clear`、`logs/report`、`fs/mkdir` 通过 `Result<Bytes, BytesRejection>` 自行处理超限：
   返回 `413 {"error":"JSON 请求体超出限制"}` 且带 `Cache-Control: no-store`（不再输出 axum
   默认纯文本 413），其他缓冲错误仍为 `400`；不会放开到无限。
3. **验证**：新增 `split_extension`/`check-file ..`/3 MiB 与超限 413 单测（先红后绿）；
   `cargo test`（库 65、二进制 58）、`cargo fmt --check`、严格 clippy 全部通过；D9
   `tests/local_web_parity` 中 `test_check_file_exact_dotdot_suggestion_format` 与
   `test_large_json_body_within_legacy_10mib_limit` 对真实 Rust 二进制转绿（其余 6 个方法仍为
   已批准差异：HEAD Content-Length、非 dict/字段类型收紧、NUL mkdir 400、STRM 路由 404）；旧版基线仍 14/14 通过。

## D32 兼容性收尾记录

基线 `origin/main=45d3b92`；对照封存 `a422a06:guangyapan/web_server.py`。

- **恢复旧版合法字段行为**：`/api/logs/report` 的 `message`/`details` 现支持旧版可转换的 JSON 值（数字/布尔/null/容器，Python 文本语义），`category` 假值回退 `system`；`/api/fs/mkdir` 的字符串 `path` 保持旧版 `strip()` + 创建 + 幂等/空路径/文件冲突语义，合法路径带首尾空白时返回裁剪后的路径。
- **保留安全收紧（已批准差异，不复制旧崩溃）**：非 dict JSON → 400；`mkdir` NUL/非字符串 `path` → 400；`report` 的 truthy 非字符串 `category`、非字符串/null `level` → 400。旧版对应请求为 200 默认值或未捕获异常 500。
- **协议头/方法**：本地管理 JSON 响应带 `application/json; charset=utf-8`；宿主 `HEAD` 非根/非 STRM 路径按旧版返回空 200 + `Content-Length: 0`，通用 `OPTIONS` 返回 200 + 旧版 `Access-Control-Allow-Methods/Headers`（仅 STRM 路径加 `Access-Control-Allow-Origin: *`）。
- **自测**：`src/local_admin/tests.rs` 覆盖数值 `message/details` 字符串化、`category` 假值、非字符串 `level`/`category` 400、NUL `path` 400、路径裁剪；`src/web.rs::tests::protocol_head_options_and_json_charset_match_legacy` 覆盖 HEAD/OPTIONS/charset 与无 `Allow` 泄漏；`cargo test --locked --offline` 全绿。
