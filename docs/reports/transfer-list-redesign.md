# 传输页下载与上传列表重设计（v1.3.22）

## 1. 背景与目标

原传输页「本地下载 → 已下载完成」把每个任务渲染成整张大卡片，文件名、状态、进度、大小、保存路径和操作按钮纵向堆叠，重复信息多、信息层级弱、一屏只能看到少量任务；「正在下载 / 排队中」与「网盘上传」列表沿用同一套整卡样式。

本次只调整 Rust 版光鸭前端 `assets/web/index.html` 的传输页列表 HTML/CSS/JS 与内嵌资源契约、测试和版本文档，不修改后端下载/上传接口、任务数据结构与状态机，并保留原有元素 id、事件绑定、API 调用、toast 业务结果校验、keyed 增量更新，以及既有无障碍与错误反馈行为。

## 2. 设计参考与吸收要点

调研了成熟开源下载器/网盘传输列表的公开界面与源码说明，只吸收布局、信息层级和交互模式，不复制受限资产或代码，不引入外部 CDN、字体、框架或运行时依赖：

- **qBittorrent WebUI**（`https://czbix.github.io/qb-web/`、`https://github.com/qbittorrent/qBittorrent/pull/22118`、`https://github.com/qbittorrent/qBittorrent/issues/20602`）：主列表使用紧凑表格列（名称/大小/进度/状态/下载速度/ETA 等），把状态图标/状态放在名称列附近，进度与状态强关联，便于横向扫描。
- **AriaNg**（`https://ariang.mayswind.net/`、`https://deepwiki.com/mayswind/AriaNg/8-ui-components-and-styling`）：任务列表突出进度条、速度与剩余时间，每行提供暂停/继续/删除等快捷操作，列表区域自适应。
- **Transmission Web**（`https://github.com/transmission/transmission/blob/main/web/assets/css/transmission-app.scss`、`https://github.com/transmission/transmission/pull/7336`、`https://github.com/transmission/transmission/issues/4994`）：使用 CSS Grid 组织紧凑任务行，并约束长文件名避免撑高整行；紧凑视图在信息量与单屏可见条数之间取舍。
- **Motrix**（`https://motrix.app/manual/interface-overview/`）：任务行集中展示文件名、状态、进度条、已下载/总大小、速度与 ETA，暂停/继续/重试为紧凑行内操作，筛选标签携带任务计数。

落地要点：

1. 桌面端用两列 Grid 紧凑任务行（左侧任务与进度、右侧操作），移动端自动降为单列卡片行；不再使用整张大卡片承载单个任务。
2. 文件名保持主信息地位（单行省略 + 完整 `title`，移动端最多两行）；状态徽标与左侧状态色条共同区分下载中/排队/暂停/失败/取消/已完成/部分成功。
3. 进度条紧跟标题行，百分比置于标题右侧；已下载/总大小、速度、剩余时间、暂停说明与失败原因集中在次级信息行，保存路径进一步弱化并支持换行、选中与一键复制。
4. 操作按钮按状态分组：运行中提供暂停/取消/删除，暂停提供继续/取消/删除，失败/取消提供重试/删除，已完成只保留弱化的删除；移动端所有操作与复制入口保持 44px 触控目标。
5. 下载与上传列表均补齐加载中、空状态、加载失败（`role="alert"`）与重试入口；沿用既有请求失败提示风格。
6. 进度条提供 `role="progressbar"`、`aria-valuemin/max/now` 与可访问名称；按钮提供 `aria-label`/`title`，并补充 `:focus-visible` 焦点样式。

## 3. 实现摘要

- `assets/web/index.html`
  - 新增 `.transfer-row` 系列紧凑行样式、状态徽标浅/深色样式、状态色左边框与进度条配色、路径换行/复制样式、空态/错误态样式，以及移动端单列与 44px 触控规则。
  - `buildTransferCardHtml` / `buildUploadCardHtml` 输出紧凑行结构，保留全部状态分支、原有按钮文案与调用（`pauseTransfer`/`resumeTransfer`/`retryTransfer`/`cancelTransfer`/`deleteTransfer`/`cancelUploadTask`）及排队序号。
  - 新增 `copyTransferPath` 辅助函数（支持 Clipboard API 与隐藏 textarea 回退），路径同时可手动选中复制。
  - `renderTransfers` / `renderUploadTransfers` 保持 keyed 增量补丁、计数/角标/排序与活动/已完成过滤不变；空态改为带图标/说明的状态块，加载失败显示明确错误与「重试」。
  - `loadTransfers` / `loadUploadTransfers` 检查 HTTP 状态，失败时保留现有成功数据（无数据时展示错误态），重试成功后清除错误并恢复列表；初始占位改为「正在加载…」。
  - 传输页下载/上传两个列表均加入桌面列标题（移动端隐藏）与下载/上传一致的行结构；原有 id、data 属性、事件绑定与 API 路径全部保留。
