## 发布规则（每次发布必读）

- 每次修改交付对外发布前，必须先在 `packaging/rust/manifest` 递增版本号（例如 `1.3.14` → `1.3.15`），同步更新 `packaging/rust/ui/config`、本文件对应版本小节与产物名（`guangyapan-<version>-x86_64.fpk`、`guangyapan-<version>-arm.fpk`），并创建新的 tag 与 GitHub Release。
- 禁止复用或移动已发布 tag，禁止覆盖/刷新已有 Release 的资产或正文；`.github/workflows/release.yml` 在合并到 `main` 后自动触发发布：manifest 版本已递增且目标 tag/Release 不存在时自动创建新 tag/Release（Latest，含 x86_64 + arm FPK 与 `SHA256SUMS.txt`）；若该版本 Release 已存在或 manifest 版本未高于现有最新发布，则自动跳过并成功结束（普通未递增推送不失败）；若 tag 已存在但缺少对应 Release，则明确失败并提示人工处理。手动 `workflow_dispatch` 仍严格校验新版本，已有 tag/Release 或未递增时直接失败并提示递增版本号。
- 应用内「检查更新」基于 GitHub `/releases/latest` 与当前版本号比较，只有递增版本号并发布新 Release 才能让已安装旧版发现更新。

## 光鸭网盘 fnOS 原生适配版 v1.3.34（Rust 正式版）

### 文件浏览与传输界面更新

- 文件列表和缩略图优先保留常见扩展名，长文件名也能区分同名视频、图片和文档。用 Tab 定位文件，按 Enter 打开目录或进入下载确认。
- 文件分类和传输方向使用分段控件，突出当前目录和任务速度。手机弹窗从底部显示，保留原有关闭与返回方式。
- 优化深浅主题下的按钮、速度和页码对比度。读屏可区分各文件的选择操作和当前视图，减少动态效果或透明度时同步简化界面。

### 安装包

- Intel / AMD x86_64：`guangyapan-1.3.34-x86_64.fpk`
- ARM64：`guangyapan-1.3.34-arm.fpk`

---

## 光鸭网盘 fnOS 原生适配版 v1.3.33（Rust 正式版）

### 文件与传输界面优化

- 电脑文件列表无需悬停即可辨认整理、移动、下载和删除操作。搜索框去掉重复边框，网格中的名称和操作按钮按行对齐。
- 手机首页常用操作排为两行，勾选文件后为批量操作保留更宽的按钮。底部导航和文件分类增加选中标记。
- 改善深浅主题下的按钮和辅助文字对比度，统一传输进度、设置数值、文件详情、分享与文本预览的排版。

### 安装包

- Intel / AMD x86_64：`guangyapan-1.3.33-x86_64.fpk`
- ARM64：`guangyapan-1.3.33-arm.fpk`

---

## 光鸭网盘 fnOS 原生适配版 v1.3.32（Rust 正式版）

### 文件整理、分享与文本预览

- 在列表、网格或搜索结果中打开「整理与详情」，查看文件属性、批量重命名或复制到指定目录。复制任务逐项显示进度。
- 勾选文件创建分享，可设置有效期和提取码。粘贴分享链接后可查看根目录、搜索文件、跨页勾选并转存到指定目录。查询中断后可继续查询原任务，无需重复提交。
- 直接预览 UTF-8 日志、配置和文档原文，不写入下载目录。每次最多 10 项，单项和整批均限 1 MiB、20 万个 UTF-16 代码单元。退出登录后停止获取后续内容。
- 网页、API 和命令行均可使用以上功能。命令行通过标准输入接收分享参数，避免把提取码写入命令历史。

### 安装包

- Intel / AMD x86_64：`guangyapan-1.3.32-x86_64.fpk`
- ARM64：`guangyapan-1.3.32-arm.fpk`

---

## 光鸭网盘 fnOS 原生适配版 v1.3.31（Rust 正式版）

### 联动任务查询

- 联动任务查询云端列表暂时失败或当前结果里没有该任务时，只显示查询提示，不再写入任务错误。任务继续保持待完成，刷新后立即重试查询，查到任务后提示自动消失，不会重复提交，也不占用重试次数。
- 查询提示继续区分上游暂时不可用、前 2000 项内未找到和超过一天未找到。未登录提示、取消与撤销后的任务行为保持不变。

### 安装包

- Intel / AMD x86_64：`guangyapan-1.3.31-x86_64.fpk`
- ARM64：`guangyapan-1.3.31-arm.fpk`

---

## 光鸭网盘 fnOS 原生适配版 v1.3.30（Rust 正式版）

### 下载与排队

- 下载达到单次时限时保留有效断点。点击重试后，支持续传的来源只需补齐缺失内容。暂停保留断点，取消清理临时文件。
- 优化批量任务和同名文件的排队速度，减少大文件连续占满下载位时小文件的等待。多连接下载限制同时发出的请求数。

### 上传与状态刷新

- 上传限速覆盖小文件、分片与重传，运行中可调整。秒传不计流量，允许短时突发。目录上传按文件轮换，其他任务不必等待整个目录传完。
- 大文件分片失败后不再转为整包上传。浏览器上传缓冲区繁忙时会提示稍后重试。
- 联动下载共用分页查询，能区分任务暂未找到与服务异常。顶部速度和云添加列表在慢网络下也能持续更新，切换页面后忽略过期响应。

### 安装包

- Intel / AMD x86_64：`guangyapan-1.3.30-x86_64.fpk`
- ARM64：`guangyapan-1.3.30-arm.fpk`

---

## 光鸭网盘 fnOS 原生适配版 v1.3.29（Rust 正式版）

### 关于页版本信息

- 设置页关于卡片的版本行只保留「当前运行版本」与版本号，去掉末尾作者署名字句、分隔符和句号。
- 桌面与手机布局均继续从设置接口写入并显示当前运行版本，其余界面与功能保持不变。

### 安装包

- Intel / AMD x86_64：`guangyapan-1.3.29-x86_64.fpk`
- ARM64：`guangyapan-1.3.29-arm.fpk`

---

## 光鸭网盘 fnOS 原生适配版 v1.3.28（Rust 正式版）

### 飞牛手机访问

- 修复从飞牛打开光鸭时，手机上仍显示桌面侧栏和表格的问题。即使飞牛分配了较宽的页面，光鸭也会按手机屏幕宽度显示底部导航、紧凑顶栏和文件卡片。
- 手机文件页的常用操作排成两列，搜索、分类与视图切换分组对齐。文件大小显示在名称下方，点行尾「•••」展开操作。空目录和加载失败提示占满整行。
- 每页条数只显示一次，选择「自定义」时才显示输入框。单页隐藏翻页按钮，翻页后回到列表顶部。
- 文件工具栏、传输任务、回收站与弹窗随手机横竖屏重排，保留正常点按区域和手动缩放。电脑仍使用侧栏和四列传输列表。

### 安装包

- Intel / AMD x86_64：`guangyapan-1.3.28-x86_64.fpk`
- ARM64：`guangyapan-1.3.28-arm.fpk`

---

## 光鸭网盘 fnOS 原生适配版 v1.3.27（Rust 正式版）

### 手机横竖屏布局

- 手机上的七个页面入口常驻底部，轻点顶部账号即可打开菜单。文件分类、搜索和批量操作随屏幕宽度分行。
- 云添加、传输、STRM、日志、回收站和设置适配窄屏。登录、解析结果和目录选择弹窗可上下滚动，横屏时压缩顶栏与导航，为内容留出空间。
- 放大常用按钮的点按区域，保留键盘焦点提示和桌面传输列表的四列布局。

### 安装包

- Intel / AMD x86_64：`guangyapan-1.3.27-x86_64.fpk`
- ARM64：`guangyapan-1.3.27-arm.fpk`

---

## 光鸭网盘 fnOS 原生适配版 v1.3.26（Rust 正式版）

### 回收站工具栏

- 回收站将批量操作与搜索、刷新分组，保留期限单独显示。勾选文件后才能批量还原或彻底删除，清空回收站保留独立确认。
- 手机上工具栏与文件信息自动分行，深浅主题均可辨认危险操作与键盘焦点。

### 安装包

- Intel / AMD x86_64：`guangyapan-1.3.26-x86_64.fpk`
- ARM64：`guangyapan-1.3.26-arm.fpk`

---

## 光鸭网盘 fnOS 原生适配版 v1.3.25（Rust 正式版）

### 传输任务与操作栏

- 本地下载与网盘上传采用分段切换，点按双向限速摘要即可调整。清空入口只在对应的历史记录中显示。
- 桌面按列对齐文件、进度、速度和操作。手机上自动分行，长文件名保留完整标题，保存路径可以一键复制。
- 键盘操作时，进度刷新保留当前按钮焦点。列表加载失败可直接重试。

### 安装包

- Intel / AMD x86_64：`guangyapan-1.3.25-x86_64.fpk`
- ARM64：`guangyapan-1.3.25-arm.fpk`

---

