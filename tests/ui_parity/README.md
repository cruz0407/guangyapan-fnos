# D27 · 顶部“登录”下拉条目绑定回归测试（`tests/ui_parity/`）

## 背景

旧版封存 `a422a06` 的前端里，顶部账号胶囊下拉条目 `#userActionBtn` 的
`onclick` 写死为 `confirmLogout()`；`initUser()` 在未登录分支只把该条目的文案
改成 `🔑 登录` 并把 class 换成 `btn-primary btn-sm`，不改事件绑定。结果是未登录
用户点击这个“登录”条目时，实际执行 `confirmLogout()`，弹出
`确定要退出当前光鸭网盘账号吗？退出后将无法浏览和下载网盘文件。`，确认后还会
`POST /api/auth/logout` 清掉云端令牌。Rust 迁移原样承载了内嵌 HTML，因此这是
旧版继承缺陷，不是 Rust 移植回归。

## 修复

`assets/web/index.html` 仅改一处属性（有意偏离旧版字节）：

```diff
-<div class="user-dropdown-item danger" id="userActionBtn" onclick="confirmLogout()">
+<div class="user-dropdown-item danger" id="userActionBtn" onclick="handleUserAction()">
```

`handleUserAction()`（页面已有函数）按 `isLoggedIn` 分发：已登录仍走
`confirmLogout()`（下拉条目文案此时是 `🚪 退出`），未登录走 `openLoginModal()`。
下拉容器自带 `onclick="event.stopPropagation()"`，不会冒泡到胶囊本体；`initUser()`
不写 `onclick`，不会二次绑定。设置页显式退出按钮 `#settingLogoutBtn` 仍直接绑定
`confirmLogout()`，行为不变。

`src/static_assets.rs`：更新 `INDEX_HTML` 钉死长度/哈希（440964 → 440967，
sha256 `a2b07a68…075c542`，仅多 3 字节 `confirmLogout()` → `handleUserAction()`），
其余静态资源仍与 `a422a06` 字节一致；并新增 `cargo test` 内的静态契约测试。

## 运行

```bash
# JS 行为回归（Node ≥ 18，无第三方依赖，仅执行真实内嵌 HTML/JS + 最小 DOM 桩 + 合成 /api/user）
node tests/ui_parity/test_login_dropdown_binding.mjs

# Rust 静态契约（随 cargo test 运行）
cargo test --bin guangyapan-rs static_assets::tests
```

隔离性：不启动服务、不访问网络/云/NAS/真实账号；`/api/user` 使用合成载荷
（`is_logged_in:false` 与 `is_logged_in:true, name:"合成测试用户"`）。

## 覆盖（4 项 JS 行为 + 2 项 Rust 静态断言）

| 用例 | 断言 |
| --- | --- |
| 标记契约 | `#userActionBtn` 的 `onclick === "handleUserAction()"`，唯一 id；`#settingLogoutBtn` 仍为 `confirmLogout()` |
| 未登录点击“🔑 登录” | `initUser` 后文案为 `🔑 登录`；点击只打开 `loginModal`，不弹 `confirm(...)`、不出现 `POST /api/auth/logout`、无 `alert` |
| 已登录点击“🚪 退出” | 文案为 `🚪 退出`；点击弹旧版退出确认，确认后 `POST /api/auth/logout` → `GET /api/user`，toast `已成功退出登录` |
| 已登录但取消确认 | 弹确认但不发 `POST /api/auth/logout` |

## 红绿证据（本地实跑）

- 红（把 `onclick` 还原为 `confirmLogout()`）：Node 4 项中 3 项 FAIL（`markup`、未登录点击、
  已登录点击均因 handler 为 `confirmLogout()` 失败）；`cargo test` 中
  `embedded_assets_match_pinned_responses`（长度 440964 vs 440967）与
  `login_dropdown_row_dispatches_by_account_state_not_unconditional_logout` 失败。
- 绿（修复后）：Node `4/4 checks passed`；`cargo test --bin guangyapan-rs static_assets::tests`
  3/3 通过。

## 未验真机项

- 未在真实飞牛 NAS / 浏览器上做点击验证；需用户在 8999 实机页面确认未登录时点下拉
  “登录”打开登录弹窗、已登录时点“退出”仍弹退出确认且可退出。
- 旧版 Python 包（`guangyapan/web_server.py` 内 `HTML_PAGE`）与封存 `a422a06` 未改动，
  保留旧行为；本仓库 `build_fpk.py` 的旧版打包读取的仍是旧版 `HTML_PAGE`。
---

## D31 · 网盘文件列表文件夹图标统一为固定黄色内联 SVG（`tests/ui_parity/`）

### 背景

Python/Rust 两版文件列表都用 emoji `📁` 渲染文件夹，CSS 尺寸相同，但真机上
`📁` 由客户端/系统 emoji 字体绘制（部分环境显示为扁平/异色/单色图标），与旧版
NAS 浏览器里的黄色文件夹观感不一致。`src/web.rs` 内嵌的 `assets/web/index.html`
直接决定 Rust 版页面，因此仅在 Rust 内嵌页面把文件夹图标改成页面内的固定黄色
内联 SVG，不依赖外网或系统字体。

