# 光鸭 Web v2 底座交接 · DeepSeek 接续说明（历史记录）

本文档是 v1.4.0 开发前的框架交接记录，基线 `ab425a3`（v1.3.42），本地分支 `cruz0407/feat-web-v2`。后续业务实现与根入口切换已在 v1.4.0 完成，旧版官方界面的全量对齐与交互修复已在 v1.4.1 完成，旧版前端全量审计补齐、身份验证门与二次确认弹窗修复已在 v1.4.2 完成，回收站响应解析容错修复已在 v1.4.3 完成，v1.4.4 改为本地世代检查后直接挂载、后台读取账号并修复面板居中与列表容错，v1.4.5 进一步还原了云添加解析、转存分享及全部旧版弹窗内部布局并调整上传页操作分组，最终入口与功能以 `README.md` 和 `RELEASE_NOTES.md` 为准；以下内容保留为当时的工程设计与验收背景。

## 1. 已完成和明确未完成的部分

```text
Rust src/web.rs::routes → GET /next/ → src/static_assets_next.rs::INDEX
                       → 精确 GET /ui-v2/assets/<name>-<hash>.* → ASSETS
frontend/index.html → src/main.tsx → ErrorBoundary → SessionGate
  ├─ web-auth/status → 失败重试 / 访问密码锁屏 → web-auth/login → 重新核验
  └─ 每会话 QueryClient → Shell → HashRouter → #/logs → features/logs/Page
        ├─ Account → /api/user、云账号确认退出、独立 Web 锁定
        ├─ TransferSummary → /api/transfers/summary?badge=1
        └─ shared/usePolledQuery → shared/poll → api/transport → 本站 Rust API
```

- `frontend/` 是 React 19、React Router 7、严格 TypeScript、Vite 7、TanStack Query 5 工程。`frontend/package-lock.json` 锁依赖。`frontend/src/app/` 管会话、缓存生命周期、导航、主题与摘要。七个 hash 路由已占位；初始入口目前跳日志，另六项显示回完整版链接。最终默认改 files。移动底栏横向可滚、桌面侧栏、主题沿用 `gyp_theme` 默认深色。锁屏与云账号独立，**云登录入口现仅链接旧站**，尚无新短信/扫码/令牌 UI。
- `src/shared/tokens.css`（下文前端路径相对 `frontend/`）定义语义变量、4/8/12/16 间距、8/12/16 圆角、系统字体、焦点、表单和按钮；局部 CSS Modules。`shared/ui.tsx` 有错误边界、状态通知、原生模态 dialog、取消、Esc 与回焦。无整套后台组件库或外部字体。后续菜单、树、复杂表单按需封装，无障碍必须有实际测试，不引入无关 UI 套件。
- `src/api/transport.ts` 只接受同源 `/api/`；不改全局 fetch。JSON 方法 GET/POST/DELETE，支持 signal、同源 Cookie 与既有 `X-Web-Session`，拒绝重定向。HTTP/非 JSON/业务失败转 `ApiError`，含 status 和 payload，禁止把原始 payload 写日志；401 Web 过期触发锁，403 不误登出，Web 登录/状态/密码错误单独处理。显式 `success:false` 或非空 error 会抛错；有特殊成功语义的接口要在域适配器单测，不要把失败当成功。`upload` 提供 XHR Blob/FormData 进度和中止，`exportLogs` 用会话头返回 Blob，不把 session 放 URL；真实上传流程、文件名处理与导出 UI 未接入。`api<T>` 不替代响应校验，关键字段在域内解码。
- `app/SessionGate.tsx` 核验通过才挂用户数据树。Web 登出、过期、换账号会中止旧请求并丢弃旧 QueryClient；云登出后重新取 `/api/user`，不清 Web 登录。复用旧 `gyp_web_session` 格式，不把凭据放 URL、查询 key、截图或报告。不要保存云账号原始凭据。`app/query.ts` 关闭自动重试、焦点/联网重取、离线排队；默认 staleTime 为 Infinity，写入后要显式更新/失效。锁屏应销毁将来的预览、上传控制器与临时 Blob。
- `src/shared/usePolledQuery.ts` 是唯一自动轮询入口：稳定 key + `(previous, signal) => Promise<T>`，一个挂载所有者，完成后再调度，隐藏/切页卸载即中止，35 秒 watchdog。`app/TransferSummary.tsx` 每 1200ms 加 0–20% 抖动呈现后端的速度和 ETA。`features/logs/` 每 1500ms 读取 `/api/logs?category=all&level=ALL&since_id=…&limit=…`，首次 600、增量 300，按 id 去重、保留 1000 条、服务重启游标下降时重取。以文本渲染、键控更新、详情折叠。尚缺分类、级别、搜索、计数、滚动跟随、手动重试、清空和导出。
- Rust `src/web.rs` 仅新增独立入口和生成表精确资源；旧 `assets/web/`、`src/static_assets.rs`、协议中间件、后端业务、打包结构均未改。页面 no-store、no-referrer、CSP 仅允许本站脚本/样式/请求，禁止 object、base、内联脚本；哈希资产正确 MIME、nosniff、immutable 一年。未知 GET 保持 404。根和 index HEAD 返回真实长度，**其他普通路径 HEAD 按旧协议空 200 长度 0，连缺失路径也可能如此，验包必须 GET**。没有 SPA 通配或 Node 运行时。旧图标、QR、品牌继续由现有固定地址提供。生产 CSP 不要为原语或样式注入放宽；外链、文本预览和 QR 另测。

