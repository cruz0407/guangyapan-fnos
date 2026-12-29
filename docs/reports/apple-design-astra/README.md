## Design review · 光鸭网盘 Web

### Summary

基线评级：Critical issues；复查：Good（限浏览器实测范围）。光鸭的核心是认清云端文件、把选对的内容送往 NAS 并追踪进度。保留橙色鸭标、文件类型图标和传输方向，将可辨识的文件名与扩展名放在装饰之前。

### Critical

- 问题：基线 `assets/web/index.html:6125,6177` 的主操作仅在 div 点击时触发，选择框没有逐项名称，视图只以样式表示。
- 依据：`accessibility.md › Mobility`、`accessibility.md › Vision`、`buttons.md › Content`、`feedback.md › Best practices`。键盘需要与指针一样可操作，状态应有语义。
- 处理：将列表和网格文件入口改为原生按钮，复用原打开或下载确认逻辑。逐项标注选择对象和操作，视图同步 aria-pressed，当前页标注 aria-current。`tests/ui_parity/test_mobile_layout.mjs` 通过浏览器发出 Tab，检查焦点、可见轮廓及完整名称；保留增量刷新。

### Improvements

- High：基线 `assets/web/index.html:953,6166` 窄列和网格把扩展名裁掉。依据 `lists-and-tables.md › Content`，改为保留末尾类型，完整名称仍在详情和可访问名称中。
- High：基线 `assets/web/index.html:240,879,2095` 亮橙与白色仅 2.90:1。依据 `color.md › Inclusive color`，亮橙用于标志和指示线，页码、任务计数改为深橙承载白字，速度数值分别使用橙、绿文字并保留方向和单位。
- Medium：基线工具栏、分类、路径及列名之间都用分隔条，目录的字重和尺寸不够突出。依据 `layout.md › Visual hierarchy`、`typography.md › Conveying hierarchy`、`toolbars.md › Item groupings`，移除两条横线，当前目录改为桌面 22、紧凑 18 px，分类和传输方向采用凸起选项，上传和危险操作仍明确区分（`buttons.md › Style`）。
- Medium：导航和内容区视觉上连成一个平面，深色切换时选中层不易分辨。依据 `dark-mode.md › Dark Mode colors`、`layout.md › Adaptability`，外壳用浅灰或深炭色，亮暗主题分别用白或略亮的灰面表示选中。仅导航使用半透明材质，支持不透明回退和增强对比轮廓；减少动态效果时停止装饰过渡和缩放。

### Craft notes

自主设计取舍：以悬浮侧栏、分段筛选和手机底部面板重组层次，不折叠现有入口；相比继续增加卡片或只放大所有控件，优先让文件名和真实的传输数字成为浏览锚点。系统字体，文件名 14/15px 起、辅助文字 12/13px 起，数字等宽；不新增动画。以 sRGB 计算，浅/深内容面 #ffffff / #202020，正文 #222222 / #f3f4f6（15.91 / 14.81），次文 #4b5563 / #cbd5e1（7.56 / 10.97），橙字 #a64000 / #ffac71（6.26 / 8.84），成功 #087044 / #70dda7（6.16 / 9.77），白字操作底 #bb4800（5.20）。

```text
宽：侧栏 | 上传 · 文件操作       搜索 · 视图
         | 选择  图标 名称… .类型   大小  修改时间  操作
窄：上传 · 文件操作 / 搜索 · 视图 / 分类
    选择  图标 名称… .类型  更多
               大小
    底部导航
```

首轮截图复查：768 宽的第二行短文件名与后缀相隔过远，改为带后缀时单行省略主名；无后缀或目录保留双行。1024/1440 的分类灰槽延伸到窗口右端，改为随标签宽度收拢；删掉桌面顶栏重复图标，保留文字标识。再次对照上一轮清单，搜索与表单按钮恢复小圆角，分类保留下划线，暗色卡片取消小投影。以上是产品设计判断，不是 HIG 的固定尺寸要求。

### What works

对照[上一轮 25 项](../ui-quality-astra/README.md)复查；[182 组同名截图索引](screen-index.md)可逐对查看。

