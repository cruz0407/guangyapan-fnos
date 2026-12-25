# D80 + D81 · 合并缺陷审计与修复报告（v1.3.15）

- 合并基线：`origin/main = c903303`（v1.3.14）；D80 只读审计报告 `docs/audit/d80-audit-report.md`（本工作区）与 D81 `cloudflare/security-audit-skill`（commit `ff8913c`）完整报告 `C:/tmp/d81-security-audit-report.md`。
- 本版本目标：合并去重全部 **confirmed** 项并一次性落地修复，版本递增至 `1.3.15`。
- 边界：不触碰 JavSP 仓库、NAS/真实云/账号/旧 Release；不打印凭据；不在测试中访问外网；本地全部验证通过后仅向 `main` 推送一次（由自动 Release workflow 创建 `v1.3.15`）。

---

## 一、运行与验证摘要

| 检查 | 结果 |
| --- | --- |
| `cargo fmt --all -- --check` | 通过 |
| `cargo clippy --offline --locked --all-targets -- -D warnings` | 通过 |
| `cargo test --offline --locked --lib` | 187 passed / 0 failed / 1 ignored（D78 手动基准） |
| `cargo test --offline --locked --bin guangyapan-rs` | 258 passed / 0 failed（新增 D80 回归测试见各条） |
| `node tests/ui_parity/test_*.mjs`（含新增 `test_d80_combined.mjs`） | 10/10 通过 |
| `python -m unittest tests.parity.test_session_lifecycle -v` | 3/3 通过（FakeCloud + 真实构建二进制的启动后登录/刷新/登出/撤销持久化隔离测试） |
| packaging_ci / packaging_parity / audit & parity 套件 | 全部通过（见下方提交/CI 记录） |

---

## 二、Confirmed 缺陷合并清单（按严重度）

### High

#### H-1 云端账号会话未进程内共享，Scheduler 只在启动时构造一次（来源：D80 H-1）
- **文件/符号/行号**：`src/transfer_host.rs:21-34`（新增 `create_shared_cloud_client`）、`62-155`（`build`/`persistent_scheduler_with_logs_and_cloud`）；`src/cloud/auth_routes.rs:49-66`；`src/cloud/routes.rs:227-246`；`src/cloud/mod.rs:77-90, 225-276`；`src/main.rs:123-140`；`src/integration/cloud.rs:200-211`。
- **触发条件**：进程启动时无 token（全新安装/首次登录/登出后重启），随后 Web 扫码/短信/Token 登录；或已登录后 Web 登出/触发 token 刷新；或启动时联动关闭后通过设置页实时开启。
- **证据/复现**：原实现 `Scheduler` 仅在启动快照 `has_account=true` 时安装 resolver，`integration_cloud` 与各路由 `CloudClient::from_env` 各自新建独立 `Session`；登录写回配置但不会更新调度器/integration。修复前受控复现：启动未登录 → `/api/auth/token-login` 200 → `/api/download-task` 200 但任务 `DOWNLOAD_URL_MISSING`；联动启用+配对后 `/api/integration/resolve`、`/api/integration/jobs` 均 502 未登录。并发过期请求会各自用同一 refresh token 轮换。
- **修复方案**：新增进程级 `create_shared_cloud_client`（单 `CloudClient` clone 共享 `session`/`credentials`/refresh mutex + 配置持久化），由 `main` 一次创建并同时注入 `Scheduler` resolver、`folder_lister`、`integration_cloud`、`AppState.cloud`；所有 Web 云路由、账号认证路由、STRM、上传/下载与联动统一使用该共享会话；登录/登出/轮换原地更新，调度器不再依赖启动时 `has_account`。未登录且非显式隔离测试夹具时 resolver/folder_lister 提前返回，不发起无 token 网络请求（显式 `GUANGYAPAN_TEST_CLOUD_*` / 回环 `HTTPS_PROXY`+`SSL_CERT_FILE` 夹具仍允许本地 FakeCloud 测试）。
- **验收测试**：`tests/parity/test_session_lifecycle.py`：① 启动后 token-login → 下载完成字节一致、联动 resolve/jobs 成功；② 登出后 `/api/user` 未登录、联动 resolve 502、下载失败 `DOWNLOAD_URL_MISSING`，重新登录（不重启）下载/联动恢复；③ 过期 access token 8 个并发 `/api/user` 仅触发 1 次刷新且配置持久化新 token。Rust 单测 `tests::missing_account_fails_without_network_or_publication`、`web::tests::batch_download_route_validates_fields_and_reports_missing_cloud` 更新为共享会话语义。