## 2. 运行、构建、校验

从仓库根执行，示例 shell 为 Bash。验证环境 Node 24.16.0、npm 11.17、Cargo 1.97.1、本机 Chrome；首次安装需有包源或已填充缓存。仅前端开发和 CI 使用 Node。浏览器测试自动在新临时目录、随机回环端口启动调试二进制，阻断非本机页面请求，使用合成账号与空配置，不连接真实云。

```bash
cd frontend
npm ci --no-audit --no-fund       # 缓存完备可加 --offline
npm run format:check             # 需要整理时 npm run format
npm run typecheck && npm test
npm run verify                   # 只重建 dist 比对快照；不改受控文件
# 修改前端源码后由整合者执行：
npm run build                    # 重建受控快照和 Rust 嵌入表
npm run verify
cd ..
cargo fmt --all -- --check
cargo clippy --locked --offline --all-targets -- -D warnings
cargo build --locked --offline --bin guangyapan-rs
cargo test --locked --offline
cargo test --offline --manifest-path packaging/fpk-packager/Cargo.toml
# Linux 可 export CHROME_BIN="$(command -v google-chrome)"，须先确认可执行
npm --prefix frontend run e2e
for script in tests/ui_parity/*.mjs; do node "$script" || exit 1; done
python -m unittest -v tests.packaging_ci.test_verify_fpk tests.packaging_ci.test_deploy_compat tests.packaging_parity.test_packaging_parity tests.packaging_audit.test_packaging_audit
```

无 Node 的离线 Rust 构建只需要已缓存 Cargo 依赖及提交中的 `assets/web-next/`、`src/static_assets_next.rs`。`frontend/scripts/assets.mjs` 从 Vite manifest 走静态及动态依赖，校验文件集合、哈希命名、允许的 MIME、外链/敏感元数据、路径和字节，生成有序 `inventory.json`（不对外开放）与 `include_bytes!` 表。使用 `git add -A -- frontend assets/web-next src/static_assets_next.rs` 一并暂存过期 chunk 的删除。不要把 `dist/`、`node_modules/`、调试产物、配置、测试凭据加入仓库。CI `.github/workflows/web-next-ci.yml` 用 `verify` 而非 `build`，删除临时 dist 后验证 Rust 和两套 UI。生成器只约束构建产物，不能替代业务数据安全审查。

