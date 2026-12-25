# D80 · 光鸭 Rust 项目只读缺陷审计报告

- 审计基线：`origin/main = c903303`（v1.3.14，`release(rust): 递增版本至 1.3.14 完整交付 D78 限速器修复`）。
- 审计工作区：独立 detached worktree `C:/Users/CRUZ/orca/workspaces/guangyapan-fnos-migration/waspfish-audit`，未改业务代码、未提交、未推送、未触发 Release、未访问 NAS/真实云/账号；临时复现脚本位于系统临时目录，不在仓库内。
- 结论：确认 **2 High / 3 Medium / 4 Low**；另有 4 项放在“待验证”。仓库现有自动化测试全部通过，但以下问题均位于现有测试未覆盖的运行时接线与异常恢复路径。

## 已运行检查

| 检查 | 命令 | 结果 |
| --- | --- | --- |
| Rust 库测试 | `CARGO_TARGET_DIR=target cargo test --offline --locked --lib` | 185 passed / 0 failed / 1 ignored（D78 手动基准） |
| Rust 二进制测试 | `CARGO_TARGET_DIR=target cargo test --offline --locked --bin guangyapan-rs` | 249 passed / 0 failed |
| 格式检查 | `cargo fmt --all -- --check` | 通过 |
| UI 脚本回归 | `node tests/ui_parity/test_*.mjs`（9 个脚本） | 9/9 通过 |
| 受控复现 1 | 本地隔离 FakeCloud + 真实构建二进制：启动时未登录 → `/api/auth/token-login` 成功 → `/api/download-task` | 任务失败：`未配置云端下载客户端` / `DOWNLOAD_URL_MISSING` |
| 受控复现 2 | 同上：登录 → 开启联动 → 配对 → `/api/integration/resolve`、`/api/integration/jobs` | 均返回 502 `光鸭账号未登录...` |
| 受控复现 3 | 启动服务设密码 → 登录 → 登出 → 重启 → 用旧 token 请求 `/api/settings`；以及登出后发送 2050 次伪造 `X-Web-Session` 到 logout | 重启后旧 token 返回 200；2050 次后已登出 token 恢复返回 200 |
| 受控复现 4 | 写入 `stage=downloading` 的 `state.json`，分别 `updated_at=now` 与 `now-2000s`，请求 `/api/update/status` | `age=0`: `active=true, can_retry=false, blocked_reason=有`；`age=2000s`: `active=true, can_retry=false, blocked_reason=None` |

未覆盖：`cargo clippy`、GitHub Actions 全 workflow、真实 fnOS/NAS、真实 App Center Unix socket/RPC、真实云/OSS/STS、真实浏览器登录与移动端渲染；Windows 本机测试不执行 Unix-only 的 App Center RPC/锁与 `statvfs`/`chown` 分支，因此更新器问题结合了源码推理与 Linux 无关的状态接口复现。

---

## High

### H-1 云端账号会话未在进程内共享，调度器只在启动时构造一次：启动后登录无法下载/联动，登出与 token 轮换存在分脑

- **位置**：`src/transfer_host.rs:62-133`（`build`，尤其是 `73-78` 的启动快照判定、`95-97` 的提前返回、`110-133` 的 `scheduler.integration_cloud = Some(client)`）；`src/cloud/auth_routes.rs:49-66`；`src/cloud/routes.rs:227-246`；`src/cloud/mod.rs:77-90, 225-276`（`CloudClient` 的 `session: Arc<Mutex<Arc<Session>>>` 只在 clone 之间共享，`from_env` 每次新建）；`src/integration/cloud.rs:200-211`（`select` 用 `has_credentials` 选账号通道）；`src/main.rs:122-131`。
- **触发条件**：
  1. 进程启动时配置中没有 `access_token`/`refresh_token`（全新安装、首次扫码/短信/Token 登录、或登出后重启），随后用户在 Web 页面登录；
  2. 或者进程启动时已登录，但之后 Web 页面登出，或任一 Web 请求/调度器触发了 refresh token 轮换；
  3. 或者禁用联动启动后通过 D74 开关实时开启联动。
