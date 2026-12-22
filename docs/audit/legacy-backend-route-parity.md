# D43 · 旧版 Python 后端路由 vs Rust 完整对照审计（只读审计报告）

- 审计分支：`cruz0407/d43-route-parity`（先基于 `origin/main` = `904837b` 新建并完成逐路由核对；审计期间 `origin/main` 前进到 `88c5a25`（合入 D41 `b962fde` + D42 `88c5a25`），本分支已 rebase 到 `88c5a25` 并对受影响的 D41/D42 文件做增量复核）。
- 旧版封存基线：`a422a06`（`archive/python-v1.2.19`，`guangyapan/web_server.py` 13498 行、`guangyapan/client.py` 1345 行、`guangyapan/integration.py` 1109 行、`guangyapan/downloader.py`）。
- Rust 基线：`origin/main` @ `88c5a25`（`src/**`；逐路由行为核对基准为 `904837b`，D41/D42 合入带来的差异已增量复核并核销 G-03 主缺口）。
- 审计期间已合入 `origin/main`（只做标注，**不重复报为缺口**）：
  - D41 `6271881` → 合入提交 `b962fde`：`fix(ui)` 短信手机号输入框样式、STRM 关闭态入口显隐与动态端口（`assets/web/index.html`、`src/static_assets.rs`、`tests/ui_parity/…`）。
  - D42 `a73176c` → 合入提交 `88c5a25`：`fix(download)` 批量下载文件夹递归展开（`src/transfer_routes.rs`、`src/transfer_exec/*`、`src/transfer_host.rs`、`src/web.rs`）。
- 边界：本任务**只读审计**，仅新增本报告；未改业务代码/旧版/归档/CI/断言，未推送、未发布、未访问真实云/NAS，未运行 `deploy_to_nas.py`。
- 证据约定：`web_server.py:1234` 指 `a422a06:guangyapan/web_server.py` 行号；`src/….rs:1234` 指 `904837b` 行号。凡代码可直接判定的写入结论，无法确认的写入 §9「未知 / 未验证」。

---

## 1. 结论摘要与统计

### 1.1 路由总量（按「HTTP 方法 + 路径模式」计）

| 方法 | 旧版 Python（a422a06） | Rust（904837b） | 双向差集 |
| --- | ---: | ---: | ---: |
| GET | 32 | 32 | 0 / 0 |
| POST | 48 | 48 | 0 / 0 |
| **合计** | **80** | **80** | **0 / 0** |

补充：
- Rust 另注册 `GET /strm/{*rest}`（`src/strm_routes.rs:276`）只是 axum 对旧版前缀匹配 `path.startswith("/strm/")`（`web_server.py:12161,12028`）的结构性拆分，不构成新增能力；`/strm/` 与 `/api/strm/stream` 两侧均有。
- 前端 `assets/web/index.html` 的 59 个 `fetch(...)` 目标与旧版内嵌 `HTML_PAGE` 的 59 个完全一致（脚本提取，差集为空）。
- 无「旧版有 Rust 缺」路由，也无「Rust 新增业务路由」（除 axum 结构拆分的 `{*rest}`）。
- 无 `b9_probe`/测试内路由计入（已排除）。
- 增量复核（`88c5a25`）：路由集合与 `904837b` 相同（D41/D42 只改实现与测试，未新增/删除路由）；G-03 主缺口已由 D42 关闭；G-01/G-02/G-04/G-05 在 `88c5a25` 上复核仍存在；D41 前端已改为窗口来源推导端口（`assets/web/index.html` 3 处 `getCurrentWebAccessInfo`），但后端 G-02 未修。

### 1.2 差异统计（本报告登记的代码可证实差异）

| 严重级别 | 数量 | 说明 |
| --- | ---: | --- |
| P0（核心链路中断 / 数据损坏 / 鉴权绕过） | 0 | 未发现 |
| P1（用户可见功能缺失或真机易踩坑） | 4 | G-01、G-02、G-04、G-05（G-05 真机影响未验，见 §9）；原 P1 G-03 已由 D42（`88c5a25`）核销，残留见 G-03R |
| P2（字段/状态码/边界/协议差异） | 21 | G-06…G-19、G-21…G-23、G-25…G-27、G-03R（含 G-19 已批准收紧，仅确认仍存在、不重复报） |
| 审计期间已合入（不重复报） | 2 | D41 `b962fde`、D42 `88c5a25`（原记为待合入，现核销 G-03 主缺口） |
| 已对齐/已批准差异（不重复报） | 见 §7 | D30、D32、D40 已处理项 |

> 路由级「有/无」已 100% 对齐；本报告的差异全部属于**同一路由的请求解析、状态码、响应字段、默认值、校验或副作用**上的不一致。

### 1.3 优先修复 Top（建议顺序）

1. **G-01 默认下载目录未做 fnOS 卷/用户空间探测** → 新装/未配置时 `download_dir`、STRM 输出目录、下载默认目标全部偏离旧版（旧版 `/volN/<uid>/光鸭网盘`，Rust `$HOME/Downloads/光鸭网盘`）。
2. **G-02 STRM `detected_ip` 与默认 `base_url` 恒为 `127.0.0.1:8998`** → 用户未显式配置时生成的 `.strm` 内 URL 指向 127.0.0.1（D41 只修了前端显示/占位符，未改后端字段与写入的 URL）。
3. **G-04 `/api/transfers/clear-completed` 只清 `completed`** → `failed` / `cancelled` 历史记录清不掉（旧版清三种）。
4. **G-05 缺少旧版 `fix_permissions`（chown uid/1001 + chmod 775/664）** → `/api/fs/mkdir`、下载目录、STRM 输出目录在 fnOS 上的属主/权限可能不符合 SMB/用户预期（真机影响未验证）。
5. ~~**G-03 `/api/batch-download-task` 文件夹/Rust 响应字段**~~ → **已核销**：D42（`88c5a25`）已支持 `resType=2` 递归展开、`保险箱` 跳过、`expandingFolders`、后台展开。仅残留校验/冲突策略细节（G-03R，P2）。

---

## 2. 核对方法（可复现）

```bash
git fetch origin
git rev-parse origin/main                    # 88c5a25（逐路由基准 904837b；若再变化需重跑）
git show a422a06:guangyapan/web_server.py > /tmp/web_server.py
git show a422a06:guangyapan/client.py     > /tmp/client.py
git show a422a06:guangyapan/integration.py> /tmp/integration.py
# 1) 旧版路由：解析 do_GET/do_POST 中 path == / in / startswith 的字面量
# 2) Rust 路由：抓取 src/**/*.rs 的 .route("…", get(...)/post(...))
# 3) 前端：提取两侧 HTML 的 fetch(<literal>) 目标（59 对 59）
```

提取脚本要点（只读，未入库）：
- Python：按 `^    def do_(GET|POST|HEAD|OPTIONS)` 切段，再匹配 `path\s*(==|in|\.startswith)` 行里的 `"(/…)"` 字面量（跳过 `def parse_version`、`def _file_prog` 等嵌套 `def` 干扰）。
- Rust：正则 `.route\(\s*"([^"]+)"\s*,` 逐条人工合并 `get(x).post(y)` 复合写法（正则首版会漏 `.post`，已人工补全）。
- 完整清单见附录 A。

---

## 3. 完整路由对照矩阵

图例：`✅` 路由存在且行为已逐项核对一致；`⚠️` 存在行为差异（见 §4 对应 gap 编号）；`🔧` 差异但已有待合入分支；`ℹ️` 存在已批准/已记录差异（§7）。

### 3.1 静态资源 / 首页 / 图标

| 方法 | 路径 | 旧版位置 | Rust 位置 | 状态 |
| --- | --- | --- | --- | --- |
| GET | `/` | `web_server.py:12053` | `src/web.rs:205` | ✅ |
| GET | `/index.html` | 同上 | `src/web.rs:206` | ✅ |
| GET | `/qrcode.min.js` | `web_server.py:12057` | `src/web.rs:207` | ✅（旧版磁盘搜索缺失时 404；Rust 内嵌必 200） |
| GET | `/empty.png` | `web_server.py:12081` | `src/web.rs:208` | ✅ |
| GET | `/brand_guangya_txt.svg` | 同上 | `src/web.rs:209` | ✅ |
| GET | `/brand_logo_text.png` | 同上 | `src/web.rs:210` | ✅ |
| GET | `/icon.png` | `web_server.py:12109` | `src/web.rs:211` | ✅（D28 同字节） |
| GET | `/icon-256.png` | 同上 | `src/web.rs:212` | ✅ |
| GET | `/favicon.ico` | `web_server.py:12136` | `src/web.rs:213` | ✅（旧版磁盘缺失回退 PNG，Rust 内嵌 ico） |
| HEAD | `/`、`/index.html` | `web_server.py:12022` | `src/web.rs:558` + `protocol_compat:270` | ✅ |
| HEAD | 其它任意路径 | `web_server.py:12028` | `src/web.rs:274-282` | ✅（D32 已对齐空 200 + CL:0） |
| OPTIONS | 任意路径 | `web_server.py:12033` | `src/web.rs:252-272` | ✅（含 `Access-Control-Allow-*`；仅 STRM 加 `Allow-Origin:*`） |
| GET/POST | `/api/integration/{*rest}` | `web_server.py:12049,12478,11863` | `src/web.rs:214-217` | ✅（子路由一致，见 3.10） |