本地开发可用独立空配置和回环实例：`tmp=$(mktemp -d); CONFIG_PATH="$tmp/config.json" BIND_ADDR=127.0.0.1 PORT=18998 ./target/debug/guangyapan-rs`（Windows 使用系统格式绝对临时路径及 `.exe`）。浏览嵌入版 `/next/#/logs`；`npm --prefix frontend run dev` 仅用于 HMR，API/旧静态资源代理到上述回环端口，Vite 自身的 `/` 不是旧版；切换、CSP、缓存及返回完整版必须在 Rust 地址验。不使用真实配置，不在开发服务器暴露给局域网。

## 3. DeepSeek 实现方式与剩余工作量（AI 执行口径）

本次底座计 25 个前端工程文件（含锁和模板）、6 个受控快照文件、Rust 表/入口/路由、CI 和属性配置。旧入口约 13,393 行，7 个一级视图，95 处 `fetch(` 文本命中，另有 XHR、动态 URL 和长任务。只读日志的复杂度不能等同传输或文件管理。

**建议一次编排，4 个并行业务 worker + 1 个整合者**。工作流内部约 3 轮：统一接口与夹具 1 轮；四条工作线各 2–4 个连续实现/自测回合；整合与完整回归 2–3 个回合。合计约 **11–20 个 agent 执行回合**（每回合交付一个可测功能簇，不是人工审批），估计新增/重构 **85–135 个源与测试文件、130–220 个单元/组件用例、25–45 个浏览器场景**，复用现有 19 脚本。按单个回合约 20–50 分钟、并行实际重叠及 1–2 次修复重跑，预留约 **4–9 小时墙钟**，单 agent 顺序约 **7–17 小时**；属工程规划区间而非速度承诺，额度等待、环境下载与真机反馈另计。不假定一个上下文窗口能可靠容纳全部旧代码；同一工作流可续接。不要让各 worker 各自写生成表、Shell、公共 token、lock 或 CI。

`frontend/src/features/README.md` 给出模板。每域创建 `features/<domain>/{Page.tsx,model.ts,api.ts,*.module.css,*.test.tsx}`，按需拆对话框和 hooks；先核对旧入口函数及 Rust 路由，记录方法/字段/单位/权限/失败/取消，再建合成夹具。路由用组件外 `lazy`，整合者在 `Shell.tsx` 替换 Legacy 分支。只共享类型、选择器、会话、缓存与动作，不能复制旧窗口变量、字符串 DOM 拼接或每卡片计时器。

| 工作线 | 交付域与接口依据 | 必过场景 |
|---|---|---|
| A 文件与分享 | `files`、`organize`、`share`、`trash`；`/api/files?parentId=`、`/api/files/search`、`/api/files/text`、`/api/files/{op}`、`/api/create-folder`、`/api/delete-file`、`/api/share/{action}`、`/api/trash` 及 restore/delete/clear | 首页路径、容量、分类、列表/网格、多选与目录树；防抖搜索分页与迟到响应；新建/重命名/移动/复制/详情、直链、文本转义；分享/失效/转存、回收站恢复与永久删。取消零写入，部分错误和回滚可见，保持选择及滚动。给 B/C 提供目录选择和下载/云添加/STRM 动作边界。 |
| B 传输 | `transfers`、`uploads`、本地目录对话框；`/api/fs/{browse,mkdir,check-file}`、`/api/download-task`、`/api/batch-download-task`、`/api/transfers/*`、`/api/upload*` | NAS 下载确认/冲突/并发设置，列表与历史、暂停继续、失败重试、取消、真实删除结果。浏览器与本地文件/文件夹、进度与中止、分批上传、失败提示，切页不中断。下方专项全部覆盖。 |
| C 云任务与媒体 | `cloud`、`strm`、完善 `logs`；`/api/cloud-add/{resolve,magnet,tasks,pause,retry,delete,clear-finished}`、`/api/strm/*`、`/api/logs*` | 磁力/BT 解析、大文件与目录选择、提交去重，云任务仅活动页 5s + 抖动；STRM 禁用隐藏快捷入口，当前来源生成端口，配置、同步、取消、清理与 302 不改后端；运行中跨页刷新。日志补齐过滤/错误/跟随/导出/清空，导出 Blob 回收且不泄露 URL。 |
| D 身份与系统 | `account`、`settings`、`integrations`、`updates`；`/api/auth/{send-sms,sms-login,device-code,poll-login,token-login,logout}`、`/api/web-auth/password`、`/api/account/rights`、`/api/settings`、`/api/integration-config`、`/api/integration/*`、`/api/version/check`、`/api/update/*` | 登录菜单状态分派、短信冷却、扫码失败/重试和关闭清理、令牌登录、权益未知值、密码修改与退出；设置只提交改变字段（0/false/缺省不同）、保存失败回滚；配对审批/撤销、更新进度/指纹二次确认和陈旧状态。只用假服务，不接真实集成或更新。 |
| 整合者 | Shell、路由、共用表单/菜单/树/通知、跨域状态、统一测试和生成表 | 统一入口切回 files、桌面和手机壳、缺块回退、旧标签页升级、不重发写入；集中核对所有动态请求、19 脚本/25 项、两架构包和性能。不要在未完成时切根或删除旧端。 |

