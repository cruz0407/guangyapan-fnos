# 回收站工具栏

回收站顶部改成和传输页一致的三层结构：左侧一组批量操作（还原选中项、彻底删除、清空回收站），右侧一组搜索框与刷新按钮，保留期限提示单独占第二行。没有勾选任何文件时批量操作保持禁用，清空回收站始终独立可用并保留原有确认弹窗。桌面端列表列与表头共用同一条网格轨道，窄屏工具栏分行、表格行重排为卡片行，操作按钮换到行尾整行显示。沿用传输页的控件尺寸（44px 触控）、焦点环与危险色变量，不新增依赖、不改后端接口。

## 复用的传输页约定

- 控件基础样式：`#view-trash button, #trashSearchInput` 与 `#view-transfers button, #view-transfers input` 共用 44px 最小高度、8px 圆角、13px 字号。
- 焦点：`#view-trash :focus-visible` 与 `#view-transfers :focus-visible` 共用 2px 主题强调色内描边。
- 语义色：`#view-trash` 与 `#view-transfers` 共用 `--accent-ink` / `--danger-ink`，浅色 `#ad4300` / `#b42332`，深色 `#ffab70` / `#ff939a`。危险操作使用 `--danger-ink` 文字色，清空回收站去掉边框弱化为文字按钮，悬停才出现淡色背景。
- 主次关系：选中后「还原选中项」带强调底色与加粗数字，「彻底删除」只用危险色文字；未选中时两者同时禁用并转为弱化灰底。

## 结构与行为

- 工具栏：`<div class="trash-toolbar" role="group" aria-label="回收站操作">` 内含 `.trash-tools`（`.trash-actions` + `.trash-query`）与单独一行 `<p>文件保留约 100 天后自动清理</p>`。
- 图标：批量按钮复用页面已有的 `#tx-delete` / `#tx-retry` 线条图标与手写还原箭头，去掉原来的 `♻️` `🗑️` `🧹` `🔄` emoji 文案；行内按钮只保留「还原」和「彻底删除」文字。
- 可访问名称：搜索框 `aria-label="搜索回收站文件"`（`type="search"`），全选 `aria-label="全选当前回收站列表"`，行内复选框 `aria-label="选择 <文件名>"`，页脚已选数量 `aria-live="polite"`，按钮保留原有 `title`。
- 触控与换行：复选框与表头复选框包在 44×44 的 `label` 内；`@media (max-width: 990px)` 下工具栏内边距收紧、搜索行占满整行、表格转网格（44px 选择列 + 名称 + 右侧保留天数），操作单元格换到行尾整行；`@media (max-width: 540px)` 下批量操作变两列，清空回收站独占一行，图标隐藏避免挤压。
- 原有业务未改：`batchRestoreTrash()`、`batchDeleteTrash()`、`confirmClearTrash()`、`restoreSingleTrash()`、`deleteSingleTrash()`、`handleTrashSearch()`、`toggleSelectAllTrash()`、`loadTrashFiles(true)`，接口 `/api/trash`、`/api/trash/restore` 与 `removeTrashItemsOptimistically` / `restoreTrashSnapshot` 的乐观更新与回滚保持不变；加载失败仍在表体内显示「重试」。

## Chrome 截图与检查

隔离无头 Chrome 通过 CDP 载入真实 `assets/web/index.html`，页面只连接本机临时 HTTP 服务上的合成回收站数据（不联网、不触云、不触 NAS、不使用真实账号）。在 1440×900、375×812、320×720 三个视口跑 58 项检查，覆盖：无横向溢出（含 200 字符长错误文案）、批量按钮禁用/启用与计数、选中行高亮、保留期限提示位于工具栏第二行、工具栏与搜索框 ≥ 44px、浅深色危险色与对比度、窄屏分行与两列操作、空态与加载失败重试、Tab 可聚焦与 `:focus-visible` 焦点环（2px 内描边）以及原有绑定与 `aria-label`。

| 检查项 | 结果 |
| --- | --- |
| 1440 / 375 / 320 横向溢出 | 0 |
| 工具栏按钮与搜索框最小尺寸 | 高 44px（窄屏清空回收站整行 329×44） |
| 危险色对比度（浅色 / 深色） | 6.51:1（`#b42332` on `#ffffff`）/ 7.67:1（`#ff939a` on `#202020`） |
| 焦点环 | 工具栏控件全部命中 `:focus-visible`，2px solid `var(--accent-ink)` |
| 批量按钮 | 未选中禁用、选中 1/2 项启用且计数同步，清空回收站始终可用 |
| 空态 / 加载失败 | 保留工具栏；失败显示「加载回收站失败」+ 44px「重试」，长文案 `overflow-wrap: anywhere` 换行 |

| 视口 | 截图 |
| --- | --- |
| 1440 | [选中两个项目](selected-1440.png)、[深色主题选中一项](selected-1440-dark.png)、[未选中（禁用态）](list-1440.png)、[空态](empty-1440.png) |
| 375 | [选中两个项目](selected-375.png)、[未选中](list-375.png)、[加载失败与重试](error-375.png) |
| 320 | [选中两个项目](selected-320.png) |

## 本地闸门

```bash
node tests/ui_parity/test_d50_incremental_updates.mjs   # 14/14（含回收站工具栏契约）
cargo test --locked --offline --bin guangyapan-rs static_assets::tests   # 13/13
cargo fmt --all -- --check
cargo clippy --locked --offline --all-targets -- -D warnings
cargo test --locked --offline
```

- `src/static_assets.rs` 新增 `recycle_bin_toolbar_reuses_transfer_controls_and_keeps_actions_named` 静态契约测试；`INDEX_HTML` 钉死长度/哈希同步为 `592_635` / `a3d726c7…d7a528`。
- Chrome 检查脚本为一次性临时文件（不入库），截图与结论已归档在本目录。

## 未验项

- 未在真实 fnOS / 8999 实机点击验证还原、彻底删除与清空回收站的确认弹窗与 toast，也未触碰真实云、NAS、账号或旧版 Python 套件；需用户在实机确认实际业务结果。
- 截图基于合成数据，仅覆盖布局、触控尺寸、对比度与键盘焦点，不代表真实文件名的渲染差异。