### 3.2 Web 访问密码（web-auth）

| 方法 | 路径 | 旧版位置 | Rust 位置 | 状态 |
| --- | --- | --- | --- | --- |
| GET | `/api/web-auth/status` | `web_server.py:12165` | `src/web.rs:635` | ✅（含旧版 `json.dumps` 空格格式） |
| POST | `/api/web-auth/login` | `web_server.py:12482` | `src/web.rs:663` | ⚠️ G-13（限流键固定 127.0.0.1、无日志） |
| POST | `/api/web-auth/logout` | `web_server.py:12499` | `src/web.rs:741` | ✅（Cookie 清除一致） |
| POST | `/api/web-auth/password` | `web_server.py:12520` | `src/web.rs:754` | ⚠️ G-14（非字符串 `new_password` 被当空串→关密码）、无日志 |

核对点：
- Cookie 名/属性一致：`gyp_web_session=…; Path=/; Max-Age=2592000; HttpOnly; SameSite=Lax`（`web_server.py:12492` vs `src/web.rs:361-363` + `auth.rs:9`）。
- 401 响应体一致：`{"error":"需要验证 Web 访问密码","web_auth_required":true}`（`web_server.py:11923` vs `src/web.rs:353-359`）。
- 5 次失败/60s 限流、429 文案、401 文案、密码错误/当前密码错误/长度<4 均逐字一致。
- 会话令牌格式（`exp.nonce.sig`、HMAC、`web_password_hash` 末 16 位 tag）与吊销 nonce 逻辑一致（`web_server.py:480-543` vs `src/auth.rs`）。
- 缺失：旧版成功/失败/改密均写 AppLogger（`web_server.py:537,542,581,598`），Rust 无对应日志。

### 3.3 云账号登录（auth）

| 方法 | 路径 | 旧版位置 | Rust 位置 | 状态 |
| --- | --- | --- | --- | --- |
| POST | `/api/auth/device-code` | `web_server.py:12538` | `src/cloud/auth_routes.rs:105` | ✅ |
| POST | `/api/auth/poll-login` | `web_server.py:12545` | `src/cloud/auth_routes.rs:125` | ✅（pending/slow_down/expired/denied/failed/success 一致） |
| POST | `/api/auth/send-sms` | `web_server.py:12554` | `src/cloud/auth_routes.rs:148` | ✅ |
| POST | `/api/auth/sms-login` | `web_server.py:12567` | `src/cloud/auth_routes.rs:176` | ✅ |
| POST | `/api/auth/token-login` | `web_server.py:12589` | `src/cloud/auth_routes.rs:209` | ✅ |
| POST | `/api/auth/logout` | `web_server.py:12599` | `src/cloud/auth_routes.rs:233` | ✅（`{"code":0,"msg":"已退出登录"}`） |

核对点：全部受 web 密码保护一致；`phone_prefix` 缺省 `+86`、`is_user` 采用 Python 真值语义一致（`auth_routes.rs` 单测 `is_user_flag_matches_python_truthiness`）；客户端校验文案（11 位手机号/验证码/验证码会话）在 `client.py:466-607` 与 `auth_flows.rs:440+` 一致；非字符串 `phone` 旧版 `str()` 转换、Rust 取空串（边界，未单列）。

### 3.4 settings

| 方法 | 路径 | 旧版位置 | Rust 位置 | 状态 |
| --- | --- | --- | --- | --- |
| GET | `/api/settings` | `web_server.py:12252` | `src/web.rs:974` | ⚠️ G-01（`download_dir` 默认）、G-17（`use_aria2`） |
| POST | `/api/settings` | `web_server.py:12624` | `src/web.rs:986` | ✅（限值 clamp 1..16 / 0..5000 / 0..1048576 一致；`download_dir` 仅建目录不修权限→G-05） |

字段清单（两侧均 11 个）：`download_dir, max_concurrent_downloads, max_concurrent_uploads, file_page_size, download_limit_kbps, upload_limit_kbps, use_aria2, web_password_enabled, config_path, version, github_url`。
POST 响应字段一致：`success, download_dir, max_concurrent_downloads, file_page_size, download_limit_kbps, upload_limit_kbps`。
非对象 JSON 差异见 G-10；旧版 `set_download_dir` 对非字符串抛错 500、Rust 忽略（边界）。

### 3.5 网盘文件 / 回收站 / 云添加

| 方法 | 路径 | 旧版位置 | Rust 位置 | 状态 |
| --- | --- | --- | --- | --- |
| GET | `/api/user` | `web_server.py:12178` | `src/cloud/routes.rs:122` | ✅（未登录 200 `is_logged_in:false`；已登录合入 `assets`） |
| GET | `/api/files` | `web_server.py:12191` | `src/cloud/routes.rs:154` | ✅（`{list,total}`） |
| GET | `/api/trash` | `web_server.py:12199` | `src/cloud/routes.rs:184` | ✅（page/pageSize 解析默认 0/100；失败 500 `{error,list:[],total:0}`） |
| GET | `/api/download-url` | `web_server.py:12214` | `src/cloud/routes.rs:342` | ℹ️ 见 §7（D40 来源校验 502 为新增加固） |
| GET | `/api/cloud-add/tasks` | `web_server.py:12222` | `src/cloud/routes.rs:364` | ✅（均触发离线任务→STRM 检查钩子） |
| POST | `/api/cloud-add/resolve` | `web_server.py:12764` | `src/cloud/routes.rs:667` | ✅（bt/url/generic 三形态字段一致；multipart 一致） |
| POST | `/api/cloud-add/magnet` | `web_server.py:12896` | `src/cloud/routes.rs:748` | ⚠️ G-09（缺 fileIndexes 子文件校验） |
| POST | `/api/cloud-add/torrent` | `web_server.py:12937` | `src/cloud/routes.rs:812` | ✅（`wrapFolderName`、`hasSubfiles` 规则一致） |
| POST | `/api/cloud-add/clear-finished` | `web_server.py:13019` | `src/cloud/routes.rs:907` | ✅（`{cleared,failed,total,errors[≤5]}` 一致，含 50 条分批+单条回退） |
| POST | `/api/cloud-add/delete` | `web_server.py:13030` | `src/cloud/routes.rs:925` | ⚠️ G-21（`deleteFile` 非布尔） |
| POST | `/api/cloud-add/retry` | `web_server.py:13043` | `src/cloud/routes.rs:956` | ✅ |
| POST | `/api/cloud-add/pause` | `web_server.py:13056` | `src/cloud/routes.rs:987` | ✅ |
| POST | `/api/create-folder` | `web_server.py:13068` | `src/cloud/routes.rs:1014` | ✅（`name\|dirName`、空名 400 `{code,msg,error}`、云失败 500 `{code:500,…}`） |
| POST | `/api/files/move` | `web_server.py:13089` | `src/cloud/routes.rs:1060` | ⚠️ G-23（字符串 `fileIds` / 响应合并顺序） |
| POST | `/api/delete-file` | `web_server.py:13109` | `src/cloud/routes.rs:1120` | ⚠️ G-06（云业务失败 400→500） |
| POST | `/api/trash/restore` | `web_server.py:13126` | `src/cloud/routes.rs:1176` | ✅ |
| POST | `/api/trash/delete` | `web_server.py:13137` | `src/cloud/routes.rs:1210` | ✅ |
| POST | `/api/trash/clear` | `web_server.py:13148` | `src/cloud/routes.rs:1247` | ✅ |

云客户端行为核对：`list_all_files` 分页/去重/终止条件一致（`client.py:758-783` vs `business.rs:73-102`）；`move_files` 双端点位回退 + 任务轮询一致（`client.py:888-929` vs `business.rs:212-247`）；`get_trash_list` `dirType=4/orderBy=12` 一致；`get_or_create_folder` 重试一致；`resolve_res` 的「子文件缓存记录」旧版有（`client.py:1008-1018`）、Rust 无（并入 G-09）。

### 3.6 上传（全部动作与任务）

