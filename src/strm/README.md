# D2 STRM 本地辅助逻辑（`src/strm`）

基线：`origin/main=d031a8f`；只读封存 `a422a06`
（`guangyapan/web_server.py`、根 `cli.py` 八命令、`docs/部署说明.md`、`README.md`）。
本模块只包含纯本地、纯函数逻辑；D2 交付时未接线，**D6 已接入库宿主**：
`src/lib.rs` 声明 `pub mod strm;`，`guangyapan_hash::strm::*`（含 `checked_*`、
`is_within_root` 路径越界保护）可被 Web/CLI/宿主复用，模块自测随根 `cargo test` 执行。
仍不包含网络/云端请求、文件读写、权限修复、线程/取消；不臆造云字段；未新增
`/api/strm/*` 或 `/strm/*` 路由（303/302 网关、云扫描与调度属于后续宿主接线）。

## 1. 公开接口与调用清单

### 文件名与目录名清洗

| 旧版位置（`a422a06:guangyapan/web_server.py`） | 新纯函数 |
| --- | --- |
| `sanitize_fs_name()` L72（STRM 子目录、`.strm`、字幕/元数据、下载落地） | `sanitize_fs_name(name) -> String` |
| `_sanitize_cloud_folder_name()` L1667（云添加包装目录） | `sanitize_cloud_folder_name(name) -> String` |
| `is_ignored_entry()` L41（仅本地上传目录扫描，STRM 扫描未调用） | `is_ignored_entry(name) -> bool` |

规则：

- `sanitize_fs_name`：`/ \ : NUL` → `_`，Python `strip()` 后空串回退 `unnamed`；
  不替换 `* ? " < > |`、控制字符、Windows 保留名，也不特殊处理 `.`/`..`（见 §3）。
- `sanitize_cloud_folder_name`：连续的 `\ / : * ? " < > | CR LF TAB` 合并为一个 `_`，
  两端仅去 ASCII 空格和 `.`，按 Unicode 码点截断 120，空回退 `云添加任务`；
  `None` 以 `""` 表示。
- `is_ignored_entry`：空串忽略；Python strip 后匹配 `IGNORED_PATTERNS`
  （`@eaDir`、`.DS_Store`、`Thumbs.db`、`desktop.ini`、`.git`、`.svn`、`.hg`、
  `__MACOSX`、`.upload_tmp_`、`.stversions`、`.debris`），或以 `._` / `.upload_tmp_` 开头。
  纯空白 `" "` 旧版返回 `false`，已按原样保留。

### 后缀、忽略与扫描分类

| 旧版位置 | 新纯函数/常量 |
| --- | --- |
| `STRM_VIDEO_EXTS` / `STRM_SUB_EXTS` / `STRM_META_EXTS` L29-34 | 同名 `pub const` 切片 |
| `IGNORED_PATTERNS` L36 | `IGNORED_PATTERNS` |
| `scan_folder` 的 `fname.rsplit(".",1)[-1].lower()` | `lower_extension(name)` |
| `write_strm_file` 的 `os.path.splitext(safe_name)` | `split_extension(name)`（POSIX 语义） |
| `scan_folder` 的 `if/elif` 分发及 30 MiB / 20 MiB 上限 | `classify_strm_entry(raw_name, file_size, download_subtitles, download_metadata) -> StrmEntryKind` |
| `fname == "保险箱"` / `res_type == 2` | `is_skipped_cloud_folder(name)` / `is_folder_res_type(res_type)` |
| `f.lower().endswith(".strm")`（清理与孤儿） | `is_strm_file_name(name)` |
| Python `.strip()` 语义 | `python_strip(value)` |

优先级保持旧版：视频后缀（无大小上限）→ 字幕（`download_subtitles` 且
`file_size <= 30*1024*1024`）→ 元数据（`download_metadata` 且
`file_size <= 20*1024*1024`）→ 忽略。`classify_strm_entry` 内部先对
`raw_file_name` 做 `python_strip`，对应旧版 `fname = (fileName or "").strip()`。

### 输出目录与目录相对路径映射

| 旧版位置 | 新纯函数 |
| --- | --- |
| `"" / "STRM影视库"` 默认目录 L376 | `default_output_dir(download_dir)`、`DEFAULT_STRM_DIR_NAME` |
| `save_strm_config` L1185 目录规范化 | `normalize_output_dir(raw)` |
| `start_strm_sync_task` L1353 目录规范化 | `normalize_task_output_dir(raw)` |
| 配置初始化 L381 | `resolve_config_output_dir(saved, download_dir)`、`slashify(path)` |
| `target_cloud_path or "全部文件"` L1485 | `initial_rel_display(cloud_folder_path)`、`DEFAULT_CLOUD_FOLDER_PATH` |
| `next_rel = f"{rel_display}/{fname}" if rel_display else fname` | `next_rel_display(rel_display, folder_name)` |
| `os.path.join(current_local_dir, sanitize_fs_name(fname)).replace("\\","/")` | `next_local_dir(current, folder_name)` |
| `keep_root_folder` 起始目录 L1509-1512 | `resolve_start_local_dir(base_out_dir, keep_root_folder, cloud_folder_path)` |
| `os.path.join(base, name).replace("\\","/")` | `join_local_path(base, name)` |

