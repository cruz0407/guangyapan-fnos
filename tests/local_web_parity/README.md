# D9 · 独立复核 D6 本地 Web / STRM 管理接口（`tests/local_web_parity/`）

## 基线、边界与结论摘要

- 分支：`cruz0407/d9-local-web-parity`，基于 `origin/main=a193ddc`（含 D5 `tests/remaining_parity`、D6 `628cb8e`）。
- 对照基线：封存 `a422a06`（根 `cli.py` 八命令、`guangyapan/web_server.py` 与 `AppLogger`）。
  CLI 为功能基线；旧版没有 STRM/本地管理 CLI 命令，因此本轮只复核 D6 已接线的 7 个
  `local_admin` HTTP 端点与 STRM 本地接口/纯辅助函数，不臆造新 CLI 行为。
- 仅新增 `tests/local_web_parity/`；未改 Rust 业务代码、旧版包、裁判期望、CI 或其他工作区；
  未推送、未访问真实云/OSS/CDN/NAS、未运行 `deploy_to_nas.py`。
- 测试全部通过回环 HTTP（`tests/parity/harness.py` 的隔离临时配置、回环端口与
  `MockNetworkGuard` 出网黑洞）；STRM 辅助探针在临时目录用 `rustc` 编译
  `src/strm/mod.rs` 零依赖副本，不改仓库文件。
- 结论：**旧版基线 14/14 全绿**；同一套断言指向真实 Rust 二进制
  `target/debug/guangyapan-rs.exe` 得到 **6 通过 / 8 方法失败（10 条断言，含 HEAD 3 个子项）**，
  其中 **2 个新发现的 Rust 实现 bug**（`check-file` 建议名、3 MiB JSON 413），
  其余为 D3/D5/D6 已记录的批准差异或旧版缺陷保留。**12/12 独立注错全部命中并还原复绿。**

## 运行

```bash
# 1) 旧版封存基线（默认 python main.py；应 14/14 OK）
PYTHONDONTWRITEBYTECODE=1 PYTHONIOENCODING=utf-8 \
  python -m unittest discover -s tests/local_web_parity -p "test_*.py" -v

# 2) 真实 Rust 二进制（可替换目标；先 cargo build）
PYTHONDONTWRITEBYTECODE=1 PYTHONIOENCODING=utf-8 \
  LOCAL_WEB_TARGET_EXE="$PWD/target/debug/guangyapan-rs.exe" LOCAL_WEB_TARGET_ARGS="" \
  python -m unittest discover -s tests/local_web_parity -p "test_*.py" -v

# 3) 负对照：临时副本 干净通过 -> 注错命中 -> 还原复绿
PYTHONDONTWRITEBYTECODE=1 PYTHONIOENCODING=utf-8 \
  python tests/local_web_parity/run_negative_controls.py \
  --json-out tests/local_web_parity/evidence/negative_control_results.json
```

可替换目标环境变量：`LOCAL_WEB_TARGET_EXE` / `LOCAL_WEB_TARGET_ARGS` /
`LOCAL_WEB_TARGET_CWD`（兼容 `REMAINING_TARGET_*`、`PARITY_TARGET_*`）；仅设
`*_CWD` 时用当前解释器运行副本目录的 `main.py`（负对照即用此路径）。

## 覆盖与结果映射（14 个测试方法）

