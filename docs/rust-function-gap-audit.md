# D30 · Rust/Python 漏迁功能审计（只读审计报告）

- 分支：`cruz0407/d30-rust-gap-audit`（基于 `origin/main` = `e7ae45f` 新建本地分支）。
- 旧版封存基线：`a422a06`（根 `cli.py` 八命令、`guangyapan/web_server.py`、内嵌前端 `HTML_PAGE`）。
- A 行为矩阵：本地分支 `docs/rust-migration-a-plan` @ `a163bcd`（`docs/migration/A-behavior-matrix.md`，333 ID）。
- 边界：本任务只新增本报告与 `tests/gap_audit/` 只读探针/证据；**未改业务、旧版、归档、CI、裁判断言**，未推送发布，未访问真实云/OSS/NAS，未运行 `deploy_to_nas.py`。全部运行均在临时 `CONFIG_PATH` + 回环端口隔离环境完成。
- 环境：Windows 11，Rust 1.97.1，Python 3.12.10，`cargo build --locked --offline` 成功（1m11s）。

## 1. 结论摘要（Top 遗漏）

Rust 路由表与旧版**方法+路径集合已基本对齐**（旧版 GET 31 / POST 48，Rust GET 31 / POST 48，双向仅差 1 条 GET），前端 58 个 `fetch` 目标两侧完全一致；但**当前 main 仍有 1 条前端实际调用、Rust 完全未实现的路由**，以及 **6 组行为契约差异**（其中 2 组被现有裁判套件判定失败）。关键遗漏 Top：

1. **`GET /api/transfers/summary` 在 Rust 宿主中缺失（404）** — 前端每 1200ms 轮询（`assets/web/index.html:9355`、`9367`），全局下载/上传速度与 ETA 面板完全失效；旧版 200 返回 `{downloadBytes,uploadBytes,downloadSpeed,uploadSpeed,...eta}`（`a422a06:guangyapan/web_server.py:12241`）。
2. **非对象 JSON 请求体处理不一致** — 旧版当 `{}` 继续（200），Rust 返回 400；同时打挂两个已提交契约套件（`tests/remaining_parity` HTTP-11、`tests/local_web_parity`）。
3. **`/api/logs/report` 字段类型容错** — 旧版 `message=123` 字符串化后 200，Rust 400（`test_field_type_handling_on_report_and_mkdir`）。
4. **HEAD 非根路径 `Content-Length` 契约** — 旧版 `do_HEAD` 返回空 200 + `Content-Length: 0`（`web_server.py:12028-12038`），Rust 由 axum `get()` 自动处理 HEAD 并回填 GET 体长度（418/520/240/420）。
5. **通用 OPTIONS/CORS 预检缺失** — 旧版 `do_OPTIONS` 对所有路径 200 + `Access-Control-Allow-Methods/Headers`（`web_server.py:12033-12043`），Rust 仅 `/strm/*` 与 `/api/strm/stream` 有 OPTIONS（`src/strm_routes.rs:272-283`），其余路径 405。
6. **JSON 响应 `Content-Type` 缺 `; charset=utf-8`** — 旧版 `_send_json`（`web_server.py:11800-11812`）带 charset，Rust `Json(body)`（`src/web.rs:284-295`）只给 `application/json`；与 A 矩阵 `GYP-HTTP-12` 不符。
7. **`POST /api/fs/mkdir` 含 NUL 路径返回 400（旧版 500）** — 仅错误码收紧，已文档化。

已确认对齐/无缺口的部分见 §4「已核对可调用」与 §5「误报排除」。

## 2. 可复现核对命令