| 方法 | 路径 | 旧版位置 | Rust 位置 | 状态 |
| --- | --- | --- | --- | --- |
| GET | `/api/upload/status` | `web_server.py:12424` | `src/cloud/routes.rs:2121` | ✅（含 folder task 兜底；404 `Upload task not found`） |
| GET | `/api/upload/folder/status` | 同上 | 同上 | ✅ |
| GET | `/api/transfers/uploads` | `web_server.py:12441` | `src/cloud/routes.rs:2140` | ✅ |
| GET | `/api/upload/tasks` | 同上 | 同上 | ✅ |
| POST | `/api/upload` | `web_server.py:13362` | `src/cloud/routes.rs:2211` | ✅（JSON `nasPath/nasPaths/parentId/customName`；multipart；`Unsupported Content-Type`） |
| POST | `/api/upload/folder` | `web_server.py:13156` | `src/cloud/routes.rs:2360` | ✅（三条 400 文案一致：空/不存在/非目录） |
| POST | `/api/upload/folder/init-browser` | `web_server.py:13173` | `src/cloud/routes.rs:2410` | ⚠️ G-16（`totalFiles` 缺省） |
| POST | `/api/upload/folder/browser-file` | `web_server.py:13185` | `src/cloud/routes.rs:2648` | ⚠️ G-26（parentId/relPath 兜底） |
| POST | `/api/upload/folder/finish-browser` | `web_server.py:13324` | `src/cloud/routes.rs:2887` | ✅（completed/partially_failed/cancelled 与 `stageText` 一致） |
| POST | `/api/upload/cancel`、`/api/transfers/upload-cancel` | `web_server.py:13348` | `src/cloud/routes.rs:2168` | ✅（`{"ok":bool}`；folder 任务额外写 `stage:"cancelled"`） |
| POST | `/api/upload/clear-completed`、`/api/transfers/upload-clear` | `web_server.py:13355` | `src/cloud/routes.rs:2190` | ✅（清理状态集合一致；`{"cleared":n}`） |

任务字段核对：`/api/upload/status` 返回的 task 均去除 `_` 前缀字段（`filter_internal` 对应旧版 `{k:v for k,v in t.items() if not k.startswith("_")}`）；`/api/transfers/uploads` 均追加 `taskType: "file"|"folder"`；旧版 file task 额外有 `filePath`，Rust 无（前端 59 个 fetch 目标未引用该字段，仅字段形状差）。

### 3.7 下载/传输控制与汇总

| 方法 | 路径 | 旧版位置 | Rust 位置 | 状态 |
| --- | --- | --- | --- | --- |
| GET | `/api/transfers` | `web_server.py:12238` | `src/web.rs:1028` | ✅（均返回 `taskId` 映射的原始任务；Rust 多 `errorCode/downloadRequestId/md5/partIdentity` 字段） |
| GET | `/api/transfers/summary` | `web_server.py:12241` | `src/cloud/routes.rs:2152` | ✅（`compute_transfer_summary` 字段/EMA/文案逐项对齐；D30 P1-1 已修） |
| POST | `/api/download-task` | `web_server.py:12702` | `src/web.rs:1039` | ⚠️ G-22（同键去重、`targetDir="/"` 归一化） |
| POST | `/api/batch-download-task` | `web_server.py:12718` | `src/transfer_routes.rs:24-89` | ✅ 主体（`88c5a25` 已支持 resType=2/`expandingFolders`，D42）；残留校验差异见 G-03R |
| POST | `/api/transfers/cancel` | `web_server.py:12728` | `src/transfer_routes.rs:72,86` | ⚠️ G-08 |
| POST | `/api/transfers/cancel-all` | `web_server.py:12734` | `src/transfer_routes.rs:68` | ✅（`{"success":true,"cancelled":n}`） |
| POST | `/api/transfers/retry` | `web_server.py:12741` | `src/transfer_routes.rs:73,87` | ⚠️ G-08 |
| POST | `/api/transfers/delete` | `web_server.py:12747` | `src/transfer_routes.rs:74,88` | ⚠️ G-07 |
| POST | `/api/transfers/clear-completed` | `web_server.py:12756` | `src/transfer_routes.rs:69` | ⚠️ G-04 |

### 3.8 STRM（config / status / sync / hit / play / clear）

| 方法 | 路径 | 旧版位置 | Rust 位置 | 状态 |
| --- | --- | --- | --- | --- |
| GET | `/api/strm/config` | `web_server.py:12234` | `src/strm_routes.rs:340` | ⚠️ G-02（`detected_ip`/默认 `base_url`） |
| GET | `/api/strm/status` | 同上 | 同上 | ⚠️ G-02 |
| POST | `/api/strm/config` | `web_server.py:12647` | `src/strm_routes.rs:352` | ✅（字段/默认值/`enabled=false` 取消运行中任务一致；`base_url` 归一化更严格） |
| POST | `/api/strm/sync` | `web_server.py:12653` | `src/strm_routes.rs:1020` | ⚠️ G-25（`singleFile: {}`）、ℹ️ G-02（写入的 base_url） |
| POST | `/api/strm/cancel` | `web_server.py:12667` | `src/strm_routes.rs:443` | ✅ |
| POST | `/api/strm/clear-cache` | `web_server.py:12674` | `src/strm_routes.rs:462` | ✅（`{"success":true,"cleared":缓存条目数}`） |
| POST | `/api/strm/clear-files` | `web_server.py:12681` | `src/strm_routes.rs:484` | ✅（vol 卷校验/仅删 `.strm`/`{ok,deleted,errors≤20,output_dir}`/非 ok 400） |
| GET/HEAD/OPTIONS | `/strm/`、`/strm/{*rest}`、`/api/strm/stream` | `web_server.py:12028,12161,11942` | `src/strm_routes.rs:272-283,590` | ✅（302/`Cache-Control:no-cache`/CORS *；关闭 403；缺 id 400；解析失败 502；proxy 模式 Range 透传） |

核对点：`status_payload` 5 个顶层字段（`config, detected_ip, cache_count, total_hits, status`）与 `initial_status` 19 个字段一致（`web_server.py:1280-1290,400-419` vs `strm_routes.rs:152-174,316-338`）；签名直链缓存 TTL `clamp(duration-180, 60, 1800)`、600 条清理、`total_hits` 一致；扫描时 `保险箱` 跳过、`resType==2` 目录递归、`clean_orphans` 仅在无扫描错误时清理一致（`web_server.py:1455-1545` vs `strm_routes.rs:1080-1180`）；`resType` 类型容错 Rust 比旧版宽（旧版仅整数 2 才是目录，Rust `parse_int_value` 接受 `"2"`）。

### 3.9 本地管理（logs / fs）

| 方法 | 路径 | 旧版位置 | Rust 位置 | 状态 |
| --- | --- | --- | --- | --- |
| GET | `/api/logs` | `web_server.py:12267` | `src/local_admin/mod.rs:238` | ⚠️ G-12（`time` 为 UTC）；字段/筛选/limit/since_id/categories 一致 |
| GET | `/api/logs/export` | `web_server.py:12282` | `src/local_admin/mod.rs:257` | ⚠️ G-12（时间文本与附件文件名 UTC）；`text/plain; charset=utf-8` + `attachment` 一致 |
| POST | `/api/logs/clear` | `web_server.py:12607` | `src/local_admin/mod.rs:284` | ✅（清空后写回一条 `system` 日志） |
| POST | `/api/logs/report` | `web_server.py:12614` | `src/local_admin/mod.rs:300` | ⚠️ G-10；ℹ️ G-19（字段类型收紧，已批准，§7） |
| GET | `/api/fs/browse` | `web_server.py:12346` | `src/local_admin/mod.rs:345` + `fs.rs:205,224` | ⚠️ G-15（`freeBytes/totalBytes=0`、根列表启动时缓存）；权限 403/不存在 400/其它 500、排序、`用户空间 (N)`、`includeFiles` 一致 |
| GET | `/api/fs/check-file` | `web_server.py:12445` | `src/local_admin/mod.rs:370` + `fs.rs:325` | ✅（`exists/path/suggestedName`、`NAME (1)` 递增、默认 targetDir=下载目录；`..` 建议名已按 `os.path.splitext` 修正） |
| POST | `/api/fs/mkdir` | `web_server.py:12688` | `src/local_admin/mod.rs:393` + `fs.rs:358` | ⚠️ G-05（无 `fix_permissions`）；`{error:"Empty path"}`/500 文案一致 |

### 3.10 版本 / 联动

| 方法 | 路径 | 旧版位置 | Rust 位置 | 状态 |
| --- | --- | --- | --- | --- |
| GET | `/api/version/check` | `web_server.py:12292` | `src/version_routes.rs:160` | ⚠️ G-18（`error` 文案）；缓存 300s/错误 15s/`force=1\|true`/字段 9 个一致 |
| GET | `/api/integration/health` | `web_server.py:11863` → `integration.py:152` | `src/integration_http.rs:175` | ✅（4 字段一致；先判 `enabled` 后判 token 一致） |
| GET | `/api/integration/jobs` | `integration.py:1081` | `src/integration/commands.rs:486-508` | ✅（`status`/`limit` 1..500/按 `updated_at` 倒序一致） |
| GET | `/api/integration/jobs/{id}` | 同上 | `src/web.rs:451-522` | ✅（`{"job":…}`；404 `作业不存在/not_found`；存储不可用 500 `internal`） |
| POST | `/api/integration/jobs` | `integration.py:362` | `src/integration/commands.rs:476` | ⚠️ G-27（非法 JSON 处理/错误文案） |
| POST | `/api/integration/jobs/{id}/retry` | `integration.py:985` | `src/integration/commands.rs:485` | ⚠️ G-27 |
| POST | `/api/integration/jobs/{id}/cancel` | `integration.py:1044` | `src/integration/commands.rs:484` | ⚠️ G-27 |

---

## 4. 差异与缺口清单（按严重级别）

### P1

