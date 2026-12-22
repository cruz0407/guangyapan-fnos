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