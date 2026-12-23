# D44 · 旧版 Python 前端动作 vs Rust 完整对照审计（只读审计报告）

- 审计时间：2026-12-22
- Rust 基线：`origin/main` = `88c5a25`（`fix(download): D42 批量下载支持文件夹递归展开`）。该提交已包含 D41（`b962fde`，与本地 `cruz0407/d41-sms-phone-input-style` `6271881` 补丁一致）与 D42（与本地 `cruz0407/d42-batch-download-folder` `a73176c` 补丁一致），因此本报告把 D41/D42 记为**已合入**，不重复上报。
- 旧版封存基线：`a422a06`（`guangyapan/web_server.py` 内嵌 `HTML_PAGE` 求值后的实际响应字节、`guangyapan/client.py`、`ui/images`、`ui/config`）。
- 边界：本任务**只新增本报告**，未改业务代码、未改旧版/归档/CI/断言，未推送发布，未访问真实云/OSS/GitHub/NAS，未操作 Windows 窗口，未运行 `deploy_to_nas.py`。所有结论来自 `git show origin/main:<path>` 与旧版归档 `a422a06` 的静态对照（只读）。

---

## 1. 结论摘要与统计

Rust 内嵌前端 `assets/web/index.html` 由旧版 `HTML_PAGE` 按字节移植。把旧版 `HTML_PAGE` 作为 Python 字面量求值后与 Rust 页面对比，**全部差异 42 个 hunk、仅 3 处有意改动**（D27 账号下拉分发、D31 文件夹图标 SVG、D41 短信输入样式/STRM 显隐/动态端口）；除此之外没有任何前端结构、事件绑定、API 调用或字段读取漂移。前端共 **83 处 `fetch(`（59 个唯一 API 端点）** 与 **230 处 `onclick=`**，59 个端点在 Rust 路由表中**全部存在**（无 `MISSING`）。

前端“页面层”几乎完全对齐，真正的差异集中在 **Rust 后端对前端请求/响应契约的处理**。本次共发现 **1 个 P1 用户可见功能缺口**（批量删除数组被序列化成字符串）、**1 个 P2 日志可观测性缺口**（账号/下载/上传/文件/云添加事件未写入日志中心）和 **3 个 P3 差异**（目标盘容量提示因 `freeBytes/totalBytes=0` 被隐藏、页面显示版本号与 FPK manifest 版本不一致、`/api/delete-file` 云业务失败状态码 500 vs 旧版 400）。

| 统计项 | 数值 |
| --- | --- |
| 审计动作/区域矩阵行数 | 57 |
| PASS | 50 |
| GAP | 5（P1×1、P2×1、P3×3） |
| MISSING | 0 |
| EXTRA | 2（均为继承旧版行为/未调用路由，非 Rust 回归） |
| UNKNOWN（需真机/真实云端浏览器验证，未计入行级状态） | 见 §10（扫码/短信/Token 真实登录、真实 OSS 上传、真实 GitHub 更新检查、真实 fnOS 文件选择器与 STRM 播放） |
| Rust 前端 vs 旧版前端 hunk 数 | 42（D27×1 + D31 文件夹图标 + D41 样式/端口/显隐） |
| 前端唯一 API 端点 | 59（Rust 路由覆盖 59/59） |
| 前端内联事件属性 | 230 |
| 前端 JS 函数 | 227（仅 `deleteOfflineTask` 未被引用，旧版同样死代码） |
| 静态资源 | `static_assets.rs` 7 个内嵌常量；HTML 引用 4 个（`/favicon.ico`、`/icon.png`、`/qrcode.min.js`、`/empty.png`），全部路由存在且字节钉死；打包 `ui/images` 27 项与旧版一致 |

### 优先修复 Top 清单

| 优先级 | 缺口 | 影响 | 建议 |
| --- | --- | --- | --- |
| **P1** | `POST /api/delete-file` 不识别 `fileId` 数组（批量删除） | 文件页勾选多个文件/文件夹点“批量删除”时，Rust 把数组 `["a","b"]` 序列化成单个字符串 ID 传给云端，批量删除失败/误删请求；旧版 Python 支持数组 | Rust `post_delete_file` 兼容 `fileId` 为字符串或数组（并兼容 `fileIds`），复用 `delete_files(&[..])`；补单元测试 + UI/E2E 用例（见 §5 P1-G1） |
| **P2** | 日志中心事件覆盖缺失（账号登录/退出、发送短信、下载/上传任务、文件增删移、云添加/暂停/重试/删除、配置修改等） | 旧版 `system/download/cloud/strm` 分类有完整运行事件；Rust 仅写启动 2 行、清空 1 行、前端上报、STRM 日志。日志页 `download/cloud/system` 分类基本为空，导出日志内容缺失 | 把 `LogStore`（或日志回调）注入 `cloud`/`transfer`/`auth` 路由，按旧版文案补事件；为关键动作加 `cargo test` 日志断言（见 §5 P2-G1） |
| **P3** | 目标盘容量提示隐藏（`freeBytes`/`totalBytes` 固定 0） | 下载确认弹窗 `updateDlTargetDiskSpace` 依赖 `totalBytes > 0`，Rust 永远不显示容量与“空间不足”拦截 | 若接受平台限制则在页面/文档标注已知降级；否则用 `statvfs`/平台 API 或 Node/命令行读取容量；补 UI 桩测试（见 §5 P3-G1） |
| **P3** | 运行版本号 `1.2.19` 与 Rust FPK manifest `1.3.0-rust.1` 不一致 | 设置页“当前运行版本”与启动日志显示 v1.2.19，而 fnOS 应用中心/包名显示 1.3.0-rust.1 | 明确 Rust profile 的 `APP_VERSION`（建议由构建注入或与 manifest 同步），若维持 1.2.19 则写入批准说明（见 §5 P3-G2） |
| **P3** | `/api/delete-file` 云业务失败返回 500（旧版 400） | 前端都走 `alert("删除失败: ...")`，UX 一致，仅协议/自动化断言差异 | 与 D30/D32 的“错误码收紧”口径统一裁决；补契约测试（见 §5 P3-G3） |

---

## 2. 可复现核对命令