## 光鸭网盘 fnOS 原生适配版 v1.3.24（Rust 正式版）

### 下载速度与剩余时间同步刷新

- 本地下载页顶部和任务列表使用同一批速度样本。只有一个下载任务时，两处下载速度一致；多个下载任务同时运行时，顶部显示合计速度。
- 剩余大小按实际下载字节计算，不再由整数百分比反推。每个下载任务显示预计剩余时间，顶部按全部传输的剩余大小和合计速度估算。
- 调整限速或暂停、继续任务后，较早发出的请求不再覆盖新进度。限速设置仍是所有下载任务共享的上限，实际速度取决于数据源和网络条件。

### 安装包

- Intel / AMD x86_64：`guangyapan-1.3.24-x86_64.fpk`
- ARM64：`guangyapan-1.3.24-arm.fpk`

---

## 光鸭网盘 fnOS 原生适配版 v1.3.23（Rust 正式版）

### 大文件上传准备更快

- 在多核设备上，单个大文件可同时计算 MD5 和分块 SHA-1，缩短上传前等待秒传判断的时间。
- 多个大文件同时计算时，自动让出辅助线程。小文件、单核设备或辅助线程跟不上时使用串行计算。
- 文件只读取一遍，共用同一块缓冲区。MD5、GCID、CID 结果与原有秒传、进度、取消及校验规则保持一致。

### 安装包

- Intel / AMD x86_64：`guangyapan-1.3.23-x86_64.fpk`
- ARM64：`guangyapan-1.3.23-arm.fpk`

---

## 光鸭网盘 fnOS 原生适配版 v1.3.22（Rust 正式版）

### 传输页下载与上传列表重设计

- 「本地下载」与「网盘上传」列表改为紧凑可扫描的列表行（桌面）与自适应卡片行（移动端）：长文件名自动省略并保留完整标题，文件类型图标、状态色徽标与左侧状态色条让进行中、排队、暂停、失败与已完成状态一眼可辨。
- 每行集中展示进度条、百分比与已下载/总大小，有数据时显示实时速度与剩余时间；保存路径弱化为次要信息，支持自动换行、选中复制与一键复制。
- 操作按钮按状态分组（暂停/继续/取消/重试/删除），已完成记录占用更少空间，删除按钮弱化但仍可聚焦操作；移动端操作与复制入口保持 44px 触控目标，进度条与按钮提供可访问名称。
- 下载与上传列表新增加载中、空状态、加载失败提示与重试入口，浅色与深色主题均正确适配；原有下载/上传接口、任务状态、进度轮询、批量操作与清空记录行为保持兼容。

### 安装包

套件 `guangyapan-rust`，默认端口 `8999`，单一 Rust 二进制 `guangyapan-rs`。

- Intel / AMD x86_64：`guangyapan-1.3.22-x86_64.fpk`
- ARM64：`guangyapan-1.3.22-arm.fpk`
- SHA-256 校验文件：`SHA256SUMS.txt`


## 光鸭网盘 fnOS 原生适配版 v1.3.21（Rust 正式版）

### STRM 影视库与 302 网关默认关闭

- 新安装、空配置或旧配置缺少 `enabled` 字段时，STRM 影视库与 302 动态串流网关默认关闭：`/strm/...` 与 `/api/strm/stream` 返回 403，手动同步、定时同步与离线下载完成联动不会启动。
- 在 STRM 页面打开开关并保存后立即生效并写入 `config.json`，重启后保持开启；已有配置显式 `enabled: true` 的用户保持开启，不会被强制关闭。
- 关闭时运行中的同步会被取消，定时同步与离线下载自动联动停止，已生成的 `.strm` 文件不会被删除，重新打开开关即可恢复服务。

### 安装包

套件 `guangyapan-rust`，默认端口 `8999`，单一 Rust 二进制 `guangyapan-rs`。

- Intel / AMD x86_64：`guangyapan-1.3.21-x86_64.fpk`
- ARM64：`guangyapan-1.3.21-arm.fpk`
- SHA-256 校验文件：`SHA256SUMS.txt`

## 光鸭网盘 fnOS 原生适配版 v1.3.20（Rust 正式版）

### 下载完整性与联动交付

- 多连接下载缺少分段记录时重新获取数据，不再把预分配空间当作完整文件。恢复中断的续传时核对文件身份，未知大小的文件可按 Range 响应继续下载。
- 暂停联动下载后可继续，清空历史记录不再影响已交付文件。勾选删除本地文件时仍核对交付回执。
- 批量下载先列举目录再统一提交。重复请求沿用原任务的 MD5；跳过或改名策略遇到归属不明的 `.aria2` 冲突时提示检查。
- 队列保存失败时告警并阻止发布。传输页按操作结果显示取消、重试和删除数量。

### 安装包

套件 `guangyapan-rust`，默认端口 `8999`，单一 Rust 二进制 `guangyapan-rs`。

- Intel / AMD x86_64：`guangyapan-1.3.20-x86_64.fpk`
- ARM64：`guangyapan-1.3.20-arm.fpk`
- SHA-256 校验文件：`SHA256SUMS.txt`

## 光鸭网盘 fnOS 原生适配版 v1.3.19（Rust 正式版）

### 下载限速与进度

- 大幅降低下载限速时，单流和多连接 Range 下载按已获额度拆分待写数据，无需等旧的大批次全部攒够额度才显示进度。
- 提速或反复调速只重新计算剩余等待量，保留原有排队顺序。并发刷新时，较早发起的读取不会覆盖已生效的较新设置。
- 修复暂停或取消后跨空闲期重复退还额度的问题，并改进超大预约和极端速率下的计算。下载任务继续共享限速器，暂停保留断点。

### 安装包

套件 `guangyapan-rust`，默认端口 `8999`，单一 Rust 二进制 `guangyapan-rs`。

- Intel / AMD x86_64：`guangyapan-1.3.19-x86_64.fpk`
- ARM64：`guangyapan-1.3.19-arm.fpk`
- SHA-256 校验文件：`SHA256SUMS.txt`

## 光鸭网盘 fnOS 原生适配版 v1.3.18（Rust 正式版）

`v1.3.18` 是光鸭网盘 fnOS 原生适配版的当前正式版本，延续 Rust 正式版全部能力：以单一 Rust 二进制 `guangyapan-rs` 交付，套件标识 `guangyapan-rust`，默认端口 `8999`，面向 Debian 12（GLIBC <= 2.36）构建，支持 x86_64 与 ARM/ARM64（RK3588 / RK3568 / 斐讯 N1 等）双架构。

### 🆕 v1.3.18 更新内容

- **联动云添加默认父文件夹（D267）**：联动作业 `cloud_parent_id` 为空或省略时，不再把云端 `create_task` 的 `parentId` 传空（云盘根目录），而是与 Web 手动云添加使用同一发现规则：在账号根目录查找列表顺序中第一个文件夹（忽略同名文件），名称包含 `来自：云添加` 或 `来自: 云添加`，或等于 `云添加`，直接复用其 folderId（不重复创建）；根目录缺失时创建 `来自：云添加`。联动任务默认与手工云添加落在同一文件夹。
- **父目录持久化与重试复用**：解析/创建出的真实 folderId 写回作业并持久化到 `cloud_parent_id`，作业失败重试、服务重启后直接复用同一父文件夹，不重复列出根目录或重复创建默认文件夹。
- **显式父目录优先**：显式传入的非空 `cloud_parent_id` 保持最高优先级，完全跳过默认文件夹查找/创建；`wrap_folder_name` 同名文件夹仍创建在最终解析出的父文件夹（显式 `cloud_parent_id` 或默认父文件夹）下。
- **失败安全不回退根目录**：根目录列表失败、默认文件夹创建失败或返回空 folderId 均返回脱敏的 `502 {"code":"upstream","error":"..."}`，作业按既有状态机落为 `failed`/`can_retry=true`，绝不静默回退到 `parentId=""` 或提交 `create_task`；错误信息不泄露 token/凭据/签名 URL。
- **既有语义保持**：D86 的 `wrap_folder_name` 本地落地目录、名称校验与安全清理、目录冲突拒绝、取消/失败隔离、幂等键升级兼容与重启对账语义保持不变；账号通道优先与隔离测试夹具兼容，下载/校验/取消等既有能力不受影响。
- **版本递增与身份同步**：`packaging/rust/manifest` 版本递增为 `1.3.18`（`appname="guangyapan-rust"`、`service_port="8999"` 保持不变），同步 README、RELEASE_NOTES、部署/打包/CI 文档与产物名 `guangyapan-1.3.18-x86_64.fpk` / `guangyapan-1.3.18-arm.fpk`；二进制通过 `GYP_RUNTIME_VERSION=1.3.18` 注入，`--version`、启动日志、`/api/settings.version`、版本检查与联动健康检查统一显示 `1.3.18`。
- **发布规则**：本版本仅创建新的 `v1.3.18` tag 与 Release，不复用或移动已发布 tag，不覆盖 `v1.3.17`、`v1.3.16`、`v1.3.15`、`v1.3.14` 及更早 Release 的资产或正文；发布前需保持 manifest 版本严格递增并通过 `check_release_version.py` 校验。