| ID | 差异 | 旧版证据 | Rust 证据 | 影响 | 建议修复 | 应补测试 |
| --- | --- | --- | --- | --- | --- | --- |
| G-01 | **默认下载目录未按 fnOS 存储卷/用户空间探测** | `web_server.py:135-157` `detect_default_download_dir()`：`/volN/<uid≥1000>/光鸭网盘` → `/volN/光鸭网盘` → `~/Downloads/光鸭网盘`；启动在 `web_server.py:350-357` | `src/web.rs:888-904` `effective_download_dir()`：仅「配置且 is_dir」否则 `$HOME/Downloads/光鸭网盘`（`HOME` 缺失才用 `USERPROFILE`） | 新装/未配置 `download_dir` 时：`GET /api/settings.download_dir`、`/api/fs/check-file` 默认 `targetDir`、`/api/download-task`/`/api/batch-download-task` 默认目录、STRM 默认 `output_dir`、上传临时目录全部偏离旧版；Rust 可能落到 `/root/Downloads/光鸭网盘`（非 fnOS 用户目录，不在共享盘） | `effective_download_dir` 增加旧版三级探测（`/proc/mounts` + `/vol0..32`、uid 目录扫描），Windows/非 fnOS 环境保留现有回退 | 纯函数单测：给定 `/volN` 布局桩返回 `/volN/<uid>/光鸭网盘`；配置目录存在时优先；Windows 回退；`GET /api/settings` 实机/回环对拍 |
| G-02 | **STRM `detected_ip` 与默认 `base_url` 恒为 `127.0.0.1:8998`** | `web_server.py:51-70` `detect_local_ip()`（UDP 探 223.5.5.5 + hostname 回退）；`377` 默认 `base_url=http://<detected>:8998`；`1280-1290` `detected_ip`；`1358` sync 默认 base_url | `src/strm/mod.rs:57-59,660-680`（`DEFAULT_LOCAL_IP="127.0.0.1"`，注释称探测在模块外）；`src/strm_routes.rs:212-220`（`resolved_config` 默认 `http://127.0.0.1:8998`）、`333`（`detected_ip`）、`949-952`（sync 默认）、`src/strm_routes.rs:1248+` 写入 `.strm` 的 URL 取该 base_url | 用户未手动改 STRM 网关地址时：① `GET /api/strm/config\|status` 的 `detected_ip` 恒 `127.0.0.1`；② 生成的 `.strm` 文件内 URL 为 `http://127.0.0.1:8998/strm/...`（媒体服务器/电视无法访问，旧版生成局域网 IP）；③ D41 前端 `cfg.base_url \|\| buildAccessUrlForHost(...)` 因后端 `base_url` 永非空而不会走窗口来源兜底（`assets/web/index.html:7107`，D41 分支 `index.html:7110`）→ **D41 未覆盖此路径** | 在 Rust 宿主内实现 `detect_local_ip()`（UDP 探路 + hostname 回退）；`resolved_config` 默认与 `sync_params_from` 使用真实探测值；保留 `DEFAULT_LOCAL_IP` 仅作最终兜底 | 单测：无配置时 `detected_ip` ≠ `127.0.0.1`（注入探测桩）；默认 `base_url` 含探测 IP + 8998/当前端口；`.strm` 写入 URL 断言；回环对拍 `/api/strm/status` |
| G-03 | **（已核销 @`88c5a25`，见 §6）批量下载不支持 `resType=2` 文件夹递归，缺 `expandingFolders`，校验过严** | `web_server.py:2045-2147` `start_batch_download_tasks`：`resType=int(item.get("resType") or 1)`；`res_type==2` → 跳过 `保险箱`、建子目录、`folder_queue` 同步展开 5 层 + 后台线程续展开；`conflictPolicy` 由 `_resolve_conflict_filename` 处理；返回 `{success,queuedCount,skippedCount,taskIds,expandingFolders}`；`items` 为空/单项非法静默跳过（`continue`） | `src/transfer_routes.rs:24-66`（904837b 旧主分支）：`item["resType"].as_i64().is_some_and(\|v\| v != 1)` → **400 `仅支持带 fileId 和 fileName 的文件`**（且字符串 `"2"` 时 `as_i64()=None` 被当普通文件下载）；`items` 为空 → 400 `items 不能为空`；单项缺字段 → 400；`batch()` 响应无 `expandingFolders`（`src/transfer_exec/operations.rs:124-187`） | 904837b 上用户勾选文件夹批量下载直接 400；前端 `expandingFolders` 读取恒 undefined（`assets/web/index.html:5303`）；D30 后新增功能未覆盖 | **D42（`a73176c`→`88c5a25`）已合入并关闭本项**：`resType` 1/2、`保险箱` 跳过、`expandingFolders`、后台展开、`parse_int_value`。残留差异拆到 G-03R（`items` 空/单项非法 400 vs 旧版 200/跳过） | 现有 D42 测试保留；补 HTTP 契约：空 `items`、单项缺字段、字符串 `resType:"2"`、`保险箱` 目录、`conflictPolicy` 缺省/非法、`expandingFolders` 真值 |
| G-04 | **`POST /api/transfers/clear-completed` 只清 `completed`** | `web_server.py:2225-2238`：`to_del = [tid for … if t["status"] in ("completed","failed","cancelled")]` | `src/transfer_exec/operations.rs:189-214` `remove(None, …)`：`None => t["status"] == "completed"`（`src/transfer_routes.rs:69`） | 前端「清空历史记录」（`assets/web/index.html:5960`）后 `failed`/`cancelled` 行仍留在转移页；旧版一次清空 | `remove(None)` 过滤改为 `completed\|failed\|cancelled`（也可用 `TERMINAL_STATUSES`），保留 receipt 保护的删文件逻辑 | 单测：三种终态均被清；运行中不被清；`deleteFile` 仅 completed 且 receipt 匹配才删；HTTP 回环断言 `cleared` 计数 |
| G-05 | **缺少旧版 `fix_permissions`（fnOS 属主 `chown uid/gid` + `chmod 775/664`）** | `downloader.py:13-50` `fix_permissions`；调用点：`web_server.py:356`（启动 download_dir）、`394`（strm output_dir）、`597`（set_download_dir）、`1188`（save_strm_config）、`12694`（fs/mkdir）、`1113`（browser init 等） | 全 `src/` 无 chown/chmod 等价物：`src/web.rs:931-936` 仅 `create_dir_all`；`src/strm_routes.rs:391-398` 仅 `create_dir_all`；`src/local_admin/fs.rs:358-371` 仅 `create_dir_all`；下载/上传目录由 `create_dir_all` 创建 | 代码差异确定。在 fnOS 上由 `os.makedirs`/`create_dir_all` 创建的目录属主为服务运行用户、按 umask 权限，可能不是该卷 uid 用户 + `001` 组，SMB/用户可能无法写入或媒体服务器无法读。**真机影响未验证（§9）** | 以纯函数形式实现「路径→目标 uid/gid 推断」，在 Linux 用 `std::os::unix` `chown`/`set_permissions`（失败静默），Windows 编译走 no-op；接入 mkdir/下载目录/STRM 输出/上传临时目录 | Linux 单测（`#[cfg(unix)]`）权限位 775/664；路径推断单测（`/vol1/1000/...`→uid 1000,gid 1001）；mkdir 路由权限断言；NAS 真机 SMB 写入验收 |

### P2