安全防护接口（旧版缺失，供新宿主选用）：

- `lexical_normpath(path)`：POSIX `normpath` 等价词法规范化。
- `normalize_path_key(path, case_insensitive)`：`normcase(abspath(path))` 比较键；
  NAS/Linux 用 `false`（区分大小写），Windows 主机传 `true`（`/`、`\` 等价并小写）。
- `is_within_root(root, candidate)`：纯词法包含检查（不解析符号链接）。
- `checked_local_component(name)`：清洗后拒绝 `.` / `..`。
- `checked_local_join(root, component)`、`checked_child_dir(root, current_local_dir, folder_name)`、
  `checked_start_local_dir(base_out_dir, keep_root_folder, cloud_folder_path)`：
  与旧版映射对正常名称结果一致，但对 `.`/`..` 和越界返回 `Result<_, StrmError>`。
- `validate_strm_output_dir(output_dir) -> Result<String, StrmError>`：
  复刻 `clear_generated_strm_files` L1249-1255 的 `/volN/...` 卷保护
  （至少 3 段、首段 `vol` 前缀且后全数字、去空白后非空），返回规范化的绝对目录。
- `StrmError`：`EmptyOutputDir`、`NotStorageVolume`、`IllegalPathComponent`、
  `EscapesOutputRoot`、`MissingFileId`（`Display` 中文文案沿用旧版两处错误）。

### `.strm` 内容、URL 与冲突规划

| 旧版位置 | 新纯函数/类型 |
| --- | --- |
| `base_url` 默认与 `rstrip("/")` L380/L1358 | `default_base_url(local_ip)`、`normalize_base_url(raw)`、`resolve_base_url(saved, local_ip)` |
| `urllib.parse.quote(v, safe="")` L1385-1386 | `percent_encode_url_component(value)` |
| `urllib.parse.unquote`（流请求解析）L11972 | `percent_decode_url_component(value)` |
| `stream_url = f"{base}/strm/{enc_fid}/{enc_name}{proxy_q}"` L1387 | `build_stream_url(base_url, file_id, file_name, use_proxy)` |
| 路由 `parts[2]` + query `fileId` 回退 L11964-11978 | `file_id_from_strm_request(path, query_file_id)` |
| `proxy in ("1","true") or use_proxy` L11977 | `resolve_use_proxy(query_proxy, config_use_proxy)` |
| 写入内容 `stream_url + "\n"` L1404 | `strm_content(stream_url)` |
| `old_content == stream_url` / `overwrite` 分支 L1394-1415 | `decide_strm_write(existing, stream_url, overwrite) -> StrmWriteAction` |
| `strm_path_owners` + `expected_strm_set` L1369-1382/L1523 | `StrmPathPlanner::{plan, owners, expected_keys, is_expected}`、`PlannedStrm` |

`StrmPathPlanner` 保留旧版冲突规则：先 `sanitize_fs_name(file_name)`，
`splitext` 取 `stem`，生成 `stem.strm`；若该路径已归其他 `fileId`，只重试一次
`stem_<ext>.strm`（`ext` 为 raw 扩展名去前导点并小写，空则 `alt`）。
`build_stream_url` 对 `file_id` 和**原始** `file_name` 做 quote；
目录扫描时旧版先 `.strip()` 文件名再传入，`single_file` 分支不 strip（调用方决定）。

### 后续接入调用顺序（建议）

1. 配置加载/保存：`resolve_config_output_dir` / `default_output_dir`、
   `normalize_output_dir`、`resolve_base_url`。
2. 同步入口：`normalize_task_output_dir`、`resolve_start_local_dir`（或 `checked_start_local_dir`）、
   `initial_rel_display`；批量删除前 `validate_strm_output_dir`。
3. 递归扫描：对每个条目先 `python_strip(fileName)`，跳过空 `fileName`/`fileId`；
   `is_folder_res_type` 判目录，`is_skipped_cloud_folder` 跳过 `保险箱`；
   子目录用 `next_rel_display` + `next_local_dir`（或 `checked_child_dir`）。
4. 文件分发：`classify_strm_entry` 判 `Video`/`Subtitle`/`Metadata`/`Ignore`。
   - Video：`planner.plan(...)` 得 `PlannedStrm`，读旧内容（失败按 `Some("")`）后
     `decide_strm_write` 决定创建/更新/跳过；写 `strm_content(&stream_url)`；
     调用方负责 `makedirs`/`fix_permissions`/计数与日志。
   - Subtitle/Metadata：调用方用清洗后的名字做已存在非空检查、下载直链、写文件和 30/20 MiB 上限判定
     （上限常量与分类已提供；下载/网络不在本模块）。
5. 孤儿清理：仅当非 `single_file`、未 `keep_root_folder`、扫描无错误时，遍历输出目录，
   对 `is_strm_file_name` 文件用 `planner.is_expected(path)` 判断是否删除
   （`path_key` 与平台大小写配置保持一致）。
6. 302/代理网关：`file_id_from_strm_request` + `resolve_use_proxy`；随后取直链、302/代理转发留在宿主。
7. 本地上传扫描忽略规则：`is_ignored_entry`；云添加包装目录：`sanitize_cloud_folder_name`。

### CLI 基线核对

封存 `a422a06:cli.py` 八命令为：无命令或 `server`（Web 宿主）、`list`、`download`、
`magnet`、`torrent`、`tasks`、`upload`、`mkdir`。**旧 CLI 没有 STRM 命令**，
因此本次不新增/臆造任何 CLI 参数或行为；未来 CLI 若暴露 STRM 同步，应复用上表纯函数，
网络、登录上下文、任务取消与退出码映射仍由宿主层补齐。

## 2. 旧版不确定行为与差异记录

1. `sanitize_fs_name` 文档称“Windows 安全”，实际只替换 `/ \ : NUL`，
   保留 `* ? " < > |`、控制字符、`CON` 等保留名和精确的 `.`/`..`。