| 项 | 复查要点与取舍 | 样本 |
|---|---|---|
| 1–4 | 外层面板 22、菜单 14、常规控件 8 px；预览内文区小圆角，工具栏无嵌套搜索框或重复胶囊 | [预览](after/320-preview.png) · [登录](after/375-loginModal.png) |
| 5–9 | 工具栏和字段组用 4/8/12/16 px 间距；窄屏常用动作两行，选中时双列；网格同排标题对齐，桌面默认操作单行 | [批量](after/375-selected.png) · [网格](after/375-grid-dark.png) · [表格](after/1024-files.png) |
| 10–12 | 保留图标及可访问名称、菜单缩进、目录选择和按内容高度排列的设置卡片 | [展开](after/375-expanded.png) · [账号](after/375-account.png) · [设置](after/1440-settings.png) |
| 13–16 | 目录、标题与说明分级，数据使用等宽数字；操作不依赖悬停，保留状态文字与可辨认的进度 | [列表](after/1440-files-dark.png) · [传输](after/375-transfers.png) |
| 17–21 | 无新增渐变、发光按钮或装饰图标；清理重复分隔、深色卡片阴影，保留导航短线、分类下划线、进度与失败重试 | [失败](after/375-failure-dark.png) · [上传记录](after/375-upload-history.png) |
| 22–25 | 直接呈现路径、容量、文件与下载；保留品牌、系统字体、主题、STRM、云解析、整理、分享、转存、回收站及弹窗焦点返回；不增加虚构统计 | [平板](after/768-files.png) · [解析](after/375-cloudParsed.png) · [转存](after/320-receive.png) · [回收站](after/1440-trash.png) |

### Platform notes

依据 [apple-design-skill](https://github.com/dickwu/apple-design-skill/tree/1a49b22) 的 Review + Design improvement，页名均相对 `references/hig/`，只转述设计依据。`designing-for-ios.md › Best practices` 和 `designing-for-macos.md › Best practices` 分别用于思考触摸范围和键鼠密度；参照 `cross-platform.md › Vocabulary` 译成 Web 控件及 CSS 变量，不模拟原生系统服务。`code-audit.md › Touch on a Mac in code`：检查网格悬停仅改变描边，操作仍可点击、触摸或键盘触发。保留用户主题开关、七个导航目的地和原生 dialog；常规手机弹窗靠底，横屏可滚动，账号菜单可用 Escape 收起。未引入外部依赖或 Apple 资源。

复现：在仓库根目录把 `538c273:assets/web/index.html` 按原字节导出到文件，以 `UI_BASELINE_HTML` 指向它，然后运行：

```sh
node tests/ui_parity/test_mobile_layout.mjs --apple=before
node tests/ui_parity/test_mobile_layout.mjs --apple=after
```

- 无头 Chrome 使用独立配置、阻断外部 HTTP 请求和模拟响应。截图宽 320、375、430、768、844 横屏、1024、1440；布局检查含宽宿主补偿共 15 组。16 个弹窗、选择、空态、失败、分页、搜索、展开、深浅主题及文本预览均在检查范围内。主要手机按钮目标至少 44 CSS px；桌面使用紧凑表格。320/768/1440 另测根字号 200% 时文件名缩放和扩展名边界，以及减少动态效果与透明度。
- 本地执行 18 个 UI 脚本、`cargo fmt --all -- --check`、`cargo clippy --locked --offline --all-targets -- -D warnings`、`cargo test --locked --offline`（540 通过，9 个探针按项目配置忽略）、release 构建及版本输出。打包、对照和审计 69 项通过；独立生命周期测试初次与审计同时使用 8999，提示已有实例，分开执行后 2 项通过。内嵌 HTML 659562 字节，SHA-256 `2758bd89324b73a417ac43b5333f53aa47db4e345426ce3816e984a9b41ef38a`。
- 边界：截图来自固定夹具，不代表真实云端结果。没有连接 NAS、真实账号或云服务；没有覆盖 Safari、系统读屏器、真实触摸硬件、所有系统字号与每种内容组合。对比度为所列实色对计算结果，不是全站合规认证。