### 📦 安装包

- **Intel / AMD x86_64**: `guangyapan-1.3.18-x86_64.fpk`
- **ARM / ARM64 (斐讯 N1 / RK3588 / RK3568 等)**: `guangyapan-1.3.18-arm.fpk`
- **校验文件**: `SHA256SUMS.txt`

## 光鸭网盘 fnOS 原生适配版 v1.3.17（Rust 正式版）

`v1.3.17` 是光鸭网盘 fnOS 原生适配版的当前正式版本，延续 Rust 正式版全部能力：以单一 Rust 二进制 `guangyapan-rs` 交付，套件标识 `guangyapan-rust`，默认端口 `8999`，面向 Debian 12（GLIBC <= 2.36）构建，支持 x86_64 与 ARM/ARM64（RK3588 / RK3568 / 斐讯 N1 等）双架构。

### 🆕 v1.3.17 更新内容

- **联动同名文件夹本地落盘（D86）**：`wrap_folder_name` 不再只用于云端同名文件夹，而是同时作为本地落地目录名 `<approved_target>/<wrap_folder_name>`；成功交付的 `files[].path` 指向该目录内文件；未提供 `wrap_folder_name` 时保持 `<approved_target>/<job_id>` 旧布局兼容。
- **名称校验与安全清理**：合法名称（例如 `LAFBD-41`）保持不变；与云添加一致的非法字符沿用清理规则（折叠为 `_`、去除首尾空格和点、最多 120 字符）；显式空值/纯空白、路径分隔符、`..`、控制字符及 `.guangyapan-incomplete` 半成品目录名返回 400；多选仍返回 400 且不提交云端任务。
- **目录冲突与隔离策略**：新作业目标同名目录已存在（含空目录）、不是目录、为符号链接或已被其他未取消作业占用时，返回 409/403 明确拒绝，绝不复用可能互相隔离的目录；仅本作业失败重试/恢复可复用其专属落地目录；取消/失败时隔离移动只涉及本作业目录，重试可正确恢复并完成。
- **云端与本地同名一致**：保留 `cloud_parent_id` 下 `get_or_create_folder` 创建/复用同名文件夹与 `cloud_wrap_folder_id` 复用语义，失败重试不重复创建云端文件夹或重复提交云端任务，云端文件夹名与本地落盘目录名一致。
- **幂等键升级兼容**：默认幂等键纳入 `client_id`、magnet、selection、目标目录与 `wrap_folder_name`，同客户端相同请求去重、不同 wrap 名称不误去重；未提供 wrap 时继续兼容 v1.3.14/v1.3.15 旧默认键，跨客户端隔离不变；显式 `idempotency_key` 行为保持；旧版本使用 `<approved_target>/<job_id>` 落盘的 wrap 作业可继续恢复/对账。
- **对外视图与文档**：`public_job` 保留合法的 `wrap_folder_name`、`landing_dir` 视图；更新 `docs/integration-api.md` 与 README 说明。
- **版本递增与身份同步**：`packaging/rust/manifest` 版本递增为 `1.3.17`（`appname="guangyapan-rust"`、`service_port="8999"` 保持不变），同步 README、RELEASE_NOTES、CI 说明与产物名 `guangyapan-1.3.17-x86_64.fpk` / `guangyapan-1.3.17-arm.fpk`；二进制通过 `GYP_RUNTIME_VERSION=1.3.17` 注入，`--version`、启动日志、`/api/settings.version`、版本检查与联动健康检查统一显示 `1.3.17`。
- **既有能力延续**：完整保留联动配对授权与自助吊销、联动授权启停开关、联动资源解析与同名文件夹、联动作业账号云通道、云离线、本地下载、校验、失败重试与取消、多连接 Range 分片与断点续传、STRM 302 网关、回收站/云添加闭环、Web 访问密码与日志中心、应用内更新与自动发布防覆盖规则等既有能力。
- **发布规则**：本版本仅创建新的 `v1.3.17` tag 与 Release，不复用或移动已发布 tag，不覆盖 `v1.3.16`、`v1.3.15`、`v1.3.14` 及更早 Release 的资产或正文；发布前需保持 manifest 版本严格递增并通过 `check_release_version.py` 校验。

### 📦 安装包

- **Intel / AMD x86_64**: `guangyapan-1.3.17-x86_64.fpk`
- **ARM / ARM64 (斐讯 N1 / RK3588 / RK3568 等)**: `guangyapan-1.3.17-arm.fpk`
- **校验文件**: `SHA256SUMS.txt`

## 光鸭网盘 fnOS 原生适配版 v1.3.16（Rust 正式版）

`v1.3.16` 是光鸭网盘 fnOS 原生适配版的当前正式版本，延续 Rust 正式版全部能力：以单一 Rust 二进制 `guangyapan-rs` 交付，套件标识 `guangyapan-rust`，默认端口 `8999`，面向 Debian 12（GLIBC <= 2.36）构建，支持 x86_64 与 ARM/ARM64（RK3588 / RK3568 / 斐讯 N1 等）双架构。

### 🆕 v1.3.16 更新内容

- **更新恢复链（D84-1/D84-3）**：更新进度回调改为读取并合并最新状态文件，不再覆盖已持久化的 App Center `task_id`、目标版本与包元数据，中断后可从 `installing/restarting` 真正恢复轮询；过期或暂存包缺失的待确认状态在状态读取/启动恢复时自动清理确认标记、指纹与失效路径并转为可重试，不再永久禁用“立即更新”，确认提交失败后状态明确落为 `failed`。
- **联动撤销兼容（D84-2）**：联动启动时先装载已吊销客户端集合再打开与对账作业存储，历史已吊销客户端的 `cloud_done/downloading` 作业会被安全取消并清理 `live`，不会因目录已从可信根移除而导致联动启动失败；撤销作业失败会记录系统日志，取消作业前先停止受管下载。
- **幂等升级兼容（D84-4）**：默认幂等键同时兼容 v1.3.14 旧公式（同客户端按 `client_id` 范围匹配旧键去重）与 v1.3.15 新公式（含 `client_id`），升级后同请求不会重复创建云端任务，跨客户端仍严格隔离、不泄露也不占用他人键。
- **数据加载失败明确反馈（D83 F-01）**：文件列表、回收站、日志页检查 HTTP/业务错误，失败时显示明确错误信息与“重试”按钮，保留已成功的当前目录数据，不再伪装为空文件夹、空回收站或空白页。
- **配置保存失败回滚（D83 F-02）**：限速保存、下载目录/并发保存、STRM 保存校验响应 `res.ok`/`success`/`error`，失败时提示错误并恢复旧值；空下载目录保存给出必填校验提示。
- **可访问性与窄屏适配（D83 F-03~F-08）**：主导航与分类标签支持键盘 Tab/Enter/Space/方向键、`role`/`aria-selected`/`aria-current` 与可见焦点样式；全部模态框增加 `role="dialog"`/`aria-modal`/`aria-labelledby`、Tab 焦点循环、Escape 关闭与触发元素焦点恢复；表单控件补齐可访问名称；320px 设置页单列收敛不再横向溢出；移动端新增主题切换入口并把常用按钮/标签触控目标提升至 44px。
- **体验与文案修复（D83 F-09~F-12）**：云添加解析失败合并重复错误前缀；二维码获取失败显示失败占位与“重试获取二维码”按钮；上传失败错误中文化并隐藏云端原始英文/错误码，失败卡片进度归零并显示“—”；下载缓冲说明“批量吹桶”更正为“批量令牌桶”。
- **版本递增与身份同步**：`packaging/rust/manifest` 版本递增为 `1.3.16`（`appname="guangyapan-rust"`、`service_port="8999"` 保持不变），同步 README、RELEASE_NOTES、CI 说明与产物名 `guangyapan-1.3.16-x86_64.fpk` / `guangyapan-1.3.16-arm.fpk`；二进制通过 `GYP_RUNTIME_VERSION=1.3.16` 注入，`--version`、启动日志、`/api/settings.version`、版本检查与联动健康检查统一显示 `1.3.16`。
- **既有能力延续**：完整保留联动配对授权与自助吊销、联动授权启停开关、联动资源解析与同名文件夹、联动作业账号云通道、云离线、本地下载、校验、失败重试与取消、多连接 Range 分片与断点续传、STRM 302 网关、回收站/云添加闭环、Web 访问密码与日志中心、应用内更新与自动发布防覆盖规则等既有能力。
- **发布规则**：本版本仅创建新的 `v1.3.16` tag 与 Release，不复用或移动已发布 tag，不覆盖 `v1.3.15`、`v1.3.14` 及更早 Release 的资产或正文；发布前需保持 manifest 版本严格递增并通过 `check_release_version.py` 校验。

### 📦 安装包