```bash
# 0) 基线与 D41/D42 归属
git fetch origin
git rev-parse origin/main                     # 88c5a25...
git log --oneline origin/main -3              # 88c5a25(D42) b962fde(D41) 904837b(D40)
git show --stat b962fde | head                # 与 6271881 同补丁
git show --stat 88c5a25 | head                # 与 a73176c 同补丁

# 1) 旧版 HTML_PAGE 求值 + 与 Rust 内嵌页逐行对比
python - <<'PY'
import ast, subprocess
src = subprocess.check_output(
    ['git', 'show', 'a422a06:guangyapan/web_server.py']
).decode('utf-8')
start = src.index('HTML_PAGE = """')
s = src.index('"""', start)
e = src.index('"""', s + 3)
open('/tmp/legacy_index_served.html', 'w', encoding='utf-8', newline='').write(
    ast.literal_eval(src[s:e + 3]))
PY
diff -u /tmp/legacy_index_served.html assets/web/index.html | grep -c '^@@'   # 42
# 逐 hunk 检查：全部属于 D27(1) / D31(.folder-icon+getFolderIcon) /
# D41(--bg-tertiary/color-scheme/input[type=tel,email,url]/toolbarQuickStrmBtn/
#      refreshStrmQuickActionVisibility/getCurrentWebAccessInfo/buildAccessUrlForHost)

# 2) 前端 API 目标清点
grep -oE 'fetch\(\s*[`"][^`"]+' assets/web/index.html \
  | sed -E 's/.*fetch\(\s*[`"]//; s/\$\{[^}]*\}/:x/g; s/\?.*//' | sort -u | wc -l   # 59

# 3) Rust 路由清点
git grep -n '      .route("' origin/main -- src \
  src/cloud/routes.rs src/cloud/auth_routes.rs src/strm_routes.rs \
  src/transfer_routes.rs src/local_admin/mod.rs src/version_routes.rs |
  grep -E '/(api|strm)/|"/"' | wc -l
```

---

## 3. 前端差异总览（Rust 88c5a25 vs 旧版 a422a06）

对旧版 `HTML_PAGE` 求值后（9421 行 / 424,399 字符）与 `assets/web/index.html`（9486 行 / 448,768 字节）做 `diff -u`，差异只包含：

| 变更 | 位置（Rust `assets/web/index.html`） | 说明 |
| --- | --- | --- |
| D27 未登录下拉“登录”误触发退出 | L1927 `#userActionBtn onclick="handleUserAction()"` | 有意偏离旧版；工具函数已存在，按 `isLoggedIn` 分发 `confirmLogout()` / `openLoginModal()`；新增回归测试 `tests/ui_parity/test_login_dropdown_binding.mjs` |
| D31/D57 文件夹图标统一 Material Symbols Rounded Filled 内联 SVG | L897 `.folder-icon` CSS、L3605–3611 `FOLDER_ICON_SVG`/`getFolderIcon()` 及 20+ 处列表/网格/回收站/树/选择器/上传/STRM/下载弹窗替换 | 有意改动；`folder_rows_render_fixed_svg_icon_without_emoji` 契约测试 |
| D41 主题/输入框 token | L33/L74 `--bg-tertiary`（亮/暗）、L101/L133 `color-scheme`、L1243–1245 `input[type=tel/email/url]` 基础控件规则、L3514 `+86` 前缀用 `var(--bg-tertiary)` | 有意改动；修复 `#inputSmsPhone` 原生边框样式；`sms_phone_input_shares_base_control_style_and_theme_tokens` 测试 |
| D41 STRM 关闭态入口显隐 | L1981 `id="toolbarQuickStrmBtn"`、行内 `.row-strm-btn`、L7310 `refreshStrmQuickActionVisibility()`，由 `applyStrmEnabledState`/`renderFileList` 调用 | 有意改动；`test_d41_inputs_strm_port.mjs` 断言 |
| D41 去掉写死端口 8998 | L2271 placeholder、L2648/L2651 端口标签、`getCurrentWebAccessInfo()`/`buildAccessUrlForHost()`（L3617–3634）、`loadSettings`/`loadStrmView`/`autoFillStrmBaseUrl` | 有意改动；页面按 `window.location` 动态生成当前协议+端口，旧版无此能力；`test_d41_inputs_strm_port.mjs` 断言无 8998 残留 |

除以上变更外，`diff` 无任何其他 hunk：没有新增/删除 DOM、没有改动事件绑定、没有改动 `fetch` 路径与请求体、没有改动响应字段读取。

---

## 4. 动作对照矩阵

状态图例：**PASS**=对齐（静态+契约核对）；**GAP**=Rust 行为差异；**MISSING**=Rust 缺失；**EXTRA**=Rust 多出/未使用（非缺功能）。有意改动（D27/D31/D41/D42/D28/D40/D32）标为 PASS 并在说明栏注明。

> 行号：旧版 `web_server.py` 指归档 `a422a06` 文件行；Rust 内嵌页指 `assets/web/index.html` 行；Rust 后端指 `origin/main` 的 `src/...` 行。

| # | 动作 / 区域 | 旧版证据（a422a06） | Rust 证据（88c5a25） | 状态 | 严重级别 | 说明 / 建议测试 |
| --- | --- | --- | --- | --- | --- | --- |
| 1 | 导航栏视图切换（文件/传输/离线/STRM/日志/回收站/设置） | `web_server.py` HTML `switchView`（served L~3999） | `index.html:3900+` `switchView` 相同，无 API | PASS | — | 纯前端；与旧版逐字节一致 |
| 2 | 主题切换与持久化（`gyp_theme`/`data-theme`） | HTML `initTheme/toggleTheme/applyTheme` | `index.html` 同函数；D41 增 `color-scheme` | PASS | — | 有意改动 D41；`test_d41_inputs_strm_port.mjs` 检查主题 token |
| 3 | 顶部账号胶囊下拉“登录/退出”分发 | `web_server.py:7055` `onclick="confirmLogout()"`（旧缺陷） | `index.html:1927` `handleUserAction()`；`initUser` `index.html:9070` | PASS | — | D27 已修待真机点击；`test_login_dropdown_binding.mjs`（4 项） |
| 4 | 登录弹窗-扫码（`/api/auth/device-code` POST + `/api/auth/poll-login`） | `web_server.py:12541-12555` | `src/cloud/auth_routes.rs:25-26,131-222`；`auth_flows.rs:341+` | PASS | — | 字段 `device_code/verification_uri_complete/interval/status` 对齐；真实扫码未验（§10）；`tests/auth_parity` |
| 5 | 登录弹窗-短信（`send-sms`/`sms-login`） | `web_server.py:12557-12588` | `auth_routes.rs:27-28,153-222`；`auth_flows.rs:440+` | PASS | — | D41 修复 `#inputSmsPhone` 样式；字段 `status/verification_id/is_user/error` 对齐；真实短信未验 |
| 6 | 登录弹窗-Token 导入（`/api/auth/token-login`） | `web_server.py:12590-12597` | `auth_routes.rs:29,224-247`；`account.rs:324-330` | PASS | — | 成功 `status=success`，失败 `status=failed` + `error`，前端仅判 `success`；`tests/auth_parity` |
| 7 | 退出登录（`/api/auth/logout`） | `web_server.py:12600-12605` | `auth_routes.rs:30,249-267`；`account.rs:340-359` | PASS | — | 返回 `{code:0,msg:"已退出登录"}`；前端 `res.ok` 后清空状态并刷新 `/api/user` |
| 8 | 账号信息/头像/VIP/容量（`/api/user`） | `web_server.py:12178-12189` | `cloud/routes.rs:122-152`；`account.rs:331-339`；`business.rs:69-71` | PASS | — | `is_logged_in/name/nickname/assets.{usedSpaceSize,totalSpaceSize,vipStatus,vipExpireTime}` 对齐；`initUser` 兜底未登录态 |
| 9 | 文件列表加载/分页/排序/搜索/筛选/空态（`/api/files`） | `web_server.py:12191-12197` | `cloud/routes.rs:154-175`；`index.html:4752,7xxx renderFileList` | PASS | — | 返回 `{list,total}`；分页/排序/搜索为前端本地逻辑，无 API 差异 |
| 10 | 文件夹图标（列表/网格/回收站/目录树/选择器） | HTML 使用 `📁` emoji（旧缺陷：随系统字体变化） | `index.html:897,3605-3611` + 渲染处；`static_assets.rs:350` 测试 | PASS | — | D31 有意改动，D57 起统一 Material Symbols Rounded Filled；`test_folder_icon_rendering.mjs`（9 项） |
| 11 | 单文件下载确认→`/api/download-task` | `web_server.py:12691-12710`（旧 `/api/download-task` 处理） | `src/web.rs:228,1039-1091`；`index.html:5300 executeDownload` | PASS | — | 返回 `taskId`；`confirmStartDownload` 先保存设置再探测重复；`tests/download_parity` |
| 12 | 重复文件检测（`/api/fs/check-file` + 重复弹窗） | `web_server.py:12445-12467` | `src/local_admin/fs.rs:325-355`；`local_admin/mod.rs:370-393` | PASS | — | 返回 `{exists,path,suggestedName}`；Rust 冲突递增算法与旧版一致（README/测试） |
| 13 | 文件夹下载（单个文件夹递归） | `web_server.py:12718` `/api/batch-download-task` | `src/web.rs` batch 路由 + `transfer_exec/operations.rs`；`src/web.rs:1721` 测试 | PASS | — | D42 已合入并覆盖混合文件夹/文件；`batch_download_route_accepts_mixed_folder_and_file_items` |
| 14 | 批量下载（多选文件+文件夹，冲突策略） | `web_server.py:12718` | `src/transfer_routes.rs:9-14`；前端 `index.html:5323 executeBatchDownload` | PASS | — | D42；返回 `success/queuedCount/skippedCount/expandingFolders` 字段对齐 |
| 15 | 目标盘容量/空间不足提示（`/api/fs/browse?path=`） | `web_server.py:12404-12431` 使用 `shutil.disk_usage` 返回真实 `freeBytes/totalBytes` | `src/local_admin/fs.rs:304-305` 固定 `0`；前端 `index.html:5098` 要求 `totalBytes > 0` 才显示 | GAP | P3 | 已知平台限制（`local_admin/README.md` 差异 2），但导致前端容量提示整块隐藏；建议裁决/补容量读取，加 UI 桩测试 |
| 16 | 批量选择/全选/批量按钮显隐 | HTML `updateBatchSelectionUI/toggleSelectAll` 等 | 与旧版逐字节一致 | PASS | — | 无 API；`selectedFileIds` 同时含文件与文件夹 |
| 17 | **批量删除**（`POST /api/delete-file`，`{fileId:[...]}`） | `web_server.py:7194-7214` 发送数组；`client.py:857-860` `delete_file` 支持 list | `web_server.py` 对应 Rust：`src/cloud/routes.rs:1120-1154`；`value_to_text` `src/web.rs:1093-1099`；`business.rs:194-210` | **GAP** | **P1** | 数组被 `Value::to_string()` 变成 `["id1","id2"]` 单个字符串 ID，`delete_file` 只传 1 个畸形 ID；旧版按数组提交。建议见 §5 P1-G1 |
| 18 | 单文件删除（`/api/delete-file` 单字符串） | `web_server.py:13109-13124` | `src/cloud/routes.rs:1120-1154`；`tests/remaining_parity` FILE-07（`fileId:"f9"`） | PASS | — | 单字符串路径正常；错误码差异见 #57 |
| 19 | 移动到其他目录（`POST /api/files/move`） | `web_server.py:13088-13107` | `cloud/routes.rs:1060-1118`；前端 `index.html:4987` 发 `{fileIds,targetParentId}` | PASS | — | Rust 读取 `fileIds` 数组与 `targetParentId`，返回 `success/moved`；旧版路径语义对齐 |
| 20 | 新建网盘文件夹（`POST /api/create-folder`） | `web_server.py:13076-13087` | `cloud/routes.rs:1014-1058`；`cloud/mod.rs:364-397` | PASS | — | 前端以 `msg==="success"` 或 `code===0` 判成功；Rust 透传云端 reply，字段一致；`data.data.fileId` 用于树刷新 |
| 21 | 直链复制（`/api/download-url`） | `web_server.py:12214-12220` | `cloud/routes.rs:333-362` | PASS | — | D40 加入 `signedURL` 可信来源校验（安全收紧）：合法官方/公网 HTTPS 返回原样，非法来源 502；旧版照抄任意链接；属有意差异 |
| 22 | 上传单文件：本机 multipart 单/多、NAS JSON 单/批量 | `web_server.py:13367-13460` | `cloud/routes.rs:2211-2360`；`index.html:8067-8200 submitUpload` | PASS | — | Rust 支持 `nasPaths` 批量返回 `count/uploadId/uploadIds`、multipart `uploadId`；字段对齐 |
| 23 | 上传文件夹：NAS 目录 / 本机浏览器三阶段 | `web_server.py:780-1145`（后台任务）+ `/api/upload/folder*` | `cloud/routes.rs:2360-2960`；前端 `submitFolderUpload` | PASS | — | `init-browser` 返回 `uploadId/dirMap/skipList`；`browser-file` 读取 `uploadId/relPath/parentId/file`；`finish-browser` 收尾；字段对齐（D34/D36） |
| 24 | 上传/下载进度轮询与任务渲染 | HTML `pollUploadProgress/pollFolderUploadProgress/renderUploadTransfers/renderTransfers` | `cloud/routes.rs:2121-2166`；`transfers.rs`/`transfer_exec/mod.rs`；前端 `index.html:5581+` | PASS | — | 任务字段（`stageText/percent/isInstant/overallPercent/currentFilePercent/finishedFiles/totalFiles/speed/status` 等）逐一对齐；`tests/queue_persistence` |
| 25 | 下载传输队列操作（取消/重试/全部取消/删除/清空） | `web_server.py:12711-12750` + `client.py` | `src/transfer_routes.rs:8-16,18-90`；前端 `index.html:5897-6010` | PASS | — | 字段 `taskId/deleteFile` 与返回 `cancelled` 对齐；`src/web.rs:1618+` 测试 |
| 26 | 上传传输队列操作（取消/清空已完成） | `web_server.py:12755-12795` | `cloud/routes.rs:2168-2201,2140-2150` | PASS | — | `uploadId` 请求体与 `{ok}`/`{cleared}` 返回对齐 |
| 27 | 全局速度/ETA（`/api/transfers/summary` 1200ms 轮询） | `web_server.py:12241-12250`、`1653-1803` | `cloud/routes.rs:2152-2166`；`transfer_exec/mod.rs:114+`；前端 `index.html:9420 updateGlobalSpeed` | PASS | — | D29 已实现；`downloadSpeed/uploadSpeed/etaText` 合同测试 `transfers_summary_route_matches_legacy_shape_auth_and_queue_state` |
| 28 | 云添加 Step1 磁链/URL 解析（`/api/cloud-add/resolve` JSON） | `web_server.py:12885-12910` | `cloud/routes.rs:667-746`；`json_url_payload` | PASS | — | 返回 `success/type/title/totalSize/formattedTotalSize/url/hasSubfiles/files[{fileIndex,fileName,fileSize,formattedSize,selected}]` 对齐 |
| 29 | 云添加 Step1 种子解析（multipart `torrent`） | `web_server.py:12970-13020` | `cloud/routes.rs:684-746`；`bt_payload` | PASS | — | 边界解析字段名 `torrent` 一致；超限 50MB；`tests/remaining_parity/offline` |
| 30 | 云添加 Step2（勾选文件/同名文件夹/提交 `/api/cloud-add/magnet`） | `web_server.py:12840-12935` | `cloud/routes.rs:748-905`；前端 `showCloudAddStep2/confirmSubmitCloudAdd` | PASS | — | Rust 支持 `fileIndexes` 数组/`newName`/`wrapFolderName` 并回写 `wrapFolderName`；`data.taskId` 判成功 |
| 31 | 云添加任务列表与操作（暂停/重试/删除/清理已结束） | `web_server.py:13025-13075` | `cloud/routes.rs:364-420,907-1012`；`business.rs:296+` | PASS | — | `list` 透传；`taskId/deleteFile` 请求字段一致；`code 128` 由前端按 `d.error` 兜底识别 |
| 32 | STRM 配置加载/保存/启用开关（`/api/strm/config`） | `web_server.py` 旧 `/api/strm/config`（约 12780） | `strm_routes.rs:266,316-442`；前端 `index.html:7105,7292,7346` | PASS | — | 11 个配置键（snake_case）+`enabled` 全部接收；`detected_ip/cache_count/total_hits/status` 返回；`post_config` 返回 `config` |
| 33 | STRM 关闭态快捷入口显隐 | 旧版无隐藏逻辑 | `index.html:1981,7310` `refreshStrmQuickActionVisibility` | PASS | — | D41 有意改动；`test_d41_inputs_strm_port.mjs` 断言 `display:none`/恢复 |
| 34 | STRM 同步/取消/清缓存/清除文件 | 旧 `/api/strm/sync`、`/api/strm/cancel`、`/api/strm/clear-cache`、`/api/strm/clear-files` 与后台同步 | `strm_routes.rs:268-271,484-580,1015-1060` | PASS | — | `sync` 返回 `{started,taskId,status}` 或 `{started:false,error}`；`clear-cache` 返回 `{success,cleared}`；`clear-files` 返回 `{ok,deleted,errors,output_dir}`，前端读取字段一致 |
| 35 | 快捷 STRM 弹窗（当前目录/文件夹/单文件/保留根目录） | 旧版同弹窗 | `strm_routes.rs:905-955`（`cloudParentId/cloudFolderPath/outputDir/keepRootFolder/downloadSubtitles/singleFile`）；前端 `index.html:7432-7505` | PASS | — | 字段名与 `sync_params_from` 完全一致；`single_file`/`keep_root_folder` 在 `run_sync_inner` 生效 |
| 36 | STRM 302 播放网关（`/strm/*`、`/api/strm/stream`） | `web_server.py:11943-11980` | `strm_routes.rs:272-283` | PASS | — | 路由 + HEAD/OPTIONS + CORS 对齐；`tests/remaining_parity/STRM-*` |
| 37 | 日志分类计数/级别/关键字/增量刷新/自动滚动（`/api/logs`） | `web_server.py:12262-12281` | `local_admin/mod.rs:238-255`；`local_admin/logs.rs:173-247`；前端 `index.html:9168 loadLogs` | PASS | — | 返回 `{logs,total,max_id,categories{all,download,cloud,strm,system}}`；`since_id/limit` 与增量合并逻辑对齐 |
| 38 | 日志导出（`/api/logs/export`，带 `web_session` query） | `web_server.py:12282-12291` | `local_admin/mod.rs:257-282`；前端 `index.html:9322` `window.open` | PASS | — | 文本头/行格式/附件名一致（仅 UTC vs localtime 已知差异，README #1） |
| 39 | 日志清空（`POST /api/logs/clear`） | `web_server.py:12607-12613` | `local_admin/mod.rs:284-298`；`logs.rs:251-265` | PASS | — | 清空后写一条 `INFO/system` “用户清空了系统运行日志”，返回 `{success:true}` |
| 40 | 前端异常上报与全局错误横幅（`/api/logs/report`） | `web_server.py:12614-12623`；前端 `reportClientError` | `local_admin/mod.rs:300-343`；D32 兼容字段类型 | PASS | — | `{ok:true}`；非法类型收紧差异已在 D32 记录；`local_admin/tests.rs` 覆盖 |
| 41 | **日志内容事件覆盖**（账号/下载/上传/文件/云添加/配置等事件写入日志中心） | `web_server.py` 共 ~80 处 `app.log`，分布 system/download/cloud/strm（如 `12550,12561,12583-12585,12593-12595,12603` 账号；`1877,1941,2041,2107-2238` 下载；`692-1015,13342-13456` 上传；`12909-13064` 云添加；`13080-13152` 文件操作；`536-594,1815-1845` Web 密码/设置） | Rust 仅：`web.rs:298-311` 启动 2 行、`logs.rs:264` 清空、`local_admin/mod.rs:336` 前端上报、`strm_routes.rs:102` STRM 日志 | **GAP** | **P2** | 日志页 download/cloud/system 分类几乎为空，导出日志缺业务事件；不阻塞主流程但明显可见。建议见 §5 P2-G1 |
| 42 | 回收站列表/单条与批量还原/彻底删除/清空 | `web_server.py:13126-13160` | `cloud/routes.rs:184-212,1176-1267`；前端 `index.html:4365-4585` | PASS | — | 请求 `fileIds` 数组；Rust `id_list` 正确展开数组；返回 `{status:"success",result}` |
| 43 | 设置页下载目录/并发/分页（GET/POST `/api/settings`） | `web_server.py:12252-12261,13300-13340` | `web.rs:905-1026`；前端 `index.html:4043,5938,6492` | PASS | — | `download_dir/max_concurrent_downloads(1..16)/file_page_size(0..5000)/download_limit_kbps/upload_limit_kbps/web_password_enabled/config_path/version` 对齐；`apply_settings` 保留未知键 |
| 44 | 设置页上传/下载限速 | 旧版 `applyTransferLimits` + `/api/settings` | `web.rs:950-967`；前端 `index.html:6432` | PASS | — | POST 返回 `download_limit_kbps/upload_limit_kbps`，前端用返回值同步输入；clamp 语义一致 |
| 45 | 设置页 Web 访问密码（状态/解锁/修改/关闭/锁屏/localStorage） | `web_server.py:12495-12540` | `web.rs:214-221,642-856`；前端 `index.html:3717-3870,9340 bootstrapApp` | PASS | — | 返回 `enabled/authenticated/session_token/success/error`；`Set-Cookie` 与 `X-Web-Session` 双通道；`tests/auth_parity`、`local_web_parity` |
| 46 | 应用介绍/访问地址/当前版本/GitHub 链接 | `web_server.py` 设置页（版本 `APP_VERSION="1.2.19"`） | `web.rs:38` `APP_VERSION="1.2.19"`；`web.rs:920` `version`；`index.html:6276-6279` 写 `v{version}` | GAP | P3 | FPK manifest 版本为 `1.3.0-rust.1`（`packaging/rust/manifest:2`），运行时页面/启动日志显示 1.2.19；需裁决同步，否则加批准说明 |
| 47 | 更新检查（`/api/version/check?force=1`） | `web_server.py` 旧版本检查（GitHub releases API） | `version_routes.rs:38,125-215`；前端 `index.html:6298 checkForUpdates` | PASS | — | 返回 `current_version/latest_version/has_update/release_url/release_title/release_notes/published_at/error/error_hint`；缓存 300s/15s；真实 GitHub 网络未验（§10） |
| 48 | NAS 文件夹选择器（`/api/fs/browse` + `/api/fs/mkdir`） | `web_server.py:12346-12437,12688-12700` | `local_admin/mod.rs:345-368,395-425`；`local_admin/fs.rs`；前端 `index.html:5407,5495` | PASS | — | `folders[{name,path,is_share/is_volume/is_dir}]`、`currentPath` 对齐；`mkdir` 返回 `{success,path}`；NUL/非字符串为 D32 已批准收紧 |
| 49 | NAS 文件选择器（`includeFiles=1`） | `web_server.py:12392-12400` | `local_admin/fs.rs:278-286`；前端 `index.html:7886` | PASS | — | 返回 `files[{name,path,size,is_dir:false}]`，前端使用 `f.name/f.path/f.size` |
| 50 | Modal/Toast/confirm/错误横幅/空态 | HTML 全部前端实现 | 与旧版逐字节一致（D27/D31/D41 外无差异） | PASS | — | 无后端依赖；空态文案一致 |
| 51 | 静态资源引用与内嵌字节 | `web_server.py:2250-2253,5687,4722,12057-12155` | `web.rs:205-213`；`static_assets.rs:23-35` + 7 个测试；D28 字节钉死 | PASS | — | `/favicon.ico`、`/icon.png`、`/icon-256.png`、`/qrcode.min.js`、`/empty.png`、`/brand_*` 内容/缓存头一致；HTML 只引用其中 4 个，全部有路由 |
| 52 | 打包 `ui/images` 27 项资源 | `build_fpk.py:124-135` / 旧 FPK 载荷 | `packaging/fpk-packager/src/packager.rs:297-329`；`packaging/README.md:39,108`；测试 `add_ui_config_and_images` | PASS | — | 7 尺寸×3 命名（`16.png/icon_16.png/icon-16.png` 等=21）+6 特殊名（`icon_{0}.png`/`{0}.png`/`icon-{0}.png`/`0.png`/`icon_0.png`/`icon.png`）=27；仓库跟踪 24 个（`ui/images/*`，与 `a422a06` 数量一致）；D28 起 Rust 16/32/.../512 使用仓库多分辨率图标，6 别名用官方 `icon.png` |
| 53 | 硬编码端口/地址残留 | 旧版 HTML 写死 `8998`（旧缺陷） | `index.html` 已无 `8998`；剩余 `127.0.0.1` 仅为 JS 兜底；`test_d41_inputs_strm_port.mjs` 断言 | PASS | — | D41 有意改动；Rust 服务默认 8999，动态取 `window.location` |
| 54 | 输入类型 CSS 与主题 token | 旧版仅 `text/password/search`，缺 `tel`；缺 `--bg-tertiary` | `index.html:33,74,101,133,1243-1245,3514`；`static_assets.rs:433` 测试 | PASS | — | D41 有意改动；其余 `number/checkbox/file` 均有 `.form-input` 或行内样式，与旧版一致 |
| 55 | 未被引用的前端函数 `deleteOfflineTask` | `web_server.py` 同样仅定义未调用 | `index.html:6246` 仅 1 处出现 | EXTRA | — | 继承旧版死代码（非 Rust 回归）；可在后续清理，不影响动作 |
| 56 | 旧版注册但旧前端未调用的后端路由(`/api/cloud-add/torrent`、`/api/upload/tasks`、`/api/transfers/upload-cancel`、`/api/transfers/upload-clear`、`/api/strm/status`) | `a422a06` 后端已注册,前端未调用 | `cloud/routes.rs:39,54-59`、`strm_routes.rs:267` 全部已注册 | EXTRA | - | 与旧版一致,不属缺口;D30 已登记 |
| 57 | `/api/delete-file` 云业务失败状态码 | `web_server.py:13117-13118` 云端 `code != 0` → HTTP 400 `{error: msg}` | `cloud/routes.rs:1152` → HTTP 500 `{error}`（`business.rs:198-199` 转 Err） | GAP | P3 | 前端 `!res.ok` 分支都弹 `alert("删除失败: "+d.error)`，UX 一致；仅协议/断言差异，建议与 D32 错误码收紧一起裁决并加契约测试 |

### 统计校对

- PASS 行：1–14、16、18–40、42–45、47–54 → **50**
- GAP 行：15（P3）、17（P1）、41（P2）、46（P3）、57（P3） → **5**
- MISSING：**0**
- EXTRA 行：55、56 → **2**
- 合计：50 + 5 + 0 + 2 = **57**

---

## 5. 缺口详情与建议修复

### P1-G1 批量删除发送数组时 Rust 误当单 ID（`POST /api/delete-file`）

**复现路径（前端）**：文件列表勾选 ≥2 项 → 点“🗑️ 批量删除” → `promptBatchDelete()`（`index.html:5005`）→ `fetch("/api/delete-file", {body: JSON.stringify({ fileId: ids })})`（`index.html:5016`，`ids` 为 `Array.from(selectedFileIds)`）。

**旧版行为**：`web_server.py:13109-13124` 把 `body.get("fileId")` 直接传给 `client.delete_file(file_id)`；`guangyapan/client.py:857-860` 明确处理两种输入：

```python
file_ids = [file_id] if isinstance(file_id, str) else list(file_id)
res = self._post("/userres/v1/file/delete_file", {"fileIds": file_ids})
```

**Rust 行为**：`src/cloud/routes.rs:1136-1145` 只取单值：

```rust
let id = body.get("fileId").map(value_to_text).unwrap_or_default();
...
match client.delete_file(id).await
```

`value_to_text`（`src/web.rs:1093-1099`）对数组走 `other.to_string()` → 得到 JSON 文本 `["id1","id2"]` 作为**一个** fileId；`business.rs:208-210` 再包成 `fileIds: ["[\"id1\",\"id2\"]"]` 提交，云端无法按 ID 删除，用户看到“批量删除失败”。

**现有测试缺口**：`tests/remaining_parity/test_cloud_file_offline_contract.py:217-234` 只断言 `{"fileId":"f9"}`；无批量数组用例；前端 `promptBatchDelete` 无 JS 测试。

**建议修复**（先红后绿）：
1. Rust `post_delete_file` 改为提取 ID 列表：`fileId` 支持 `String` / `Array<String>`（并兼容旧调用方可能用的 `fileIds` 数组），空则 400 `{"error":"请提供 fileId"}`；调用 `client.delete_files(&ids)`。
2. 成功返回保持旧版兼容：`{"status":"success","msg":"删除成功", ...reply}`（保留现有字段）。
3. 错误分支与旧版对齐：云端业务失败返回 400 `{error: msg}`（与 #57 一并裁决），异常 500。
4. 测试：
   - Rust 单测：`POST /api/delete-file {"fileId":["a","b"]}` 断言上游收到 `{"fileIds":["a","b"]}`；`{"fileId":"a"}` 仍兼容；`{"fileId":[]}`/缺失 → 400。
   - `tests/remaining_parity` 增加批量删除契约（FILE-07b）。
   - UI/E2E（Node VM 或 Playwright，隔离桩）：勾选两个文件+一个文件夹 → 点批量删除 → 断言请求体 `fileId` 为 3 元素数组、确认后清空选择并刷新列表。

### P2-G1 日志中心业务事件缺失

**旧版**（`a422a06:guangyapan/web_server.py`，约 80 处 `app.log`）在下列动作写入日志：
- `system`：Web 密码验证成功/失败/修改/关闭（`536,543,566,582`）、下载目录/并发/分页修改（`594,1815-1845`）、账号扫码/短信/Token 登录成功与失败、退出（`12550-12603`）、文件创建/移动/删除/回收站还原/彻底删除/清空（`13080-13152`）、上传单文件/文件夹开始与结果（`692-1015,13342-13456`）。
- `download`：添加任务、批量入队、开始/完成/未完成/异常、重试/取消/取消全部/移除/清理（`1877-2238`）。
- `cloud`：提交磁链/种子成功/失败、创建同名文件夹、清理/删除/重试/暂停（`1713,12909-13064`）。
- `strm`：同步与清除（Rust 已实现）。

**Rust 现状**：`git grep '\.log(' origin/main -- src` 仅有 `web.rs:298-311`（启动 2 条）、`local_admin/logs.rs:264`（清空）、`local_admin/mod.rs:336`（前端上报）、`strm_routes.rs:102`（STRM）。`auth_routes.rs`、`cloud/routes.rs`、`transfers.rs`、`transfer_exec/*` 均未接入 `LogStore`，日志页 `download`/`cloud`/`system` 分类为空，`/api/logs/export` 同样缺失。

**影响**：不阻断下载/上传/登录，但“日志中心”页与导出功能的内容严重缺项（用户可见功能退化）。

**建议修复**：为 `AppState` 提供可选的 `LogStore` 句柄（与 `local_admin` 共享同一 `Arc`），按旧版文案在关键分支补日志（至少覆盖：账号 5 类事件、添加/批量/完成/失败/取消/重试下载、上传开始/完成/失败/取消、磁链提交/清理/删除/重试/暂停、文件创建/移动/删除/回收站、设置变更）。补 `cargo test` 断言各分类计数与关键文案；`tests/local_web_parity` 校验 `GET /api/logs?category=download|cloud` 非空。

### P3-G1 目标盘容量提示被隐藏（`freeBytes/totalBytes=0`）

- 前端 `updateDlTargetDiskSpace`（`index.html:5087-5120`）调用 `/api/fs/browse?path=`，仅在 `data.totalBytes > 0` 时显示“剩余可用/总容量”与“空间不足”拦截。
- 旧版 `web_server.py:12404-12431` 使用 `shutil.disk_usage(target_path)` 返回真实值。
- Rust `local_admin/fs.rs:304-305` 固定 `freeBytes:0,totalBytes:0`（`src/local_admin/README.md` 差异 2，不引入 `statvfs` FFI），导致 Rust UI 永远不显示容量，也不禁用超容量下载按钮。
- 建议：要么实现容量查询（平台可用的 `statvfs`/`GetDiskFreeSpaceEx` 或复用已有 crate）并加 Rust 单测；要么在 README/README 页面标注已知降级并接受。UI 测试：桩 `totalBytes:0` 时不报错、`totalBytes>0 && freeBytes<bytes` 时禁用提交按钮。

### P3-G2 运行版本号与 FPK manifest 不一致

- 设置页 `loadSettings`（`index.html:6276-6279`）把 `/api/settings` 的 `version` 显示为 `v{version}`；`src/web.rs:38` 为 `"1.2.19"`（与旧版 `APP_VERSION` 一致），启动日志（`web.rs:301`）同值。
- 但 Rust 测试包 `packaging/rust/manifest:2` 为 `version="1.3.0-rust.1"`（`packaging/rust/ui/config` 只含端口/appid）。
- 建议：Rust profile 编译期注入版本（如 `env!("CARGO_PKG_VERSION")` 或构建脚本读取 manifest/feature），或在文档明确“页面版本沿用 1.2.19 为有意对齐旧版”，并加契约测试锁定。

### P3-G3 `/api/delete-file` 错误状态码 500 vs 400

- 旧版 `web_server.py:13117-13118`：云端 `code != 0` → HTTP 400 `{"error": msg}`。
- Rust `cloud/routes.rs:1152`：`business.rs:198-199` 对 `!code_ok` 返回 `CloudError::Api` → 500。
- 前端两版都进入错误 `alert`，用户文案一致；但违反旧版契约，且与 D32 “错误响应保持旧 `{"error":...}`、云端异常 500”的细化需要统一。建议区分“业务 code 非 0（400）”与“传输/解析异常（500）”，补契约测试。

---

## 6. 隐藏问题类别核查（任务指定清单 + 额外发现）

| 类别 | 核查方法 | 结果 |
| --- | --- | --- |
| 写死端口/地址/版本 | `grep -nE '8998\|8999\|127\.0\.0\.1\|192\.168\|version'` 内嵌页；对比 `web.rs:38`、`packaging/rust/manifest`、`packaging/rust/ui/config` | HTML 已无 8998（D41 动态生成）；剩余 `127.0.0.1` 均为 JS 兜底默认值；Rust 默认端口 8999 与 manifest/ui config 一致；版本字符串差异见 P3-G2 |
| `input` 类型与 CSS token | 统计 `<input type>` 分布（checkbox 25、file 3、number 10、password 4、tel 1、text 16）；对比基础控件选择器与 `--bg-tertiary`/`color-scheme` | D41 已把 `tel/email/url` 加入基础规则并补两主题 token；`number` 字段均有 `.form-input` 或行内样式，与旧版一致；无未定义 CSS 变量残留（`--bg-tertiary` 已定义） |
| 状态显隐 | 对比 `applyStrmEnabledState`/`refreshStrmQuickActionVisibility`/批量按钮/锁屏/空态显隐 | D41 修复 STRM 关闭态快捷按钮残留；其余与旧版一致；无新增隐藏 bug |
| 批量目录 | 前端多选同时包含 `resType===2`；后端 `batch-download`（D42）、`files/move`、`trash/restore`、`trash/delete` 均支持数组；`delete-file` 数组见 P1-G1 | 文件夹下载/移动/回收站 OK；**批量删除文件+文件夹均受 P1-G1 影响** |
| 错误分支 | 逐端点核对前端 `res.ok/d.error/d.success/status` 判据与 Rust 返回 | 除 P3-G3 外一致；创建文件夹成功判据 `msg === "success"` 或 `code === 0` 由云端透传满足；登录失败 `{status:"failed",error}` 与 500 `{error}` 前端都能显示 |
| DOM id 引用完整性 | 提取 296 个字面 `getElementById` 引用 vs 351 个 `id=` 属性（含运行时动态创建） | 仅 `globalErrorBanner`、`fileListStatsText` 静态不存在，但均由 JS 动态创建（`index.html:3879-3900,4799`），非缺陷 |
| 事件绑定/未定义函数 | 提取 230 个内联事件属性调用的函数名与 227 个 `function` 定义比对 | 除标准内置方法外无未定义 handler；D27 `handleUserAction` 存在且已测试 |
| 死代码 | 统计仅在定义处出现一次的函数 | 仅 `deleteOfflineTask`（`index.html:6246`），旧版同样未被调用；非 Rust 回归 |
| 静态资源引用 | 提取 HTML `<link>/<script>/<img>/url()` 引用并比对 Rust 路由 + `static_assets.rs` 常量 | 4 个实际引用全部有路由且字节一致；额外 `/brand_*`、`/icon-256.png` 旧版也提供，Rust 同；无外链 CDN 依赖 |
| 前端其它超时/重试 | 检查 `setInterval`/`setTimeout` 轮询 API | 与旧版完全一致（summary 1200ms、transfers 轮询、登录 polling 等）；`updateGlobalSpeed` 在 `document.hidden`/未初始化时跳过，同旧版 |

---

## 7. 静态资源与 `ui/images` 27 项核对

- `src/static_assets.rs:23-35` 内嵌 7 份资产：`INDEX_HTML`、`QRCODE_JS`、`EMPTY_PNG`、`BRAND_SVG`、`BRAND_PNG`、`ICON_256_PNG`、`FAVICON_ICO`；`embedded_assets_match_pinned_responses`（`static_assets.rs:76+`）钉死长度与 sha256（`INDEX_HTML.len()==448_768`、`QRCODE_JS 19_927`、`EMPTY_PNG 26_330`、`BRAND_SVG 6_898`、`BRAND_PNG 68_829`、`ICON_256_PNG 31_341`、`FAVICON_ICO 41_962`）。
- `src/web.rs:205-213` 9 条静态路由（`/`、`/index.html`、`/qrcode.min.js`、`/empty.png`、`/brand_guangya_txt.svg`、`/brand_logo_text.png`、`/icon.png`、`/icon-256.png`、`/favicon.ico`）；Content-Type/Cache-Control 与旧版 `web_server.py:12055-12160` 逐项一致（动态 JS/SVG/PNG `public, max-age=86400`，图标/favicon `no-cache, no-store, must-revalidate`）。
- 内嵌页引用：`/favicon.ico?v=1.1.1`、`/icon.png?v=1.1.1`、`/qrcode.min.js`、`/empty.png`（两处空态）——全部命中路由；HTML 不引用 `ui/images/*`（这些是 fnOS 桌面图标载荷）。
- `ui/images`：
  - 仓库跟踪 24 个文件（`a422a06` 与 `origin/main` 相同，无增删；含 `16/32/48/64/128/256/512.png`、`icon-*.png`、`icon_*.png`、`icon_{0}.png`、`{0}.png`、`icon-{0}.png`、`0.png`、`icon_0.png`、`icon.png` 等，其中 `ui/images/icon-{0}.png` 与旧版相同为占位生成物）。
  - 实际 FPK 载荷打包 27 项（`packaging/README.md:39,108`；`build_fpk.py:124-135`；`packaging/fpk-packager/src/packager.rs:297-329`）：7 尺寸 × 3 命名 = 21，加 6 特殊别名 = 27。D28 起 Rust profile 对 7 尺寸优先采用仓库 `ui/images/<size>.png`/`guangyapan/icon-{size}.png`，6 个 `{0}` 别名用官方 `icon.png`，与已安装 Python 版一致；`add_ui_config_and_images` 单测（`packager.rs:668-730`）已覆盖。

---

## 8. 测试缺口与建议

### 现有覆盖（Rust 侧 UI/前端相关）
- `tests/ui_parity/`：仅 3 个 Node VM 脚本——`test_login_dropdown_binding.mjs`（4 项，D27）、`test_folder_icon_rendering.mjs`（8 项，D31）、`test_d41_inputs_strm_port.mjs`（6 项，D41）。均隔离执行真实内嵌 HTML/JS + DOM 桩，不启动服务。
- `src/static_assets.rs`：7 个 `#[test]`（哈希/长度/静态契约）。
- `tests/gap_audit/probe_routes.py`：静态路由+前端 fetch 端点双向对账（D30），不校验请求体/响应字段/行为。
- `tests/remaining_parity`、`tests/local_web_parity`、`tests/auth_parity` 等：后端 HTTP 契约（部分覆盖前端调用的端点，但以 `curl` 式合成请求为主，不驱动前端 JS）。
- `tests/queue_persistence`、`tests/download_parity`、`tests/oss_parity`：调度/协议层。

### 缺口
1. **批量动作**：`POST /api/delete-file` 批量数组无任何测试（P1-G1 因此漏检）；`files/move`、`trash/restore|delete` 批量也缺少前端请求体形状的回归测试。
2. **登录 3 流程的 UI 交互**：无 Node/Playwright 测试覆盖打开弹窗 → 切换 QR/短信/Token 标签 → 校验请求体/成功刷新（`initUser/loadFiles/loadCloudTasks`）；现有只有后端契约。
3. **后端响应字段 vs 前端读取字段**的自动对账缺失：没有测试把 `index.html` 中的 `data.xxx` 读取集合与 Rust JSON 输出键对比（手工审计才能发现版本/容量/字段问题）。
4. **日志中心**：无测试断言“完成一次下载/上传/登录/云添加后 `GET /api/logs?category=...` 出现对应事件”（P2-G1 漏检）。
5. **重复文件/批量下载 UI**：无测试覆盖 `fs/check-file` 冲突弹窗、批量下载冲突策略与“文件夹展开中”提示。
6. **STRM 快捷生成**：无测试覆盖 `singleFile`/`keepRootFolder` 请求体到 sync 参数映射的端到端（仅有后端单测）。
7. **设置页/选择器**：无测试覆盖 `updateDlTargetDiskSpace` 在 `freeBytes=0` 下的降级表现、目录选择器面包屑与 `mkdir`。
8. **真实浏览器/真机**：所有前端行为仍是静态/VM 桩，无真实 Chrome 点击、无真实 fnOS 8999 页面验证。

### 建议新增测试（按性价比）
- 高：`tests/ui_parity/test_batch_delete_payload.mjs`（拦截 `fetch` 断言 `fileId` 为数组；同时可作为 P1-G1 的红测）；Rust `routes.rs` 单测覆盖数组/字符串/空。
- 高：`tests/logs_events`（隔离宿主，触发登录/下载/上传/文件/云添加后断言 `categories` 计数与关键文案）。
- 中：`probe_routes.py` 扩展为“前端字段读取 vs Rust 响应键”静态对账（从 `index.html` 收集 `d./data./json.` 字段，对每个 handler 的 `json!`/透传字段做白名单比对）。
- 中：Node VM 测试登录三流程请求体与成功后的刷新调用序列；批量下载/重复文件弹窗。
- 低：`deleteOfflineTask` 死代码清理后回归。

---

## 9. 已确认对齐 / 误报排除

1. **D30 报告中的旧缺口在当前 main 已关闭**：`/api/transfers/summary` 已实现（`cloud/routes.rs:2152`，D29）；JSON `Content-Type: application/json; charset=utf-8`（`web.rs:338`）；通用 `OPTIONS` 与 `HEAD` 协议拦截（`web.rs:241-276`，D32）；`/api/logs/report` 字段类型容忍（D32）；非对象 JSON 收紧等已记录在 `docs/rust-function-gap-audit.md` 与 `src/local_admin/README.md`。**不要按 D30 旧结论重复上报。**
2. **D41 / D42 已合入 `origin/main`**：`b962fde` 与 `88c5a25` 分别包含 `6271881` / `a73176c` 的完整补丁（`git diff 6271881 b962fde` 为空）。D41 的三处修复（tel 样式/STRM 显隐/动态端口）与 D42（批量下载文件夹递归）均不再列为 gap。
3. **D27/D31 有意偏离**：`#userActionBtn` 的 `handleUserAction()` 与文件夹 SVG 图标是已批准改动，不是回归；旧版缺陷在封存归档中保留。
4. **D28 图标字节**：Rust 静态 `/icon.png`、`/icon-256.png` 使用官方 `icon.png` 字节（sha256 `e22af...`）而非源码 `icon-256.png`（`86208...`），与安装版 Python 一致；`ui/images` 27 项由打包器单独生成。
5. **D40 下载 URL 来源校验**：合法下载 URL 原样返回；仅非法/伪造来源从旧版透传改为 502，属安全收紧，不是前端动作缺口。
6. **旧版前端同样存在的问题（非 Rust 回归）**：`deleteOfflineTask` 死代码；`fileListStatsText`/`globalErrorBanner` 仅动态创建；`input[type=number]` 基础选择器不在统一规则内（已由 `.form-input`/行内样式覆盖）；多文件本机上传 `fetch` 不带 `X-Web-Session` 头（依赖 Cookie，旧版相同）。
7. **前端未调用但旧版后端已注册的路由**(`/api/cloud-add/torrent`、`/api/upload/tasks`、`/api/transfers/upload-cancel`、`/api/transfers/upload-clear`、`/api/strm/status`)：Rust 全部提供,非缺口(D30 §5.5 已登记)。
8. **前端无 `MISSING` 端点**：59 个唯一 fetch 目标逐一在 Rust 路由表命中（`web.rs`、`cloud/routes.rs`、`cloud/auth_routes.rs`、`strm_routes.rs`、`transfer_routes.rs`、`local_admin/mod.rs`、`version_routes.rs`）。

---

## 10. UNKNOWN / 未验项（不得自签放行）

1. **真实云端登录链路**：扫码（`/api/auth/device-code`→官方扫码→`poll-login`）、短信（真实验证码/盾牌验证码）、Token 导入三个流程仅在契约/桩层面核对，未在真实飞牛 NAS 浏览器 + 真实光鸭账号验证（沿用 D20/D26 记录）。
2. **真实 OSS 上传与下载**：本机/文件夹上传、秒传、断点/取消、下载落盘均未访问真实 OSS/云端；D36–D40 修复仅有单测/隔离桩。
3. **真实 GitHub 更新检查**：`/api/version/check` 需出站 HTTPS，本次未联网；`error_hint`/缓存逻辑以代码与单测核对。
4. **真实 fnOS 文件系统**：`/api/fs/browse` 的共享目录/存储卷发现、`freeBytes` 修复（若做）、`/api/fs/mkdir` 实际权限与 SMB 共享路径未在 NAS 验证。
5. **真实浏览器点击与响应式布局**：D27/D31/D41 的 Node VM 测试只验证 DOM 契约/JS 逻辑，未在真实 Chrome/Safari/手机浏览器上验证图标渲染、移动端表格/弹窗、`type=tel` 聚焦样式。
6. **STRM 网关播放**：302 重定向/Range 代理在真实播放器（PotPlayer/VLC/Infuse）与真实云直链下的表现未验证；本次只核对路由与状态字段。
7. **性能/并发与长时间轮询**：`/api/transfers/summary` 1200ms 轮询、日志 400ms 增量轮询在长时运行下的资源占用未压测。

---

## 附：本次审计新增文件

- `docs/audit/legacy-frontend-action-parity.md`（本报告）

未修改任何业务代码、测试、断言、旧版源码或归档内容。