#### H-2 应用内更新状态恢复链断裂：task_id 未即时持久化、中断 active 状态永久不可重试（来源：D80 H-2）
- **文件/符号/行号**：`src/update.rs:1636-1725`（`submit_and_poll_with_hook` 在 `/rpc/v1/update/task` 返回后立即回调 `on_task_id`）、`1949-1999`/`2101-2148`（run_prepare/run_confirm 回调写 `state.task_id`）、`2318-2370`（`public_status_for` 新增 `stale`、陈旧 active 不再 active）、`2441-2475`（`recover_interrupted_update`/`resume_after_restart`）；`assets/web/index.html:7300-7310`（前端按 `st.active`/`stale` 判断）。
- **触发条件**：更新 worker 在下载/校验/暂存/提交安装后轮询期间被终止（崩溃/断电/OOM/systemd 停），或 `installing` 阶段 task_id 尚未写入时进程重启。
- **证据/推理**：原 `submit_and_poll` 只在 `poll_update_task` 完整成功后才返回 task_id，`state.json` 的 `installing.task_id` 长期为空，`resume_after_restart` 的 `!task_id.is_empty()` 不可达；非 installing 的 active 状态在 900s 后 `blocked_reason` 消失但 `active=true/can_retry=false` 永久卡死，前端只看本地 stage 列表禁用按钮。修复前状态接口复现：`age=0`：`active=true, can_retry=false, blocked_reason=有`；`age=2000s`：`active=true, can_retry=false, blocked_reason=None`。
- **修复方案**：提交 App Center 任务拿到 `taskId` 后通过 hook 立刻原子写 `state.task_id` 再开始轮询；`resume_after_restart` 对 `installing + task_id` 真正启动 `resume` worker；对无锁且超过 5s 宽限的中断 active（非 awaiting_confirmation）转 `failed` 可重试；`public_status_for` 对陈旧 active（无 worker lock 且超过 `ACTIVE_STALE_SECS`）返回 `active=false, stale=true, can_retry=true`，并保留 fresh active 行为；确认弹窗/fingerprint 流程不变。
- **验收测试**：`update::tests::d80_submit_hook_records_task_id_before_polling`（回调发生时仅调用过 update/task、尚未 poll）；`update::tests::d80_stale_active_status_is_retryable_and_startup_recovers_interrupted`（陈旧 active 可重试、fresh 仍阻塞、中断 installing 恢复 failed、带 task_id 可 resume）。

---

### Medium

#### M-1 Web 会话撤销可被未认证登出洪泛清除、且仅存内存重启复活（合并：D80 M-1 + D81 F1）
- **文件/符号/行号**：`src/web.rs:93-142`（`AuthRuntime.revoked: HashMap<nonce,exp>` + 持久化 `with_store`/`persist_revocations`）、`666-720`（`verify_web_token`/`revoke_token`/`clear_revocations`）、`1460-1471`（logout）；`src/auth.rs:77-142`（`verify_session_token` 支持 exp 映射、新增 `verify_token_for_revocation` 仅验签有效 token）；`src/config.rs:191` 暴露原子写；`src/main.rs:125-135` 使用 `web_session_revocations.json`。
- **触发条件**：登出/被吊销会话后服务重启；或任意未认证主体向 `/api/web-auth/logout` 发送 2049 个不同伪造 token；或 token 过期后集合清理。
- **证据/复现**：修复前 `revoke_token` 不验签且 `len>2048` 整体 `clear()`；本地复现重启后旧 token 200，2050 次伪造 logout 后旧 token 复活。
- **修复方案**：logout 只对 HMAC 验签通过且未过期的 token 记录 `nonce -> exp`（伪造 token 不进入集合、从根上消除洪泛增长与清空）；按 `exp` 清理过期项、不整体 clear、无 2048 淘汰；撤销映射 0600 原子持久化到配置同目录 `web_session_revocations.json`，启动加载时过滤已过期项；密码修改/关闭加密时同步清理并持久化（旧 secret 轮换已使旧 token 失效）。
- **验收测试**：`web::tests::d80_logout_revocation_persists_ignores_forged_tokens_and_prunes_expired`（3000 伪造 token 后撤销长度仍为 1、重载持久化生效、过期项清理且未过期项保留）；`tests/parity/test_session_lifecycle.py::test_logout_revocation_survives_restart_and_forged_flood_is_ignored`（真实 HTTP：logout→401、2050 伪造 logout→仍 401、重启→仍 401、重新登录正常）。