- **证据/复现**：
  - `transfer_host::build` 只在启动时读取一次 `snapshot`，`has_account=false` 时直接返回 `Scheduler::unavailable`（无下载 resolver，且 `integration_cloud=None`）；即使 `integration_enabled=true` 返回的 `Scheduler::unavailable` 也无法在运行时补装 resolver。
  - 登录、登出、Token 导入、短信登录等路由各自调用 `auth_routes::cloud_client`/`cloud_routes::cloud_client`，每次 `CloudClient::from_env` 创建**新的** `Session` 并只把 token 写回 `ConfigStore`；没有任何代码更新 `Scheduler` 的 resolver 或 `integration_cloud` 会话。
  - 本地 FakeCloud 实测（只读隔离，无真实云）：启动 `/api/user` 为未登录 → `POST /api/auth/token-login` 返回 200 `success` 且 `config.json` 已写入 token → `POST /api/download-task` 返回 200 `taskId` → 轮询 `/api/transfers` 该任务为 `status=failed, errorCode=DOWNLOAD_URL_MISSING`（错误文案“未配置云端下载客户端”）。
  - 同一会话下 `POST /api/integration-config {"enabled":true}` → 配对成功 → `POST /api/integration/resolve` 与 `POST /api/integration/jobs` 均因 `scheduler.integration_cloud` 仍为 `None`/匿名客户端而返回 502 `光鸭账号未登录，请先在光鸭登录账号后再提交联动作业`。
  - `CloudClient::from_env`（`src/cloud/mod.rs:225-276`）每次新建 `session` 与 `credentials` 原子标志；并发 Web 请求会在同一个过期 access token 上各自使用同一个 refresh token 并行轮换，可能产生 refresh 失败/相互覆盖持久化 token；调度器持有的旧会话在 Web 轮换后仍使用旧 refresh token，可能失效或覆盖较新的 token。
- **实际影响**：全新安装或首次登录后，Web 下载队列和配对联动接口必须重启服务才能工作；登出后调度器仍持有旧凭据可继续调用云端；token 轮换存在竞态和会话分脑。这直接违背 D75 文档“与设置页登录、云添加和云下载共用同一个账号客户端”的承诺。
- **历史/文档状态**：`docs/integration-api.md` 与 `src/cloud/README.md` D75 声称共享同一个账号客户端；`src/transfer_host.rs:101` 注释也声称“same session/token rotation”。实际只在一个 `CloudClient` 的 clone 内共享；现有测试均从带 token 的配置启动或直接注入 client，没有覆盖“启动后登录/登出”。
- **建议修复/验收**：将账号会话提升为进程级共享状态（例如 `OnceLock<Arc<SharedCloudSession>>` 或 `AppState` 内唯一 `CloudClient`，所有路由通过 clone 使用同一个 `session`/`credentials`/refresh mutex），登录/登出/轮换直接更新该共享会话并提供构造/替换 `Scheduler` resolver 或懒 resolver 的机制；增加端到端验收：未登录启动 → Web 登录 → 云添加/下载/联动 resolve+create 成功，无需重启；登出后 scheduler/integration 立即 `has_credentials=false`；并发刷新只轮换一次。

### H-2 应用内更新状态恢复链断裂：`task_id` 未在提交后立即持久化，中断后的 active 状态永久显示“更新中/不可重试”