```bash
# 0) 基线与构建（离线）
git rev-parse HEAD                         # e7ae45f...
cargo build --locked --offline             # 产出 target/debug/guangyapan-rs.exe

# 1) 静态双向对账：旧版路由表/前端 fetch vs Rust 路由表/当前前端
python tests/gap_audit/probe_routes.py --out tests/gap_audit/evidence/routes.json

# 2) 隔离实机对拍：Rust 与封存旧版（仅回环+临时 CONFIG_PATH，仅 GET/HEAD/OPTIONS 无副作用端点）
python tests/gap_audit/probe_live_http.py --out tests/gap_audit/evidence/live_http.json

# 3) 现有裁判套件指向当前 Rust 二进制
LOCAL_WEB_TARGET_EXE="$PWD/target/debug/guangyapan-rs.exe" LOCAL_WEB_TARGET_ARGS="" \
  PYTHONDONTWRITEBYTECODE=1 PYTHONIOENCODING=utf-8 \
  python -m unittest discover -s tests/local_web_parity -p "test_*.py" -v
REMAINING_TARGET_EXE="$PWD/target/debug/guangyapan-rs.exe" REMAINING_TARGET_ARGS="" \
  PYTHONDONTWRITEBYTECODE=1 PYTHONIOENCODING=utf-8 \
  python -m unittest discover -s tests/remaining_parity -p "test_*.py" -v
```

本次已留存证据（均已提交在本分支）：

| 证据 | 结果 |
| --- | --- |
| `tests/gap_audit/evidence/routes.json` | 路由/前端双向差集：仅 `GET /api/transfers/summary` 缺失；Rust UI 58 = 旧版 UI 58 |
| `tests/gap_audit/evidence/live_http.json` | 17 组请求实机对拍：2 处状态码差异（summary 200/404、OPTIONS 200/405）+ JSON charset 头差异 |
| `tests/gap_audit/evidence/local_web_parity_rust.out` | 当前 Rust：`Ran 14 tests ... FAILED (failures=6)` |
| `tests/gap_audit/evidence/remaining_parity_rust.out` | 当前 Rust：`Ran 23 tests ... FAILED (failures=2)` |

## 3. 缺口清单（P0/P1/P2）

状态图例：**已测**=有本次实跑证据；**未验**=本任务未执行真实环境/浏览器验证；**已批准差异**=仓库文档/裁决已记录的差异。

### P0（核心流程中断 / 数据损坏 / 安全）

本次未发现 P0 级数据损坏或核心下载/上传/登录链路缺失。`GET /api/transfers/summary` 具有本次最高用户可见性（前端持续 404、速度面板失效），置于 P1 首条。

### P1（用户可见功能缺失或现有契约套件失败）

| # | 缺口 | 位置（Rust / 旧版） | 实际请求 | 证据/状态 | 备注 |
| --- | --- | --- | --- | --- | --- |
| P1-1 | **`GET /api/transfers/summary` 未实现** | Rust：全 `src/` 无该路由（`routes.json`）；HTML 轮询 `assets/web/index.html:9355`、`9367`；宿主观测 `src/local_admin/README.md:37` 明确「待 transfers 队列接线后由宿主提供」<br>旧版：`guangyapan/web_server.py:12241-12250` | `GET /api/transfers/summary` | **已测**：旧版 200 `{"downloadBytes":0,"uploadBytes":0,"downloadSpeed":"0 KB/s","uploadSpeed":"0 KB/s",...}`；Rust 404 `{"error":"Not Found"}`（`live_http.json`）。Rust 无全局速度/ETA 聚合代码（仅任务级 `speedBytes`：`src/transfer_exec/mod.rs:343`） | 关联矩阵 `GYP-RATE-07`（`get_global_speeds`）、`GYP-RATE-08`（`get_transfer_eta`），旧测 `T-GS-01`、`T-ETA-01..05`，均 `裁判用例ID=TBD`。前端期望字段 `downloadSpeed/uploadSpeed/etaText` |
| P1-2 | **非对象 JSON 请求体返回 400（旧版按 `{}` 处理）** | Rust：`src/web.rs:297-299`、`src/local_admin/mod.rs` 解析分支；旧版：`web_server.py:11926-11950`（`_read_json_body`） | `POST /api/logs/report`，`Content-Type: application/json`，体 `[1,2,3]` | **已测失败**：Rust 400 vs 旧版 200 `{"ok":true}`。`remaining_parity` 1 条失败（`test_local_http_contract.py:190`）+ `local_web_parity` 1 条失败（`test_local_admin_contract.py:494`） | `src/local_admin/README.md` 记录为「坏输入更严格」的有意收紧，但已提交裁判仍按旧版断言，需协调者裁决「改 Rust 或批准差异」 |
| P1-3 | **`/api/logs/report` 与 `/api/fs/mkdir` 字段类型容错差异** | Rust：严格类型校验返回 400；旧版：`web_server.py:12614-12623`（`message` 直接拼 f-string，整数可字符串化）、`12688-12700` | `POST /api/logs/report` `{"message":123}`；`POST /api/fs/mkdir` `{"path":123}` | **已测失败**：`test_field_type_handling_on_report_and_mkdir`（`local_web_parity/test_local_admin_contract.py:524`，Rust 400 vs 旧版 200/500） | 同属「收紧」差异类别，需裁决；矩阵 `GYP-LOG-07`/`GYP-FILE-11` 状态为待验 |