2. `sanitize_fs_name` 的 `.strip()` 是 Python Unicode 空白（含 `\u3000`、`\x1c-\x1f`、`\x85`），
   不含 BOM `\ufeff` 与零宽空格 `\u200b`；`sanitize_cloud_folder_name` 只去 ASCII 空格/点。
3. `sanitize_cloud_folder_name` 不替换 NUL，且 120 码点截断在去两端空格/点之后，
   截断后可能留下新的尾部 `.`（如第 120 位恰为 `.`）或代理对边界由宿主语言处理。
4. `is_ignored_entry(" ")` 为 `false`（`strip` 后空串不在集合），而 `""` 为 `true`；
   旧版只在本地 NAS 文件夹上传扫描调用忽略规则，**STRM 云盘扫描不调用**，
   所以云端的 `@eaDir`、`.DS_Store` 等仍会被扫描（仅跳过 `保险箱` 与空名/空 id）。
5. 目录扫描对 `fileName` 做 `.strip()`；`single_file` 分支不做，导致 `.strm` 内 URL
   可能编码首尾空格（parity 场景 `single-file-untrimmed` 已记录）。
6. 旧版路径映射无越界保护：`sanitize_fs_name("..") == ".."`，目录名 `..` 会让
   `next_local_dir("/vol1/1000/strm", "..")` 得到 `/vol1/1000/strm/..` 并可能写到输出根之外；
   `.` 同理。旧版仅批量删除有 `/volN` 校验。本模块保留旧函数语义并另提供 `checked_*` 防护。
7. 批量删除卷保护 `parts[0][3:].isdigit()` 为 Python `str.isdigit()`：
   接受 `/vol١/...` 等 Unicode 数字，拒绝大写 `Vol1`，接受 `//vol2/...` 与反斜杠在 abspath 后转换
   （`/vol1\1000\a` 在 Linux 下通过），且 `abspath` 依赖进程 cwd：相对路径可能因 cwd 深潜到 `/volN`
   而意外通过；纯函数 `validate_strm_output_dir` 因此只接受以 `/` 开头的绝对路径，相对路径一律拒绝
   （`NotStorageVolume`，错误详情不再带未知 cwd 前缀）。Unicode 方面 Rust `char::is_numeric()`
   还接受罗马数字/分数类（Python `isdigit()` 拒绝），属已知轻微差异。
8. `os.path.splitext` / `normcase` 依赖宿主：旧版部署在 Linux NAS（POSIX、区分大小写）；
   若在 Windows 运行旧代码，`normcase` 会小写并转换分隔符，同名异大小写视频会被判定冲突。
   本模块默认 POSIX 键，`StrmPathPlanner::with_case_insensitive_keys(true)` /
   `normalize_path_key(path, true)` 可复现 Windows 行为。`split_extension` 固定 POSIX 语义，
   反斜杠视为普通字符（清洗后本就不应存在）。
9. 冲突重命名只重试一次：同目录第三个同 stem 文件会复用 `stem_<ext>.strm` 并覆盖
   owners 映射，可能覆盖第二个文件（parity 场景 `nested-conflicts-sanitize` 中
   `Dup.mkv`/`Dup.MKV`/`Dup.Mkv` 最终只留 `Dup.strm` 与内容属于 `g3` 的 `Dup_mkv.strm`，
   状态 `created=6 updated=1`）。
10. `clean_orphans` 在 `single_file` 或 `keep_root_folder` 时被强制关闭；扫描任意目录
    `list_all_files` 失败时整次跳过孤儿清理。`keep_root_folder` 取
    `cloud_folder_path.split("/")[-1].strip()`，尾斜杠会得到空段而回退到基础目录；
    `"全部文件"` 不建根目录。
11. `base_out_dir = (...).rstrip("/\\").replace("\\","/")` 会把 `"/"` 变成 `""`，
    旧版随后 `os.makedirs("")` 失败；本模块 `normalize_task_output_dir("/") == ""` 保持该结果，
    `checked_*` 对空根返回 `EmptyOutputDir`。