| ID | 差异 | 旧版证据 | Rust 证据 | 影响 / 建议 / 测试 |
| --- | --- | --- | --- | --- |
| G-06 | `/api/delete-file` 云业务失败映射 | `web_server.py:13113-13118`：`res.get("code") != 0` → **400** `{"error": res.get("msg") or f"删除失败 (错误码: {code})"}` | `src/cloud/business.rs:194-210` `delete_files` 失败 `Err(api_error)` → `src/cloud/routes.rs:1145` `error_json(500, err)` → **500** `{"error": msg}` | 状态码 400→500、缺「(错误码: N)」回退文案。建议：业务错误维持 400（客户端可区分传输错误/业务错误）。测试：回环云桩返回 `{code:1001,msg:"x"}` 断言 400 与文案 |
| G-07 | `/api/transfers/delete` 语义收紧 | `web_server.py:2210-2224`：任何状态任务都可 pop（运行中先 cancel）；`deleteFile` 对任意任务删 `path/.aria2/.tmp`；返回 `{success:true,deleted,fileDeleted}` | `src/transfer_exec/operations.rs:189-214`：只删非活跃任务（活跃返回 `deleted:false`）；`delete_file` 仅 `status=="completed"` 且 receipt 匹配才删；响应多 `cleared/filesDeleted` | 活跃任务删除失效、失败任务的半成品文件不再随删。建议：放宽为终态（含 failed/cancelled）可删并删除受管半成品（receipt 规则可保留）；文档化「活跃任务不可删」。测试：活跃/终态/带 deleteFile |
| G-08 | `/api/transfers/cancel`、`retry` 返回与条件 | `web_server.py:2169-2181` `cancel` 恒 `{"success": true}`；`2150-2168` `retry` 只要任务存在即置 pending 返回 `True`（不检查原状态） | `src/transfer_routes.rs:72-74,86-88` → `src/transfer_exec/mod.rs:170-208`：`cancel` 仅对 pending/getting_url/downloading 且存在返回 true；`retry` 仅 `failed\|cancelled` | 前端忽略返回（`index.html:5862-5877`），仅工具/契约差异。建议统一为旧版语义或在文档声明收紧；测试：未知 taskId、completed 任务 retry |
| G-09 | `/api/cloud-add/magnet` 缺 `fileIndexes` 子文件校验 | `client.py:1028-1052`：`file_indexes is not None` 时查子文件缓存/必要时 `resolve_res`，无子文件则**丢弃** `fileIndexes`；`resolve_res` 写缓存（`1008-1018`） | `src/cloud/mod.rs:401-417` `cloud_add_magnet` 直接带 `fileIndexes` 提交；无缓存 | 单文件磁链若前端传 `fileIndexes`，旧版不提交、Rust 提交，可能被云端拒绝/产生异常任务。建议移植缓存+校验；测试：磁链无子文件时请求体无 `fileIndexes`（需 mock HTTP） |
| G-10 | 非对象 JSON 请求体：旧版按 `{}` 继续，Rust 一律 400 | `web_server.py:11926-11940` `_read_json_body`：`return data if isinstance(data, dict) else {}`（`do_POST` 顶层 `except (ValueError, json.JSONDecodeError)` → 400 仅语法错误） | `src/web.rs:365-371` `parse_body` 非对象 → `None` → 各 handler 400 `{"error":"请求格式无效"}`；`src/local_admin/mod.rs:146-155` 同理 400 `请求格式无效: JSON 请求体必须是对象` | 影响所有 POST（body 为 `[]`/标量/字符串 JSON 时旧版走默认逻辑，Rust 400）。D30 P1-2 已记录、`tests/local_web_parity/README.md:93` 列为「批准收紧」，本报告不改变裁决，仅确认 904837b **仍未改**。建议：若保持 400，需在 D30 矩阵与验收清单中登记「已批准差异」；否则在 `parse_body` 对非对象返回空 map（更贴旧版）。测试：`[1,2,3]` 于 `/api/logs/report`、`/api/settings`、`/api/web-auth/login` |
| G-11 | 请求体上限：cloud 路由 60MiB vs 旧版 JSON 10MiB | `web_server.py:11931-11934` `_read_json_body(max_bytes=10MB)`；`13175` init-browser `max_bytes=32MB`；multipart 无总上限（torrent/resolve 50MB 特判 `12767,12942`） | `src/cloud/routes.rs:26,73` `DefaultBodyLimit::max(60MB)` 覆盖整个云路由（含 JSON 路由、`/api/upload` multipart）；local_admin 已为 10MiB（`src/local_admin/mod.rs:78`） | 10–60MiB JSON 旧版 400 `请求格式无效: JSON 请求体超出限制 (N bytes)`，Rust 接受；>60MiB multipart `/api/upload` 旧版接受、Rust 413。建议按路由分层设置上限（JSON 10MiB/init-browser 32MiB/multipart 保持）。测试：10MiB+1 JSON、60MiB+1 multipart |
| G-12 | 日志时间为 UTC | `web_server.py:184,204,289` `time.strftime(..., time.localtime(now))` | `src/local_admin/logs.rs:4,43-53` `format_time` 固定 UTC（注释自述） | `/api/logs` 与导出文本在 +08 时区早 8 小时；导出文件名同。已由 `tests/local_web_parity/README.md:110` 记为批准差异，**但会误导排查时间**。建议：Linux 读 `localtime`（可用 `libc`/`chrono` 或 `date` 无依赖时区偏移缓存）；若保留 UTC 必须在 UI 标 UTC。测试：注入 TZ=Asia/Shanghai 断言本机时间格式 |
| G-13 | 登录失败限流键固定 `127.0.0.1` + 不写系统日志 | `web_server.py:12485-12486` 取 `self.client_address[0]`；`521-543` 按 IP 计数并写 `log()`（成功/失败） | `src/web.rs:684` `let client_ip = "127.0.0.1";`；`663-740` 无任何 `logs.log` | ① 任一客户端失败 5 次→**所有客户端** 429 锁定 60s；② 日志页缺失「Web 访问密码验证通过/失败/已更新/已关闭」审计记录。建议：从 `ConnectInfo`/`X-Forwarded-For`（受信配置）取来源 IP；把 4 条日志接回 `LocalAdmin.logs`。测试：两来源独立计数；日志出现条目 |
| G-14 | 非字符串 `new_password` 被当空串 → **关闭密码** | `web_server.py:547` `new_pwd = str(new_password or "")`（数字 `1234` → `"1234"`） | `src/web.rs:770-774` `and_then(Value::as_str).unwrap_or("")` → `""` → 走关闭密码分支（`web.rs:831-849`）；`current_password` 同理（`775-780`） | 恶意/异常 JSON（`{"new_password":1234}`）在旧版设密码、在 Rust 关闭保护；`{"new_password":false}` 旧版 `str(False)`=「False」设密码，Rust 关闭。建议对非字符串返回 400（与旧版设密码语义不同需裁决）而非静默关闭；测试：数字/布尔/数组 `new_password` 断言 400 且 `web_password_hash` 不变 |
| G-15 | `/api/fs/browse` 容量与根发现 | `web_server.py:12346-12422`：每次请求 `get_fnos_user_shares()`/`get_fnos_storage_volumes()` 实时扫描；`shutil.disk_usage()` 填 `freeBytes/totalBytes`（成功时真实值） | `src/local_admin/fs.rs:205-222` 根列表来自启动时 `FsRoots::discover()`（`src/web.rs:310`）；`fs.rs:224-323` `freeBytes/totalBytes` 固定 0（注释：避免 FFI） | 前端文件夹选择器不显示剩余容量；启动后新增的卷/共享目录不出现。已由 `tests/local_web_parity/README.md:110` 记为批准差异。建议：Linux 用 `statvfs`（`nix`/`libc` 或 `std` 无依赖的 `/proc/mounts`+`df` 不可取时保留 0 并在 UI 隐藏）；根列表按请求刷新（或 TTL 缓存）。测试：注入根桩；Unix 容量 >0 |
| G-16 | `/api/upload/folder/init-browser` `totalFiles` 缺省（原拟 G-20） | `web_server.py:13175-13191` `total_files=int(body.get("totalFiles", 0))`（缺省 0，即便 `files` 非空） | `src/cloud/routes.rs:2437-2445` 缺省回退 `files.len()` | 前端总是传 `totalFiles`（`index.html` 批量上传），仅手工/第三方调用差异；`totalFiles` 非数字旧版 400（`int("x")` ValueError）、Rust 走回退。建议：缺省保持旧版 0 或文档化；响应字段与任务负载同 | 
| G-17 | `GET /api/settings.use_aria2` | `web_server.py:12259` 取 `self.app.downloader.use_aria2`（运行时 aria2 是否可用） | `src/web.rs:918` `data.get("use_aria2").unwrap_or(true)`（配置值） | 无 aria2 环境旧版 false、Rust true；前端仅展示/提示。建议：宿主探测 aria2 可用性（与下载执行器一致）后返回。测试：注入不可用状态 |
| G-18 | `/api/version/check.error` 文案 | `web_server.py:12320-12324` `result["error"]=str(e)`（如 `HTTP Error 403: Forbidden`、`<urlopen error …>`） | `src/version_routes.rs:48-123,203-208` 固定文案（`GitHub API HTTP 403`、`无法连接 GitHub API` 等） | `error` 字段内容不同，`error_hint` 一致；UI 显示 error。建议保留明确分类即可（可文档化）；测试：非 200/超时/坏 JSON 的 `error` 断言 |
| G-19 | 字段类型收紧（已批准） | `web_server.py:12614-12622`（`message` f-string / `level.upper()` 抛 500）、`12688-12700`（`path` 非字符串 `.strip()` 500；NUL `os.makedirs` ValueError→400/外层）；`12453`（NUL `os.path.exists` ValueError→400） | `src/local_admin/mod.rs:157-187,300-341,393-421`：统一 400 `请求格式无效: 字段…必须是字符串`、NUL→400 `Invalid path`/400 `Path does not exist` | D30 已登记（`docs/rust-function-gap-audit.md` P1-2/P1-3/P2-4；`src/local_admin/README.md` 差异 5；`tests/local_web_parity/README.md:95-103`）。本报告仅确认仍在；不重复计入新缺口 |
| G-21 | `deleteFile` 非布尔取值 | `/api/cloud-add/delete`：`web_server.py:13032` `delete_file=body.get("deleteFile", False)` 原样传给客户端（字符串 `"false"` 在 Python 真值判断中为 True 且会原样进 JSON body）；`/api/transfers/delete\|clear-completed`：`bool(body.get("deleteFile", False))` → `"false"` 为 True | `src/cloud/routes.rs:935-940`、`src/transfer_routes.rs:32-36`：`and_then(Value::as_bool).unwrap_or(false)` → 非布尔一律 false | 仅非标准客户端（字符串布尔）行为相反；前端发真实布尔（`index.html:5965,5973`）。建议统一 Python 真值语义或 400；测试：`deleteFile:"true"`/`"false"` |
| G-22 | `/api/download-task` 去重与 `targetDir` 归一化 | `web_server.py:2011-2038` 每次调用必新建任务（无同键去重）；`target_dir.rstrip("/\\").replace("\\","/")`（`"/"` → `""`） | `src/transfers.rs:140-182` 同 `(fileId,fileName,safe targetDir)` 非终态或已校验交付即复用旧 `taskId`；`targetDir="/"` 保留为 `"/"`（`src/transfers.rs:150-160`） | 重复点「下载到NAS」旧版产生两个任务/Rust 合并为一个；`/` 根目录路径字符串不同（影响 `path` 字段）。属设计改进（队列持久化/防重复）但应记录；测试：重复提交同文件返回同 taskId；`targetDir="/"` 输出 |
| G-23 | `/api/files/move` 字符串 `fileIds` 与响应合并顺序 | `web_server.py:13089-13104`：`fileIds` 为字符串时 `[str(i) for i in raw_ids]` 会按**字符**拆分（旧版缺陷）；响应 `{success:true, moved:n, **res}`（云端同名键覆盖） | `src/cloud/routes.rs:1075-1105`：字符串视为单个 id（更合理）；响应先取 reply 再写入 `success/moved`（覆盖云端同名键） | 仅异常输入/云端返回 `success\|moved` 键时不同。建议保持 Rust 行为并文档化；测试：字符串 `fileIds`、reply 含 `moved` |
| G-24 | `/api/fs/mkdir` 权限修复 | 同 G-05 | 同 G-05 | 合并入 G-05，不单列 |
| G-25 | `/api/strm/sync` `singleFile: {}` | `web_server.py:1313-1360` `single_file=body.get("singleFile")`，`single_file is None` 判定（`{}` 视为单文件分支，生成 `sf_id=""` 的失败日志） | `src/strm_routes.rs:922-933` `and_then(Value::as_object).filter(\|m\| !m.is_empty())` → `{}` 视为「整目录扫描」 | 空对象语义相反（旧版按单文件但 id 空 → 失败；Rust 会整目录同步）。建议与旧版一致判 `Some(value)`（含空对象）或 400；测试：`singleFile:{}` |
| G-26 | `/api/upload/folder/browser-file` `parentId`/`relPath` 兜底 | `web_server.py:13195-13224,13311-13320`：`rel_path=fields.get("relPath","").strip()`；`parent_id=fields.get("parentId","")`；响应 `{"ok":true,"fileName":filename,"relPath":rel_path}`（可空） | `src/cloud/routes.rs:2684-2720`：`relPath` 缺省取 filename；`parentId` 为空时用 `_dir_map[dir_key]` 推导父目录 | 旧前端总是同时传 `parentId` 与 `relPath`（`assets/web/index.html` 浏览器文件夹流水线），仅非标准调用差异；兜底更健壮。建议保留并文档化；测试：缺 `parentId`/`relPath` 两路由对照 |
| G-03R | 批量下载残留校验/冲突策略（`88c5a25` 新增登记） | `web_server.py:2050-2062,1994-2009`：`items` 为空返回 200 `{success:true,queuedCount:0,…}`；单项缺 `fileId/fileName` 静默 `continue`；未知 `conflictPolicy` 等同 `overwrite`；存在 `.aria2` 控制文件时视为可覆盖；重命名用 `os.path.splitext` | `src/transfer_routes.rs:34-66`（`88c5a25`）：`items` 空/单项非法/`resType` ∉ {1,2} → 400；`src/transfer_exec/operations.rs:133-135,146-190`：非法 `conflictPolicy` → `Err("无效冲突策略")`→400；无 `.aria2` 例外；重命名用 `Path::file_stem` | 仅非标准调用/边界输入差异；D42 单测 `batch_download_route_validates_fields_and_reports_missing_cloud` 已把「非法 items→400」固化为 Rust 契约（与旧版不同，需裁决是否批准）。建议：未知策略回落 overwrite 或文档化；重命名改用 `strm`/`fs` 已有 `split_extension` 语义；补 `.aria2` 存在用例与旧版 HTTP 对拍 |
| G-27 | 联动接口 POST body/错误细节 | `web_server.py:11893-11897` 任何 POST 非法 JSON → 400 `{"error":"请求格式无效: …","code":"bad_request"}`；`integration.py:1081+` create 校验文案（如 `magnet 无效`、`target_dir 必须…` 等，见 `integration.py:246-466`） | `src/web.rs:500-505` `serde_json::from_slice(&body).unwrap_or(Value::Null)`；`src/integration/commands.rs:476-512` `Failure` 映射 `{"code","error"}`（`invalid()`→400 `参数无效`；`forbidden()`→403 `目标目录不在允许范围内`） | ① `/jobs/{id}/retry\|cancel` 带非法 JSON body：旧版 400、Rust 200 执行；② 非法 JSON 创建：均 400 但文案不同（`参数无效` vs `请求格式无效: …`）；③ 参数级校验文案与 `integration.py:246-466` 是否逐字一致**未逐条核对（§9）**。建议：`integration_post` 对非空体先 `serde_json::from_slice` 失败即回 400 `请求格式无效: …`+`bad_request`；逐项对齐 `create_job` 校验文案；测试：非法 JSON 于 create/retry/cancel；空 body create |