- `src/static_assets.rs`
  - 更新内嵌 HTML 长度与 SHA-256 钉死断言，并新增静态契约测试覆盖紧凑行、状态/主题、路径复制、错误重试与关键操作绑定。
- `tests/ui_parity/test_transfer_list_redesign.mjs`
  - 新增 Node/VM 回归：CSS 契约、id/绑定保留、下载各状态与上传状态渲染、进度条/aria/路径复制、空态/加载失败/重试恢复、keyed 增量更新、复制函数。
- 版本与文档
  - `packaging/rust/manifest` 递增为 `1.3.22` 并更新 changelog；`README.md`、`RELEASE_NOTES.md`、`docs/部署说明.md`、打包/CI 文档与打包兼容测试同步当前版本与产物名。

## 4. 隔离浏览器证据

使用本机临时 HTTP 服务提供合成任务数据（不连接真实云、NAS 或账号），通过 headless Chrome DevTools Protocol 在精确视口下加载真实 `assets/web/index.html` 并采集布局指标与截图。临时 Chrome profile、服务进程与脚本均在采集后清理。

### 截图（仓库内）

- `docs/reports/transfer-list-redesign/cdp-desk-active-dark.png`：1440×900，深色主题，正在下载/排队。
- `docs/reports/transfer-list-redesign/cdp-desk-done-light.png`：1440×900，浅色主题，已下载完成。
- `docs/reports/transfer-list-redesign/cdp-mobile-active-375.png`：375×812，深色主题，正在下载。
- `docs/reports/transfer-list-redesign/cdp-mobile-done-320.png`：320×720，浅色主题，已下载完成。
- `docs/reports/transfer-list-redesign/cdp-mobile-upload-375.png`：375×812，深色主题，网盘上传。
- `docs/reports/transfer-list-redesign/cdp-mobile-error-375.png`：375×812，下载列表加载失败与重试。

### 布局与无障碍指标

| 场景 | 视口 | 平均行高 | 横向溢出 | 文档/视图宽度 | 操作按钮 |
| --- | --- | --- | --- | --- | --- |
| 桌面下载进行中（深色） | 1440×900 | 83px | 0 | 1440 / 1328=1328 | 暂停/取消/删除 66×30，复制 22×22 |
| 桌面已下载完成（浅色） | 1440×900 | 83px | 0 | 1440 / 1328=1328 | 删除 66×30，复制 22×22 |
| 移动下载进行中（375） | 375×812 | 181px | 0 | 375 / 355=355 | 暂停/取消/删除 72×44，复制 44×44 |
| 移动已下载完成（320） | 320×720 | 174px | 0 | 320 / 300=300 | 重试/删除 72×44，复制 44×44 |
| 移动上传进行中（375） | 375×812 | 148px | 0 | 375 / 355=355 | 取消 72×44 |

其它证据：

- 进度条：`role="progressbar"`、`aria-label="下载进度"`/`"上传进度"`、`aria-valuenow` 随百分比更新。
- 路径：桌面 `overflow-wrap: anywhere` 自动换行，移动端单行省略 + `title` 完整路径 + 44×44 复制按钮；`user-select: text`。
- 错误态：`role="alert"` 文本为「加载下载任务失败 / … (HTTP 500) / 重试」，重试调用 `loadTransfers()`。
- 主题：深色与浅色下状态徽标使用对应前景/背景色（例如浅色已完成 `rgba(16,185,129,0.12)` / `rgb(4,120,87)`，深色下载中 `rgba(59,130,246,0.22)` / `rgb(147,197,253)`）。

## 5. 待实机确认

- 在真实 fnOS 8999 页面确认浅色/深色主题、桌面 1440 与手机 375/320 宽度下的视觉观感、滚动与触控体验。
- 结合真实下载任务确认暂停/继续/取消/重试/删除/清空及上传取消/清空的业务提示与进度轮询表现。