12. URL：`quote(safe="")` 仅保留 `A-Za-z0-9_.-~`，UTF-8 百分号大写；`base_url` 只
    `rstrip("/")` 不去空白（配置 `base_url` 为 `" "` 时旧版也保留 `" "`）。路由仅对
    以 `/strm/` 开头的路径取 `split("/")[2]`，`unquote` 后 strip，否则/为空时回退 query `fileId`；
    `proxy=1` 仅精确匹配 `"1"`/`"true"`（小写）或配置开启。
13. `.strm` 旧内容比较用 `read().strip()`，因此尾部空白/换行差异会被忽略；读取异常按 `""` 处理：
    `overwrite=true` 时判 `Updated`，否则 `Skipped`；新建/更新内容均带单个结尾 `\n`。
    文件权限 `fix_permissions`、原子写入、并发写保护不本模块范围。
14. `default_output_dir` 使用 POSIX join 再 `replace("\\","/")`；Windows 旧版
    `os.path.join` 对尾反斜杠输入可能与 POSIX join 不同（本模块按 NAS Linux 语义）。
15. 词法越界检查不解析符号链接；真实符号链接逃逸需宿主在写入前 `canonicalize` 复核。

## 3. 验证记录（隔离临时目录，未访问真实云/NAS）

复现命令（仓库根）：

```sh
python src/strm/legacy_parity.py
python src/strm/legacy_parity.py --negative-controls
```

临时 crate 方式与 C7/C8 相同：新建零依赖 edition 2024 crate，`src/lib.rs` 写
`pub mod strm;`，复制 `src/strm/mod.rs` 与 `tests.rs` 到 `src/strm/` 后执行
`cargo fmt --check`、`cargo clippy --offline --all-targets -- -D warnings`、
`cargo test --offline`。

- 模块自测：`cargo test` **17/17 通过**；`clippy -D warnings` 通过；`cargo fmt` 通过。D6 接入根 `src/lib.rs` 后，根 `cargo test` 会编译并执行这 17 项（库测试合计 62 项）。
  覆盖空路径、特殊字符、Unicode 空白/全角空格/零宽字符、BOM、emoji 截断、
  POSIX/Windows 路径形态、`.`/`..` 越界、大小写冲突、URL 编解码、
  `.strm` 写/跳过/更新、冲突三次覆盖、词法 normpath、`/volN` 卷保护。
- 旧版对照：直接从 git 提取 `a422a06:guangyapan/web_server.py` 的真实
  `sanitize_fs_name`、`is_ignored_entry`、`_sanitize_cloud_folder_name`、
  `start_strm_sync_task` 及 `clear_generated_strm_files` 校验段；假客户端在临时目录
  执行真实扫描/写入逻辑，与 Rust 纯函数模拟逐行比对：
  - `PURE_CASES OK=205/205`
  - 8 个同步场景全部一致：`nested-conflicts-sanitize`（含同名异后缀、第三次覆盖、
    `剧集:2024` 清洗、跳过保险箱）、`overwrite-skip-clean`、`overwrite-true-and-clean`、
    `keep-root-folder`、`single-file-untrimmed`（proxy URL 与首尾空格）、
    `aux-size-caps`（30 MiB / 20 MiB 边界及 `.strm`/保险箱忽略）、
    `ignore-rules-not-applied-to-cloud-scan`、`empty-folder-and-missing-fields`。
  - `PARITY OK`