### 修复

- `assets/web/index.html`：
  - 新增 CSS `.folder-icon`：`width: 1em; height: 1em; display: inline-block;
    vertical-align: middle; flex-shrink: 0;`，沿用原有 `font-size`（20px 列表、
    38px 网格、26px 文件夹卡片等）驱动尺寸，不改变布局。
  - 新增 JS 常量 `FOLDER_ICON_SVG` 与 `getFolderIcon()`：返回内联
    `<svg class="folder-icon" viewBox="0 0 24 24">`，黄色文件夹（`#E0A100` 背板 +
    `#FFC83D` 前板），无任何 URL 引用。
  - 文件列表（表格/网格）、回收站列表、网盘目录树、NAS 文件夹选择器、NAS 文件
    选择器文件夹项、下载确认弹窗（单项与批量列表）、快速 STRM 弹窗、上传任务列表
    以及静态文件夹/目标目录指示都改用该 SVG（含“新建文件夹”的 `📁⁺` 改为同款
    文件夹 + 加号路径）；`itemIcon` 通过 `innerHTML` 写入。
  - `loadFolderPickerList` 仍保留对旧版服务端返回的 `📁` 名称前缀解析（去掉前缀
    后显示名称），仅图标改为 SVG。
  - 其他文件类型 emoji（`🎬🎵🖼️📦⚡📝📄`）、`💽`/`🏠` 存储卷与共享图标、D27 的
    `handleUserAction()`/`confirmLogout()` 绑定及全部点击/选择/折叠/路径逻辑不变。
- `src/static_assets.rs`：`INDEX_HTML` 钉死长度/哈希更新为
  `446_068` / `sha256 109f5134ca260bcd9e65b7fb969e44230589bc9e560a84448d02617d3ec0ac70`
  （D27 的 440_967 上加 5_101 字节，全部为文件夹图标 SVG/CSS/替换）；
  `embedded_assets_match_pinned_responses` 注释记录 D27/D31 两处有意 UI 修改；
  新增 `folder_rows_render_fixed_svg_icon_without_emoji` 静态契约测试
  （不新增静态文件，无需新路由/缓存头）。其余静态资源哈希不变。

### 运行

```bash
node tests/ui_parity/test_folder_icon_rendering.mjs
node tests/ui_parity/test_login_dropdown_binding.mjs
cargo test --locked --bin guangyapan-rs static_assets::tests
```

`test_folder_icon_rendering.mjs` 隔离执行真实内嵌 HTML/JS + 最小 DOM 桩 + 合成
接口数据，不启动服务、不访问网络/云/NAS/真实账号。

### 覆盖（8 项 Node 检查 + 1 项 Rust 静态测试）

| 用例 | 断言 |
| --- | --- |
| 标记契约 | `.folder-icon` CSS 为 1em 尺寸；内联 SVG 含 `#E0A100`/`#FFC83D`、无 `http`；HTML 中 `📁` 仅剩 `loadFolderPickerList` 旧名称前缀解析两行；D27 绑定与文件 emoji 保留 |
| 表格视图 | 文件夹行 `<span class="file-icon"><svg class="folder-icon">` 且无 `📁`，`navigateTo(...)`、复选框、STRM 按钮、`--` 大小不变；文件行保留 `🎬` 与 `promptStartDownload(...)` |
| 网格视图 | 文件夹卡片 SVG + “文件夹”标签 + 点击回调仍导航；文件卡片保留 `🎬` 与下载回调 |
| 回收站列表 | 文件夹行 SVG、无 `📁`，还原回调不变；`report.pdf` 保留 `📝` |
| 网盘目录树 | 根 + 子节点均 SVG、无 `📁`，`▼` 折叠箭头、`selectCloudTreeNode`/`toggleCloudTreeNode`、选中态不变 |
| NAS 文件夹选择器 | 文件夹项 SVG、无 `📁`，旧 `📁 影视剧` 前缀仍被剥离、共享加粗样式/路径选择回调/当前路径/底部路径/面包屑不变；存储卷保留 `💽` |
| NAS 文件选择器 | 文件夹项 SVG、无 `📁`；文件项保留 `📝` |
| 上传任务列表 | 文件夹任务 SVG、无 `📁`，`🖥️ NAS 磁盘` 来源标签不变；文件任务保留 `🎬` |

### 本地验证结果

- `node tests/ui_parity/test_folder_icon_rendering.mjs`：8/8 passed；
  `node tests/ui_parity/test_login_dropdown_binding.mjs`：4/4 passed（D27 无回归）。
- `cargo fmt --all -- --check`：通过；`cargo clippy --locked --all-targets -- -D warnings`：通过；
  `cargo test --locked`：95 passed（`static_assets::tests` 4/4）。