- **位置**：`src/update.rs:1636-1693`（`submit_and_poll` 在 `poll_update_task` 完成后才返回 `task_id`）、`1700-1708`（`make_progress_updater` 基于提交前的 `base` 状态，不写 `task_id`）、`1949-1970`（`AutoSubmit` 先写空 `task_id` 的 `installing`，再提交并轮询）、`1972-1982`（确认分支同样先写空 `task_id`）、`2270-2312`（`public_status_for` 的 `active = lock_active || active_stage(&stage)` 不看陈旧时间，`can_retry` 只看 stage）、`2387-2398`（`resume_after_restart` 仅当 `stage=="installing" && !task_id.is_empty()` 才恢复）；`assets/web/index.html:7304-7305, 7337-7353`（前端只看 `UPDATE_ACTIVE_STAGES` 和 `st.blocked_reason`，active 时按钮禁用）。
- **触发条件**：更新 worker 在下载/校验/暂存/提交安装后等待 App Center 完成期间被终止（断电/重启/OOM/OOM-kill/systemd unit 被停/手动 kill），或 Web 在 `installing` 且 `task_id` 尚未写入时重启。
- **证据/推理链**：
  - `run_prepare` 的 `AutoSubmit` 分支在 `/rpc/v1/update/task` 返回前后都没有把 `task_id` 写入 `state.json`；`state.task_id` 只在 `submit_and_poll` 完整 `poll_update_task` 成功后由 `finish_outcome` 写入（此时通常已更新完成）。因此 worker 中断后磁盘上通常是 `stage="installing", task_id=""`，`resume_after_restart` 的 `!state.task_id.is_empty()` 条件永远不成立——文档所称“Web 重启后可恢复轮询”只对 `StageDecision::ExistingTask` 路径有效。
  - 对 `downloading/checking/verifying/staging` 中断，`resume_after_restart` 完全不处理；`start_block_reason_for` 在 900 秒内以 fresh 为由阻塞，900 秒后 `blocked_reason` 消失，但 `public_status_for` 仍固定 `active=true`、`can_retry=false`；前端用本地 `UPDATE_ACTIVE_STAGES` 判定 active，继续显示“⏳ 更新中...”并禁用按钮，页面刷新也不会恢复。
  - 受控状态接口复现（写入 `target=1.3.99`、`stage=downloading`）：`updated_at=now` 返回 `active=true, can_retry=false, blocked_reason=更新任务正在进行中`；`updated_at=now-2000` 返回 `active=true, can_retry=false, blocked_reason=None`。
- **实际影响**：一次中断后应用内更新 UI 卡在“更新中”且没有重试入口，API 也要等待 15 分钟或手工删除 `/var/tmp/guangyapan-rust-update/state.json` 才能恢复；真实安装路径（AutoSubmit/确认）的 `resume_after_restart` 实际不可达。
- **历史/文档状态**：D66 引入状态机与 `resume_after_restart`，D73 只处理“目标版本不再更新”的过期状态；现有测试 `d66_*`/`d73_newer_target_*` 只覆盖 fresh active 状态，没有覆盖陈旧状态/中断恢复。
- **建议修复/验收**：将“提交任务”和“轮询任务”拆分，`/rpc/v1/update/task` 返回 `taskId` 后立刻原子写入 `state.task_id` 再开始轮询（或让 `poll_update_task` 接收可写状态回调）；active 状态按 `lock_is_active` + `updated_at` 判定是否 stale，陈旧且无锁时在 `public_status` 返回非 active/可重试并让前端以服务端 `active/can_retry` 为准；增加重启/worker 被杀后的状态恢复测试（含 `installing` 空 `task_id` 与 stale `downloading`）。

---

## Medium

### M-1 Web 会话登出吊销仅存内存，重启即失效；且 2048 上限会清空全部已吊销 nonce

