## 发布规则（每次发布必读）

- 每次修改交付对外发布前，必须先在 `packaging/rust/manifest` 递增版本号（例如 `1.3.14` → `1.3.15`），同步更新 `packaging/rust/ui/config`、本文件对应版本小节与产物名（`guangyapan-<version>-x86_64.fpk`、`guangyapan-<version>-arm.fpk`），并创建新的 tag 与 GitHub Release。
- 禁止复用或移动已发布 tag，禁止覆盖/刷新已有 Release 的资产或正文；`.github/workflows/release.yml` 在合并到 `main` 后自动触发发布：manifest 版本已递增且目标 tag/Release 不存在时自动创建新 tag/Release（Latest，含 x86_64 + arm FPK 与 `SHA256SUMS.txt`）；若该版本 Release 已存在或 manifest 版本未高于现有最新发布，则自动跳过并成功结束（普通未递增推送不失败）；若 tag 已存在但缺少对应 Release，则明确失败并提示人工处理。手动 `workflow_dispatch` 仍严格校验新版本，已有 tag/Release 或未递增时直接失败并提示递增版本号。
- 应用内「检查更新」基于 GitHub `/releases/latest` 与当前版本号比较，只有递增版本号并发布新 Release 才能让已安装旧版发现更新。

## 光鸭网盘 fnOS 原生适配版 v1.4.4（Rust 正式版）

### 桌面窗口启动与账号验证

- 修复大窗口中「正在验证账号身份…」卡片贴在左侧的问题。加载、错误和解锁面板现在都居中显示，小屏可以滚动查看完整内容。
- Web 鉴权与本地身份世代检查通过后立即显示主界面，无需等待云端账号资料和权益。首次读取账号资料失败时可在账号区重试，文件浏览不被阻塞。
- 本地检查超时会显示错误与重试入口。账号资料与本地世代配对后才显示；切号或已验证身份复核失败时，清理旧数据，避免混用不同账号的内容。

### 列表与网络兼容性

- 文件、搜索和云任务列表兼容空值、嵌套数据和字段别名；目录与云任务保留大整数标识。混合列表中的异常条目不再遮住其余有效文件、分享内容、日志或上传任务。
- 页面读取请求增加超时保护。保留权限错误、网络故障与空列表的区别，不自动重放写入。

### 既有能力与行为保持不变

- 保留 v1.4.3 回收站响应解析修复、旧版界面与交互、全局错误横幅、二次确认与旧版 WebView 兼容。
- 保留 React + 严格 TypeScript + Vite 工程与单个 Rust 二进制/FPK 嵌入方式（不新增外部运行时、CDN 或字体）；根 `/` 与 `/index.html` 为新版入口，`/next/` 与 `/next/index.html` 保留别名，`/legacy/` 与 `/legacy/index.html` 仅作为隐藏的旧版可逆回退，旧版 `assets/web/index.html` 字节不变。
- 保留本地只读 `GET /api/account/identity-generation` 身份世代与跨标签页账号变化同步、共享轮询组与缓存/草稿隔离、页面隐藏时中止轮询。
- 保留既有下载与传输行为：Rust 下载器、机械盘自动单流与有界四读顺序写窗口、5 秒滑动窗显示速度与 ETA、断点续传与段表、GCRA 严格限速、删除任务清理 NAS 文件、STRM 默认关闭、联动下载接口、应用内更新与既有 API/权限/登录语义。

### 安装包

- Intel / AMD x86_64：`guangyapan-1.4.4-x86_64.fpk`
- ARM64：`guangyapan-1.4.4-arm.fpk`