### P2（协议头/边界差异、错误码差异）

| # | 缺口 | 位置（Rust / 旧版） | 实际请求 | 证据/状态 | 备注 |
| --- | --- | --- | --- | --- | --- |
| P2-1 | **非根路径 HEAD 返回 GET 体长度而非 0** | Rust：`src/web.rs:199-232` 各 `.route(..., get(...))` 由 axum 自动处理 HEAD；旧版：`web_server.py:12028-12038` `do_HEAD` 其它路径 `_send_empty(200)` | `HEAD /api/settings`、`HEAD /api/logs`、`HEAD /api/fs/browse` | **已测失败**：Rust `Content-Length` 418/520/240/420 vs 旧版 0。`remaining_parity` HTTP-07 失败（`test_local_http_contract.py:128`）；`local_web_parity` HEAD 子项 3 条失败（`test_local_admin_contract.py:561`） | `HEAD /` 两侧一致（Rust 显式 `index_head`）。关联矩阵 `GYP-HTTP-06/07` |
| P2-2 | **通用 OPTIONS/CORS 预检缺失** | Rust：仅 `src/strm_routes.rs:272-283` 注册 `options(gateway_options)`；旧版：`web_server.py:12033-12043` 对所有路径 200 + `Access-Control-Allow-Methods: GET, POST, HEAD, OPTIONS` / `Access-Control-Allow-Headers: Content-Type, Range, X-Web-Session` | `OPTIONS /api/settings` | **已测**：旧版 200，Rust 405 `allow: GET,HEAD,POST`（`live_http.json`）；`OPTIONS /api/strm/stream` 两侧均 200 + `Access-Control-Allow-Origin: *`。`remaining_parity` HTTP-08 断言因上一断言先失败未跑完 | 旧版非 STRM 路径同样不发 `Allow-Origin`，浏览器跨域仍会被拦，因此影响主要是协议/工具兼容，判 P2。矩阵 `GYP-HTTP-08` |
| P2-3 | **JSON 响应缺 `; charset=utf-8`** | Rust：`src/web.rs:284-295` `Json(body)` → `application/json`；旧版：`_send_json` → `application/json; charset=utf-8`（`web_server.py:11805`） | 任意 JSON 端点（如 `GET /api/settings`、`GET /api/definitely-not-a-route`） | **已测**：`live_http.json` 两侧 content-type 头差异；现有测试仅断言含 `application/json`（不失败），但 A 矩阵 `GYP-HTTP-12` 明确要求 charset | 浏览器按 RFC 8259 默认 UTF-8，功能影响低；对外部客户端/契约比对可见 |
| P2-4 | **`POST /api/fs/mkdir` 含 NUL 路径返回 400（旧版 500）** | Rust：`src/local_admin/fs.rs` 拒绝 NUL；旧版：`web_server.py:12688-12700` 抛异常→500 | `POST /api/fs/mkdir` `{"path":"bad\u0000x"}` | **已测失败**：`local_web_parity/test_local_admin_contract.py:544` Rust 400 vs 旧版 500 | `src/local_admin/README.md` 已记录差异 5（收紧，避免非法路径）；建议批准为已批准差异 |