- **Intel / AMD x86_64**: `guangyapan-1.3.16-x86_64.fpk`
- **ARM / ARM64 (斐讯 N1 / RK3588 / RK3568 等)**: `guangyapan-1.3.16-arm.fpk`
- **校验文件**: `SHA256SUMS.txt`

## 光鸭网盘 fnOS 原生适配版 v1.3.15（Rust 正式版）

`v1.3.15` 是光鸭网盘 fnOS 原生适配版的当前正式版本，延续 Rust 正式版全部能力：以单一 Rust 二进制 `guangyapan-rs` 交付，套件标识 `guangyapan-rust`，默认端口 `8999`，面向 Debian 12（GLIBC <= 2.36）构建，支持 x86_64 与 ARM/ARM64（RK3588 / RK3568 / 斐讯 N1 等）双架构。

### 🆕 v1.3.15 更新内容

- **云端账号会话进程内共享（D80 H-1）**：Web 登录/登出、Token 导入、云添加、下载、上传、STRM 与配对联动共用同一个进程级 `CloudClient`/会话与 token 轮换锁；启动时未登录，随后在 Web 登录后即可直接下载与创建联动作业，无需重启服务；登出立即清除共享凭据（联动作业返回明确未登录提示），并发请求只触发一次刷新轮换并持久化新 token，消除 Web 显示已登录而后台仍旧或 502 的分脑。
- **应用内更新状态恢复（D80 H-2）**：提交 App Center 更新任务后立即原子持久化 `task_id`，再开始轮询，`resume_after_restart` 可真正恢复轮询/终态；超过陈旧阈值的 active 状态不再永久显示“更新中”，前端按服务端 `active/stale/can_retry` 恢复重试入口；启动时对无锁且无法恢复的中断状态转为 `failed` 可重试。
- **Web 会话撤销持久化（D80 M-1 / D81 F1）**：只对 HMAC 签名校验通过且未过期的 token 记录撤销，未认证的伪造 logout 请求不会增长或清空集合；撤销记录按 token 过期时间清理并持久化到 `web_session_revocations.json`，重启后旧 token 仍失效，取消原 2048 条整体清空的漏洞。
- **配对授权撤销闭环（D80 M-3 / D81 F2）**：吊销客户端时同步停止其排队/进行中作业、取消 managed 下载、清理 `live` 并隔离落地目录；后台 reconcile/refresh/drive 拒绝已撤销 owner；`all_client_dirs`/作业可信根过滤撤销目录（保留共享活跃目录与 legacy 作业兼容）。
- **上传全局限速与并发队列（D80 M-2）**：所有上传任务共享一个按实时配置更新的全局限速令牌桶，合计不超过 `upload_limit_kbps`，运行中修改限速约 50 ms 内生效；真正执行 `max_concurrent_uploads`（1–8，默认 2）的队列/槽位调度，动态提高并发会唤醒等待任务。
- **Low 缺陷一次修复**：联动作业幂等键与查重按 `client_id` 隔离（跨客户端不泄露不占键，默认幂等键纳入 client_id）；更新 start/confirm 增加 Web 侧串行锁避免并发覆盖状态或误标运行中任务失败；下载队列跳过同路径冲突的队头 pending，不再阻塞其他无关任务；D76 实时时钟限速回归改用中位数/分位与离群容忍阈值避免共享 runner 误报（确定性 GCRA 单测保留）；STRM 网关拒绝含控制字符的 fileId 并清洗日志字段；设置页限速文案与多连接/实时生效/上传合计实际行为对齐；联动 `list_task` 轮询支持翻页查找 100 条之后的云任务。
- **版本递增与身份同步**：`packaging/rust/manifest` 版本递增为 `1.3.15`（`appname="guangyapan-rust"`、`service_port="8999"` 保持不变），同步 README、RELEASE_NOTES、CI 说明与产物名 `guangyapan-1.3.15-x86_64.fpk` / `guangyapan-1.3.15-arm.fpk`；二进制通过 `GYP_RUNTIME_VERSION=1.3.15` 注入，`--version`、启动日志、`/api/settings.version`、版本检查与联动健康检查统一显示 `1.3.15`。
- **既有能力延续**：完整保留联动配对授权与自助吊销、联动授权启停开关、联动资源解析与同名文件夹、联动作业账号云通道、云离线、本地下载、校验、失败重试与取消、多连接 Range 分片与断点续传、STRM 302 网关、回收站/云添加闭环、Web 访问密码与日志中心、应用内更新与自动发布防覆盖规则等既有能力。
- **发布规则**：本版本仅创建新的 `v1.3.15` tag 与 Release，不复用或移动已发布 tag，不覆盖 `v1.3.14`、`v1.3.13` 及更早 Release 的资产或正文；发布前需保持 manifest 版本严格递增并通过 `check_release_version.py` 校验。

### 📦 安装包

- **Intel / AMD x86_64**: `guangyapan-1.3.15-x86_64.fpk`
- **ARM / ARM64 (斐讯 N1 / RK3588 / RK3568 等)**: `guangyapan-1.3.15-arm.fpk`
- **校验文件**: `SHA256SUMS.txt`

## 光鸭网盘 fnOS 原生适配版 v1.3.14（Rust 正式版）

`v1.3.14` 是光鸭网盘 fnOS 原生适配版的当前正式版本，延续 Rust 正式版全部能力：以单一 Rust 二进制 `guangyapan-rs` 交付，套件标识 `guangyapan-rust`，默认端口 `8999`，面向 Debian 12（GLIBC <= 2.36）构建，支持 x86_64 与 ARM/ARM64（RK3588 / RK3568 / 斐讯 N1 等）双架构。

### 🆕 v1.3.14 更新内容

- **完整交付 D78 下载限速器改进（含绝对截止定时器修复）**：继承 v1.3.13 对照成熟 GCRA/令牌桶实现（governor、flux-limiter、rclone/golang.org/x/time/rate）的改进——虚拟时间日历使用 u128 定点（1/2^64 秒）整数运算消除 f64 长期累计误差并保留极高/极低限速精度，动态 `set_limit` 按旧速率结算并保留信用/欠额（信用封顶新突发、欠额不豁免，不丢不借旧额度），取消/暂停仅回收自身时间片并只唤醒受影响等待者，立即预约走单锁快路径，溢出与极值饱和安全；同时纳入在 v1.3.13 发布后补入主干的绝对截止时间定时器修复，每个等待者按绝对截止时间休眠，避免 CPU 抢占在相对定时器上逐批累加延迟，使多连接高限速与 5 MB/s → 50 MB/s 动态提速在负载下保持稳定贴近设定值。
- **版本递增与身份同步**：`packaging/rust/manifest` 版本递增为 `1.3.14`（`appname="guangyapan-rust"`、`service_port="8999"` 保持不变），同步 README、RELEASE_NOTES、CI 说明与产物名 `guangyapan-1.3.14-x86_64.fpk` / `guangyapan-1.3.14-arm.fpk`；二进制通过 `GYP_RUNTIME_VERSION=1.3.14` 注入，`--version`、启动日志、`/api/settings.version`、版本检查与联动健康检查统一显示 `1.3.14`。
- **既有能力延续**：完整保留联动配对授权与自助吊销、联动授权启停开关、联动资源解析与同名文件夹、联动作业账号云通道、云离线、本地下载、校验、失败重试与取消、多连接 Range 分片与断点续传、STRM 302 网关、回收站/云添加闭环、Web 访问密码与日志中心、应用内更新与自动发布防覆盖规则等既有能力。
- **发布规则**：本版本仅创建新的 `v1.3.14` tag 与 Release，不复用或移动已发布 tag，不覆盖 `v1.3.13`、`v1.3.12`、`v1.3.11` 及更早 Release 的资产或正文；发布前需保持 manifest 版本严格递增并通过 `check_release_version.py` 校验。

### 📦 安装包

- **Intel / AMD x86_64**: `guangyapan-1.3.14-x86_64.fpk`
- **ARM / ARM64 (斐讯 N1 / RK3588 / RK3568 等)**: `guangyapan-1.3.14-arm.fpk`
- **校验文件**: `SHA256SUMS.txt`

## 光鸭网盘 fnOS 原生适配版 v1.3.13（Rust 正式版）

`v1.3.13` 是光鸭网盘 fnOS 原生适配版的当前正式版本，延续 Rust 正式版全部能力：以单一 Rust 二进制 `guangyapan-rs` 交付，套件标识 `guangyapan-rust`，默认端口 `8999`，面向 Debian 12（GLIBC <= 2.36）构建，支持 x86_64 与 ARM/ARM64（RK3588 / RK3568 / 斐讯 N1 等）双架构。

### 🆕 v1.3.13 更新内容