- `python -m unittest -v tests.packaging_ci.test_verify_fpk tests.packaging_ci.test_deploy_compat`：30 passed；
  `tests.packaging_parity.test_packaging_parity`+`test_lifecycle_stop.LifecycleStaticTests`：15 passed；
  `python -m tests.packaging_parity.run_parity`：ok=true；
  `tests.packaging_audit.test_packaging_audit`：1 passed。

### 未验真机项

- 未在真实 fnOS / 浏览器上确认新黄色文件夹 SVG 的实际显示与像素尺寸（需用户在
  8999 实机页面确认文件列表/网格/目录树/选择器/回收站/上传任务里的文件夹图标）。
- 未改动旧版 Python `guangyapan/web_server.py` 内 `HTML_PAGE`、归档/其他分支/CI，
  未推送、未发布、未触碰真实云/NAS。

---

## D41 · 短信手机号输入框样式 / STRM 快捷按钮显隐 / 动态端口（`tests/ui_parity/`）

### 背景与根因

- 短信登录页 `#inputSmsPhone`（`<input type="tel">`）缺少基础样式：页面基础输入框
  规则只列了 `input[type="text"]`、`password`、`search`，漏了 `tel`，导致聚焦时
  仍使用浏览器原生边框/直角/白底；旧版 `a422a06:guangyapan/web_server.py` 同样
  遗漏，Rust 内嵌页面原样继承了该缺陷。
- STRM 已关闭时，文件页工具栏「生成 STRM」和行内「🎬 STRM」按钮仍显示。
- 设置页“网页独立访问地址”及 STRM base_url 默认/placeholder/自动填充写死
  `8998`，而 Rust FPK 实际服务在 `8999`。

### 修复（仅 `assets/web/index.html`）

- 基础输入框选择器加入 `input[type="tel"]`、`input[type="email"]`、
  `input[type="url"]`，与 `type="text"` 共享背景 `var(--bg-input)`、
  `1px solid var(--border)`、`var(--radius-sm)` 圆角、`8px 12px` 内边距、文字色
  和 `input:focus` 的橙色边框 + `var(--brand-alpha-15)` 光晕。
- `:root` 与 `body[data-theme="dark"]` 均补充 `--bg-tertiary`（`#eef0f3` /
  `#303236`），`+86` 前缀改用 `var(--bg-tertiary)` 不再使用未定义 fallback；
  `body` 增加 `color-scheme: light`，暗色主题增加 `color-scheme: dark`。
- 工具栏按钮新增稳定 id `toolbarQuickStrmBtn`，行内文件夹/视频 STRM 按钮新增
  `.row-strm-btn`；新增 `refreshStrmQuickActionVisibility()`，按
  `strmState.enabled === false` 设置 `display: none`（开启恢复 `""`）。它在
  `applyStrmEnabledState()` 与 `renderFileList()`（入口及表格行重建后）调用，
  设置页开关切换后无需刷新页面即时生效；设置页启用开关、横幅、立即同步、
  清除已生成 STRM 均保留。
- 新增 `getCurrentWebAccessInfo()` / `buildAccessUrlForHost()`，由
  `window.location.origin` / `protocol` / `hostname` / `port` 动态生成当前地址：
  `aboutWebAccessLink` / `aboutWebAccessCode` / `aboutWebAccessPort` 及文案改为
  “当前端口”；STRM `cfg.base_url` 缺省 fallback、`autoFillStrmBaseUrl()` 与
  `strmBaseUrlInput` placeholder 均使用当前页面协议+端口。已保存的 `cfg.base_url`
  仍优先原样使用，不改写。
- `src/static_assets.rs`：`INDEX_HTML` 钉死长度/哈希更新为 `448_768` /
  `sha256 d8a9ca695c4b0da87d2b8631eab5a8b17d1820dc2f6a78c21feac6f874f404a1`，
  新增 3 项静态契约测试及 `tests/ui_parity/test_d41_inputs_strm_port.mjs`。

### 运行

```bash
node tests/ui_parity/test_d41_inputs_strm_port.mjs
node tests/ui_parity/test_folder_icon_rendering.mjs
node tests/ui_parity/test_login_dropdown_binding.mjs
cargo test --locked --bin guangyapan-rs static_assets::tests
```

### 未验真机项

- 未在真实 fnOS / 浏览器确认手机号框暗色背景、圆角、橙色聚焦与验证码框视觉一致；
  未在 8999 实机确认应用介绍地址、STRM 默认地址与开关切换后工具栏/行内按钮即时
  隐藏恢复。未改旧版/归档/后端，未推送、未发布、未触碰真实云/NAS。

---

## D50 · 无感增量更新 / 首页分类抽拉抽屉 / 设置页下载缓冲上限（`tests/ui_parity/`）

### 背景

