# D45 · 按 D43/D44 审计报告修复云/账号/上传/批量删除与云侧日志（修复报告）

- 基线：`origin/main = 88c5a25`；本地分支 `cruz0407/d45-audit-fix`（基于该提交新建）。
- 旧版封存基线：`a422a06`（`guangyapan/web_server.py`、`guangyapan/client.py`）。
- 只读依据：D43 `73f27c4:docs/audit/legacy-backend-route-parity.md`、D44 `1caa50e:docs/audit/legacy-frontend-action-parity.md`。
- 边界：业务代码仅改 `src/cloud/**`；按协调者批准的最小接线在 `src/web.rs::routes()` 增加 1 行 `.layer(axum::Extension(admin.logs.clone()))`（未改 `AppState`/其他 web.rs 逻辑）；新增测试在 `tests/audit_fix_d45/`；按协调者批准更新 1 处共享 parity 期望（FILE-07 500→400）。未改任何旧版/归档/CI/其他断言，未推送、未发布、未部署 NAS、未访问真实云/NAS/账号。

## 1. 按 gap 编号逐项结果

| 编号 | 状态 | 处理与证据 |
| --- | --- | --- |
| D44 P1 `/api/delete-file` | 已修 | `fileId` 支持字符串/数组且兼容 `fileIds`，去重去空；空输入 400 `请提供 fileId`；调用 `delete_file_batch` 提交完整 `fileIds` 数组；成功响应按旧版展开顺序 `{status,msg,**reply}`。单测 `d45_tests::delete_file_ids_*`/`delete_success_payload_*`；回环 `audit_fix_d45` delete 用例。 |
| G-06 云业务失败 400 | 已修 | `business::delete_file_batch` 区分 `DeleteFileError::Business`/`Other`：业务码非 0 → HTTP 400，`msg` 缺失回退 `删除失败 (错误码: N)`（`code` 按 Python `f"{code}"` 文本）；传输/轮询失败保持 500。同步更新 `tests/remaining_parity/test_cloud_file_offline_contract.py` FILE-07 期望为 400，并保留错误文案断言；新增回环用例覆盖 `msg` 与无 `msg` 回退。 |
| G-09 magnet `fileIndexes` 子文件缓存/resolve/丢弃 | 已修 | `CloudClient::resolve_res`/`resolve_torrent` 记录进程级 512 条 LRU 子文件缓存（URL、btih 大写、infoHash 大写）；`cloud_add_magnet` 在存在 `fileIndexes` 时先查缓存、未命中调用 `resolve_res`，无子文件丢弃 `fileIndexes`，解析失败保留；`cloud_add_torrent` 保持旧版直接按解析结果构造 `create_task`（不误走磁链缓存）。单测 `btih_extraction_and_subfiles_cache_match_legacy`、`magnet_without_subfiles_drops_file_indexes_before_create_task`；回环用例验证 resolve 后缓存命中不重复 resolve、无缓存时内部 resolve 并丢弃、有子文件保留。 |
| G-11 云路由分层请求体上限 | 已修 | JSON 云路由 10 MiB；`init-browser` 32 MiB；resolve/torrent 种子 multipart 50 MiB 特判；上传 multipart 保持既有 60 MiB 内存上限（避免误伤正常上传，JSON 分支在处理器内再校验 10 MiB）。超限 JSON 返回 400 `请求格式无效: JSON 请求体超出限制 (N bytes)`；种子 50 MiB 返回 400 `种子文件大小超出上限 (50MB)`；上传 multipart 超限返回 413 JSON。回环测试覆盖 10 MiB+1 JSON、32 MiB+1 init-browser、50 MiB+1 resolve multipart 及小 multipart `/api/upload` 仍成功。 |
| G-16 init-browser `totalFiles` 缺省/非法类型 | 已修（契约明确） | 缺省回到旧版 `0`（不按 `files` 数量回退）；`totalBytes` 同规则；布尔/数字（截断）/整数字符串接受，`null`/数组/对象/非整数字符串返回 400 `请求格式无效: 字段 totalFiles 必须是整数`。单测 `init_browser_int_fields_default_to_zero_and_reject_bad_types`；回环用例校验任务 `totalFiles=0` 与非法输入 400。 |
| G-21 `cloud-add/delete` `deleteFile` 真值语义 | 已修（云侧） | `/api/cloud-add/delete` 按 Python 真值（`"false"`/非空字符串/非零数/非空容器 true；`""`/0/false/null/空容器 false）转换为上游布尔。单测 `delete_file_truthiness_matches_python_for_g21`；回环用例覆盖 10 种取值。`src/transfer_routes.rs` 同类逻辑不在 D45 可写边界（见 §3 未做）。 |
| G-23 `/api/files/move` 字符串 `fileIds`/响应合并顺序 | 保留（按报告建议） | 保留 Rust 行为：字符串 `fileIds` 作为单个 ID（旧版按字符拆分为缺陷）；响应 `success/moved` 以本地为准，不被云端同名键覆盖；在代码注释、`docs/cloud-web-routes.md` 与报告登记。单测 `move_string_file_ids_is_single_id_and_reply_cannot_override_counts`；回环用例断言字符串单 ID 与云端 `success/moved` 覆盖被忽略。 |
| G-26 browser-file `parentId`/`relPath` 兜底 | 保留（健壮行为，已文档化） | 保留既有兜底：缺 `relPath` 取文件名；缺 `parentId` 按 `relPath` 目录从任务 `_dir_map` 推导并回退根目录；响应返回 `fileName/relPath`。回环用例覆盖根目录与嵌套 `sub/` 推导（断言上游 token `parentId` 命中 `dirMap`）。 |
| G-10 / G-19 已批准差异 | 保留 + 补测试 | 非对象 JSON 仍 400 `{"error":"请求格式无效"}`（G-10）；`/api/logs/report`、`/api/fs/mkdir` 等字段类型收紧/路径 NUL 400 不变（G-19）。新增回环用例 `test_g10_non_object_json_remains_approved_400`；旧共享 parity 已知批准差异（见 §2）。 |
| D44 P2 云侧日志覆盖 | 已修 | 通过 `Extension<LogStore>` 写入共享日志中心（`system`/`cloud` 分类，格式对齐旧版）：账号（设备码、扫码 success、短信发送/登录、Token 登录/失败、退出）、文件（新建文件夹、移动、删除、回收站还原/彻底删除/清空）、上传（单文件开始/成功/失败、multipart 接收完成/失败、NAS 文件夹扫描/完成/取消/部分失败/异常、浏览器文件夹初始化/完成/文件完成/失败/取消、清理已结束任务）、云添加（resolve JSON/种子、magnet/torrent 包裹目录/提交成功/无 taskId/失败、暂停/重试/删除/清理）。`src/cloud/logging.rs` 脱敏：不写 token/密码/验证码/签名 URL/did/smid/凭据；手机号掩码；详情过滤 URL/凭据关键字/控制字符并限长。认证回环用例 `test_account_events_logged_without_secrets` 断言 6 类事件与敏感值不落日志；云/上传回环用例断言对应分类消息。 |