- **位置**：`src/web.rs:93-105`（`AuthRuntime.revoked: HashSet<String>` 仅内存）、`639-646`（`revoke_token`：`if runtime.revoked.len() > 2048 { runtime.revoked.clear(); }`）、`1460-1471`（`web_auth_logout` 未认证即可用任意 `X-Web-Session` 调用）；`src/auth.rs:77-107`（验签只检查 `revoked.contains(nonce)`）。
- **触发条件**：用户点击退出登录后服务重启；或任意能访问 HTTP 端口的主体向 `/api/web-auth/logout` 发送 2050 个不同的格式合法 token 头。
- **证据/复现**：本地构建二进制复现：
  1. 设置密码并登录 → 登出 → 同一进程旧 token 请求 `/api/settings` 返回 401；重启同配置后旧 token 返回 **200**（吊销集合已清空）。
  2. 重新登录拿新 token → 登出后返回 401 → 不带任何认证向 logout 发送 2050 次 `X-Web-Session: 1.n{i}.b` → 旧 token 请求 `/api/settings` 恢复 **200**。
- **实际影响**：被盗/已登出的 30 天会话 token 在服务重启后继续有效；未认证攻击者可清除所有吊销记录并让已登出 token 复活，同时 logout 路由接受伪造 token 写入集合。
- **历史/文档状态**：D45/D69 审计只覆盖登录限流与密码字段类型，未见会话吊销持久化或上限行为的文档/测试。
- **建议修复/验收**：把吊销记录持久化到配置同目录的 0600 文件或改为服务端会话版本/代次（登出递增 generation，或每次启动轮换 session secret；最稳妥是会话表/代次持久化），并避免 `clear()` 整体清空（过期 nonce 可带过期时间清理）；logout 不应因伪造未验签 token 改变全局状态（可仅吊销已验签 token 或按 token 过期时间淘汰）。验收：登出→重启→旧 token 401；>2048 次伪造登出不影响真实吊销；并发/重启持久化测试。

### M-2 上传限速不是“所有任务合计”，每个上传任务各自创建 TokenBucket；`max_concurrent_uploads` 未被任何上传路径执行

- **位置**：`src/cloud/routes.rs:2373-2376`（`run_file_upload` 每个单文件任务调用一次 `physical_from_config`）、`2675-2678`（每个 NAS 文件夹任务一次）、`3713-3716`（每个浏览器单文件请求一次）；`src/upload/wiring.rs:23-27`（每次新建 `TokenBucket::new(rate)`，状态相互独立）；`src/web.rs:1742` 仅回显 `max_concurrent_uploads`，`apply_settings` 不处理该字段、上传路由也没有并发信号量；`assets/web/index.html:2647` 文案“所有上传任务合计不超过该值”，`2633` “所有任务合计生效”。
- **触发条件**：同时提交多个上传任务（如 `/api/upload` 的 `nasPaths` 多文件、多个浏览器单文件/文件夹任务，或并发多个文件夹任务），或设置 `upload_limit_kbps` 后并发上传。
- **证据/推理链**：每个任务入口都从当前配置快照构造新的 `Physical { limiter: Some(Arc::new(TokenBucket::new(rate))) }`；`TokenBucket` 的 `tokens/last` 锁状态不在任务间共享，因此 N 个并发任务各自拥有完整速率，合计可达 N×`upload_limit_kbps`。浏览器文件夹上传的每个文件请求也各自构造桶，无法跨文件共享限速状态。`max_concurrent_uploads` 只在配置/settings 响应出现，上传流程无任何读取点（`grep` 仅命中 `config.rs`/`web.rs`/测试）。
- **实际影响**：设置页“所有上传任务合计不超过该值”在并发上传时不成立；上传并发上限设置被忽略，可能占满上行/OSS 连接。下载侧 D48 已共享一个 `RateLimiter`，上传侧未对齐。
- **历史/文档状态**：`src/upload/README.md:81` 只声明“按旧版同语义构造阻塞令牌桶”，未说明跨任务不共享；UI 文案承诺合计限速。`tests/oss_parity/README.md:172` 明确 `max_concurrent_uploads`/上传任务层未验。
- **建议修复/验收**：在 `AppState`/`Scheduler`（或全局 `OnceLock`）持有共享的上传 limiter，`physical_from_config` 接受共享 limiter 与实时配置读取，所有上传任务共用；若需保留并发上限则加入上传队列/信号量。验收：两个并发上传任务在 1 MiB/s 限制下合计 ≤1.05 MiB/s；修改设置对运行中任务按刷新周期生效；修正文案或实现语义。