用户反馈「云添加」提交成功后整页刷新闪烁，并且同类问题扩散到网盘文件删除、回收站、
传输/上传队列轮询、日志、STRM 列表。原因统一是：操作成功后 `loadFiles()` /
`loadTrashFiles()` / `loadCloudTasks()` 整表 `innerHTML = ""` 重建 + 显示加载占位，
以及各轮询每 1.5s~5s 无条件重建全部卡片，导致闪烁、滚动位置/勾选/展开状态丢失。

### 修复（仅 `assets/web/index.html`）

- **共享 keyed 增量助手**：新增 `incrementalKeyedPatch(container, items, {keyOf, create, update, signature, placeholder})`
  以及 `setTextIfChanged` / `setHtmlIfChanged` / `incrementalSignature` / `incrementalNodeKey` /
  `incrementalRemoveNode`。未变化 key 不碰 DOM，变化 key 原地更新节点，新增按顺序插入，
  消失的 key 删除；空态/加载占位同样按内容去重。所有渲染文本继续经 `escapeHtml` / `escapeJsAttr`，
  无新增 HTML 注入面。
- **云添加**：`confirmSubmitCloudAdd` 成功后立即用返回的 `d.data.taskId` + 已知 resolve
  信息 `upsertOfflineTask(...)` 插入列表并 `switchView("offline", { skipLoad: true })`
  （不再二次请求 `/api/cloud-add/tasks`、不再清空容器/显示占位）。`loadCloudTasks` 保留
  20s 内的 `_optimistic` 任务直到服务端列表确认，随后按 key 合并。`renderOfflineTasks`
  改为 keyed patch（`buildOfflineTaskCardHtml`）；计数/角标用 `setTextIfChanged`。
  `pauseOfflineTask`/`retryOfflineTask`/`confirmDeleteCloudTask`/`clearOfflineTaskRecords`
  先原地更新卡片（失败 `upsertOfflineTask(prevTask)` 或 `restoreOfflineTasks(snapshot)` 回滚 + 提示）；
  `clear` 仅在 `d.failed` 时静默对账。
- **网盘文件列表**：`renderFileList` 表格/网格改为 keyed patch（`buildFileRowHtml` /
  `buildFileGridCardHtml` + 独立选中态同步，勾选不重建行）；`loadFiles(parentId, options)`
  同目录刷新默认静默（不写“正在加载目录文件...”占位、不清选中/页码），换目录仍保留加载占位。
  `deleteFile` / `promptBatchDelete` 先 `removeFileRowsInPlace(...)` 原地移除（同步
  `currentRawFiles`/筛选/分页/选中），失败 `restoreFileListState(snapshot)` 回滚并提示；
  删空当前页由 `renderFileList` 自动夹到上一页并用已加载数据补齐，不重新拉取。
  移动成功后本地移走节点、新建文件夹本地插入节点；上传完成统一走静默 `loadFiles`。
- **回收站**：`renderTrashList` keyed patch（`buildTrashRowHtml`，选中态独立同步）；
  `loadTrashFiles` 仅首次显示“正在加载回收站文件...”占位并保留仍存在项的勾选；
  还原/删除/批量/清空均先 `removeTrashItemsOptimistically` 原地移除，失败
  `restoreTrashSnapshot(snapshot)` 回滚；清空才回到整体空态。
- **传输/上传队列**：`renderTransfers`（`buildTransferCardHtml`，排队序号并入签名）与
  `renderUploadTransfers`（`buildUploadCardHtml`）改 keyed patch，轮询相同数据零 DOM 写入。
- **日志**：`loadLogs` 增量轮询时仅把新到的匹配条目 `insertAdjacentHTML("beforeend")`
  追加（`buildLogEntryHtml`，维护 `renderedLogViewKey/renderedLogIds`），不再整段重建；
  筛选/切分类/清空仍走 `renderLogs` 并按原 `forceScroll`/`logAutoScroll` 滚动。
- **STRM**：`renderStrmStatus` 的 recent 列表改 keyed patch（`buildStrmRecentRowHtml`），
  日志文本用 `setTextIfChanged` 并仅在变化时滚动到底；sync 取消/清空/轮询不再重建未变项。
- **首页分类抽拉抽屉**：全局 header 内 `#categoryTabsNav` 移入 `#view-files` 工具条右侧，
  新增入口按钮 `#categoryDrawerToggleBtn`（显示当前分类文案 `#categoryDrawerToggleLabel`，初始“全部 ▾”）、
  抽屉 `#categoryDrawer`（`.cat-drawer` 默认收起、`opacity/transform/max-height` 过渡展开，
  `.cat-drawer.open` 才可交互）。保留 7 个 `.cat-tab-item` 与 `switchCategory()` 语义；
  `switchCategory` 调 `syncCategoryDrawerUI()` 并自动收起；空态“显示当前目录所有文件”同样同步。
  点击抽屉外部 / `Esc` 自动关闭（`wrap.contains(target)` 判定内部点击不误关）。