## 2. 验证证据（Windows 本地离屏/回环）

| 验证项 | 命令 | 结果 |
| --- | --- | --- |
| 格式 | `cargo fmt --check` | 通过 |
| 严格 clippy | `cargo clippy --offline --locked --all-targets -- -D warnings` | 通过 |
| Rust 全量测试 | `cargo test --offline --locked` | 通过（lib 121 + bin 128 + `cloud_transport_prod` 1，含新增 lib/路由单测 9 项） |
| 新增 D45 回环契约 | `PARITY_TARGET_EXE=target/debug/guangyapan-rs.exe PARITY_TARGET_ARGS= python -m unittest discover -s tests/audit_fix_d45 -p "test_*.py"` | 9/9 通过（含认证日志 1 项） |
| D5 remaining parity（Rust 目标） | `REMAINING_TARGET_EXE=target/debug/guangyapan-rs.exe REMAINING_TARGET_ARGS= python -m unittest discover -s tests/remaining_parity -p "test_*.py"` | 22/23 通过；唯一失败 `HTTP-11` 非对象 JSON 为既有**已批准差异**（`tests/remaining_parity/README.md:102`：旧版 200 / Rust 400），本次未回退，也未改该断言；原 FILE-07 已按 G-06 改为 400 并通过 |
| D20/D26 auth parity（Rust 目标） | `AUTH_TARGET_EXE=target/debug/guangyapan-rs.exe AUTH_TARGET_ARGS= python -m unittest discover -s tests/auth_parity -p "test_*.py"` | 17/17 通过 |
| D21 CLI 残余 | `python -m unittest tests.cli_d21.test_d21_residuals` | 4/4 通过 |
| local_web_parity（Rust 目标） | `LOCAL_WEB_TARGET_EXE=target/debug/guangyapan-rs.exe ... discover -s tests/local_web_parity` | 11/14；3 项为 `tests/local_web_parity/README.md` §B 已批准差异（非对象 JSON 400、log level 类型 400、NUL mkdir 400），非本次回归 |
| 路由探针 | `python tests/gap_audit/probe_routes.py --out /tmp/d45_routes.json` | 正常退出，无新增/删除路由 |

### 红绿与注错（临时改源码→定向测试失败→恢复→复绿）

1. 注错 `delete_file_ids` 丢弃 `fileId` 数组分支 → `cargo test --offline --locked --bin guangyapan-rs d45_tests` 出现 `delete_file_ids_accepts_string_array_and_file_ids_alias ... FAILED`；恢复后 6/6 通过。
2. 注错 `DeleteFileError::Business` 响应状态 400→500 → `audit_fix_d45` delete 回环用例失败（`AssertionError: 500 != 400`）；恢复并重建后 9/9 通过。
3. 注错关闭 `if !has_subfiles { indexes = None; }` 丢弃逻辑 → `cargo test --offline --locked --lib magnet_without_subfiles` 出现 `FAILED`；恢复后通过。

## 3. 未做 / 保留差异 / 未验项

- **未改 `src/transfer_routes.rs`**（边界禁止）：G-21 在 `/api/transfers/delete` 与 `/api/transfers/clear-completed` 的同类 `deleteFile` 真值语义仍为 `as_bool`；D44 P2 中的下载/传输日志（`download` 分类）也未接线。二者需在 transfer 归属分支处理。
- **G-23/G-26** 按 D43/D44 建议保持 Rust 既有健壮/安全行为并文档化+补契约测试，不复制旧版字符拆分等缺陷。
- **G-10/G-19** 保留已批准收紧；`tests/remaining_parity` `HTTP-11` 与 `local_web_parity` 3 项为既有已知批准差异，不作为本次失败。
- **G-11 上传 multipart**：保持 60 MiB 内存上限（未改为流式无限）；>60 MiB 上传仍返回 413，真机大文件上传未验。
- **G-16** 非法类型采用明确 400 契约（旧版为 Python `ValueError`/`TypeError` 的 400/500 混用），已在报告与测试固定。
- 未验：真实云/账号登录（扫码/短信/Token）、真实 OSS 物理上传与 STS、真实 GitHub 更新检查、真实 NAS/浏览器 UI、长时间日志内存占用与轮转；未在真实 fnOS 上部署。