- **对照成熟 GCRA/令牌桶实现改进限速器精度、动态调整与唤醒路径**：参考 governor、flux-limiter、rclone/golang.org/x/time/rate 等实现，下载全局限速器的绝对虚拟时间日历改用 u128 定点（1/2^64 秒）整数运算，按 `bytes × 2^64 / rate` 精确预约时间片，消除 f64 长时间累计误差并保留极高/极低限速精度；突发仍为速率的 1/4 并限制在 16 KiB–1 MiB，大于突发的请求按差额等待而不被拒绝或直接放行。
- **动态限速保留余额且不丢不借**：运行中调整限速（如 5 MB/s → 50 MB/s 或高位降至低位）立即生效，旧速率下的信用/欠额按新速率换算后保留，信用封顶新突发、欠额不豁免，既额外发放免费突发也不丢弃既有额度；队列按 FIFO 顺序以新速率重排，仅唤醒截止时间提前的等待者，相同数值刷新保持零开销。
- **取消/暂停与唤醒路径**：取消或暂停立即移除等待者并回收其预约时间片，仅把后续受影响的等待者提前并定向唤醒，不留下幽灵欠额也不广播惊群；每个等待者按精确剩余定点时间休眠（纳秒向上取整并限制单次休眠上限），使用独立通知避免丢失唤醒；立即满足的预约走单次加锁快路径，不分配等待者。
- **边界与公平**：多任务与多连接共享同一 FIFO 限速器，合计不超过设定值；溢出、时钟回退、极小与极大限速均饱和安全处理，长时间运行累计速率保持精确。
- **版本递增与身份同步**：`packaging/rust/manifest` 版本递增为 `1.3.13`（`appname="guangyapan-rust"`、`service_port="8999"` 保持不变），同步 README、RELEASE_NOTES、CI 说明与产物名 `guangyapan-1.3.13-x86_64.fpk` / `guangyapan-1.3.13-arm.fpk`；二进制通过 `GYP_RUNTIME_VERSION=1.3.13` 注入，`--version`、启动日志、`/api/settings.version`、版本检查与联动健康检查统一显示 `1.3.13`。
- **既有能力延续**：完整保留联动配对授权与自助吊销、联动授权启停开关、联动资源解析与同名文件夹、联动作业账号云通道、云离线、本地下载、校验、失败重试与取消、多连接 Range 分片与断点续传、STRM 302 网关、回收站/云添加闭环、Web 访问密码与日志中心、应用内更新与自动发布防覆盖规则等既有能力。
- **发布规则**：本版本仅创建新的 `v1.3.13` tag 与 Release，不复用或移动已发布 tag，不覆盖 `v1.3.12`、`v1.3.11` 及更早 Release 的资产或正文；发布前需保持 manifest 版本严格递增并通过 `check_release_version.py` 校验。

### 📦 安装包

- **Intel / AMD x86_64**: `guangyapan-1.3.13-x86_64.fpk`
- **ARM / ARM64 (斐讯 N1 / RK3588 / RK3568 等)**: `guangyapan-1.3.13-arm.fpk`
- **校验文件**: `SHA256SUMS.txt`

## 光鸭网盘 fnOS 原生适配版 v1.3.12（Rust 正式版）

`v1.3.12` 是光鸭网盘 fnOS 原生适配版的当前正式版本，延续 Rust 正式版全部能力：以单一 Rust 二进制 `guangyapan-rs` 交付，套件标识 `guangyapan-rust`，默认端口 `8999`，面向 Debian 12（GLIBC <= 2.36）构建，支持 x86_64 与 ARM/ARM64（RK3588 / RK3568 / 斐讯 N1 等）双架构。

### 🆕 v1.3.12 更新内容

- **联动新增资源解析接口**：新增已配对客户端接口 `POST /api/integration/resolve`（`X-Integration-Token`、联动接口启用门控），使用已登录光鸭账号云通道解析磁链与 HTTP 资源，返回与光鸭 `/api/cloud-add/resolve` 完全一致的 success 负载（`success`、`type`、`title`、`totalSize`、`formattedTotalSize`、`url`、`hasSubfiles`、`files`，其中 `files[].selected` 来自云端 `excludeIndices`）。解析负载与云添加共用同一计算逻辑，上游错误安全脱敏返回 `502`，未登录/无可用云通道返回明确提示。
- **联动作业默认选择与同名文件夹**：创建作业未提供 `selection` 时默认采用解析结果中选中的文件索引（与光鸭云添加默认选择一致，不再默认全选），显式 `file_indexes`/`file_names` 优先，`expected_files` 与提交云端 `create_task` 的 `fileIndexes` 只包含所选文件；新增 `wrap_folder_name`（非空表示同名文件夹），仅当无子文件或恰好选中 1 个文件时允许，多选返回 `400` 清晰错误；目录名复用光鸭清理规则（非法字符规范化、首尾空格/点裁剪、最多 120 字符），通过已登录账号客户端 `get_or_create_folder` 在 `cloud_parent_id` 下创建或复用同名文件夹并作为云端任务父目录，作业保存 `wrap_folder_name`/`cloud_wrap_folder_id`，重试与对账复用已有文件夹语义，提交的云端任务仍走账号云通道并出现在光鸭「云添加」任务列表。
- **版本递增与身份同步**：`packaging/rust/manifest` 版本递增为 `1.3.12`（`appname="guangyapan-rust"`、`service_port="8999"` 保持不变），同步 README、RELEASE_NOTES、CI 说明与产物名 `guangyapan-1.3.12-x86_64.fpk` / `guangyapan-1.3.12-arm.fpk`；二进制通过 `GYP_RUNTIME_VERSION=1.3.12` 注入，`--version`、启动日志、`/api/settings.version`、版本检查与联动健康检查统一显示 `1.3.12`。
- **既有能力延续**：完整保留联动配对授权与自助吊销、联动授权启停开关、联动作业账号云通道、云离线、本地下载、校验、失败重试与取消、多连接 Range 分片与断点续传、STRM 302 网关、回收站/云添加闭环、Web 访问密码与日志中心、应用内更新与自动发布防覆盖规则等既有能力。
- **发布规则**：本版本仅创建新的 `v1.3.12` tag 与 Release，不复用或移动已发布 tag，不覆盖 `v1.3.11`、`v1.3.10` 及更早 Release 的资产或正文；发布前需保持 manifest 版本严格递增并通过 `check_release_version.py` 校验。

### 📦 安装包

- **Intel / AMD x86_64**: `guangyapan-1.3.12-x86_64.fpk`
- **ARM / ARM64 (斐讯 N1 / RK3588 / RK3568 等)**: `guangyapan-1.3.12-arm.fpk`
- **校验文件**: `SHA256SUMS.txt`

## 光鸭网盘 fnOS 原生适配版 v1.3.11（Rust 正式版）

`v1.3.11` 是光鸭网盘 fnOS 原生适配版的当前正式版本，延续 Rust 正式版全部能力：以单一 Rust 二进制 `guangyapan-rs` 交付，套件标识 `guangyapan-rust`，默认端口 `8999`，面向 Debian 12（GLIBC <= 2.36）构建，支持 x86_64 与 ARM/ARM64（RK3588 / RK3568 / 斐讯 N1 等）双架构。

### 🆕 v1.3.11 更新内容

- **修复高限速下载达不到上限、动态提速后速度波动**：下载限速器由「队头计费 + 每批按剩余时间精确休眠」改为绝对虚拟时间预约（GCRA）调度：每个请求按 `bytes / 速率` 预约时间片并按 FIFO 顺序获得绝对截止时间，到点即取；唤醒延迟与定时器粒度不再吞掉额度，也不再逐个等待者串行唤醒，取消/暂停立即把取消的时间片让给后续请求；修改限速（如 5 MB/s → 50 MB/s）后按新速率和新突发额度立即重排等待队列，在下一个 0.8 秒速度采样窗口贴近新上限。默认 512 KiB 缓冲、单连接与自动/4 连接、较高缓冲（如 4096 KiB）在 50 MB/s 下均可稳定贴近设定值，0.8 秒速度显示不再大幅跳动。
- **突发与合计上限保持**：仍保留有界突发（速率的 1/4，限制在 16 KiB–1 MiB，高限速下不超过 1 MiB/约 20 ms），多任务共享同一限速器时合计速率不超过设定值；低限速（如 5 MB/s）、取消及时、暂停/继续、多连接分片与断点续传、动态并发槽行为保持。
- **设置与预期行为**：设置页限速仍以 KB/s 保存（`download_limit_kbps`，0 为不限速，按 1024 换算为字节/秒）并作用于所有下载任务合计，修改后无需重启，正在运行的下载在一个 250 ms 刷新周期内按新限速生效；`download_buffer_kb` 默认 512 KiB（64 KiB–8 MiB），`download_connections` 0=自动（4 连接）/1=单连接/2–16 手动。相同环境下 5 MB/s → 50 MB/s 动态提速应在数秒内贴近 50 MB/s（稳定阶段均值达到设定值的 95% 以上且不超过 1.05 倍），单流与多连接均可接近上限。
- **版本递增与身份同步**：`packaging/rust/manifest` 版本递增为 `1.3.11`（`appname="guangyapan-rust"`、`service_port="8999"` 保持不变），同步 README、RELEASE_NOTES、CI 说明与产物名 `guangyapan-1.3.11-x86_64.fpk` / `guangyapan-1.3.11-arm.fpk`；二进制通过 `GYP_RUNTIME_VERSION=1.3.11` 注入，`--version`、启动日志、`/api/settings.version`、版本检查与联动健康检查统一显示 `1.3.11`。
- **既有能力延续**：完整保留联动配对授权与自助吊销、联动授权启停开关、联动作业云通道、云离线、本地下载、校验、失败重试与取消、多连接 Range 分片与断点续传、STRM 302 网关、回收站/云添加闭环、Web 访问密码与日志中心、应用内更新与自动发布防覆盖规则等既有能力。
- **发布规则**：本版本仅创建新的 `v1.3.11` tag 与 Release，不复用或移动已发布 tag，不覆盖 `v1.3.10`、`v1.3.9` 及更早 Release 的资产或正文；发布前需保持 manifest 版本严格递增并通过 `check_release_version.py` 校验。