- **设置页下载缓冲上限**：`设置 → 传输限速` 卡片新增 `#settingDownloadBufferInput`
  （`type=number`，`min=64 max=8192 value=512`，单位 KB，文案说明“仅限速时作为每任务批量扣桶上限…
  越大越少限速器开销但内存和进度延迟增加”）。`loadSettings` 读取 `d.download_buffer_kb`；
  `saveTransferLimitSetting` 校验 64-8192 整数（非法即 `alert` + 状态行 ❌ 提示且不 POST），
  合法时随 `download_limit_kbps`/`upload_limit_kbps` 一起 POST `download_buffer_kb`；
  `applyTransferLimits(dl, ul, bufferKb)` 兼容旧调用（弹窗路径带当前缓冲值），服务端回填值规范化后同步输入框。
- `src/static_assets.rs`：`INDEX_HTML` 钉死长度/哈希更新为 `482_144` /
  `sha256 a3825908e693b194249940d8a7d41402813ee99764acc195f90d62d7f06f1a64`；
  新增 `d50_lists_patch_incrementally_with_category_drawer_and_download_buffer_field` 静态契约测试，
  并同步 D31/D41 静态断言到新的行/卡片 builder；其余静态资源哈希不变。

### 运行

```bash
node tests/ui_parity/test_d50_incremental_updates.mjs
node tests/ui_parity/test_d41_inputs_strm_port.mjs
node tests/ui_parity/test_folder_icon_rendering.mjs
node tests/ui_parity/test_login_dropdown_binding.mjs
cargo test --locked --bin guangyapan-rs static_assets::tests
```

### 覆盖（13 项 Node 检查 + 1 项 Rust 静态契约测试）

| 用例 | 断言 |
| --- | --- |
| 标记契约 | 增量助手与各列表 keyed patch 存在、无 `container.innerHTML = ""` 重建；`confirmSubmitCloudAdd` 不调 `loadCloudTasks()`；`deleteFile`/`promptBatchDelete` 不含 `loadFiles(` 且带回滚 |
| 云添加提交 | 仅 1 次 `/api/cloud-add/magnet` 请求；返回 `taskId` 立即插入为新卡；容器 `innerHTML` 写入 0；计数/角标同步 |
| 云轮询 diff | 相同载荷二次 `loadCloudTasks` 卡片节点与文本写入均不变；仅进度变化的那张卡原地更新，容器写入 0 |
| 筛选/计数/按钮 | 全部/下载中/已完成/失败计数正确；运行中卡保留⏸️暂停、已完成卡保留⬇️下载到 NAS；筛选切换复用原节点 |
| 暂停/重试 | 暂停成功原地变“已暂停”+继续按钮；云端 128 失败回滚为下载中并提示；重试成功清 errCode，失败还原失败态 |
| 删除/清空 | 删除成功原地移除卡片且保留其余节点；删除失败回滚并提示；清空仅移除完成/失败记录，失败整体回滚 |
| 文件列表 | 相同数据重渲染零写入、节点不变；勾选不重建行；单删成功原地移除且不请求 `/api/files`；失败还原行与提示 |
| 批量删除/分页 | 第 2 页唯一项删除后夹回第 1 页并用已加载数据补齐，无加载占位/容器清空；失败回滚选中态与行 |
| 静默刷新 | 同目录 `loadFiles` 不写“正在加载目录文件...”占位且复用未变行节点 |
| 回收站 | 相同数据零写入；删除成功原地移除；还原失败回滚并提示；容器未被清空 |
| 传输/上传队列 | 相同数据轮询零写入、节点不变；仅进度变化的卡被重写 |
| 分类抽屉 | header 不含 tabs；`#view-files` 内保留 7 个 `.cat-tab-item`；初始收起；点击展开、选类更新文案/active 并收起；外部点击/Esc 关闭，内部点击不关 |
| 设置缓冲上限 | 输入标记 `min=64 max=8192 value=512`、卡片文案齐全；`loadSettings` 读 `d.download_buffer_kb`；合法保存 POST 含 `download_buffer_kb`；63/8193/非数字被拦截且不发请求；服务端回填 2048 同步输入与状态行 |

### 本地验证结果

- `node tests/ui_parity/test_d50_incremental_updates.mjs`：13/13 passed；
  `test_d41_inputs_strm_port.mjs`：6/6；`test_folder_icon_rendering.mjs`：8/8；`test_login_dropdown_binding.mjs`：4/4。
- `cargo test --locked --bin guangyapan-rs static_assets::tests`：8/8 passed；
  `cargo test --locked --bin guangyapan-rs`：152 passed；`cargo fmt --all -- --check`：通过。

### 保留的必要加载 / 待办

- 首次进入、切换网盘目录（不同 `parentId`）、未登录态：保留“正在加载目录文件...”占位与选择清空。
- 云文件夹树 `loadTreeFolderChildren(pid)` 仍按需重拉目标子树（节点保留展开状态，未改子树级 diff）；
  文件夹选择器/NAS 选择器导航仍为按需加载（非整页刷新）。
- `tests/ui_parity` 未在真实浏览器/真机复测：需用户在 8999 实机确认抽屉动画、云添加即时插入无闪动、
  文件/回收站删除无闪动、队列进度平滑、下载缓冲上限保存与刷新回填。

