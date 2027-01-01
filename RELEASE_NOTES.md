## 发布规则（每次发布必读）

- 每次修改交付对外发布前，必须先在 `packaging/rust/manifest` 递增版本号（例如 `1.3.14` → `1.3.15`），同步更新 `packaging/rust/ui/config`、本文件对应版本小节与产物名（`guangyapan-<version>-x86_64.fpk`、`guangyapan-<version>-arm.fpk`），并创建新的 tag 与 GitHub Release。
- 禁止复用或移动已发布 tag，禁止覆盖/刷新已有 Release 的资产或正文；`.github/workflows/release.yml` 在合并到 `main` 后自动触发发布：manifest 版本已递增且目标 tag/Release 不存在时自动创建新 tag/Release（Latest，含 x86_64 + arm FPK 与 `SHA256SUMS.txt`）；若该版本 Release 已存在或 manifest 版本未高于现有最新发布，则自动跳过并成功结束（普通未递增推送不失败）；若 tag 已存在但缺少对应 Release，则明确失败并提示人工处理。手动 `workflow_dispatch` 仍严格校验新版本，已有 tag/Release 或未递增时直接失败并提示递增版本号。
- 应用内「检查更新」基于 GitHub `/releases/latest` 与当前版本号比较，只有递增版本号并发布新 Release 才能让已安装旧版发现更新。

## 光鸭网盘 fnOS 原生适配版 v1.4.3（Rust 正式版）

### 回收站数据解析修复

- 修复回收站页面在云接口返回空数据或特殊响应时，表格显示「加载回收站失败 / 回收站数据格式异常 / 重试」并提示「回收站加载失败」的问题：新版前端解析回收站列表时兼容缺失 `list`、`list: null`、空对象、非数组 `list`、嵌套 `data.list` 与数组直出响应，空回收站显示旧版「回收站空空如也」正常空态而不是错误页；兼容缺失、字符串与负值 `total`，缺失或非法时按实际列表长度回退。
- 单个畸形条目仅跳过该条，不再导致整页报错，其余有效文件与文件夹正常显示；沿用旧版 `fileId/fileName/resType/fileSize/utime/leftTime` 字段并兼容 `id`/`name`/`type`/`size` 及不同大小写、下划线别名；合法大整数文件 ID 可无损展示并继续还原、彻底删除与清空。
- Rust 回收站接口对空/null/非数组列表输出规范化 `list` 数组，提升嵌套 `data.list`/`data` 数组，保留 `total` 等其余字段并对数字 ID 字段无损字符串化；有效列表原样透传，`dirType=4`、分页与 `orderBy=12/sortType=1` 请求参数、云端错误 500 与还原/彻底删除/清空契约保持不变。
- 真实 HTTP、网络与权限错误仍由传输层抛出并显示「加载回收站失败」与重试；加载失败时底部汇总与表格错误提示保持旧版行为，不改变既有布局与空态插图。

### 既有能力与行为保持不变

- 保留 v1.4.2 的全部功能与界面：身份验证门 15 秒超时与重试、品牌化加载/错误/访问密码锁屏、旧版 WebView 降级、全局错误横幅、全部二次确认弹窗单 footer 与红色 `.btn-danger` 危险按钮、旧版前端全量审计补齐。
- 保留 React + 严格 TypeScript + Vite 工程与单个 Rust 二进制/FPK 嵌入方式（不新增外部运行时、CDN 或字体）；根 `/` 与 `/index.html` 为新版入口，`/next/` 与 `/next/index.html` 保留别名，`/legacy/` 与 `/legacy/index.html` 仅作为隐藏的旧版可逆回退，旧版 `assets/web/index.html` 字节不变。
- 保留本地只读 `GET /api/account/identity-generation` 身份世代与跨标签页账号变化同步、共享轮询组与缓存/草稿隔离、页面隐藏时中止轮询。
- 保留既有下载与传输行为：Rust 下载器、机械盘自动单流与有界四读顺序写窗口、5 秒滑动窗显示速度与 ETA、断点续传与段表、GCRA 严格限速、删除任务清理 NAS 文件、STRM 默认关闭、联动下载接口、应用内更新与既有 API/权限/登录语义。

### 安装包

- Intel / AMD x86_64：`guangyapan-1.4.3-x86_64.fpk`
- ARM64：`guangyapan-1.4.3-arm.fpk`