- 注错验证（临时副本改坏实现后要求 `cargo test` 失败）：
  - `sanitize_replaces_less`（漏替换 `\`/`:`/NUL）被捕获；
  - `subtitle_cap_off_by_one`（字幕上限减 1 字节）被捕获；
  - `url_drops_proxy`（丢弃 `?proxy=1`）被捕获；
  - `planner_no_collision_retry`（禁用冲突重命名）被捕获；
  - `volume_guard_skips_digit_check`（去掉 `/volN` 数字校验）被捕获；
  - `NEGATIVE_CONTROLS OK`。
- 旧版路径穿越实证：`next_local_dir("/vol1/1000/strm", "..")` 旧版与兼容函数均返回
  `/vol1/1000/strm/..`（`is_within_root` 判定越界）；`checked_child_dir` 返回
  `IllegalPathComponent`，正常目录名映射结果与旧版一致。
- 未验项：
  - 已接入 `src/lib.rs`（库宿主），但仍未接入 `/api/strm/*`、`/strm/*` 网关、CLI 或 FPK；
  - 未验证真实 NAS 权限（`fix_permissions`）、磁盘满/IO 异常、并发同路径写入、
    符号链接与挂载点逃逸、真实云字段缺失/异常类型（`fileSize` 非整数字符串等旧版会抛异常）；
  - 旧版在 Windows 宿主上的实际运行行为未复现（对照基于 POSIX 参考实现 + 显式 Windows 键测试）；
  - Python `isdigit()` 与 Rust `is_numeric()` 对罗马数字/分数的差异未逐码点穷举；
  - 网络直链缓存 TTL、302/代理转发、`detect_local_ip` 探测与云端 API 均不在本模块且未验证。
---

## 4. D19 STRM/version HTTP 路由接线（`src/strm_routes.rs`、`src/version_routes.rs`）

基线 `origin/main=429a8b4`，对照封存 `a422a06:guangyapan/web_server.py` 的
`/api/strm/*`、`/strm/*`、`/api/strm/stream` 与 `/api/version/check`。
本次只新增宿主 HTTP 接线与自测/文档：复用 `guangyapan_hash::strm` 纯函数、
D17 `CloudClient`/`cloud_client` 传输与 `trusted_download_url`、D3 `LogStore`
（改为 `Arc` 内部共享以便 `/api/logs?category=strm` 读取同一日志源），未修改旧版
`guangyapan/`、归档、其他分支、CI 或既有裁判断言；未推送、未访问真实云/NAS/CDN。

### 路由与契约

| 路由 | 认证 | 行为 |
| --- | --- | --- |
| `GET /api/strm/config`、`GET /api/strm/status` | Web 会话 | 返回 `{config, detected_ip, cache_count, total_hits, status}`；`config` 固定 12 键（`enabled` 默认 false：新配置初始关闭，缺失或非布尔 `true` 按关闭处理，显式 `enabled: true` 保持开启；`base_url` 空时回退 `http://<detect_local_ip()>:<当前实际端口>`（D46/G-02：真实局域网 IP + 运行端口；未识别到时才回落 `127.0.0.1` 与 legacy 8998；旧写死 `http://127.0.0.1:8998` 已修复）、`output_dir` 空时回退 `<download_dir>/STRM影视库`、`cloud_folder_path` 回退 `全部文件`） |
| `POST /api/strm/config` | Web 会话 | 子集更新、`base_url` 去尾 `/`、`output_dir` 规范化并创建目录、`schedule_interval_min` 负值钳制 0、持久化到 `config.json.strm_config`；`enabled=false` 同时取消运行中同步 |
| `POST /api/strm/sync` | Web 会话 | 关闭返回 200 `{started:false,error:"…已关闭…"}`；运行中拒绝；否则启动后台扫描，返回 `taskId` 与状态 |
| `POST /api/strm/cancel` | Web 会话 | 置取消标记，运行中状态改 `cancelled`，返回 `{"success": true}` |
| `POST /api/strm/clear-cache` | Web 会话 | 清空直链缓存并返回清空前的条目数 |
| `POST /api/strm/clear-files` | Web 会话 | 仅当 `output_dir` 通过 `/volN/...` 卷校验时递归删除 `*.strm`（不跟随符号链接）；否则 400 `ok=false` 且零删除 |
| `GET/HEAD /strm/{...}`、`/api/strm/stream` | 无（旧版网关语义） | 关闭时 403（GET JSON、HEAD 空体，均带 `Access-Control-Allow-Origin: *`）；缺 `fileId` 400；302 `Location` 直链（`Cache-Control: no-cache`）；解析失败记录 `ERROR` `strm` 日志并 502 |
| `GET/HEAD /strm/...?...proxy=1` 或配置 `use_proxy=true` | 无 | 经隔离 HTTP 客户端代理上游，透传 `Range`（206）、`Content-Type/Length/Range/Accept-Ranges/ETag/Last-Modified`、上游 4xx 空体（如 416）、HEAD 空体；上游请求仅允许 `trusted_download_url` 通过的回环 HTTP 测试端口或云/CDN HTTPS 域名 |
| `OPTIONS /strm/...`、`/api/strm/stream` | 无 | 200 空体，返回旧版 `Allow-Methods`/`Allow-Headers` 并带 CORS `*` |
| `GET /api/version/check` | Web 会话 | `force=1/true` 强制刷新；成功缓存 300s、失败缓存 15s；字段映射 `tag_name`（去前导 `v`）、`html_url`、`name`、`body`、`published_at`；失败保留当前版本并附旧版 `error_hint` |

### 安全差异（不复制旧版缺陷）

1. **路径越界**：目录映射用 `checked_start_local_dir`/`checked_child_dir`/`checked_local_join`，
   拒绝 `.`/`..` 与词法越界；每次写入前对目录做 `canonicalize` 并确认仍在输出根内，
   目标为符号链接时拒绝写入（旧版会跟随）。
2. **直链来源校验**：302/代理/附属文件下载均先过 `trusted_download_url`（仅允许云/CDN
   白名单 HTTPS 域名或显式回环 HTTP 测试端口，拒绝凭据、任意 IP/域名）。
3. **GitHub 版本检查**：目标 URL 固定为 `api.github.com` 公开常量，无调用方 URL 参数；
   只走显式 `HTTPS_PROXY`（失败不降级直连）、禁用重定向与重试、4s 超时；可通过
   回环代理 + 私有 CA（`SSL_CERT_FILE`）完整隔离模拟。
4. **云不可用/未配置**：`CloudClient::from_env` 不可用或目录扫描全部失败且无产物时同步状态
   落 `failed` 并写 `error`/ERROR 日志；不伪造成功。

### 自测与结果（本地隔离，未访问真实云/NAS）

新增 Rust 自测（`cargo test --offline`，二进制测试合计 74 项通过）：

- `web::strm_routes::tests::strm_config_routes_defaults_merge_disable_and_volume_guard`
- `web::strm_routes::tests::strm_gateway_missing_file_id_and_helpers_guard_escape`
- `web::strm_routes::tests::strm_helpers_map_write_actions_and_reject_symlink_aux_target`
- `web::version_routes::tests::version_compare_and_release_mapping_follow_legacy_fields`
- `web::version_routes::tests::loopback_proxy_helper_accepts_only_loopback_http`

外部裁判（回环假云/黑跳代理，Rust 二进制为目标）：

```sh
cargo build --offline --bin guangyapan-rs
REMAINING_TARGET_EXE="$PWD/target/debug/guangyapan-rs.exe" REMAINING_TARGET_ARGS="" \
  python -m unittest -v tests.remaining_parity.test_strm_contract \
  tests.remaining_parity.test_version_upload_contract.VersionUploadParityTest.test_HTTP_18_version_check_update_fields_and_force_cache \
  tests.remaining_parity.test_version_upload_contract.VersionUploadParityTest.test_HTTP_18_version_check_offline_error_and_failure_cache
LOCAL_WEB_TARGET_EXE="$PWD/target/debug/guangyapan-rs.exe" LOCAL_WEB_TARGET_ARGS="" \
  python -m unittest -v tests.local_web_parity.test_strm_local.StrmLocalHttpParityTest
```

- D5 STRM（4 用例）+ HTTP-18（2 用例）：**6/6 通过**。
- D9 本地 STRM HTTP（2 用例）：**2/2 通过**；D9 其余 404 断言对应端点现已接线。
- `cargo fmt --check`、`cargo clippy --offline --all-targets -- -D warnings`、`cargo test --offline` 均通过。
- 注错验证：临时去掉 `/api/strm/config` 的 `enabled` 默认值与版本 `has_update` 比较后，
  对应 Rust 自测失败；还原后复绿（详见交付记录）。

### 实际未验

1. 真实云账号下载直链、真实 CDN HTTPS/Range 大文件代理（仅验证回环 Range 上游与假云）。
2. 真实 GitHub API/企业代理/私有仓库；仅验证回环假 released 响应与黑跳代理由失败路径。
3. 真实 fnOS `/volN` 权限与 `clear-files` 成功删除路径（非 `/volN` 拒绝已验）。
4. 后台定时同步/离线完成联动调度（旧版 `_strm_background_scheduler` 轮询与
   `check_offline_tasks_for_strm` 未接入；仅手动 `/api/strm/sync` 与取消）。
5. POSIX 原生符号链接越界（Windows 本机以目录联接/词法用例与 `canonicalize` 检查覆盖，
   未在 Linux 实机建符号链接复测）、并发同步/取消竞态、大目录压力。

---

## 5. D22 STRM/离线任务后台定时调度接线（`src/strm_routes.rs`、`src/web.rs`、`src/cloud/routes.rs`）

基线 `origin/main=606d9a5`，只读封存 `a422a06`。本次只改 STRM/后台调度相关源码与
自测/文档（`src/strm_routes.rs`、`src/web.rs`、`src/cloud/routes.rs`、本 README），
未改旧版/归档/其他分支/CI/既有裁判断言，未推送、未访问真实云或 NAS。

### 旧版自动调度语义核对（`a422a06:guangyapan/web_server.py`）

旧版确实存在后台自动调度，不是本次臆造：

- `__init__` L375-437：`strm_config` 含 `auto_sync_offline`（默认 true）、
  `schedule_interval_min`（默认 0）；保存 `strm_sync_lock`、`strm_cancel_flag`；
  初始化 `_seen_completed_offline_ids = None`、`_last_scheduled_sync_ts = time.time()`、
  `_last_offline_poll_ts = 0.0`、`_recent_offline_submit_ts = 0.0`，并启动守护线程
  `_strm_background_scheduler`（L437）。
- `_strm_background_scheduler` L1580-1606：每 30 秒醒来；STRM 关闭时直接 continue；
  - 有账号（旧版判 `self.client.access_token`）且 `auto_sync_offline` 为真时轮询云任务：
    最近 1200 秒内有离线提交则间隔 30 秒，否则 90 秒；`list_cloud_tasks(page=0, page_size=50)`；
    异常整体 `except: pass`。
  - `schedule_interval_min > 0` 且无运行中同步时，若
    `now - _last_scheduled_sync_ts >= interval_min * 60`，先更新 `_last_scheduled_sync_ts`
    再调用 `start_strm_sync_task(reason="定时自动同步 (每 N 分钟)")`。
- `check_offline_tasks_for_strm` L1553-1578：STRM 关闭直接返回；遍历任务，凡
  `taskId` 非空且 `status == 2` 或 `fileId` 为真视为完成；`_seen_completed_offline_ids`
  为 `None` 时首次只建立基线不触发；之后只对新增完成项触发，若
  `auto_sync_offline` 且未运行且有账号，则以 `reason="离线下载完成联动 (<首个完成文件名>)"`
  启动整库同步（旧的基线/已见集合只在内存中，重启即重新基线）。
- `start_strm_sync_task` L1313-1550：关闭时返回 `started:false` 与关闭错误；`strm_sync_lock`
  下若已 `running` 则拒绝并返回运行中错误；接受后清零取消标记、重置计数与日志并开线程；
  线程 `finally` L1545-1549 将 `running=false`、写 `finishTime` 并更新 `_last_scheduled_sync_ts`
  （任何原因的手动/定时同步结束都会重置定时器）。
- `save_strm_config` L1195-1200：关闭 STRM 时调用 `cancel_strm_sync()`；
  `schedule_interval_min` 取 `max(0, int(...))`。
- 手动触发联动：`/api/cloud-add/tasks` L12220-12231 取到列表后更新
  `_last_offline_poll_ts` 并调用 `check_offline_tasks_for_strm`；磁链提交（L12926）、
  种子提交（L13011）、重试（L13048）成功时更新 `_recent_offline_submit_ts`。

### 新实现

- `StrmRuntime` 增加可注入时间源 `Clock`（生产默认 `SystemTime` epoch 秒）与
  `Mutex<SchedulerState>`；`StrmRuntime::new` 行为不变，`with_clock` 供隔离测试。
- 调度状态（`SchedulerState`）纯粹、可单测：`last_scheduled_sync_at`（构造时=now，重启等满
  一个间隔）、`last_offline_poll_at=0`（首个 tick 立即轮询）、`recent_offline_submit_at=0`、
  `seen_completed_offline_ids=None`（首个成功轮询只建立基线）、`last_offline_poll_error`（日志去重）。
- `plan_tick` 复刻旧版判定：关闭时不改变任何状态；轮询间隔 30 秒（20 分钟内提交）/90 秒；
  定时到期条件 `interval_min > 0 && 有账号 && !running && now - last_scheduled >= interval*60`。
  运行中不消耗定时槽位（旧版条件同样不更新 `_last_scheduled_sync_ts`）。
- `start_strm_sync_task` 的互斥/校验被提取为 `try_start_sync`，手动 `POST /api/strm/sync`
  与后台定时/离线联动共用同一把状态锁，返回 `Started`/`Disabled`/`AlreadyRunning`；
  接受启动时清零 `cancelled`；响应 JSON 形状保持 D19 契约不变。
- `run_sync` 结束（成功/取消/失败）统一写 `running=false`、`finishTime` 并调用
  `note_sync_finished`，定时器从结束时刻重新计时（与旧版 `finally` 一致）。
- 后台循环 `spawn_scheduler` 由 `web::routes` 在创建 `StrmRuntime` 后以弱引用启动，每 30 秒
  调用 `scheduler_tick`；`/api/cloud-add/tasks` 与磁链/种子/重试路由通过
  `on_manual_cloud_tasks` / `note_offline_submit` 接入同一运行时。
- 定时/联动启动均调用同一个 `try_start_sync`，因此手动与自动、定时与离线联动之间
  天然互斥、同一间隔/同一完成项不重复触发（幂等）。
- 诚实的失败：未配置账号时调度器不轮询、不启动（旧版语义）；有账号但缺
  `HTTPS_PROXY`/`SSL_CERT_FILE` 或云端失败时，轮询记录 `WARN` 日志、不建立基线、
  不伪造状态；定时同步真正启动后走 `CloudClient`，失败时状态落 `failed` 并带非空
  `error` 与 ERROR 日志，不会误标 `completed`。
- 取消：`POST /api/strm/cancel` / 关闭配置仍通过 `cancelled` 标记取消运行中的同步；
  取消运行期间调度 tick 不会另起并发同步，取消结束后下一次定时从整间隔重新等待。

### 与旧版的已知差异

1. 账号判定沿用 D17 `cloud_routes::has_account`（`access_token` 或 `refresh_token` 任一非空）；
   旧版只判 `access_token`。仅剩 refresh 令牌的会话也会轮询/定时。
2. 旧版调度器 `except: pass` 吞掉轮询异常；新版对轮询错误写去重后的 `WARN`（`strm` 日志），
   仍不改变同步状态、不建立基线；成功轮询后清除错误记忆。
3. 旧版在提交磁力时仅当返回 `data.taskId` 为真才记录提交时间，种子/重试成功即记录；
   新版一致。`/api/cloud-add/tasks` 无论开关是否开启都记录轮询时间，关闭时 `observe` 不更新
   （旧版 `check_offline_tasks_for_strm` 首行即返回），`auto_sync_offline=false` 时仍建立
   基线但不触发（与旧版一致）。
4. 轮询 `page_size=50` 与旧版一致；手动 `/api/cloud-add/tasks` 保留原 D17 的 `page_size=100`。
5. 调度器状态仍在内存中，不持久化（旧版亦无持久化）：重启后重新建立离线基线、定时器从
   启动时刻等满间隔。测试通过 `with_clock` 注入临时时钟，不依赖真实睡眠。

### 自测与结果（本地隔离，未访问真实云/NAS）

新增 7 项 Rust 自测（`src/strm_routes.rs`，共 83 项二进制测试通过）：

- `strm_scheduler_plan_matches_legacy_interval_poll_gap_and_disabled`：定时到期/未到期、
  运行中不消耗槽位、30 秒/90 秒轮询间隔、关闭与无账号完全不动作。
- `strm_scheduler_offline_completion_baseline_dedup_and_restart`：首次基线不触发、
  `status==2` 与 `fileId` 完成判定、缺失 `fileName` 回退 `taskId`、去重、重启重新基线且等满间隔。
- `strm_scheduler_tick_is_inert_without_account_and_fails_honestly_when_due`：空配置保持
  `idle`；有账号到期后启动一次并在隔离传输下诚实落 `failed`/非空 `error`，同间隔不重触发。
- `strm_scheduler_manual_and_timed_starts_share_one_mutex_slot`：运行中阻塞定时、
  手动/定时共享互斥（第二次 `AlreadyRunning`）、取消标记不阻塞下次已接受启动。
- `strm_scheduler_cancel_route_blocks_tick_and_waits_next_interval`：`/api/strm/cancel`
  置 `cancelled`、运行中不允许并发 tick、结束后下一槽位等满整间隔。
- `strm_scheduler_offline_poll_failure_is_reported_without_fake_completion`：无回环代理时
  轮询失败被报告、不建立基线、不伪造完成、不推进 poll 时间为下次轮询抑制。
- `strm_scheduler_manual_cloud_tasks_hook_baselines_then_triggers_linkage`：
  `/api/cloud-add/tasks` 路径首次基线、新完成触发 `离线下载完成联动 (New.mkv)`、
  重复列表不重复启动、`auto_sync_offline=false` 只记录不触发。

回归与验证命令（仓库根）：

```sh
cargo fmt --all -- --check
cargo clippy --offline --all-targets -- -D warnings
cargo test --offline
cargo build --offline --bin guangyapan-rs
REMAINING_TARGET_EXE="$PWD/target/debug/guangyapan-rs.exe" REMAINING_TARGET_ARGS="" \
  python -m unittest -v tests.remaining_parity.test_strm_contract \
  tests.remaining_parity.test_cloud_file_offline_contract
LOCAL_WEB_TARGET_EXE="$PWD/target/debug/guangyapan-rs.exe" LOCAL_WEB_TARGET_ARGS="" \
  python -m unittest -v tests.local_web_parity.test_strm_local.StrmLocalHttpParityTest
```

- `cargo fmt --check`、`cargo clippy --offline --all-targets -- -D warnings`、`cargo test --offline`
  均通过（库测试 88 项、二进制测试 83 项）。
- D5 回归：STRM 4 用例 + 云文件/离线任务 4 用例（含 `/api/cloud-add/tasks`）**8/8 通过**；
  D19/D9 本地 STRM HTTP **2/2 通过**。
- 注错验证（临时改坏实现后要求对应自测失败，已还原）：定时边界 `>=` 改 `>` 被
  `strm_scheduler_plan_...` 捕获；删除首次基线（`None` 改 `Some(empty)`）被
  `strm_scheduler_offline_completion_...` 捕获。

### 实际未验

1. 真实云账号下离线任务轮询、真实任务 `status`/`fileId` 字段与离线完成联动整链路。
2. 真实 NAS 进程跨多分钟的 30 秒后台循环/定时自动同步实际执行、真实重启后的基线行为。
3. 真实网络在途同步的取消竞态、并发手动/定时 HTTP 请求竞态、大影视库长时间同步。
4. 真实云配置缺失时的用户侧日志展示效果（仅验证隔离传输失败与状态诚实）。

---

## 6. 1.3.21 STRM 默认关闭

- 新安装写入的 `strm_config.enabled` 为 `false`；读取配置时 `enabled` 缺失、为空或非布尔 `true` 一律按关闭处理，显式 `enabled: true` 保持开启，不会被强制关闭。
- `GET /api/strm/config` 在缺失时返回 `enabled: false`；关闭状态下 `/strm/...` 与 `/api/strm/stream` 保持既有 403 语义；手动同步、定时同步与离线下载完成联动均以 `enabled` 为 `true` 为门，关闭时不启动同步。
- `POST /api/strm/config` 仅在显式提交布尔 `true` 时开启并持久化；保存其他字段不会关闭已开启的开关；提交 `false` 会取消运行中的同步，但不会删除已生成的 `.strm` 文件，重新打开开关后恢复服务。
- 前端以 `cfg.enabled === true` 判断开启，缺失或非 `true` 时渲染为已关闭、开关关闭并显示禁用提示；开关保存失败时回滚界面状态；保存成功后立即应用并持久化。
- 内嵌页面长度与 SHA-256 断言同步更新；界面脚本测试覆盖缺失/非布尔/显式 `true` 与保存回滚；接口对照测试在 Rust 目标下断言默认关闭，旧版对照目标保持原有基线断言。