## 4. 已核对可调用（未发现缺口）

- **CLI 八命令**（`server/list/download/magnet/torrent/tasks/upload/mkdir`）：`src/cli.rs:18-87` 全部定义，`src/main.rs:62-109` 处理 `server` 与默认配置，`src/cli/dispatch.rs` 实现其余 7 命令；`tests/cli_audit/evidence/rust_suite.out` 23/23 OK；`docs/rust-cli.md` 记录了 D10/D21 修复与批准差异。
- **认证/Web 密码/会话**：`src/cloud/auth_routes.rs:25-30`（6 条 `/api/auth/*`）与 `src/web.rs:217-220`（4 条 `/api/web-auth/*`）齐全；`tests/auth_parity/evidence/rust_contract.out` 11/11 OK、`rust_hardening.out` 6/6 OK。
- **云端文件/离线/STRM/版本/上传路由**：`remaining_parity` 指向当前 Rust 23 项中 21 项通过（FILE-01..08、OFF-02..11、STRM-01..06、HTTP-13..17、HTTP-18、UP-01..13 的主要契约）；STRM 路由已接入（`src/strm_routes.rs:265-285`，旧 D9 证据中的 STRM 404 已过时）。
- **本地管理 7 端点**：`src/local_admin/mod.rs:82-88`（logs 4 + fs 3）已接入 `src/web.rs:231`；鉴权（X-Web-Session/Cookie/query）、no-store、401 形状在 `local_web_parity` 前 5 项通过。
- **静态资源与 SPA**：`src/web.rs:204-212`（`/`、`/index.html`、`qrcode.min.js`、SVG/PNG/favicon）与旧版响应状态、缓存头、内容一致（`remaining_parity` HTTP-01..05 通过；CI 显示 `assets/web/index.html` 与旧版内嵌前端 58 个 fetch 目标一致）。
- **集成接口**：`/api/integration/*` 在 `src/web.rs:213-216` 合并；默认关闭时两侧均 404（`live_http.json`）；`tests/parity/test_integration_http.py` 存在（本轮未重跑，见 §6）。
- **上传文件夹状态**：Rust `UploadRuntime::snapshot_task`（`src/cloud/routes.rs:1264-1278`）与 `all_tasks`（`1280-1308`）同时查 file/folder 两类任务，与旧版 `web_server.py:12424-12438` 的双 map 回退等价；`taskType` 字段也与旧版 `get_all_upload_tasks`（`web_server.py:1160-1171`）一致。

## 5. 误报排除（曾失败但现已对齐 / 已批准差异 / 旧版同样缺失）

