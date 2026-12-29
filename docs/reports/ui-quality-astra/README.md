# 光鸭网盘 Web 界面核对表 · 1.3.33

目标是让用户更快找到文件、选择操作、确认传输结果。保留光鸭标志、橙色、文件夹图形、桌面侧栏和手机底栏；不增加仪表盘、统计数据或新业务入口。

## 截图与复现

[整改前](before/) 与 [整改后](after/) 各 119 张 PNG，按相同文件名配对。Chrome 使用独立临时配置、无头模式与设备仿真；拦截 HTTP(S)，用仓库布局测试中的文件、任务、日志及模拟响应驱动真实页面。示例容量、账号外观和任务不是线上数据。截图按 CSS 像素导出，测试期间暂停动画。两组文件名、尺寸逐一相同。

| 场景 | 整改前 | 整改后 |
| --- | --- | --- |
| 桌面列表与文件行命令 | [1440](before/1440-files.png) · [1024](before/1024-files.png) | [1440](after/1440-files.png) · [1024](after/1024-files.png) |
| 平板与横屏 | [768 深色](before/768-files-dark.png) · [844](before/844-files.png) | [768 深色](after/768-files-dark.png) · [844](after/844-files.png) |
| 手机首页 | [320](before/320-files.png) · [375](before/375-files.png) · [430](before/430-files.png) | [320](after/320-files.png) · [375](after/375-files.png) · [430](after/430-files.png) |
| 网格与操作 | [网格](before/375-grid.png) · [展开](before/375-expanded.png) | [网格](after/375-grid.png) · [展开](after/375-expanded.png) |
| 传输和设置 | [历史](before/375-history.png) · [设置](before/430-settings.png) | [历史](after/375-history.png) · [设置](after/430-settings.png) |

文件名为 `宽度-场景.png`。320、375、430、768、844、1024、1440 的 `files` 与 `transfers` 都有深浅两套：430 默认深色，其他默认浅色，另一套有 `-light` 或 `-dark` 后缀。844 为 844×390 横屏。375、430、1440 另有下表场景；`account`、`expanded` 为手机专属，`preview` 在 320 与 1440 截取。

| 页面 | 文件名中的场景 |
| --- | --- |
| 文件与账号 | `grid`、`category`、`search`、`upload-menu`、`selected`、`expanded`、`account`、`loginModal` |
| 文件弹窗 | `rename`、`details`、`copy`、`share`、`receive`、`preview` |
| 云添加 | `offline`、`cloudAddModal`、`cloudParsed` |
| 下载与上传 | `transfers`、`no-tasks`、`history`、`upload`、`upload-empty`、`upload-history`，历史页同时含完成和失败 |
| 管理 | `strm`、`logs`、`trash`、`settings` |

```sh
git show 3a3a2e8:assets/web/index.html > target/ui-baseline.html
UI_BASELINE_HTML=target/ui-baseline.html node tests/ui_parity/test_mobile_layout.mjs --quality=before
node tests/ui_parity/test_mobile_layout.mjs --quality=after
```

需要 Node 22+、Chrome 和已有的 `target` 目录；非默认安装位置用 `CHROME_BIN` 指定。先检查原页面，再进行样式调整。首轮复拍发现桌面删除按钮仍单独换行；第二轮统一图标、收窄按钮内距并调整操作列，再复拍确认。浏览器测试增加操作区高度、默认透明度、工具栏行数、搜索框内边框和网格标题对齐断言。文件基线在整合提交与上一版之间一致。

## 25 项检查

证据列以 `after/` 为根目录，同名原图在 `before/`。结论只覆盖上述浏览器和状态。