---

## 5. 最近真实缺陷类专项核对

| 缺陷类 | 旧版基线 | Rust `904837b` | 结论 |
| --- | --- | --- | --- |
| **`resType=2`（目录）** | 下载：`web_server.py:2058-2110` 支持目录递归；STRM：`1480` 递归；上传跳过判断 `client.py:810`；前端过滤 `index.html:9079`（旧版 HTML） | ① 批量下载：`88c5a25` 已支持 `resType` 1/2（`src/transfer_routes.rs:47-66`、`transfer_exec/operations.rs` 递归展开；`parse_int_value` 接受 `"2"`）；② STRM 支持（`strm_routes.rs:1147-1148`）；③ 上传跳过 `cloud/routes.rs:2625` 支持；④ CLI `is_directory` 严格数值（`cli/dispatch.rs:127`，仅 CLI 非 HTTP） | 已对齐（批量下载主缺口由 D42 `88c5a25` 关闭）；残留见 G-03R |
| **缺省 `code`（云响应无业务码）** | `delete_file`：`if res.get("code") != 0 and res.get("code") is not None: raise`（`client.py:860-861`）；`move_files`：`code in (0, None)`（`888-919`）；`_ensure_api_ok`（`380-388`） | `checked`：`Value::Null => true`（`cloud/mod.rs:583-606`，键缺失即 Null）；`code_ok`：`Null => true`（`business.rs:8-13`）；`checked_download` 同（`562-581`）；上传 D38 已按「缺失业务码按成功」修 | 一致（D38 已核，未见回归） |
| **动态 host/port** | `detect_local_ip()` + 固定 8998；前端多处硬编码 `:8998`（旧版 HTML `8441,9297,9457`） | 后端：`DEFAULT_LOCAL_IP=127.0.0.1` + 默认 8998（**G-02**，`88c5a25` 复核 `strm_routes.rs:217,333` 未变）；前端：D41 已合入 `b962fde`，改为 `window.location` 推导端口（`assets/web/index.html` `getCurrentWebAccessInfo`/`buildAccessUrlForHost`）；Rust 打包 `APP_PORT=8999`（`packaging/rust/cmd/main:4`）与二进制默认 8998（`src/main.rs:17`）不同 | 前端已对齐；**后端 `detected_ip`/默认 `base_url` 仍未修（G-02，D41 不覆盖）** |
| **文件夹递归（下载）** | `web_server.py:2045-2147`（5 层同步 + 后台线程续→`expandingFolders`） | `88c5a25`（D42 合入）：`transfer_routes.rs` 支持 `resType` 1/2；`transfer_exec/operations.rs` 递归展开 + `保险箱` 跳过 + `expandingFolders` + 后台 `expand_folders` 任务 + `transfer_host.rs` 注入 `folder_lister` | ✅ 已合入对齐；残留仅校验/策略细节（G-03R） |
| **冲突策略** | `_resolve_conflict_filename`（`web_server.py:1994-2009`）：仅当「文件存在且无 `.aria2`」才 skip/rename，否则原样覆盖；未知策略等同 overwrite；rename 生成 `NAME (N).EXT`（`os.path.splitext`） | `operations.rs:133-190`（`88c5a25`）：非法策略 `Err("无效冲突策略")`→400；`"overwrite"` 直接插；`"skip"` 存在即跳过；`"rename"` 用 `Path::file_stem` + `(N)`（对点名/多扩展语义未逐例验证，见 §9-6）；另有「同路径同 fileId 复用」去重 | ① 未知 `conflictPolicy` 旧版按 overwrite、Rust 400；② 旧版 `.aria2` 例外（有 aria2 控制文件时视为可覆盖）Rust 无；③ `os.path.splitext` vs `Path::file_stem` 对点名/多扩展（如 `a.tar.gz`、`..`）可能与 `split_extension` 同样需专门处理。建议：未知策略落回 overwrite 或文档化；用旧版 `split_extension` 语义生成重命名；补 `.aria2` 存在用例 |
| **保险箱跳过** | 下载批量 `web_server.py:2066,2092,2126`；STRM `strm_routes.rs` 对应旧版 `1480`；前端目录选择过滤 | 批量：`88c5a25` `operations.rs` 递归 child 判定 `保险箱`（D42）；STRM：`strm_routes.rs:1148` + `strm/mod.rs:210` | 一致（批量主分支缺口已随 D42 关闭） |