1. **旧 D9 证据里的 5 类 Rust 失败其中有 4 类已修复**：`tests/local_web_parity/evidence/rust_target_run.out`（提交时旧二进制）记录 `check-file` `.. (1)` 格式、3MiB JSON 413、`/api/strm/*` 404、`/strm/*` 404。本次在当前 `e7ae45f` 二进制重跑，这 4 项全部通过（`local_web_parity_rust.out`），**不要按旧证据重复上报**。
2. **CLI 已批准差异（非缺陷）**：`download` 缺直链 Rust 退出 1 vs 旧版 0；`-p 65536` 解析阶段退出 2 vs 旧版 bind 抛错退出 1；无子命令 server 读取 `PORT`（旧版忽略）；错误信息凭据脱敏（旧版 traceback 明文）。见 `docs/rust-cli.md`「D10/D21」。
3. **NUL 路径 mkdir 400 vs 500**、**非 dict/字段类型收紧 400**：`src/local_admin/README.md`「已知差异 3/5」已记录为有意收紧；**但尚未获协调者批准**，且与现有裁判冲突，列 P1-2/P1-3/P2-4 待裁决，不当作已通过。
4. **Rust 多出的 `GET /` 路由条目**：属于 probe 正则口径差异，旧版 `do_GET` 同样提供 `/` 与 `/index.html`（`remaining_parity` HTTP-01 通过），不是新增/缺失。
5. **`/api/upload/tasks`、`/api/strm/status`、`/api/cloud-add/torrent`、`/api/transfers/upload-cancel|upload-clear`**：旧版后端注册但旧内嵌前端不调用；Rust 已全部注册（`src/cloud/routes.rs:39,54-58`、`src/strm_routes.rs:267`），A 矩阵 §6.3 已登记，不属缺口。
6. **`/api/integration/health` 404**：两侧默认关闭行为一致（`live_http.json`），非缺口。
7. **`/api/upload/status?uploadId=nope` 404**：两侧一致，非缺口。
8. **`/api/transfer/summary` 中 `etaText` 等字段的精确形状**：本次只对拍了旧版空载输出（`downloadBytes/uploadBytes/downloadSpeed/uploadSpeed` + ETA 尾部字段），实现 P1-1 前需按 `tests/test_transfer_eta.py`（旧版单测）逐字段锁定；旧版 ETA 逻辑在 `web_server.py:1653-1803`。

## 6. 未验 / 残余 TBD（不得自签放行）

1. **真实浏览器前端交互**：A 矩阵 `GYP-FE-01..106` 全部为静态清点；D 阶段浏览器用例未跑；`tests/ui_parity/test_login_dropdown_binding.mjs` 只覆盖 D27 登录下拉绑定。`GYP-UNK-02` 仍未真实浏览器验证。
2. **实机 `config.json` 形态与迁移**（`GYP-UNK-06`）、**并发写 config**（`GYP-UNK-09`）、**kill -9/断电恢复**（`GYP-UNK-10`）：本任务禁碰 NAS/归档，未验证。
3. **真实云/OSS/GitHub/登录**：本任务只跑离线/回环；真实 fnOS 扫码/短信登录、真实 OSS 分片上传、真实 GitHub 版本检查、真实 aria2 路径均未验（沿用 D26 记录）。
4. **本轮未重跑的现有套件**：`tests/download_parity`、`tests/hash_parity`、`tests/queue_persistence`、`tests/oss_parity`、`tests/parity`（启动/配置/Web 密码/恢复/集成/传输）、`tests/packaging_*`、`tests/upgrade_parity`、`tests/auth_parity` 等仅引用仓库中已留存的证据，本次未逐一执行；§4 中其结论来自已提交 evidence 文件与 `cargo build` 后的 `remaining_parity`/`local_web_parity` 实跑。
5. **矩阵中 `裁判用例ID=TBD` 的行为行**（如 `GYP-RATE-01..11` 除已测项、`GYP-OFF-01..11` 未覆盖部分、`GYP-CFG-17..24` 打包生命周期、`GYP-BOOT-*`）：本审计只核对当前 main 路由/模块与现有测试命中情况，未为每行新建裁判用例；TBD 状态应保留。
6. **`GYP-AUTH-17`（吊销集合仅内存）、`GYP-CFG-08`（clean_default 无 integration 段）、`GYP-CFG-22`（chown 与 run-as root）、`GYP-FILE-11`（mkdir 无白名单）** 等旧版安全/行为候选：本任务未裁决。

## 7. 建议处理顺序（交协调者）