**传输专项不可弱化**：下载列表激活时卸载 `TransferSummary` 的 badge 时钟，改由 `summary?downloads=1` 同一响应喂卡片和顶栏，其他页恢复 `summary?badge=1`。列表/上传/运行中 STRM/日志按旧 1500ms 组背压组织，避免多域同时排队；当前底座是单 key 背压，不等于未来组调度。无二次平滑，不把兼容 `smoothedSpeedBytes` 当当前值，不改 Rust HDD 单流、自动有序多读、5 秒速度和 ETA。暂停与终态不展示旧速度；并发三个入口联动，限速单位一致。`download_diagnostics_enabled` 缺省关，仅按用户动作单字段写入。

删除参照旧入口 `deleteTransfer` / `fileDeleteOutcomeNote` / `confirmDeleteTransfer`：完成任务和批量默认不勾删盘，已有非完成任务默认勾；单项 POST `delete` 传 `{taskId,deleteFile}`、清空 `clear-completed` 传 `{deleteFile}`。分别判 HTTP、success、deleted/cleared、filesDeleted、fileDeleteStatus/嵌套 fileDelete 和原因（deleted/cleaned/partial/none/skipped/failed）；绝不能把清记录说成删盘成功。取消零请求、禁重复、失败后刷新并显示原因。

## 4. 两套门禁的迁移索引

`tests/ui_parity/test_<下列名称>.mjs` 当前 19 个脚本继续跑旧版；**下列是新业务测试待对齐的契约，不是 19 项都已迁入 React**。每项用旧脚本夹具复现新组件或 HTTP 行为，不搜索压缩 JS 的函数名。

| # | 脚本名中段 | 新测试责任 |
|---|---|---|
|1|about_version|D：版本与仓库地址，不硬编码旧版本|
|2|cloud_task_large_file|C：大文件解析选择与提交|
|3|d41_inputs_strm_port|C/D：tel/email/url、主题、网关端口与入口|
|4|d50_incremental_updates|A/B/C：稳定行 id、插入不重拉、原位回滚、日志追加|
|5|d58_pause_resume|B：暂停/继续和活动计数|
|6|d66_auto_update|D：指纹确认、状态轮询与失败恢复|
|7|d69_search_account_rights|A/D：全盘搜索防竞态及权益缺省|
|8|d74_integration_toggle|D：联动开关 GET/POST 与即时反馈|
|9|d75_integration_account_cloud|D：账号云通道，无错误代理引导|
|10|d80_combined|B/D：限速文案及服务端 active/stale|
|11|d83_ui_audit|全体：12 项含加载重试、保存回滚、键盘/回焦、名称、320 宽、主题/触控、错误去重、QR 重试、上传错误和文案|
|12|d87_transfer_results|B：逐项对照删除、批量、取消结果|
|13|file_organize|A：整理、目录、重名冲突与取消|
|14|folder_icon_rendering|A：固定 SVG、新建目录、双色主题|
|15|login_dropdown_binding|D：未登录只打开登录，确认才退出|
|16|mobile_layout|整合：手机、宿主缩放、触控底栏与弹窗|
|17|poll_backpressure|整合/B/C：隐藏、过期、杜绝并发、迟到、恢复|
|18|share_panel|A：分享与转存流程、权限及安全展示|
|19|transfer_list_redesign|B：下载/上传、历史与响应式行布局|