### M-3 吊销配对客户端只拒绝对外认证，不停掉在途/排队作业，且已吊销目录继续作为可信根保留

- **位置**：`src/integration/pairing.rs:817-838`（`revoke_at` 只写 `revoked_at`）、`875-882`（`all_client_dirs` 不区分 `revoked_at`）；`src/web.rs:224-239`（`refresh_roots` 继续把全部客户端目录写入 `JobStore.roots`）、`937-944`（管理员吊销后仅 refresh_roots）；`src/integration/mod.rs:124-131`（`JobStore::open` 用 `approved_roots` 建根）、`src/integration/commands.rs:428-460`（`poll_pending`/`refresh` 继续轮询）、`src/integration/commands/delivery.rs`（`drive`/`stop` 继续推进 managed 下载）；`src/web.rs:260-276`（后台定时 `reconcile_once` 遍历 `active_jobs`）。
- **触发条件**：外部客户端 A 的作业处于 `cloud_pending`（已有 `cloud_task_id`）/`cloud_done`/`downloading`，管理员或客户端自助吊销 A。
- **证据/推理链**：`revoke_at` 只设置 `revoked_at` 并持久化，不调用 `JobStore::finish`/`cancel`，也不通知 scheduler；`all_client_dirs()` 仍返回 A 的 `approved_dir`，因此 `refresh_roots` 之后 `JobStore::roots` 仍包含 A 的目录（重启时 `open_integration_resources` 同样包含）。`IntegrationRuntime::reconcile_once` 每 5 秒遍历 `store.active_jobs()`，`refresh` 继续 `poll_pending` + `delivery::drive`，managed 任务继续从云端下载并发布到已吊销目录；A 凭据已 401，无法查询/取消作业，管理员设置页也没有作业取消入口。
- **实际影响**：撤销授权后，已授权目录仍被后台任务写入、云端任务继续运行；被撤销方虽不能再调 API，但其作业不可停止，直到手工编辑/删除 `integration_jobs.json` 或删除目录/重启清理。
- **历史/文档状态**：`docs/integration-api.md:110` 只承诺“旧凭据调用返回 401、从列表消失、撤销状态持久化”，未说明在途作业的策略；D74/D76 配对测试只覆盖 401 与重启后认证拒绝，未覆盖作业停止。
- **建议修复/验收**：吊销时对 owned 活跃作业执行停止/取消并移入隔离（或明确文档规定“只停新请求、允许完成在途任务”并在管理页提供取消）；将 `all_client_dirs` 拆为 active/revoked，`JobStore::update_client_roots` 只保留 active 客户端目录（如需兼容遗留 legacy job，仅保留其 `legacy_roots`）；验收：吊销后在途作业停止、不再写入其目录、重启后不再恢复其 root。

---

## Low

### L-1 设置页文案与 D53/D76/D78 实际行为不一致（单流/即时生效/上传合计）

- **位置**：`assets/web/index.html:2637`“启用了限速后自动改用单流下载，所有下载任务合计不超过该值”；`assets/web/index.html:2647` 上传“所有上传任务合计不超过该值”；`assets/web/index.html:2935` “保存后对新开始的任务立即生效”。
- **证据**：`src/download/mod.rs:176-190` 与 `src/download/segments.rs` 在限速下仍按 `download_connections`（0=auto 4 连接/2..16 手动）走并行 Range 分片，`src/download/limiter.rs` 及 `d76_tests` 明确验证“限速+4 连接”仍多连接；D48/D49/D78 的 provider 与 250ms 刷新使下载限速修改对运行中任务生效（`src/download/mod.rs:99-112`、`docs/部署说明.md:150`），而不是“只对新开始任务”；上传合计问题见 M-2。
- **实际影响**：用户按文案预期限速会自动变单流/上传合计受限/运行中不生效，实际行为相反，属于明显文档-行为不一致。
- **建议**：更新设置页文案为“限速由共享限速器按配置连接数/所有下载任务合计生效，运行中任务 250ms 内生效”；上传文案在共享 limiter 修好后再保留“合计”或改成“单任务限速”；如产品希望限速自动禁用多连接，应在 `download_connections` 解析层显式实现并测试。