1. 实现并接入 `GET /api/transfers/summary`（复用 `src/transfers.rs`/`transfer_exec` 任务快照汇总速度 + 从旧版 `1653-1803` 移植 ETA；补 `GYP-RATE-07/08` 裁判，先红后绿）。
2. 裁决 `local_admin` 收紧差异（P1-2/P1-3/P2-4）：要么在 Rust 侧恢复旧版容错以过现有裁判，要么在裁判/矩阵「差异/批准人」列明确批准收紧并更新断言（二者择一，不能两套并存）。
3. 修 HEAD 非根路径（返回空 200 + `Content-Length: 0`，或为每个 route 显式 `.head(empty)`）与通用 OPTIONS（全局 fallback 或中间件回 200 + `Allow-Methods/Headers`）。
4. 统一 JSON 响应 `Content-Type: application/json; charset=utf-8`（改 `json_response`/`error_json` 头），复核 `GYP-HTTP-12`。

---

附：本审计新增文件
- `docs/rust-function-gap-audit.md`（本报告）
- `tests/gap_audit/probe_routes.py`（静态路由/前端双向对账，只读）
- `tests/gap_audit/probe_live_http.py`（隔离实机对拍，回环 + 临时配置）
- `tests/gap_audit/evidence/routes.json`、`live_http.json`、`local_web_parity_rust.out`、`remaining_parity_rust.out`
---

## D32 收尾记录（P1/P2 兼容缺口处理）

- 分支：`cruz0407/d32-gap-closure`（基于 `origin/main=45d3b92` 新建）。
- 范围：仅改相关路由协议层（`src/web.rs`）、本地管理接口与自测（`src/local_admin/*`）、审计文档与证据；未改旧版/归档、CI、既有裁判断言、其他分支，未推送发布、未访问真实云/NAS。
- 前置：P1-1 `GET /api/transfers/summary` 已由 D29 在基线实现；本次 `probe_routes` 显示双向缺失集合为空。

### 逐项结论

| 项 | 分类 | 处理 | 最小复现 / 证据 |
| --- | --- | --- | --- |
| P1-2 非对象 JSON 请求体 | 已批准安全收紧 | 保留 Rust `400 {"error":"请求格式无效: JSON 请求体必须是对象"}`，不复制旧版按 `{}` 静默 200；Rust 自测固定 400，D5/D9 旧版基线断言仍保留为历史裁判断言 | `POST /api/logs/report` body `[1,2,3]`：Rust 400 vs 旧版 200（`remaining_parity` HTTP-11 / `local_web_parity` malformed 子项；见下表） |
| P1-3 `/api/logs/report` 字段类型 | 兼容修复 + 安全收紧 | `message`/`details` 恢复旧版 Python `f-string`/`str()` 字符串化（数字/布尔/null/容器；`details` 假值归一为 `""`）；`category` 假值按旧版回退 `system`；`level` 缺失 `ERROR`、空串 `INFO`；非字符串 truthy `category` / 非字符串或 null `level` 旧版 500 → 保留安全 `400` | 最小复现：`{"message":123}` 旧版 200 且日志 `🌐 [Web 前端] 123`，修复前 Rust 400、修复后 Rust 200 且日志一致；`{"details":456}` 同理；`{"category":null}` 旧版 200 默认 system，修复后一致；`{"level":123}` 旧版 500 / Rust 400（批准差异） |
| P1-3 `/api/fs/mkdir` 字段/边界 | 合法行为已兼容 + 安全收紧 | 字符串 `path` 按旧版 `strip()` 后创建、幂等 200、空/缺失/空白 400 `Empty path`、文件冲突 500；NUL/非字符串 `path` 旧版 500 → 保留安全 `400` | `{"path":"  <dir>  "}` 返回裁剪路径并创建；`{"path":"bad\\u0000path"}` Rust 400 vs 旧版 500（批准差异）；`{"path":123}` Rust 400 vs 旧版 500（批准差异） |
| P2-1 HEAD 非根路径 | 协议修复 | 宿主顶层协议中间件（位于 axum MethodRouter 外层）：`/`、`/index.html` 保留真实长度，`/strm/*`、`/api/strm/stream` 保持网关行为，其余路径统一空 200 + `Content-Length: 0`（旧版 `do_HEAD`） | 最小复现：`HEAD /api/settings`、`HEAD /qrcode.min.js` 修复前 Rust 返回 GET 长度 379/19927，修复后均 `Content-Length: 0`；`HEAD /` 两侧均等于 GET 长度。`probe_live_http.py` 已无 HEAD 头差异；`remaining_parity` HTTP-07 与 `local_web_parity` HEAD 子项转绿 |
| P2-2 通用 OPTIONS | 协议修复（CORS 安全保持） | 顶层协议中间件对所有路径返 200 空体 + `Access-Control-Allow-Methods: GET, POST, HEAD, OPTIONS` + `Access-Control-Allow-Headers: Content-Type, Range, X-Web-Session`；仅 `/strm/*` 与 `/api/strm/stream` 加 `Access-Control-Allow-Origin: *`；非 STRM 无 `Allow-Origin`、响应不泄漏 axum `Allow` 头 | 最小复现：`OPTIONS /api/settings` 修复前 405，修复后 200 且头完全对齐；`OPTIONS /strm/f1/movie.mp4` 两侧 200 + `Allow-Origin: *`；`probe_live_http.py` 已无 OPTIONS 差异；`remaining_parity` HTTP-08 转绿 |
| P2-3 JSON `charset=utf-8` | 协议修复 | 统一 `web::json_response`、`web_auth_status` 与 `local_admin::json_response` 为 `application/json; charset=utf-8`，保留 `Cache-Control: no-store` 与现有鉴权/CORS | 最小复现：`GET /api/settings`、`GET /api/definitely-not-a-route`、`GET /api/web-auth/status` 修复前 `application/json`，修复后带 charset；`probe_live_http.py` 已无 content-type 差异 |
| P2-4 `mkdir` NUL 路径 | 已批准安全收紧 | 保留 `400 {"error":"Invalid path"}`，不复制旧版 `os.makedirs` 500 崩溃 | `POST /api/fs/mkdir` `{"path":"bad\u0000path"}`：Rust 400 vs 旧版 500（`local_web_parity` NUL 子项） |