---

## 6. D41 / D42：审计期间已合入 `origin/main`（原记为待合入，不重复报）

> `git fetch origin` 后确认 `origin/main` 已前进到 `88c5a25` = `904837b` + `b962fde`(D41) + `88c5a25`(D42)。本报告已 rebase 到 `88c5a25`；G-03 主缺口按已修复核销，其余结论在 `88c5a25` 上复核未变。

| 分支 | 原提交 → 合入提交 | 改动 | 影响的路由/文件 | 合入后注意 |
| --- | --- | --- | --- | --- |
| `cruz0407/d41-sms-phone-input-style` | `6271881` → `b962fde` | 短信手机号 `input[type=tel]` 样式、`--bg-tertiary`、STRM 关闭态工具栏/行按钮隐藏（`toolbarQuickStrmBtn`/`.row-strm-btn`）、按 `window.location` 推导访问端口与 STRM 占位符（`getCurrentWebAccessInfo`/`buildAccessUrlForHost`） | `assets/web/index.html`、`src/static_assets.rs`、`tests/ui_parity/test_d41_inputs_strm_port.mjs` | ① 只在前端；**不修 G-02 后端 `detected_ip`/默认 `base_url`**；② `static_assets.rs` 固定新 HTML 长度 448_768 与 sha256；③ 合入后 `/` 返回的 HTML 与旧版差异变大（D28/静态资源字节一致性断言仅针对非 HTML 资产） |
| `cruz0407/d42-batch-download-folder` | `a73176c` → `88c5a25` | 批量下载支持 `resType=2` 文件夹递归展开、`保险箱` 跳过、`expandingFolders`、后台展开、`BatchItem`、`parse_int_value` 容错 | `src/transfer_routes.rs`、`src/transfer_exec/{mod,operations,tests}.rs`、`src/transfers.rs`、`src/transfer_host.rs`、`src/web.rs`、`docs/cloud-web-routes.md` | 合入后状态（`88c5a25` 复核）：① G-03 主体关闭（`resType=1\|2`、`保险箱`、`expandingFolders`、后台展开、`file_indexes` 兼容）；② 保留 `items` 空/单项缺字段 → 400（旧版 200/跳过）→ 已拆为 G-03R，并由 `src/web.rs` 新单测 `batch_download_route_validates_fields_and_reports_missing_cloud` 固化为 Rust 契约；③ 与 `transfers.rs` 队列持久化/去重（G-22）叠加 |

---

## 7. 已确认一致 / 已批准差异（不重复报）

- **D30 已修（当前 main 已具备）**：`GET /api/transfers/summary` 已注册（`src/cloud/routes.rs:53,2152`）；HEAD 非根路径空 200+CL 0（`src/web.rs:248-282`）；全路径 OPTIONS 200（`src/web.rs:252-272`）；JSON `Content-Type: application/json; charset=utf-8` + `Cache-Control: no-store`（`src/web.rs:332-347`、`local_admin/mod.rs:97-107`）；`/api/logs/report` 字段 `str()`/truthy 兼容（`local_admin/mod.rs:189-235,300-341`）；`/api/fs/mkdir` NUL→400（`fs.rs:358-371`）；`/api/fs/check-file` `..` 建议名按 `os.path.splitext`（`fs.rs:337-354`）；local_admin 10MiB 上限（`local_admin/mod.rs:78-89`）。
- **已批准差异（文档/裁判已记录）**：`src/local_admin/README.md` 差异 5（NUL 路径 400 收紧）、字段类型收紧 400；`tests/local_web_parity/README.md` §B（非 dict JSON 400、HEAD、NUL、日志 UTC/容量 0、symlink 越界、`mkdir` 任意绝对路径）。这些仍在，本报告不重复计入。
- **D40 新增加固（旧版无）**：`/api/download-url` 与 `/strm/*` 对 `signedURL` 做来源校验，不通过 502 `下载地址未通过来源校验`（`src/cloud/routes.rs:247-340,333-341`；`src/strm_routes.rs:694-699`）。属有意差异，建议在合规/安全清单中保留并在验收脚本允许 502。
- **完全一致的关键响应**：`/api/web-auth/status`（含空格格式）、`/api/web-auth/logout`、`/api/transfers/summary` 字段与 EMA、`/api/strm/clear-files`、`/api/fs/check-file`、`/api/logs` 过滤与 envelope、`/api/upload/status`、`/api/version/check` 9 字段与缓存 TTL、`/api/integration/health`、`/api/trash*` 三分支、`/api/cloud-add/resolve` 三种形态。

---

## 8. 测试缺口与验收建议

### 8.1 现有裁判套件已覆盖
- `tests/local_web_parity/`（local_admin：logs/fs/HEAD/OPTIONS/非对象 JSON/3MiB 上限）、`tests/remaining_parity/`（settings/upload/version/integration/cloud 契约）、`tests/auth_parity/`、`tests/download_parity/`、`tests/strm/`（含 `legacy_parity.py`）、`tests/gap_audit/`（D30 探针与证据）、`tests/ui_parity/`、`tests/queue_persistence/`、`tests/packaging_*`。

### 8.2 本轮新发现的测试缺口（按 gap）
- G-01：无「默认下载目录按 `/volN/<uid>` 探测」单测/回环对拍。
- G-02：无 `detected_ip` ≠ `127.0.0.1`、默认 `base_url`、`.strm` 写入 URL 断言。
- G-03：主分支缺「resType=2 批量」HTTP 契约；D42 补了单测，合入后需在 `tests/remaining_parity` 增加回环 HTTP 用例（含空 items/非法项/字符串 resType/保险箱）。
- G-04：无「clear-completed 清 failed/cancelled」断言。
- G-05：无 Unix 权限/属主断言；无 NAS 真机 SMB 写入验收用例。
- G-06：无「云业务错误码→HTTP 400」假云端桩用例（`/api/delete-file`）。
- G-09：无 magnet `fileIndexes` 丢弃逻辑的请求体断言（需假云端记录 `/cloudcollection/v1/create_task` body）。
- G-10/G-11：非对象 JSON 与 10MiB/60MiB 上限仅有 local_admin 侧用例；cloud 路由无。
- G-13/G-14：无限流多来源、非字符串密码、Web 认证日志落盘的用例。
- G-18：`/api/version/check` 非 200/超时 `error` 字段文案断言。
- G-25：`singleFile` 空对象语义。
- 路由集合回归：无「Python/Rust 路由双向差集 = ∅」的持续断言脚本（本报告附录 A 可直接固化为 `tests/gap_audit/route_inventory.py`）。

### 8.3 验收建议
1. **路由清单进入 CI**：把附录 A 的提取逻辑固化为只读脚本，断言「旧版 80 路由全部在 Rust 注册」「Rust 无额外业务路由」，每次路由变更自动提示更新本矩阵。
2. **假云端回环对拍**：对依赖云的 30+ 路由，用回环 mock 云服务器（类似 `tests/oss_parity`/`cloud_transport_prod` 已有设施）逐条比较状态码/JSON 顶层字段/关键错误文案；覆盖 G-06/G-09/G-18/G-21/G-23/G-27。
3. **P1 优先验收**：在 fnOS 真机（或 loopback 挂载桩）验证 G-01/G-02/G-05：新装后 `download_dir`、STRM 生成的 `.strm` 内 URL、mkdir/下载目录属主权限。
4. **D41/D42 合入顺序**：先 D42（关闭 G-03 主体），再 D41（前端端口），随后按 §4 修 G-01/G-02/G-04/G-05；G-10/G-19 保持「已批准差异」并在 D30 矩阵登记，不要反复报。
5. **回归命令**（来自仓库现有套件，不新增依赖）：
   ```bash
   cargo test --locked --offline
   LOCAL_WEB_TARGET_EXE=target/debug/guangyapan-rs.exe LOCAL_WEB_TARGET_ARGS="" \
     python -m unittest discover -s tests/local_web_parity -p "test_*.py" -v
   REMAINING_TARGET_EXE=target/debug/guangyapan-rs.exe REMAINING_TARGET_ARGS="" \
     python -m unittest discover -s tests/remaining_parity -p "test_*.py" -v
   python tests/gap_audit/probe_routes.py --out /tmp/routes.json
   ```

---

## 9. 未知 / 未验证（不得当结论）