### 📦 安装包

- **Intel / AMD x86_64**: `guangyapan-1.3.11-x86_64.fpk`
- **ARM / ARM64 (斐讯 N1 / RK3588 / RK3568 等)**: `guangyapan-1.3.11-arm.fpk`
- **校验文件**: `SHA256SUMS.txt`

## 光鸭网盘 fnOS 原生适配版 v1.3.10（Rust 正式版）

`v1.3.10` 是光鸭网盘 fnOS 原生适配版的当前正式版本，延续 Rust 正式版全部能力：以单一 Rust 二进制 `guangyapan-rs` 交付，套件标识 `guangyapan-rust`，默认端口 `8999`，面向 Debian 12（GLIBC <= 2.36）构建，支持 x86_64 与 ARM/ARM64（RK3588 / RK3568 / 斐讯 N1 等）双架构。

### 🆕 v1.3.10 更新内容

- **修复联动接口报未配置隔离代理**：修复联动接口创建/重试/查询作业在真实环境报未配置隔离代理，改用已登录光鸭账号云通道：联动作业（创建、重试、查询对账与目录展开）复用当前登录账号的官方云端客户端，与设置页登录、云添加和云下载共用同一账号会话、token 刷新与持久化、官方 HTTPS/TLS 校验、设备头与响应脱敏；提交的云端任务直接出现在光鸭「云添加」任务列表（`/api/cloud-add/tasks`）并正常进入光鸭任务/队列，不另造隐藏云任务。
- **明确未登录提示**：未登录光鸭账号且未配置隔离校验通道时，创建/重试联动作业返回 `502` 与「光鸭账号未登录，请先在光鸭登录账号后再提交联动作业」，不再返回隔离代理相关提示；查询与后台对账在缺少登录态或云端暂不可用时保持作业原状态并可稍后重试，服务不崩溃。生产默认路径不再依赖 `HTTPS_PROXY`/`SSL_CERT_FILE`，隔离代理通道仅保留给显式隔离校验环境。
- **受控云端调用边界**：账号云通道只允许固定的 `cloudcollection` 端点（`v1/resolve_res`、`v1/create_task`、`v2/retry_task`、`v1/list_task`），不接受任意 URL 或路径；业务码非 0 或 HTTP 错误均返回脱敏错误，不外泄 token 或原始敏感响应。
- **版本递增与身份同步**：`packaging/rust/manifest` 版本递增为 `1.3.10`（`appname="guangyapan-rust"`、`service_port="8999"` 保持不变），同步 README、RELEASE_NOTES、CI 说明与产物名 `guangyapan-1.3.10-x86_64.fpk` / `guangyapan-1.3.10-arm.fpk`；二进制通过 `GYP_RUNTIME_VERSION=1.3.10` 注入，`--version`、启动日志、`/api/settings.version`、版本检查与联动健康检查统一显示 `1.3.10`。
- **既有能力延续**：完整保留联动配对授权与自助吊销、联动接口启停开关、云离线、本地下载、校验、失败重试与取消、多连接 Range 分片与断点续传、STRM 302 网关、回收站/云添加闭环、Web 访问密码与日志中心、应用内更新与自动发布防覆盖规则等既有能力。
- **发布规则**：本版本仅创建新的 `v1.3.10` tag 与 Release，不复用或移动已发布 tag，不覆盖 `v1.3.9`、`v1.3.8` 及更早 Release 的资产或正文；发布前需保持 manifest 版本严格递增并通过 `check_release_version.py` 校验。

### 📦 安装包

- **Intel / AMD x86_64**: `guangyapan-1.3.10-x86_64.fpk`
- **ARM / ARM64 (斐讯 N1 / RK3588 / RK3568 等)**: `guangyapan-1.3.10-arm.fpk`
- **校验文件**: `SHA256SUMS.txt`

## 光鸭网盘 fnOS 原生适配版 v1.3.9（Rust 正式版）

`v1.3.9` 是光鸭网盘 fnOS 原生适配版的当前正式版本，延续 Rust 正式版全部能力：以单一 Rust 二进制 `guangyapan-rs` 交付，套件标识 `guangyapan-rust`，默认端口 `8999`，面向 Debian 12（GLIBC <= 2.36）构建，支持 x86_64 与 ARM/ARM64（RK3588 / RK3568 / 斐讯 N1 等）双架构。

### 🆕 v1.3.9 更新内容

- **设置页联动授权新增启用开关**：设置页「🔗 联动授权」卡片新增「启用联动接口」开关与状态徽标（未启用 / 未连接 / 已连接 N / 待确认 N），开启后即可配对，无需修改配置重启；关闭前提示关闭期间外部配对与联动作业接口不可用但已连接绑定保留，关闭后 `/api/integration/*` 立即返回 404 disabled，重新开启自动恢复已持久化的客户端与作业数据。
- **联动启停即时生效且无需手改 config.json**：新增管理员接口 `GET /api/integration-config`（返回 `{"enabled": bool}`）与 `POST /api/integration-config`（严格校验 `{"enabled": true|false}` 布尔值），沿用 Web 管理员会话鉴权；写入 `config.json` 的 `integration.enabled` 时保留 `stability_seconds`、`max_attempts`、`reconcile_interval_seconds`、`jobs_file` 等既有字段，缺失 `integration` 段时自动创建；原子持久化，配置文件只读时返回清晰错误；开启时重建联动授权与作业运行时并启动对账定时器，打开失败时返回错误并保持原状态；关闭时清空运行态与内存待确认请求，已连接客户端与作业文件保留，默认仍为关闭。
- **版本递增与身份同步**：`packaging/rust/manifest` 版本递增为 `1.3.9`（`appname="guangyapan-rust"`、`service_port="8999"` 保持不变），同步 README、RELEASE_NOTES、CI 说明与产物名 `guangyapan-1.3.9-x86_64.fpk` / `guangyapan-1.3.9-arm.fpk`；二进制通过 `GYP_RUNTIME_VERSION=1.3.9` 注入，`--version`、启动日志、`/api/settings.version`、版本检查与联动健康检查统一显示 `1.3.9`。
- **既有能力延续**：完整保留联动配对授权与自助吊销、云离线、本地下载、校验、失败重试与取消、多连接 Range 分片与断点续传、STRM 302 网关、回收站/云添加闭环、Web 访问密码与日志中心、应用内更新与自动发布防覆盖规则等既有能力。
- **发布规则**：本版本仅创建新的 `v1.3.9` tag 与 Release，不复用或移动已发布 tag，不覆盖 `v1.3.8`、`v1.3.7` 及更早 Release 的资产或正文；发布前需保持 manifest 版本严格递增并通过 `check_release_version.py` 校验。

### 📦 安装包

- **Intel / AMD x86_64**: `guangyapan-1.3.9-x86_64.fpk`
- **ARM / ARM64 (斐讯 N1 / RK3588 / RK3568 等)**: `guangyapan-1.3.9-arm.fpk`
- **校验文件**: `SHA256SUMS.txt`

## 光鸭网盘 fnOS 原生适配版 v1.3.8（Rust 正式版）

`v1.3.8` 是光鸭网盘 fnOS 原生适配版的当前正式版本，延续 Rust 正式版全部能力：以单一 Rust 二进制 `guangyapan-rs` 交付，套件标识 `guangyapan-rust`，默认端口 `8999`，面向 Debian 12（GLIBC <= 2.36）构建，支持 x86_64 与 ARM/ARM64（RK3588 / RK3568 / 斐讯 N1 等）双架构。

### 🆕 v1.3.8 更新内容