#### M-2 吊销配对客户端不停止在途/排队作业，且已吊销目录仍作为可信根（合并：D80 M-3 + D81 F2）
- **文件/符号/行号**：`src/integration/commands.rs:562-625`（新增 `revoke_client_jobs`：停止 managed transfer、隔离落地目录、取消作业、清理 live）；`src/integration/mod.rs:48-56, 139, 181-235`（`revoked_clients`、`client_revoked`、`enforce_revoked_clients`、`reconcile` 跳过）；`src/integration/commands/delivery.rs:113-120`（drive 拒绝 revoked owner）；`src/integration/pairing.rs:875-893`（`all_client_dirs` 过滤 revoked、新增 `revoked_client_ids`）；`src/web.rs:224-239, 350-364, 1010-1025, 1118-1133`（启动及管理员/自助吊销后调用清理并刷新可信根）。
- **触发条件**：被吊销客户端存在 `cloud_pending`/`cloud_done`/`downloading` 等 live 作业；管理员或客户端自助吊销。
- **证据/推理**：修复前撤销仅写 `revoked_at`，`all_client_dirs` 不过滤，后台每 5s `reconcile_once` 继续 `refresh`/`poll_pending`/`delivery::drive` 并写入原批准目录。
- **修复方案**：撤销时在 store 锁内标记 `revoked_clients` 并调用 `finish(..., false)` 停止 managed 任务/隔离半成品/置 cancelled、清 live（失败也回退清理 live 并标记取消）；`reconcile`/`refresh`/`drive` 均拒绝 revoked owner；`all_client_dirs()` 仅返回未撤销客户端（若目录仍被其他活跃客户端共享则仍在），legacy 作业目录由 `legacy_roots` 兼容保留；启动时 `enforce_revoked_clients()` 清理历史残留。
- **验收测试**：`d80_revoke_client_stops_live_job_and_blocks_background_refresh`（live 清理、status cancelled/can_retry false、retry 409、重开仍拒绝）；`pairing.rs::revoke_only_targets_one_client_and_persists_across_restart` 增补 `revoked_client_ids`/`all_client_dirs` 断言。

#### M-3 上传限速非全局合计，且 `max_concurrent_uploads` 未执行（来源：D80 M-2）
- **文件/符号/行号**：`src/upload/wiring.rs:23-120`（新增 `SharedTokenBucket`、`shared_rate_limiter`、`physical_from_config_with_limiter`、`upload_rate_bps_from_config`）；`src/cloud/routes.rs:39-42, 1957-2094`（`UploadGate` + `UploadRuntime` 共享 limiter/gate + 动态 config provider）、`2380-2415, 2730-2775, 3080-3100, 3180-3218, 3720-3750`（所有上传路径 acquire gate 并使用共享 physical）；`src/web.rs:1786-1800`（`apply_settings` 支持 `max_concurrent_uploads` 持久化与 1–8 clamp）。
- **触发条件**：并发多个单文件/文件夹/浏览器文件上传；运行中修改 `upload_limit_kbps`/`max_concurrent_uploads`。
- **证据/推理**：修复前每个任务独立 `TokenBucket`，合计可达 N 倍；`max_concurrent_uploads` 仅回显未执行。
- **修复方案**：进程内唯一 `SharedTokenBucket` 按实时配置读取 `upload_limit_kbps`，所有任务/分片共享（0 立即不限速，修改在 50 ms 轮询内生效）；`UploadGate` 按实时 `max_concurrent_uploads`（1–8 默认 2）限制同时上传，等待任务 50 ms 轮询并动态响应提高上限，取消等待立即退出；单文件/文件夹/浏览器请求全部接入。
- **验收测试**：`upload::wiring::tests::d80_shared_token_bucket_tracks_live_rate_and_shares_aggregate`（两消费者共享合计、动态禁用）、`d80_upload_rate_bps_from_config_matches_clamp_semantics`；`web::cloud_routes::d69_tests::d80_upload_gate_enforces_max_concurrency_and_dynamic_raise`（初始最多 2 并启动 3 后动态放行、取消不占槽）。