`docs/reports/ui-quality-astra/README.md` 是 25 项 UI 底线的依据，验收矩阵逐项保留旧图和新证据：

- 1 弹窗/菜单/按钮 16/12/8；2 预览外 16 内 8、横距 16；3 桌面顶栏矩形；4 控件统一小圆角；5 间距 4/8/12/16；6 网格名称与大小 4、项目 8、字段组 12；7 长名、说明与内距不溢出。
- 8 手机五操作两行、选择双列、网格不拉伸；9 标题对齐及桌面命令行；10 16px 矢量操作和可访问名称；11 账号/目录层级缩进；12 文件传输列表、设置自适应；13 上传主色、分类与导航独立标识。
- 14 标题 600 正文常规；15 辅文和操作无需悬停；16 等宽数字与列对齐；17 品牌橙、无渐变发光；18 去冗余色块、保留危险提示；19 不套卡或重复描边；20 无橙色投影、弱化深色阴影；21 状态文字、进度、失败及导航/分类标记。
- 22 首页直达文件路径容量；23 下载到 NAS、云解析、STRM、速度和目录顺序；24 不加假数据、假功能或外部资源；25 标志字体主题、快捷入口、焦点返回和控件形状。

完整浏览器验收须覆盖 320/375/430/768/1024/1440、明暗、键盘/读屏/触控、宿主窄视口与安全区、缩放、错误和空态、慢请求、重复点击、上传中切页、过期、非法输入、焦点恢复和无外连。追加 WebKit/Firefox、axe 以及实际 fnOS WebView，不能用旧脚本通过代替新界面验收。

## 5. 验证、风险和统一落地

本地已验证：离线缓存 `npm ci`、format:check、typecheck、9 项 Vitest/Testing Library、build + verify（人为改变懒加载 chunk 后校验失败，恢复后通过）；嵌入 5 个响应合计 312,059 字节，Vite gzip 报告约 100 kB，仅为压缩参照，非 HTTP 压缩承诺。Playwright 3 项使用隔离 Chrome 与真实嵌入版：回环日志写入/增量安全渲染与导航、401 清树、320 宽模拟双层登录/登出/回焦与主题。旧 UI 19 脚本、Rust fmt/strict clippy、完整 Cargo 668 通过（既有 12 个 ignored 未强行开启）、独立 packager 14 项、旧 HTTP-01 与 HTTP-06 两个黑盒测试、Python 包验证/部署兼容/双架构 parity/audit 共 66 项通过。只用合成/回环环境，不代表真实云测试。

未验：远端 Linux CI、生产双架构 FPK 实机构建/安装、宿主 WebView（特别是 `AbortSignal.any`、dialog 和 ESM）、真实上传/账号/升级、完整版速度基准和 25 项新界面逐项验收。CI 独立 job 不代表发布流水线已经设置强制门禁；最终整合时需确保同一提交快照校验成功才可打包。若最低浏览器不支持组合信号，补回退和取消测试。当前锁屏/会话共用旧站本地存储，后续收紧必须核对兼容性。切换前再做跨标签会话、上传中的失效、升级后懒加载 404 的保存提示与回退测试。

最终只做一次完整验收：全部 Legacy 占位移除，领域合同逐条有证据，运行以上全套，比较同环境冷启动、首屏、内存、千行列表及 FPK 增量，再决定原子切换 `/` 与 `/index.html`（同一字节源同步根 HEAD，保留旧入口和回退包）。失败仅回滚入口，不改数据或下载器，不自动重放有副作用的操作。本交接不授权合并、推送、真机部署、发布或删除旧版。