- **修复应用内更新下载约 24% 报「请求超时」**：根因是版本检查与更新包下载共用 4 秒连接/总超时客户端，16.9 MiB 的 FPK 在部分下载后被执行超时中断（并非 Release URL 或 GitHub 不可访问）。现拆分独立下载客户端：连接超时 10 秒、读超时 60 秒、总超时 15 分钟；版本检查仍保持 4 秒快速失败。
- **安全边界不变**：下载与版本检查共用同一客户端安全构建逻辑（`https_only`、`redirect(Policy::none())` + 手动官方重定向主机校验、固定 User-Agent、`HTTPS_PROXY`/`SSL_CERT_FILE` 与证书校验），不跳过证书校验、不引入任意镜像；下载客户端同时用于 FPK 与 `SHA256SUMS.txt`。
- **有界重试与校验保持**：下载失败清理 `.part` 并以全新 `.part` 有界重试一次；保留 GitHub asset digest、`SHA256SUMS.txt` 与本地 SHA-256 校验、manifest 目标版本校验及安装/回滚流程。
- **升级提示**：已安装 v1.3.6/v1.3.7 的应用内置旧 4 秒下载逻辑，首次升级到 1.3.8 需手动安装 `guangyapan-1.3.8-<arch>.fpk`，之后应用内自动更新才会使用新的下载客户端。
- **版本递增与身份同步**：`packaging/rust/manifest` 版本递增为 `1.3.8`（`appname="guangyapan-rust"`、`service_port="8999"` 保持不变），同步 README、RELEASE_NOTES、CI 说明与产物名 `guangyapan-1.3.8-x86_64.fpk` / `guangyapan-1.3.8-arm.fpk`；二进制通过 `GYP_RUNTIME_VERSION=1.3.8` 注入，`--version`、启动日志、`/api/settings.version`、版本检查与联动健康检查统一显示 `1.3.8`。
- **既有能力延续**：完整保留联动配对授权接口、云离线、本地下载、校验、失败重试与取消、多连接 Range 分片与断点续传、STRM 302 网关、回收站/云添加闭环、Web 访问密码与日志中心、应用内更新与自动发布防覆盖规则等既有能力。
- **发布规则**：本版本仅创建新的 `v1.3.8` tag 与 Release，不复用或移动已发布 tag，不覆盖 `v1.3.7`、`v1.3.6` 及更早 Release 的资产或正文；发布前需保持 manifest 版本严格递增并通过 `check_release_version.py` 校验。

### 📦 安装包

- **Intel / AMD x86_64**: `guangyapan-1.3.8-x86_64.fpk`
- **ARM / ARM64 (斐讯 N1 / RK3588 / RK3568 等)**: `guangyapan-1.3.8-arm.fpk`
- **校验文件**: `SHA256SUMS.txt`

## 光鸭网盘 fnOS 原生适配版 v1.3.7（Rust 正式版）

`v1.3.7` 是光鸭网盘 fnOS 原生适配版的当前正式版本，延续 Rust 正式版全部能力：以单一 Rust 二进制 `guangyapan-rs` 交付，套件标识 `guangyapan-rust`，默认端口 `8999`，面向 Debian 12（GLIBC <= 2.36）构建，支持 x86_64 与 ARM/ARM64（RK3588 / RK3568 / 斐讯 N1 等）双架构。

### 🆕 v1.3.7 更新内容

- **联动下载接口改为配对授权连接**：外部客户端（如 JavSP）调用 `POST /api/integration/pair/requests` 发起配对（待确认请求仅存内存、5 分钟过期、按来源 IP 限流并限制数量）；光鸭管理员在设置页「联动授权」区块查看来源 IP、客户端名/版本、申请时间、建议目录与剩余有效期，点击同意或拒绝；同意后外部客户端首次轮询一次性领取 `client_id`、配对凭据与批准目录（重复轮询返回已消费，不重复发放凭据，错误凭据返回拒绝）。管理员可查看已连接客户端列表并断开/吊销任意客户端；客户端也可使用自己的配对凭据（`X-Integration-Token`）通过 `POST /api/integration/clients/self/revoke` 或 `DELETE /api/integration/clients/self` 自助吊销自身凭据，且不能吊销其他客户端。
- **移除手工令牌与旧目录配置**：不再支持 `token_hash`、`allowed_roots`、`GUANGYAPAN_INTEGRATION_TOKEN` 手工令牌及“生成令牌哈希”入口，作业请求统一使用配对凭据。每个已授权客户端在批准时绑定唯一一个联动目录（校验目录存在、可写、非符号链接、不含 `..` 且位于允许的宿主范围），作业强制落地到 `<批准目录>/<job_id>/`，越权或非批准目录请求返回 `403`；已连接客户端持久化在 `integration_clients.json`（0600，原子写，不保存明文凭据）。
- **旧配置自动迁移清理**：启动迁移时清除旧配置中的 `integration.token_hash`、`allowed_roots` 与手工令牌字段（主配置与 `.bak` 均写回清理），旧手工令牌立即失效，需重新完成配对授权；历史作业继续按原批准目录对账/下载，但不再暴露给新客户端。
- **版本递增与身份同步**：`packaging/rust/manifest` 版本递增为 `1.3.7`（`appname="guangyapan-rust"`、`service_port="8999"` 保持不变），同步 README、RELEASE_NOTES、CI 说明与产物名 `guangyapan-1.3.7-x86_64.fpk` / `guangyapan-1.3.7-arm.fpk`；二进制通过 `GYP_RUNTIME_VERSION=1.3.7` 注入，`--version`、启动日志、`/api/settings.version`、版本检查与联动健康检查统一显示 `1.3.7`。
- **既有能力延续**：完整保留云离线、本地下载、校验、失败重试与取消、多连接 Range 分片与断点续传、STRM 302 网关、回收站/云添加闭环、Web 访问密码与日志中心、应用内更新与自动发布防覆盖规则等既有能力。
- **发布规则**：本版本仅创建新的 `v1.3.7` tag 与 Release，不复用或移动已发布 tag，不覆盖 `v1.3.6` 及更早 Release 的资产或正文；发布前需保持 manifest 版本严格递增并通过 `check_release_version.py` 校验。

### 📦 安装包

- **Intel / AMD x86_64**: `guangyapan-1.3.7-x86_64.fpk`
- **ARM / ARM64 (斐讯 N1 / RK3588 / RK3568 等)**: `guangyapan-1.3.7-arm.fpk`
- **校验文件**: `SHA256SUMS.txt`

## 光鸭网盘 fnOS 原生适配版 v1.3.6（Rust 正式版）

`v1.3.6` 是光鸭网盘 fnOS 原生适配版的当前正式版本，延续 Rust 正式版全部能力：以单一 Rust 二进制 `guangyapan-rs` 交付，套件标识 `guangyapan-rust`，默认端口 `8999`，面向 Debian 12（GLIBC <= 2.36）构建，支持 x86_64 与 ARM/ARM64（RK3588 / RK3568 / 斐讯 N1 等）双架构。

### 🆕 v1.3.6 更新内容

- **清理升级后残留的旧更新失败状态**：升级到新版本后，状态文件中可能残留上一版本（如目标 `1.3.4`）的 `failed`/50% 记录；现当 `target_version` 非空且不高于当前运行版本时，`/api/update/status` 与更新启动判定会将其视为过期状态：清理暂存包、清空 `error`/`message`/`progress`/`needs_confirmation`/`task_id` 等字段并重置为 `idle`（同时尽力持久化），不再显示旧版本失败原因、不阻塞新版本更新，也不会在重启/升级后复活旧错误。目标版本仍高于当前运行版本的失败、进行中与等待确认状态保持不变。
- **GitHub API 失败时回退固定 Releases 页面**：`GET /api/version/check` 与应用内更新优先使用 GitHub API；当 API 返回非 200（如限频 403/429）或连接失败时，自动请求固定页面 `https://github.com/cruz0407/guangyapan-fnos/releases/latest`，手动解析 301/302/303/307/308 的 `Location`：必须为 HTTPS、Host `github.com`、路径 `/cruz0407/guangyapan-fnos/releases/tag/v<安全版本>`，拒绝任意主机、非官方路径与非法标签；按 tag 构造 `tag_name`、`html_url` 与官方下载地址（`guangyapan-<tag>-x86_64.fpk`、`guangyapan-<tag>-arm.fpk`、`SHA256SUMS.txt`），继续提供版本比较与自动更新能力。
- **回退路径不降低校验强度**：回退数据不含 GitHub asset digest 时，安装包仍强制通过 `SHA256SUMS.txt` 与本地 SHA-256 双重校验；API 提供 digest 时继续逐项校验（非法 digest 仍拒绝）。下载地址仍限定固定官方仓库前缀，任意主机/仓库地址继续被拒绝；两路检查都失败时保留原有错误信息与手动访问 Releases 页面的提示。
- **版本递增与身份同步**：`packaging/rust/manifest` 版本递增为 `1.3.6`（`appname="guangyapan-rust"`、`service_port="8999"` 保持不变），同步 README、RELEASE_NOTES、CI 说明与产物名 `guangyapan-1.3.6-x86_64.fpk` / `guangyapan-1.3.6-arm.fpk`；二进制通过 `GYP_RUNTIME_VERSION=1.3.6` 注入，`--version`、启动日志、`/api/settings.version`、版本检查与联动健康检查统一显示 `1.3.6`。
- **既有能力延续**：完整保留应用内更新版本比较与 fnOS 应用中心 RPC 对齐、合并到 `main` 自动发布与防覆盖规则、服务端全盘搜索、账号权益完整展示、D58 暂停/继续与公平限速、多连接 Range 分片与断点续传、STRM 302 网关、回收站/云添加闭环、Web 访问密码与日志中心等既有能力。