### D32 验证结果（本机隔离回环）

- `python tests/gap_audit/probe_routes.py --out tests/gap_audit/evidence/routes.json`：Rust GET 32 / POST 48 / HEAD 4，`legacy_routes_missing_in_rust` 为空，前端 58 无缺失。
- `python tests/gap_audit/probe_live_http.py --out tests/gap_audit/evidence/live_http.json`：17 组对拍状态码、JSON Content-Type、HEAD/OPTIONS 头差异均消除（除响应体长度因 JSON 空格/平台路径不同）。
- 旧版基线：`local_web_parity` 14/14 OK；`remaining_parity` 23/23 OK。
- Rust 目标：`local_web_parity` 11/14 通过，3 项失败均为已批准安全收紧（非 dict 400、非字符串 level 400、NUL mkdir 400）；`remaining_parity` 22/23 通过，1 项为同一非 dict 批准差异。证据：`tests/gap_audit/evidence/local_web_parity_rust.out`、`tests/gap_audit/evidence/remaining_parity_rust.out`。
- 其他回归：`cargo fmt --all -- --check`、`cargo clippy --locked --offline --all-targets -- -D warnings`、`cargo test --locked --offline` 全绿（库 96、二进制 106、集成 1）；`tests/auth_parity`（11+6）、`tests/cli_d21`（4）、`tests/queue_persistence`（D15，3）、`tests/packaging_ci`（30）、`tests/packaging_parity`（12）全部 OK。
- `tests/parity` 指向 Rust 时 37 项中 7 项 `test_integration_http` 502 为既有 Windows Schannel `--cacert` 平台限制（见 `docs/cloud-web-routes.md` 既有记录），非本次改动；旧版基线 10/10 OK。4 项 skipped 为既有平台条件。
