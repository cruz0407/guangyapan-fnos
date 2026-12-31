## 发布规则（每次发布必读）

- 每次修改交付对外发布前，必须先在 `packaging/rust/manifest` 递增版本号（例如 `1.3.14` → `1.3.15`），同步更新 `packaging/rust/ui/config`、本文件对应版本小节与产物名（`guangyapan-<version>-x86_64.fpk`、`guangyapan-<version>-arm.fpk`），并创建新的 tag 与 GitHub Release。
- 禁止复用或移动已发布 tag，禁止覆盖/刷新已有 Release 的资产或正文；`.github/workflows/release.yml` 在合并到 `main` 后自动触发发布：manifest 版本已递增且目标 tag/Release 不存在时自动创建新 tag/Release（Latest，含 x86_64 + arm FPK 与 `SHA256SUMS.txt`）；若该版本 Release 已存在或 manifest 版本未高于现有最新发布，则自动跳过并成功结束（普通未递增推送不失败）；若 tag 已存在但缺少对应 Release，则明确失败并提示人工处理。手动 `workflow_dispatch` 仍严格校验新版本，已有 tag/Release 或未递增时直接失败并提示递增版本号。
- 应用内「检查更新」基于 GitHub `/releases/latest` 与当前版本号比较，只有递增版本号并发布新 Release 才能让已安装旧版发现更新。

## 光鸭网盘 fnOS 原生适配版 v1.4.0（Rust 正式版）

### React + TypeScript Web 管理端与根入口切换

- Web 管理端完整迁移到 React 19、严格 TypeScript、Vite 构建的前端工程并嵌入单个 Rust 二进制与 FPK；不新增外部运行时、CDN 或字体，运行时仅依赖同源资源。完整保留网盘文件管理、整理/分享/回收站、下载与上传传输、云添加、STRM 302 网关、日志中心、账号与设置、联动接口、应用内更新、响应式布局、昼夜主题与键盘/焦点可访问性等全部既有功能及既有 API/权限/登录语义。
- 根 `/` 与 `/index.html` 统一服务新版入口，`/next/` 与 `/next/index.html` 保留为新版别名；`/legacy/` 与 `/legacy/index.html` 固定提供旧版原始页面字节和旧缓存行为作为可逆回退，新版资源缺失或懒加载失败时仅提供手动返回 `/legacy/` 的入口，不自动刷新或重放写入。新版入口保持 `no-store`、`no-referrer` 与严格同源 CSP，哈希资源使用不可变缓存。
- 新增本地只读 `GET /api/account/identity-generation` 身份世代标识：稳态仅检查本地世代，不再周期性拉取完整云端账号资料与权益；身份复核前后配对本地世代，慢响应期间发生连续账号切换也不会遗漏，旧版 `/legacy/` 的登录、退出与切号同样会触发新版清理与重新复核。新增跨标签页账号变化同步，收到变化后中止旧请求、清理模块状态并卸载旧私有树，复核完成后才挂载新身份；只广播无秘密的随机标记，不包含账号或凭据。
- 交互与性能优化：共享轮询组在页面隐藏时中止请求、恢复可见立即刷新，同一节拍最多一个在途请求并带 35 秒看门狗；设置页按分区维护草稿与失败回滚，保存每页数量后文件页即时同步；下载确认、上传、删除清理结果、文本预览、窄屏布局、主题切换和弹窗焦点等交互保持完整并修复边界场景。
- 保持既有下载与传输行为不变：Rust 下载器、机械盘自动单流、有界四读顺序写窗口、5 秒滑动窗显示速度与 ETA、断点续传、GCRA 严格限速、删除任务清理 NAS 文件、STRM 默认关闭、应用内更新与旧版静态资源字节均保持原语义；旧版 `assets/web/index.html` 与 `src/static_assets.rs` 未改动。

### 安装包

- Intel / AMD x86_64：`guangyapan-1.4.0-x86_64.fpk`
- ARM64：`guangyapan-1.4.0-arm.fpk`