### ⚡ Rust 版相比旧版 Python 的核心优势

- **性能与资源**：单二进制 `guangyapan-rs` 无 Python 运行时、无 GIL，也无需 `pip` / `oss2` / `aria2c` 等外部组件；毫秒级冷启动到 HTTP ready 中位 0.005450 s（旧版 0.163163 s，约 30x 更快），就绪 RSS 8.26 MiB、空闲 RSS 7.99 MiB（旧版 41.79 / 41.71 MiB，约 1/5），CLI `--help` 0.002398 s（旧版 0.171656 s，约 71.6x 更快）；原生哈希吞吐与 HTTP 并发吞吐同 runner 实测相对旧版领先（详见下表）。
- **并发与传输**：Tokio 异步运行时支持多并发任务与多连接 Range 分片（`download_connections`：`0` 自动 / `1` 单连接 / `2..16` 手动）；所有任务与连接共享全局限速器，配合批量令牌桶与 `download_buffer_kb` 缓冲上限、`max_concurrent_downloads` 动态并发槽即时补位、0.8 秒短窗口瞬时速度与约 4 秒 EMA ETA、持久化队列与断点续传（`.part` + `.segmeta`）、原子发布与大小/MD5 校验，以及 HTTP 200/非法 Range 回退单流。旧版 Python 限速时切换单流、依赖外部 `aria2c`，且限速无法统一覆盖 `aria2c` 多连接；Rust 版在同一引擎内统一并发、分片与全局限速。
- **上传、可靠性与安全**：官方 Skill 协议上传与 OSS STS 直传支持迅雷哈希秒传、整对象/分片上传、断点续传、取消 `abort` 与云端回执确认；严格 TLS 校验与下载 host 校验；`PBKDF2-HMAC-SHA256` + HMAC 会话 + 按来源 IP 限流的 Web 访问密码；结构化日志、敏感信息脱敏、权限修复与目录探测；前端 keyed 增量无感更新（云添加、文件、回收站、队列、日志、STRM），消除整表重建闪烁与状态丢失。
- **兼容与部署**：保留旧版 STRM 与 302 网关、云离线、回收站、Web 密码、日志中心及通用联动下载接口（外部调度器）；独立 `guangyapan-rust` / 端口 `8999` 与旧版 `guangyapan` / `8998` 并存，数据目录独立；单二进制 FPK 覆盖 `x86_64` 与 `arm`，面向 Debian 12（GLIBC <= 2.36），无需 Python 运行时。

### 📊 同 runner 实测对比（Benchmark CI run 51236697565）

环境：GitHub Actions `ubuntu26` 同一 Linux x86_64 runner，AMD EPYC 7763（4 vCPU，约 16 GiB 内存），Python 3.14.4 vs rustc 1.97.1，旧版 Python `a422a06` vs Rust `5659db2`，串行交替重复采样中位数。

| 指标 | 旧版 Python a422a06 | Rust 5659db2 | 对比 |
| --- | ---: | ---: | --- |
| 冷启动到 HTTP ready（中位数） | 0.163163 s | 0.005450 s | 约 30x 更快 |
| 就绪时 RSS（中位数） | 41.79 MiB | 8.26 MiB | 约 1/5 |
| 空闲 RSS（中位数） | 41.71 MiB | 7.99 MiB | 约 1/5 |
| CLI `--help` 延迟（中位数） | 0.171656 s | 0.002398 s | 约 71.6x 更快 |

| 同机 HTTP API 并发负载（3 轮中位数） | 旧版 req/s | Rust req/s | 说明 |
| --- | ---: | ---: | --- |
| 1 并发 / 20 请求 | 1703.881 | 2464.178 | Rust 约 1.45x |
| 4 并发 / 40 请求 | 2077.697 | 3026.655 | Rust 约 1.46x |
| 8 并发 / 80 请求 | 78.157 | 3001.010 | Rust 约 38.4x，旧版高并发明显退化 |
| 负载期间峰值 RSS（最大） | 41.90 MiB | 8.38 MiB | Rust 约 1/5 |

| 64 MiB 哈希吞吐（5 次中位数） | 旧版 MiB/s | Rust MiB/s | 提升 | 结果 |
| --- | ---: | ---: | ---: | --- |
| all（MD5+GCID+CID） | 441.337 | 461.661 | 1.046x | 完全一致 |
| gcid_cid（GCID/CID） | 440.571 | 461.394 | 1.047x | 完全一致 |
| md5（仅 MD5） | 636.290 | 668.072 | 1.050x | 完全一致 |

结论：同一 runner 上 Rust 版冷启动约快 30 倍、就绪/空闲常驻内存约为旧版 1/5，高并发 HTTP API 吞吐显著领先且无旧版 8 并发退化，64 MiB 哈希吞吐提升约 4.6%–5.0% 且结果完全一致，CLI `--help` 延迟约快 71.6 倍。

### 核心特性

- **网盘浏览与管理**：官方 OAuth 设备扫码登录、短信登录、Token 导入与登出；文件/文件夹分页浏览、分类筛选与真正的服务端全盘搜索（关键词/文件类型/分页加载更多）、新建文件夹、移动、删除、回收站恢复/彻底删除/清空、账号权益完整展示（空间/上传流量/高速下载流量/会员/能力）、云添加磁链/BT `.torrent`/HTTP 直链与离线任务暂停/继续/重试/清理记录。
- **官方 Skill 协议上传下载**：下载携带 `requestId` 获取直链，支持 `Range` 断点续传、`Content-Range` 严格校验、`.part` 临时文件与身份校验、大小/MD5 校验以及硬链接/排他复制原子发布；上传支持迅雷哈希秒传与 STS 签名 OSS 物理上传（整对象 PUT / 分片上传 / abort / 云端确认）。
- **多连接 Range 分片下载**：`download_connections` 支持 `0` 自动（大文件默认 4 连接）、`1` 单连接、`2..16` 手动连接数；实测分段并发、缺失区间续传与损坏 `.segmeta` 安全回退。
- **任务暂停/继续与公平限速**：下载任务支持单个/全部暂停与继续（`paused` 状态），暂停保留 `.part`/`.segmeta` 与分片元数据、恢复后按 Range 仅补缺失区间；共享下载限速器改为 FIFO 公平队列，多任务按到达顺序公平分配令牌、合计不超限且避免长任务独占。
- **全局限速与动态并发**：下载/上传独立共享令牌桶，所有并发任务合计限速、运行中调整即时生效；`max_concurrent_downloads`（1..16）保存后立即调度补位；`download_buffer_kb`（64 KiB..8 MiB，默认 512 KiB）控制限速下载单批缓冲上限。
- **批量下载与批量删除**：多选文件/文件夹递归批量下载并保留目录结构，下载任务支持取消、重试、删除与同步清理本地文件；批量删除/移动与回收站管理。
- **STRM 影视库与 302 直连网关**：扫描网盘目录生成 `.strm` 映射、同步外挂字幕/元数据，动态 302 重定向网关与直链缓存，支持定时/增量同步、总开关与清理已生成 STRM，适配飞牛影视、Emby、Jellyfin、Infuse、PotPlayer。
- **通用联动下载接口（外部调度器）**：`/api/integration/*` 作业接口默认关闭，独立 `X-Integration-Token`、令牌哈希、目录白名单、持久化作业、幂等提交、失败重试、半成品隔离与重启对账。
- **Web 访问密码与安全**：`PBKDF2-HMAC-SHA256` 加盐密码哈希、HMAC 会话、Cookie/Header 双轨认证、登录暴破限流；STRM 播放链路保持免密直连。
- **日志中心与设置**：下载传输、云端离线、STRM 同步、系统服务等分类日志、级别筛选、关键词搜索、导出 TXT 与轮转归档；设置页集中管理下载目录、并发数、连接数、限速、缓冲、STRM 与 Web 密码。
- **CLI 工具**：`guangyapan-rs` 提供 `server`（默认）、`list`、`download`、`magnet`、`torrent`、`tasks`、`upload`、`mkdir` 命令。

- **项目仓库**: [https://github.com/cruz0407/guangyapan-fnos](https://github.com/cruz0407/guangyapan-fnos)

### 📦 安装包

- **Intel / AMD x86_64**: `guangyapan-1.3.6-x86_64.fpk`
- **ARM / ARM64 (斐讯 N1 / RK3588 / RK3568 等)**: `guangyapan-1.3.6-arm.fpk`
- **校验文件**: `SHA256SUMS.txt`

安装后可在飞牛桌面图标打开微应用窗口，或在浏览器访问 `http://<NAS_IP>:8999`。数据与配置保存在 `/vol1/@appdata/guangyapan-rust/config.json`（升级自动保留）。