### L-2 更新启动/确认的检查-执行非原子：并发请求可重复写状态并可能把运行中任务标记为 failed

- **位置**：`src/update_routes.rs:55-108`（`update_start` 先 `start_block_reason`/`begin_prepare` 再 `spawn_worker`）、`151-180`（`update_confirm` 先 `start_block_reason`/`can_confirm` 再 `spawn_worker`）；`src/update.rs:304-348`（真正互斥的 lock 只在 worker `run_worker` 获取）。
- **触发条件**：两个并发 `POST /api/update/start` 或 `POST /api/update/confirm`（直接 API/重试/多标签页；前端只有单页按钮防重，不防多客户端）。两个请求都可能通过 `start_block_reason`；后写 `begin_prepare` 覆盖先写状态；若第二个 `systemd-run --unit=guangyapan-rust-updater` 因同名 unit 正在运行而失败，`update_start` 会调用 `mark_start_failed` 把正在运行的 worker 状态改成 `failed`（代码路径 101-103 / 172-174）。
- **影响**：状态被覆盖、UI 误报失败、可能产生两个 worker 仅一个持锁；实际冲突是否由 systemd-run 返回错误取决于 systemd 行为（待真机确认）。建议在 Web 处理函数进入临界区前先以 O_EXCL 获取同一 `update.lock`（或 `begin_prepare` 内置锁/令牌），`spawn_worker` 失败仅在确认没有其他活跃更新时写 failed；加并发 POST 测试。

### L-3 下载队列的 `schedule()` 遇到同路径活跃任务即 `return`，队头阻塞其他无关 pending 任务

- **位置**：`src/transfer_exec/mod.rs:569-592`（`schedule` 选 seq 最小的 pending；若其 path 与任一 active 相同直接 `return`，而不是跳过该任务继续找其他 pending）。
- **触发条件**：通过 `/api/download-task` 直接提交两个不同 `fileId` 但同 `targetDir`+`fileName` 的任务且允许并发槽 >1；或已有同路径 active 时队列中有多个不同路径的 pending。
- **影响**：只要队头 pending 与 active 路径冲突，所有其他 pending 任务（即使不同路径、空余并发槽）都被阻塞，直到该 active 完成；队列吞吐下降/任务饿死。建议把碰撞判断改成过滤/跳过候选，继续寻找无冲突的 pending；单测覆盖“active A 与 pending B 同路径、pending C 不同路径时 C 必须启动”。

### L-4 D76 回环限速回归使用真实时钟和严格窗口阈值，共享 CI runner 抖动仍可能造成重跑

- **位置**：`src/download/d76_tests.rs:246-290`（`assert_windows`：均值必须 0.93–1.05x、每个 0.5s 窗口必须 0.80–1.08x、std ≤8%）；`src/download/d76_tests.rs:330-405`（真实 loopback + `tokio::sleep` + 4 线程，单次 2.9s/4.5s 窗口）；`src/download/limiter.rs:839-883`（固定 5→50 MB/s、2.6s 实测，最后 0.5s 窗口必须 ≥0.70×50 MB/s）。
- **证据/历史**：近期 D76 连续 3 个测试稳定性提交（`b9764d2` 排除 fsync 尾窗、`0036c0d` 自适应容量并放宽突发/公平阈值）说明该组测试曾因 CI 抖动失败；剩余硬阈值仍与 CPU/调度抖动耦合，且与 `cargo test` 默认并行运行时的其他测试争抢资源。未在本次实际观察到失败（本机 185 lib tests 通过）。
- **建议**：把真实时钟吞吐断言改为 `#[ignore]` 手动基准或显著放宽/取多窗口中位数、允许单个低窗；将关键数值正确性保留为确定性虚拟时钟单测；在 CI 为 `download::d76_tests` 单独串行执行。