| 项 | 检查与结论 | 证据 |
| --- | --- | --- |
| 1 | 弹窗、菜单、按钮分为 16、12、8 px 圆角；大容器与小控件不再同形。 | [登录](after/375-loginModal.png) |
| 2 | 预览外框 16 px，内文区 8 px，保留 16 px 横向内距；内层不再重复描边。 | [预览](after/320-preview.png) |
| 3 | 桌面搜索、空间与账号区由胶囊改为圆角矩形；保留头像和小计数标识。 | [顶栏](after/1440-files.png) |
| 4 | 同类按钮、输入框和视图切换统一用小圆角；移动端不再单独改为 10 px。 | [搜索](after/375-search.png) |
| 5 | 工具栏、网格和设置优先使用 4、8、12、16 px；紧凑表格和触控目标保留必要例外。 | [设置](after/375-settings.png) |
| 6 | 网格名称与大小间隔 4 px，项目间隔 8 px，弹窗字段组间隔 12 px。 | [分享](after/430-share.png) |
| 7 | 设置、整理和分享正文保留内距，长文件名可换行或截断，窄屏不越界。 | [转存](after/320-receive.png) |
| 8 | 手机五个常用操作由三行变两行；勾选后使用双列。网格按内容高度靠上排列，不拉伸填满。 | [首页](after/375-files.png) · [批量](after/375-selected.png) |
| 9 | 修正目录与文件标题上下错位；默认桌面命令在一行显示，启用额外命令时可换行。 | [网格](after/375-grid.png) · [列表](after/1024-files.png) |
| 10 | 移动、下载、直链、删除改为 16 px 同线宽矢量图形；图标按钮补充可访问名称。 | [展开](after/375-expanded.png) |
| 11 | 账号标题左对齐，子操作额外缩进 8 px；目录树保留逐级缩进和箭头。 | [账号](after/430-account.png) · [复制](after/375-copy.png) |
| 12 | 文件与传输使用行，设置面板随内容定高，只有用户选择网格时使用文件格。 | [设置](after/1440-settings.png) |
| 13 | 上传保留主色，逐行下载退为浅底，分类与导航有独立标记，突出当前工作对象。 | [分类](after/1440-category.png) |
| 14 | 弹窗标题用 600 字重，说明和详情字段用常规字重；正文不与标题争夺注意力。 | [详情](after/375-details.png) |
| 15 | 移除操作默认 25% 透明度，调整占位文字和辅助文字；按钮文字不必依赖悬停。 | [深色列表](after/1440-files-dark.png) |
| 16 | 数字采用等宽数字特性，速度与并发值重点显示；大小、时间和进度按列排列。 | [传输](after/1440-transfers.png) |
| 17 | 保留品牌橙，无蓝紫渐变或按钮发光，去除媒体库标题图标的渐变底。 | [媒体库](after/375-strm.png) |
| 18 | 去除传输文件图标和手机顶栏按钮的重复色块，保留文件类型与危险操作提示。 | [上传](after/430-upload.png) |
| 19 | 去除搜索框的内层边框、设置数字项的套卡与云任务的多余外框。 | [云任务](after/375-offline.png) |
| 20 | 主操作不再投射橙色阴影，深色面板去除小阴影并减轻浮层阴影。 | [上传菜单](after/375-upload-menu.png) |
| 21 | 下载和上传保留进度、状态文字及失败提示；导航增加短线，分类增加下划线。 | [下载](after/430-history.png) · [上传](after/375-upload-history.png) |
| 22 | 首页直接显示网盘内容、路径、容量与操作，不添加装饰性欢迎页。 | [平板](after/768-files.png) |
| 23 | 保留下载到 NAS、云添加解析、STRM、传输速度和目录选择的工作顺序。 | [解析](after/320-cloudParsed.png) · [目录](after/1440-copy.png) |
| 24 | 页面只使用原有来源；示例数据局限在测试夹具，不添加虚构统计或功能。 | [空历史](after/375-no-tasks.png) · [日志](after/375-logs.png) |
| 25 | 保留光鸭标志、字体、主题、快捷入口和焦点返回；统一弹窗与控件形状。 | [重命名](after/430-rename.png) · [回收站](after/1440-trash.png) |

## 验证范围与边界

- 布局检查覆盖 15 组视口与宿主组合，包含 360、390 及宽布局手机补偿；检查页面溢出、底部导航、手机主要控件 44 px 触控区域、分页、选择、空态、错误重试、对话框焦点和预览安全。桌面保留紧凑文件表格，并非全部桌面按钮都为 44 px。
- 18 个 UI 脚本全部通过，覆盖 Node、VM 和 Chrome。`cargo fmt --all -- --check`、`cargo clippy --locked --offline --all-targets -- -D warnings`、`cargo build --release --locked --offline` 通过。`cargo test --locked --offline` 通过 540 项，按仓库配置忽略 9 项探针。嵌入 HTML 为 652531 字节，SHA-256 为 `e59b86eff6c2615c800287855a916aa322ac0be9646d1aadf27d4f60d23f9d17`。
- 打包校验、差分及审计共 71 项通过，无跳过，涵盖两种架构的文件名、清单、生命周期和审计。发布前版本检查确认旧版不被覆盖。
- 截图证明布局和模拟响应的渲染，不证明云端操作成功。范围不含真实账号、真实云、NAS、物理手机、其他浏览器内核、系统读屏器或完整 WCAG 认证。短列表保留剩余工作区，横屏长内容通过滚动访问。没有发现阻断本次界面使用的布局问题。