1. **G-05 fnOS 真机影响**：代码层确定无 `chown/chmod`；真正是否导致 SMB/媒体服务器不可写未在 NAS 实测。
2. **G-02 媒体端影响**：`.strm` 内 `127.0.0.1` 会否被播放器改写/代理未知；代码层默认值差异确定（`88c5a25` 复核未修）。
3. **G-09 云端对多余 `fileIndexes` 的反应**：是否报错或忽略未知（未访问真实云；按旧版逻辑为「主动丢弃」）。
4. **G-27 联动 `create_job` 校验文案**：仅抽样核对（magnet/target/selection/root 等结构），未把 `integration.py:246-466` 的每条错误文案与 `commands.rs` 逐字比对；状态码类别（400/403/409/502）已核对。
5. **`/api/integration`（无尾斜杠）**：旧版 `do_GET/do_POST` 仅匹配前缀 `/api/integration/`；Rust 路由 `/api/integration/{*rest}` 对无斜杠路径是否命中未实测（axiom matchit 行为需 `cargo test` 验证）。
6. **Rust `Path::file_stem` 对 `..`、`.hidden`、`a.tar.gz` 的重命名**：未逐例验证，旧版 `_resolve_conflict_filename` 用 `os.path.splitext`（与已修的 `fs.rs:split_extension` 同类问题）。
7. **`/api/upload/status` 任务字段**：仅确认前端 59 个 fetch 目标未读取 `filePath`；外部脚本是否依赖未知。
8. **Rust 二进制默认端口 8998 vs 打包 `APP_PORT=8999`**：二进制 `src/main.rs:17` 默认 8998、`packaging/rust/cmd/main:4` 默认 8999 属打包层设计（D25/D41），对旧版默认 8998 的契约影响以打包验收为准，本报告不判为路由差异。
9. **`use_aria2` 运行时探测**：Rust 下载执行器是否已有独立探测未深入核对（仅确认 settings 返回的是配置值）。

---

## 附录 A：两侧路由提取清单（脚本提取）

### A.1 旧版 Python（`a422a06:guangyapan/web_server.py`）

GET（32）：
```
/api/integration/            /api/logs                    /api/strm/status
/                            /api/logs/export             /api/strm/stream
/index.html                  /api/settings                /api/transfers
/qrcode.min.js               /api/strm/config             /api/transfers/summary
/empty.png                   /api/web-auth/status         /api/transfers/uploads
/brand_guangya_txt.svg       /api/user                    /api/trash
/brand_logo_text.png         /api/files                   /api/upload/folder/status
/icon.png                    /api/download-url            /api/upload/status
/icon-256.png                /api/cloud-add/tasks         /api/upload/tasks
/favicon.ico                 /api/fs/browse               /api/version/check
/strm/                       /api/fs/check-file
```
行号：`12049,12053,12057,12081,12081,12081,12109,12109,12136,12161,12161,12165,12178,12191,12199,12214,12222,12234,12234,12238,12241,12252,12267,12282,12292,12346,12424,12424,12441,12441,12445`。

POST（48）：
```
/api/integration/            /api/strm/config             /api/cloud-add/delete
/api/web-auth/login          /api/strm/sync               /api/cloud-add/retry
/api/web-auth/logout         /api/strm/cancel             /api/cloud-add/pause
/api/web-auth/password       /api/strm/clear-cache        /api/create-folder
/api/auth/device-code        /api/strm/clear-files        /api/files/move
/api/auth/poll-login         /api/fs/mkdir                /api/delete-file
/api/auth/send-sms           /api/download-task           /api/trash/restore
/api/auth/sms-login          /api/batch-download-task     /api/trash/delete
/api/auth/token-login        /api/transfers/cancel        /api/trash/clear
/api/auth/logout             /api/transfers/cancel-all    /api/upload/folder
/api/logs/clear              /api/transfers/retry         /api/upload/folder/init-browser
/api/logs/report             /api/transfers/delete        /api/upload/folder/browser-file
/api/settings                /api/transfers/clear-completed /api/upload/folder/finish-browser
/api/cloud-add/resolve       /api/cloud-add/magnet        /api/upload/cancel
/api/cloud-add/torrent       /api/cloud-add/clear-finished /api/transfers/upload-cancel
/api/upload/clear-completed  /api/transfers/upload-clear  /api/upload
```
（去重后 48 条；含方法别名：`/api/upload/cancel`←→`/api/transfers/upload-cancel`，`/api/upload/clear-completed`←→`/api/transfers/upload-clear`，`/api/upload/status`←→`/api/upload/folder/status`，`/api/transfers/uploads`←→`/api/upload/tasks`。）

其它方法：
- HEAD：`/`、`/index.html`（`12022`）；`/strm/`、`/api/strm/stream`（`12028`）；其余空 200。
- OPTIONS：全部路径 200 + `Allow-Methods/Headers`（`12033-12042`）；STRM 额外 `Allow-Origin: *`。

### A.2 Rust（`904837b:src/**/*.rs`）

| 模块 | 路由（方法） |
| --- | --- |
| `src/web.rs:205-232` | GET `/`、`/index.html`（+HEAD）、`/qrcode.min.js`、`/empty.png`、`/brand_guangya_txt.svg`、`/brand_logo_text.png`、`/icon.png`、`/icon-256.png`、`/favicon.ico`；GET+POST `/api/integration/{*rest}`；GET `/api/web-auth/status`；POST `/api/web-auth/{login,logout,password}`；GET+POST `/api/settings`；GET `/api/transfers`；POST `/api/download-task` |
| `src/cloud/routes.rs:29-75` | GET `/api/user`、`/api/files`、`/api/trash`、`/api/download-url`、`/api/cloud-add/tasks`、`/api/upload/status`、`/api/upload/folder/status`、`/api/transfers/summary`、`/api/transfers/uploads`、`/api/upload/tasks`；POST `/api/cloud-add/{resolve,magnet,torrent,clear-finished,delete,retry,pause}`、`/api/create-folder`、`/api/files/move`、`/api/delete-file`、`/api/trash/{restore,delete,clear}`、`/api/upload`、`/api/upload/cancel`、`/api/transfers/upload-cancel`、`/api/upload/clear-completed`、`/api/transfers/upload-clear`、`/api/upload/folder`、`/api/upload/folder/{init-browser,browser-file,finish-browser}` |
| `src/cloud/auth_routes.rs:24-31` | POST `/api/auth/{device-code,poll-login,send-sms,sms-login,token-login,logout}` |
| `src/local_admin/mod.rs:80-90` | GET `/api/logs`、`/api/logs/export`、`/api/fs/browse`、`/api/fs/check-file`；POST `/api/logs/clear`、`/api/logs/report`、`/api/fs/mkdir` |
| `src/strm_routes.rs:265-283` | GET+POST `/api/strm/config`；GET `/api/strm/status`；POST `/api/strm/{sync,cancel,clear-cache,clear-files}`；GET+HEAD+OPTIONS `/strm/`、`/strm/{*rest}`、`/api/strm/stream` |
| `src/transfer_routes.rs:6-13` | POST `/api/batch-download-task`、`/api/transfers/{cancel,cancel-all,retry,delete,clear-completed}` |
| `src/version_routes.rs:38` | GET `/api/version/check` |

### A.3 前端 `fetch` 目标
- `assets/web/index.html`（904837b）59 个；旧版 `HTML_PAGE` 59 个；双边差集均为空（脚本：`fetch\(\s*[`"]([^`"$?]*)`）。方法/路径与上表 80 路由一一可映射。

---

## 附录 B：提取脚本（只读，未入库；可固化到 `tests/gap_audit/`）

```python
# python extract_routes.py  （在仓库根执行；需先 git show a422a06:guangyapan/web_server.py > /tmp/web_server.py）
import re, glob, json
lines = open('/tmp/web_server.py', encoding='utf-8').read().splitlines()
routes = {'GET': set(), 'POST': set()}; cur = None
for i, l in enumerate(lines):
    if re.match(r'^    def do_', l): cur = l.strip().split('_')[-1].split('(')[0]; continue
    if re.match(r'^    def \w', l): cur = None; continue
    if cur in routes and re.search(r'\bpath\s*(==|in|\.startswith)', l):
        routes[cur] |= set(re.findall(r'"(/[^"]*)"', l))
rust = {'GET': set(), 'POST': set()}
for f in glob.glob('src/**/*.rs', recursive=True):
    if 'b9_probe' in f or '/tests' in f: continue
    txt = open(f, encoding='utf-8').read()
    for m in re.finditer(r'\.route\(\s*"([^"]+)"\s*,(.*?)\)\s*\n', txt, re.S):
        path, body = m.group(1), ' '.join(m.group(2).split())
        if re.search(r'\bget\(', body): rust['GET'].add(path)
        if re.search(r'\bpost\(', body): rust['POST'].add(path)
print(json.dumps({k: sorted(v) for k, v in routes.items()}, ensure_ascii=False, indent=1))
print(json.dumps({k: sorted(v) for k, v in rust.items()}, ensure_ascii=False, indent=1))
```
> 注意：Rust 复合写法 `.route("/x", get(a).post(b))` 需用非贪婪到行尾/手动核对，否则会漏 `.post`（本报告人工补齐：settings、integration、strm config）。