### 未验真机项

- 未在真实 fnOS / 浏览器打开页面验证视觉动画与滚动位置；未推送、未发布、未触碰真实云/NAS；
  未改动旧版 Python `guangyapan/web_server.py`、归档/其他分支/CI 与 `src/` 后端（`download_buffer_kb`
  需 D49 后端字段配合生效）。

---

## D51 · 首页分类抽屉改为明显的页内正常文档流抽拉抽屉（`tests/ui_parity/`）

### 背景与根因

D50 把分类 tabs 从全局 header 移到 `#view-files` 工具条右侧 `.toolbar-right`，入口是一个
`全部 ▾` 小按钮，抽屉面板 `.cat-drawer` 用 `position: absolute; top: calc(100% + 6px); right: 0;`
叠加在工具条/表格之上，并受 `.official-card { overflow: hidden; }` 裁剪风险影响。用户真机反馈
“抽屉坐哪去了，我抽不出来”：入口不显眼、面板被裁剪或无法展开，导致分类筛选实际不可发现/不可用。

### 修复（仅 `assets/web/index.html`）

- **移除**工具条右侧 `.toolbar-right` 内的 `全部 ▾` 绝对定位下拉入口与面板。
- 在 `#view-files` 内、`.file-toolbar` 正下方（面包屑/文件表格上方）新增**正常文档流**分类抽屉栏
  `#categoryDrawerWrap`（`.cat-drawer-wrap { display: block; position: static; width: 100%; }`）：
  - 常驻可见触发条 `#categoryDrawerToggleBtn`：`🔽 文件分类：<当前分类> ▾`（`#categoryDrawerToggleLabel`
    初始“全部”），整行可点，`aria-expanded` 同步开合状态。
  - 展开面板 `#categoryDrawer.cat-drawer { position: static; max-height: 0; opacity: 0; overflow: hidden;
    pointer-events: none; transition: max-height .24s ease, opacity .2s ease, margin-top .2s ease; }`，
    `.cat-drawer.open { max-height: 480px; margin-top: 8px; opacity: 1; pointer-events: auto; }`；
    `.cat-drawer-inner` 不再 `overflow: hidden`，`.cat-drawer .cat-tabs` 使用 `flex-wrap: wrap`，
    7 个分类 chips（全部/最近/视频/图片/文档/音频/安装包）任意宽度都换行/可见、可点。
  - 因触发条与面板都在 `.official-card` 的 flex 列正常流内，展开时表格区自动压缩滚动，不会被
    `overflow: hidden` 裁剪，也不依赖绝对定位叠加在工具条/表格上。
- 交互沿用既有 JS：`toggleCategoryDrawer()` 开合（再点触发条收起）、`switchCategory(cat)` 走原过滤
  逻辑并 `syncCategoryDrawerUI()` 同步标签/active、选分类后自动收起；外部点击与 `Esc` 仍关闭
  （`#categoryDrawerWrap.contains(target)` 内部点击不误关）；初始收起但触发条始终可见。
- 移动端 `@media (max-width: 768px)` 补充 `.cat-drawer-wrap { padding: 8px 12px; }` 与
  `.cat-drawer .cat-tab-item { padding: 8px 12px; }`。
- 保留 D50 全部无感增量更新、设置页 `download_buffer_kb` 缓冲输入、所有数据/API/过滤语义不变。
- `src/static_assets.rs`：`INDEX_HTML` 钉死长度/哈希更新为 `482_924` /
  `sha256 34c2f7ca4cbe8b7f7b59b45093d9d22b18eb429b8a5dc37e6db7f60588ec4490`
  （D50 的 `482_144` 上加 780 字节；追加 download_connections 后的新哈希见下一节）；D50 静态契约测试新增/更新 D51 断言（抽屉栏在工具条之后、
  面包屑之前且不嵌套在 `.file-toolbar`；`.cat-drawer-wrap`/`.cat-drawer` 为 `position: static`、
  `max-height`/`opacity` 过渡与 `.cat-drawer.open` 展开；`.cat-drawer-inner` `overflow: visible`；
  触发条含“文件分类：”；7 个 `.cat-tab-item`）。

### 运行

```bash
node tests/ui_parity/test_d50_incremental_updates.mjs
node tests/ui_parity/test_d41_inputs_strm_port.mjs
node tests/ui_parity/test_folder_icon_rendering.mjs
node tests/ui_parity/test_login_dropdown_binding.mjs
cargo test --locked --bin guangyapan-rs static_assets::tests
cargo fmt --all -- --check
```

隔离性：Node 测试仅读取真实 `assets/web/index.html` 并在 `vm` + 最小 DOM 桩中跑真实 JS，不启动
服务、不访问网络/云/NAS/真实账号。

### 覆盖（D50 Node 13 项中“分类抽屉”用例已更新；Rust 静态契约同步）