### L-5 STRM 网关日志直接写入路径解码后的 `file_id`，缺少控制字符/换行清洗

- **位置**：`src/strm_routes.rs:666-679`（`format!("🎬 STRM 媒体播放请求: FileID={file_id}")` 传入 `runtime.log`，`runtime.log` 在 `src/strm_routes.rs:126-143` 直接 `self.logs.log(level,"strm",message,details)` 未调用 `cloud::logging::sanitize_details`；`file_id_from_strm_request` 在 `src/strm/mod.rs:724-743` 对 URL 路径 percent-decode）。
- **触发条件**：请求 `/strm/foo%0a%0d[FAKE]/x`（无需 Web 认证，网关设计公开）→ file_id 含换行/CR，写入内存日志与 `app.log`/导出文本；`/api/logs/report` 也直接记录用户 message/details。
- **影响**：日志行注入/伪造、导出文件格式污染（Low；不直接泄露凭据）。建议在 `LogStore::log` 统一清洗控制字符/换行或在 STRM 日志前清洗/截断 file_id。

---

## 待验证（未作为已确认缺陷）

1. **联动 `poll` 只查 `list_task` 第 0 页 100 条**：`src/integration/cloud.rs:365-373`。若账号云端任务超过 100 且列表不按最新优先排序，新建任务可能永远查不到，作业停在 `cloud_pending`；需真实云 API 分页排序/实际任务数验证，建议按 `taskId` 分页查找或使用按任务查询接口。
2. **`/api/upload` 与 `/api/upload/folder` 的 `nasPath` 未限制到存储卷/允许根**：`src/cloud/routes.rs:3090-3150, 3278-3299` 接受任意本机绝对路径（只要求存在且类型正确），认证后可把 `/vol1/@appdata/.../config.json` 等包含账号 token 的文件上传到云端；`/api/fs/browse`/`mkdir` 任意绝对路径已见于 `docs/audit/legacy-backend-route-parity.md` 的既有差异/设计说明，需产品确认该上传能力是否应限制到 `FsRoots`/下载目录，并补回归测试。
3. **`resolve_client_ip` 对回环对端信任 `X-Forwarded-For` 首跳**：`src/web.rs:1337-1352`。D46 为兼容本地代理有意如此，但若部署在会透传客户端自填 XFF 的反向代理之后，登录/配对限流可按伪造 IP 绕过，且日志 IP 可伪造；需确认 fnOS 实际反代拓扑后决定是否只信任代理追加的最后一个可信跳。
4. **`max_concurrent_uploads` 语义**：`src/web.rs:1742` 仅回显、`apply_settings` 不接受、上传代码无读取；若产品/旧版 API 承诺该设置，应补队列/信号量并写入测试（见 M-2）。

---

## 未覆盖与限制

- 未执行 `cargo clippy --offline --locked --all-targets -- -D warnings`（本次时间用于代码审计与复现；`fmt` 与全量 lib/bin 测试通过）。
- 未运行 GitHub Actions workflow、未执行 FPK 打包/GLIBC/释放 script 的 Linux 实跑，未访问 GitHub API/真实发布，未验证 `release.yml` 与 `packaging/rust/manifest` 的发布时刻行为。
- 未访问真实光鸭云、OSS/STS、Device/SMS 登录、真实 CDN Range 行为或 NAS 文件系统权限；更新器 App Center RPC/Unix socket/systemd-run 路径未在 Windows 运行，只能由源码推理和 state 接口复现。
- 未覆盖所有前端移动端断点/真实浏览器渲染，未做长时间限速/大文件/多并发压力测试；D76 基准 `#[ignore]` 未手动运行。
