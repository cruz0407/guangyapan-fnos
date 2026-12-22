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