| 用例 | 断言 |
| --- | --- |
| 抽屉结构 | header 无 tabs；`#view-files` 内保留 7 个 `.cat-tab-item` 与 `switchCategory()` 绑定；触发条含 `文件分类：` 与当前分类标签“全部” |
| 正常流/不嵌套 | 用嵌套 `<div>` 计数取出 `.file-toolbar` 完整块：抽屉栏不在工具条内、`.toolbar-right` 不再有 `cat-drawer`；抽屉栏位于工具条之后、面包屑之前 |
| 无裁剪风险 | `.cat-drawer-wrap`/`.cat-drawer` 均为 `position: static`、无 `absolute/fixed/top/right` 叠加；面板以 `max-height: 0`+`opacity: 0`+`pointer-events: none` 收起，`.cat-drawer.open` `max-height: 480px`+`opacity: 1` 展开；`.cat-drawer-inner` `overflow: visible`、`.cat-tabs` 换行；移动端抽屉栏有 padding |
| 开合/过滤 | 初始收起；点触发条展开（`aria-expanded=true`）；再点触发条收起；`switchCategory('video')` 更新标签/active/`filtering` 并收起；`doc` 过滤只保留 `.pdf`、`all` 恢复全部；外部点击与 `Esc` 关闭，内部点击不关 |

### 红绿证据

- 红（对照 `origin/main` 即 D50 的 `c0d9e30` HTML 检查）：`.cat-drawer` 为 `position: absolute`
  （`true`）、触发条无“文件分类：”文案（`false`）、入口嵌套在 `.toolbar-right`；新断言均不满足。
- 绿（本次修改后）：
  - `node tests/ui_parity/test_d50_incremental_updates.mjs`：13/13 passed；
  - `test_d41_inputs_strm_port.mjs`：6/6；`test_folder_icon_rendering.mjs`：8/8；`test_login_dropdown_binding.mjs`：4/4；
  - `cargo test --locked --bin guangyapan-rs`：162 passed（`static_assets::tests` 8/8）；
  - `cargo fmt --all -- --check`：通过。

### 真机复测步骤（待用户验证）

1. 实机打开首页（文件列表页）：工具条下方应始终看到一条整行宽的分类触发条 `🔽 文件分类：全部 ▾`。
2. 点击该触发条：下方平滑展开 7 个分类 chips（全部/最近/视频/图片/文档/音频/安装包），无被裁剪、
   无被表格遮挡；再次点击触发条应收起。
3. 点击“视频”等任一分类：列表按类型过滤，触发条文案变为对应分类且高亮（`.filtering`），面板自动收起；
   点“全部”恢复。
4. 分别拉到窄屏/手机宽度确认触发条与 chips 换行可点、可滚动；`Esc` 或点击页面别处应收起面板。

### 未验真机项

- 未在真实 fnOS/浏览器打开页面实测动画与不同宽度视觉；未推送、未发布、未部署、未触碰真实云/NAS；
  未改动旧版 Python `guangyapan/web_server.py`、归档/其他分支/CI 与 `src/` 后端。

---

## D51 追加 · 设置页多连接分片下载配置 `download_connections`（`tests/ui_parity/`）

### 背景

用户批准多连接分片下载能力（后端由 D53 在 `src/` 实现）。本任务只做设置页 UI 与 Rust-only 配置
字段 `download_connections` 的前端读写：整数 `0..16`，`0` 自动（默认）、`1` 单连接、`2..16`
手动连接数，超过 clamp；非法/缺失按 `0`。旧字段 `download_limit_kbps` / `upload_limit_kbps` /
`download_buffer_kb` 与旧 3 参数 `applyTransferLimits(dl, ul, bufferKb)` 调用语义保持不变。

### 修复（仅 `assets/web/index.html`）

- 「设置 → 🚦 传输限速」卡片内、`🧮 下载缓冲上限` 行下方新增一行
  `🔀 下载连接数（多连接 Range 分片）`：数字输入 `#settingDownloadConnectionsInput`
  （`type=number min=0 max=16 step=1 value=0`，单位“连接”），提示文案为
  “多连接 Range 分片，仅支持 Range 的大文件生效，仍受总下载限速；连接越多占用更多连接/内存；0 自动（0-16，默认 0）”。
- 新增常量/状态 `DOWNLOAD_CONNECTIONS_MIN=0`、`DOWNLOAD_CONNECTIONS_MAX=16`、
  `DOWNLOAD_CONNECTIONS_DEFAULT=0`、`downloadConnections`。
- 新增助手：`normalizeDownloadConnections(value)`（`undefined/null/''/非数字` → `0`，小于 0 clamp 到
  0，超过 16 clamp 到 16）、`parseDownloadConnectionsInput(raw)`（空串 → 0；非整数提示
  “下载连接数必须为 0-16 之间的整数（0 自动）”；越界提示“下载连接数范围 0-16，当前输入 N”）、
  `formatDownloadConnections(value)`（0 → “自动”，否则数字）。