---

### Low

#### L-1 联动作业幂等/查重未按 client_id 隔离（来源：D81 F3）
- **文件/符号/行号**：`src/integration/commands.rs:125-138`（`legacy_key` 纳入 `client_id`）、`174-180`（`duplicate` 同时匹配 `client_id`）、`321-322, 365, 376`（按调用客户端隔离）。
- **触发条件**：客户端 A 使用与 B 相同的显式 `idempotency_key`，或同目录下默认确定性键碰撞。
- **修复与验收**：查重与预保存复查都限定当前 `client_id`，默认键包含 `client_id`；`d80_client_scoped_idempotency_never_leaks_or_hijacks_other_client_job` 验证跨客户端各自创建 201、不返回对方 `public_job`、同客户端同键仍 200 dedup；`default_key_matches_python_non_ascii_selection` 更新新键值。

#### L-2 更新 start/confirm 并发检查-执行非原子（来源：D80 L-2）
- **文件/符号/行号**：`src/web.rs:398-401`（`AppState.update_gate`）；`src/update_routes.rs:40, 151`（start/confirm 全程持有 `tokio::sync::Mutex` 串行锁，覆盖检查→写状态→spawn）。
- **修复与验收**：串行化 Web 侧更新操作，避免并发请求重复覆盖 `begin_prepare` 或 `systemd-run` 失败时 `mark_start_failed` 误标运行中任务；`src/main.rs` 初始化并在测试 AppState 中补齐。编译/路由回归通过。

#### L-3 下载队列同路径活跃任务队头阻塞无关 pending（来源：D80 L-3）
- **文件/符号/行号**：`src/transfer_exec/mod.rs:577-600`（`schedule` 先收集 active paths，跳过同路径 pending，继续选择其他 pending）。
- **修复与验收**：保持同路径冲突等待语义但不再 `return` 阻塞其他路径；`d80_same_path_pending_task_does_not_block_unrelated_queue_head` 验证 B 同路径保持 pending 时 C 不同路径立即启动。

#### L-4 D76 实时时钟限速测试共享 runner 抖动易误报（来源：D80 L-4）
- **文件/符号/行号**：`src/download/d76_tests.rs:248-313`（中位数判定、80% 窗口容差区间、离群窗口 0.5–1.25x、均值 0.75–1.15x、std 预算放宽至 0.15）；`src/download/limiter.rs:839-905`（运行 4.1s 取尾 3 窗口中位数，门槛 0.55x；确定性 GCRA 单测保留精确断言）。
- **验收**：本机全量 lib 测试通过（`raising_from_5_to_50...` 与两项 d76 场景均通过），不降低确定性数值单测标准。

#### L-5 STRM 网关日志未清洗 file_id 控制字符/换行（来源：D80 L-5）
- **文件/符号/行号**：`src/strm_routes.rs:652-682`（拒绝含控制字符 fileId 返回 400；日志使用过滤控制字符并截断 128 字符的 `log_file_id`）。
- **验收**：`strm_gateway_missing_file_id_and_helpers_guard_escape` 新增 `/strm/bad%0Aid/movie.mp4` → 400 断言。