| 测试方法 | 旧版基线 | Rust 目标 | 说明 |
| --- | --- | --- | --- |
| `test_auth_401_no_store_all_seven_routes_and_no_side_effects` | ok | ok | 7 端点无 token/坏 header/坏 cookie 均 401、`Cache-Control: no-store`、稳定 JSON、未授权 `mkdir` 零创建 |
| `test_auth_header_cookie_query_and_logout_revocation` | ok | ok | `X-Web-Session`/Cookie/`?web_session=` 三种鉴权、成功 JSON no-store、logout 撤销后 401 |
| `test_logs_filters_report_export_clear_and_file_mirror` | ok | ok | 启动日志、category/level/keyword/since_id、尾部 limit、坏参数回退、`app.log` 镜像、导出 4 行头/时间戳附件/无尾换行、clear 截断并留事件 |
| `test_fs_browse_check_file_and_mkdir_contract` | ok | ok | browse 根/目录/过滤/排序/`用户空间 (N)`/includeFiles/400；check-file 默认目录/清洗/递增建议/零写入；mkdir 空/嵌套/幂等/文件冲突 500 |
| `test_path_traversal_and_symlink_escape_behaviour` | ok | ok | `../`、`..\`、`../../` 清洗；精确 `..` 旧缺陷保留；symlink/junction 指向根外目录被 browse/check-file 跟随；mkdir 任意路径 |
| `test_strm_pure_helpers_match_legacy_and_guard_traversal` | ok | ok | 临时探针编译 `src/strm/mod.rs`，与 `a422a06` 真实 `sanitize_fs_name`/`_sanitize_cloud_folder_name` 对照；`checked_*`/`is_within_root`/`validate_strm_output_dir`/`file_id_from_strm_request`；内含 1 个探针注错命中 |
| `test_head_content_length_legacy_contract` | ok | **FAIL** | Rust `HEAD /api/settings|/api/logs|/api/fs/browse` 返回 GET 等长 Content-Length（418/520/240）而非旧版 `0` |
| `test_malformed_and_non_dict_json_bodies` | ok | **FAIL** | 非法 JSON 两者 400；非 dict JSON 旧版当 `{}` 返回 200，Rust 400 |
| `test_field_type_handling_on_report_and_mkdir` | ok | **FAIL** | 旧版 `message=123` 200、`level=123` 500、`mkd path=123` 500；Rust 均 400 |
| `test_nul_inputs_browse_mkdir_and_check_file` | ok | **FAIL** | browse NUL 两者 400；mkdir NUL 旧版 500、Rust 400 |
| `test_large_json_body_within_legacy_10mib_limit` | ok | **FAIL** | 3 MiB 合法 JSON report：旧版 200，Rust **413**（axum 默认 body limit ~2 MiB） |
| `test_check_file_exact_dotdot_suggestion_format` | ok | **FAIL** | 旧版 `.. (1)`，Rust **`. (1).`**（`split_extension` 对全点名的差异） |
| `test_strm_config_status_merge_persist_and_disable_safety` | ok | **FAIL** | 旧版 config/status 200、保存/持久化/禁用阻止同步与网关 403；Rust `/api/strm/*`、`/strm/*` 均 404（未接线，不伪造） |
| `test_strm_gateway_missing_fileid_clear_cache_and_volume_guard` | ok | **FAIL** | 旧版缺 fileId 400、clear-cache、非 `/volN` clear-files 400 零删除；Rust 404 |

证据文件：

- `evidence/baseline_legacy.out`：旧版基线 `Ran 14 tests ... OK`。
- `evidence/rust_target_run.out`：真实 Rust 二进制 `Ran 14 tests ... FAILED (failures=10)`（HEAD 子项 3 条）。
- `evidence/negative_control_results.json`：12/12 命中（脱敏，仅 ID/类别/注入说明/布尔/耗时）。

## 差异分类（旧缺陷 / 批准差异 / 实现 bug）

### A. 新发现的 Rust 实现 bug（建议修复，未在本分支改业务代码）

1. **`GET /api/fs/check-file?fileName=..` 建议名格式错误**
   - 旧版：`{"exists":true,"path":"<dir>/..","suggestedName":".. (1)"}`
   - Rust：`{"exists":true,"path":"<dir>/..","suggestedName":". (1)."}`
   - 最小复现：`GET /api/fs/check-file?targetDir=<任意目录>&fileName=..`
   - 原因：`src/local_admin/fs.rs::split_extension` 用 `rfind('.') > 0` 近似
     `os.path.splitext`，对全点名（`..`、`...`）把最后一个点当扩展名；Python
     `splitext("..") == ("..", "")`。对应失败：`test_check_file_exact_dotdot_suggestion_format`。
   - 注：精确 `..` 不 sanitize 本身是旧版缺陷（两版均保留），这里仅建议名格式是 Rust 回归。

2. **3 MiB 合法 JSON 请求被 413 拒绝（低于旧版 10 MiB 上限）**
   - 旧版：`POST /api/logs/report` 3 MiB JSON -> `200 {"ok": true}`（`_read_json_body` 上限 10 MiB）。
   - Rust：`413 Failed to buffer the request body: length limit exceeded`。
   - 最小复现：`test_large_json_body_within_legacy_10mib_limit`（或向 `/api/logs/report`
     发送 `{"message":"large-"+"x"*(3*1024*1024)}`）。
   - 原因：宿主未把 axum `DefaultBodyLimit` 配置为旧版 10 MiB；影响所有 `Bytes` 提取的
     local_admin POST（`/api/logs/report`、`/api/fs/mkdir`）。对应失败：
     `test_large_json_body_within_legacy_10mib_limit`。

### B. 已记录的批准差异（不算新 bug，但旧版基线断言会失败）

1. **HEAD Content-Length**：旧版 `do_HEAD` 对非 `/`、非 STRM 路径返回空 200 且
   `Content-Length: 0`；Rust/axum 对 GET 路由自动响应 HEAD，Content-Length 等于 GET 实体长度
   （D5 已记录差异）。对应 `test_head_content_length_legacy_contract`（3 个子项）。
2. **非 dict JSON / 非字符串字段**：旧版 `_read_json_body` 非对象当 `{}`，字段非字符串时
   `message` 被 `str()` 转成字符串（200）、`level/category` 500；Rust 统一 400 且错误体为
   `{"error":"请求格式无效: ..."}`（`src/local_admin/README.md` 已声明收紧）。
3. **NUL 路径**：旧版 `mkdir` 500（Python `embedded null character`），Rust 400
   `{"error":"Invalid path"}`（README 已声明拒绝）；`check-file` 的 NUL `targetDir`
   旧版返回含 NUL 的 200，Rust 400（同属收紧）。
4. **STRM 本地 HTTP 路由未接线**：D6 只把 `src/strm` 接入库宿主与 lib 测试，未新增
   `/api/strm/*`、`/strm/*` 路由；Rust 统一 404 `{"error":"Not Found"}`（README 已声明“不伪造”）。
   旧版本地 STRM 契约仍由探针与旧版基线保留，待后续宿主接线后复用本套测试。
5. **日志时间 UTC / 磁盘容量 0**：README 已记录（旧版 localtime、`disk_usage` 真实值；
   Rust UTC 文本同格式、`freeBytes/totalBytes=0`）；本轮只断言格式与整数类型，不把平台差异当 bug。

### C. 旧版缺陷（两版均保留，不误报为 D6 新 bug）

1. **`check-file` 精确 `..` 未清洗**：`sanitize_fs_name("..") == ".."`，两版都把
   `targetDir/..` 当合法路径并报告 `exists=true`（可能指向父目录）。本轮用
   `test_path_traversal_and_symlink_escape_behaviour` 固定该行为；修复应独立评估并更新裁判期望。
2. **symlink / junction 越界跟随**：browse 列出指向根外的链接目录，`check-file` 以链接为
   `targetDir` 时跟随到外部目录并报告外部文件存在；两版均无 canonicalize 边界检查。
   `src/strm` 提供的 `is_within_root/checked_*` 只做词法检查且未接入 `local_admin::fs`；
   纯函数探针已验证 `is_within_root("/root","/root/link/file")==true`（文档已说明不解析符号链接）。
   备注：symlink 本身是旧版设计（本地管理员可浏览任意本机路径），但“根外跟随”属于旧安全缺口。
3. **mkdir 任意绝对路径**：auth 通过后可创建盘上任意目录（旧版本地管理语义），本轮只验证
   鉴权门禁与零副作用，未改语义。

## 负对照（12/12 命中）

`run_negative_controls.py` 只复制 `main.py + guangyapan/` 到系统临时目录并注入 1 处错误，
仓库源码、断言、期望、输入不变；每个对照均执行“干净通过 → 注错失败且命中预期消息 → 还原复绿”：

| ID | 注错点 | 命中断言 |
| --- | --- | --- |
| NC-D9-01 | 日志 limit 取最早而非最新 | `limit must keep the newest entries` |
| NC-D9-02 | check-file 建议名去掉空格 | `Movie (3).mkv` |
| NC-D9-03 | `sanitize_fs_name` 漏替换冒号 | `a_b_c_d.txt` |
| NC-D9-04 | 数字目录不再显示 `用户空间 (N)` | `用户空间 (1000)` |
| NC-D9-05 | 401/JSON 不再输出 `Cache-Control: no-store` | `401 must carry Cache-Control no-store` |
| NC-D9-06 | `_require_web_auth` 恒真（绕过密码） | `401` |
| NC-D9-07 | 前端日志去掉 `🌐 [Web 前端]` 前缀 | `Web 前端` |
| NC-D9-08 | 导出附件名固定 `logs.txt` | `guangyapan_logs_` |
| NC-D9-09 | check-file 跳过 `sanitize_fs_name` | `.._escape.txt` |
| NC-D9-10 | STRM 保存配置不去尾部 `/` | `strm-out` |
| NC-D9-11 | STRM clear-files 跳过 `/volN` 校验 | `non-/volN output dir must be refused` |
| NC-D9-12 | mkdir 空路径返回 200 | `200 != 400` |

另有 STRM 纯函数探针内置注错：临时复制 `src/strm/mod.rs` 去掉 `:` 替换后，探针输出与旧版
期望不一致而被捕获（`test_strm_pure_helpers_match_legacy_and_guard_traversal` 内）。

## 未覆盖 / 未验项（不得自签放行）

1. **真实 NAS 权限 403**：当前进程可读测试目录；`/api/fs/browse` 的 PermissionError 分支未实测。
2. **>10 MiB 大请求**：仅验证 3 MiB（旧版 10 MiB 内、Rust 413）；旧版 >10 MiB 关闭连接与
   Rust 413 响应头细节未逐一记录，避免大流量/时序抖动。
3. **Linux 原生 symlink**：本机 Windows 用 `mklink /J` 目录联接验证；POSIX 符号链接路径
   （`os.symlink`）在 Linux CI 上才会实际执行，未在本机验证。
4. **STRM 宿主 HTTP 接线**：Rust 未实现 `/api/strm/*`、`/strm/*`，仅验证 404 未伪造与
   `src/strm` 纯函数；同步扫描/302/代理/清理的 Rust HTTP 行为留待后续接线后复用 D5/D9。
5. **并发/竞态**：日志并发写入、clear/report 竞争、mkdir 并发同路径、`app.log` 5MB 轮转边界未压测。
6. **真实云/NAS/OSS/CDN 与部署**：本轮全程回环隔离、出网 guard 为空快照；未触碰真实凭据、
   真实 fnOS 路径、服务重启或 `deploy_to_nas.py`。
7. **Rust 实现 bug 修复**：本轮按边界只复核不改业务代码；`split_extension` 与 body limit
   两项待单独修复并回归本套测试（修复后对应失败应转绿，旧版基线保持全绿）。
## D32 复核更新（基于 `origin/main=45d3b92`）

本节更新上述 D9 历史状态；旧版基线断言与负对照未改。Rust 目标现为 **11/14 通过、3 项批准差异失败**，证据见
`tests/gap_audit/evidence/local_web_parity_rust.out`。

| 测试方法 | D32 Rust 结果 | 说明 |
| --- | --- | --- |
| `test_head_content_length_legacy_contract` | ok（转绿） | 宿主协议层对非根/非 STRM HEAD 返回空 200 + `Content-Length: 0`，`HEAD /` 仍等于 GET 长度 |
| `test_malformed_and_non_dict_json_bodies` | 批准差异（失败） | 旧版非 dict JSON 按 `{}` 200；Rust 保留安全 `400 {"error":"请求格式无效: JSON 请求体必须是对象"}` |
| `test_field_type_handling_on_report_and_mkdir` | 批准差异（失败） | `message=123` 已恢复旧版 200/字符串化，`mkdir path=123` 的 400 被测试接受；仅 `level=123` 旧版崩溃 500 → Rust 安全 `400` 仍失败 |
| `test_nul_inputs_browse_mkdir_and_check_file` | 批准差异（失败） | browse NUL 两侧 400；NUL `mkdir` 旧版 500 → Rust 保留安全 `400 {"error":"Invalid path"}` |
| 其余 10 项（含 STRM/大 body/check-file/鉴权等） | ok | 既有修复保持通过 |

D32 另修复了 JSON 响应头 `application/json; charset=utf-8`（旧版契约）并恢复 `/api/logs/report`
`message/details` 的旧版合法字段类型字符串化；旧版字段类型边界已逐项对拍，差异仅保留旧版未捕获异常
500 的安全 400 收紧（见 `docs/rust-function-gap-audit.md`「D32 收尾记录」）。