- `saveTransferLimitSetting()`：在原有缓冲校验后用同样风格校验连接数（失败 `alert` + 状态行
  `❌ ...` 且不 POST），成功 toast 追加 `· 连接 <自动|N>`，并随
  `applyTransferLimits(dl, ul, bufferKb, connections)` 一起 POST `download_connections`。
- `applyTransferLimits(dl, ul, bufferKb, connections)`：仅当 `connections` 传入时在 payload 写
  `download_connections`（旧 3 参数调用不发该字段，保持旧 API 行为）；响应/回退值经
  `normalizeDownloadConnections` 后回填 `#settingDownloadConnectionsInput` 与 `downloadConnections`。
- `loadSettings()`：读取 `d.download_connections` 并回填；缺失/非法按 `0`（自动）写回输入框。
- `updateTransferLimitStatus()`：状态行追加 `· 连接 <自动|N>`（保留原下载/上传/缓冲文案）；
  `saveTransferLimitFromModal()` 继续传当前 `downloadBufferKb` 与 `downloadConnections`。
- `src/static_assets.rs`：`INDEX_HTML` 钉死长度/哈希在 D54 仓库地址修正后为 `487_617` /
  `sha256 50ed673e1242d69af02bdf1809f650590db664211ce25b6c997ef636a5babb37`
  （D53 时为 `487_619` / `74a3f8a3921d8bbd80ed4aea2bded1910f887cf14ded7d0a038e208c587333aa`）；D50 静态契约测试同步断言 `settingDownloadConnectionsInput`
  属性/提示文案、`normalizeDownloadConnections`/`parseDownloadConnectionsInput` 常量与错误文案、
  `applyTransferLimits` 的 `download_connections` payload、`saveTransferLimitSetting` 校验与 4 参调用、
  `loadSettings` 回填；并更新原 `applyTransferLimits(dl, ul, bufferKb)` 断言为 4 参调用。
- 未改 `src/` 后端、旧版 Python、CI、其它分支；未推送/未部署。

### 运行

```bash
node tests/ui_parity/test_d50_incremental_updates.mjs
node tests/ui_parity/test_d41_inputs_strm_port.mjs
node tests/ui_parity/test_folder_icon_rendering.mjs
node tests/ui_parity/test_login_dropdown_binding.mjs
cargo test --locked --bin guangyapan-rs static_assets::tests
cargo fmt --all -- --check
```

### 覆盖（D50 Node 13 项中 settings 用例已扩展；仍为 13/13）

| 断言 | 内容 |
| --- | --- |
| 字段标记 | `#settingDownloadConnectionsInput` 为 number、`min=0`/`max=16`/`step=1`/`value=0`，位于传输限速卡片；标题/提示包含多连接 Range 分片、仅大文件、仍受限速、资源占用、0 自动、0-16 |
| 归一化/解析 | `normalizeDownloadConnections`：`undefined/null/''/abc/-3` → 0、`99` → 16、`4` → 4；`parseDownloadConnectionsInput`：`0/1/16` 通过、空串 → 0、`17/-1/abc` 失败 |
| 保存 POST | 合法保存时 POST 同时包含 `download_limit_kbps`/`upload_limit_kbps`/`download_buffer_kb`/`download_connections`；缓冲与连接数非法都会被拦截且不 POST（`alert` + `❌` 状态行）；toast 含 `缓冲 1024 KB` 与 `连接 8` |
| 回填/兼容 | `applyTransferLimits(0,0,512,2)` 响应 `download_connections:4` 回填输入与状态行 `连接 4`；旧 3 参数调用 payload 不含 `download_connections`；`loadSettings` 读取并回填 `d.download_connections`（缺失按 0） |

### 本地验证结果

- `node tests/ui_parity/test_d50_incremental_updates.mjs`：13/13 passed；
  `test_d41_inputs_strm_port.mjs`：6/6；`test_folder_icon_rendering.mjs`：8/8；`test_login_dropdown_binding.mjs`：4/4。
- `cargo test --locked --bin guangyapan-rs`：162 passed（`static_assets::tests` 8/8）；
  `cargo fmt --all -- --check`：通过。

### 真机复测步骤（待用户验证）

1. 打开 8999 实机设置页 →「传输限速」卡片：在“下载缓冲上限”下方应看到“🔀 下载连接数（多连接 Range 分片）”
   数字框，默认显示 0（自动），提示文案完整。
2. 将连接数改为 4 并点“保存限速”：应提示保存成功（toast 含“连接 4”）；刷新页面后数字框仍回填 4。
3. 输入 17 或 abc 点保存：应弹出范围/整数提示、状态行显示 ❌，且不保存；清空后保存按 0 自动处理。
4. 结合 D53 后端观察大文件 Range 下载是否按连接数分片、是否仍受总下载限速（本任务未改后端）。

### 未验真机项

- 未在真实 fnOS/浏览器实测控件视觉与保存回填；`download_connections` 后端行为待 D53 落地后配合验证；
  未推送、未发布、未部署、未触碰真实云/NAS。