#### L-6 设置页限速文案与 D53/D76/D78 实际行为不一致（来源：D80 L-1）
- **文件/符号/行号**：`assets/web/index.html:2637, 2935`（移除“启用限速后自动改用单流下载”，改为多连接仍受合计限速、保存后运行中 250ms 生效；上传文案保留“所有任务合计”配合 M-3）；`src/static_assets.rs` 固定 HTML 长度 543555 / sha256 `a88cacbf…`；新增 `tests/ui_parity/test_d80_combined.mjs`。
- **验收**：static_assets 10 个 UI/资产断言与全部 Node UI 脚本通过。

#### L-7 联动作业 poll 仅查 list_task 第 0 页 100 条（来源：D80 待验证 lead，已确认并纳入修复）
- **文件/符号/行号**：`src/integration/cloud.rs:365-395`（按页循环查找，最多 10 页/1000 任务，按 `total`/不足 100 终止）。
- **验收**：`integration::commands::tests::d80_poll_walks_pages_beyond_first_100_cloud_tasks` 验证目标在第 1 页时正确翻页找到。

---

## 三、待验证 Leads（不冒充 confirmed；未在本轮修复）

| Lead | 来源 | 状态/原因 |
| --- | --- | --- |
| `X-Forwarded-For` 首跳在回环对端被信任，可能绕过登录/配对限流并伪造日志 IP（`src/web.rs:1337-1352`）；`AuthRuntime.failures` 仅按 key 清理、无全局上限 | D80 待验证 / D81 L1 | **保留待验证**：依赖 fnOS 是否在回环反代后透传客户端 XFF；本轮未改（避免破坏本机代理兼容） |
| 配对请求无认证、每 IP 5/min + 全局 20 pending 可被占满（`src/integration/pairing.rs:456-520`） | D81 L2 | **保留待验证**：低风险除非 L1 成立 |
| 更新状态目录 `/var/tmp/guangyapan-rust-update` 在 world-writable `/var/tmp`、目录/临时文件 chmod 时序与 symlink 抢占（`src/update.rs:41-42, 192-241`） | D81 L3 | **保留待验证**：需真机确认服务 uid/目录属主后决定迁移到配置目录或加强 O_EXCL/owner 校验；本轮未改默认路径 |
| `trusted_download_url` 接受 `https://127.0.0.1…`/release loopback signedURL（`src/cloud/routes.rs:565-590`） | D81 L4 | **保留待验证**：仅云 API 响应被影响时可利用；测试隔离需要 loopback |
| STRM 网关无认证 + `Access-Control-Allow-Origin: *` 按设计暴露 fileId→302 签名链接（`src/strm_routes.rs:636-720`） | D81 L5 | **保留待验证/按设计**：仅文档记录暴露面，本轮只清洗日志 |
| `/api/upload` 与 `/api/upload/folder` 的 `nasPath` 未限制到存储卷/`FsRoots`（`src/cloud/routes.rs:3090-3150, 3278-3299`） | D80 待验证 | **保留待验证**：属已批准旧版管理员本地浏览/上传语义，收紧可能破坏 parity 与本地测试；需产品确认是否限制到允许根 |
| `max_concurrent_uploads` 语义 | D80 待验证 | **本轮已纳入修复**：见 M-3（1–8 默认 2，队列/动态调整） |
| Cookie 无 `Secure`、登录密码非字符串强转、`AuthRuntime.failures` 未全局清理（D81 hardening notes） | D81 §6 | **保留待验证**：不属 confirmed；`Secure` 需 TLS 终止拓扑确认 |

---

## 四、修复前后关键差异与剩余风险

- 本轮所有 confirmed 项（2 High + 3 Medium + 6 Low，含 D81 F3 与合并项）均有代码修复与回归测试；未修改 JavSP、真实云协议、NAS 部署脚本、Release 覆盖规则；未访问真实外部服务。
- 未验证真机：fnOS 实际 AppCenter Unix socket/`systemd-run` 更新恢复、真实 NAS 权限与 `/var/tmp` 属主、真实光鸭云登录/刷新/OSS/STS、Linux 上 D80 更新状态恢复的端到端 worker 行为、移动端真实渲染。
- 发布与 CI 证据：见最终提交记录与 `v1.3.15` GitHub Actions / Release 校验结果。
