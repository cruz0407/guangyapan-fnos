# D78 · 限速器成熟实现对照审核与改进报告

- 基线：`origin/main = 3eb2b7258fea42895d042bf0a5d4ea21e641b713`（v1.3.12 已发布）；工作分支 `cruz0407/d78-limiter-reference`（基于该提交新建）。
- 边界：仅修改下载限速器 `src/download/limiter.rs` 及其单测、审核报告与版本/发布文档；未改云协议、联动、UI 业务、NAS、真实云与旧 Release；本版本目标 `1.3.13`。
- 参考源码（公开 GitHub，本地只读克隆，未复制代码；以下实现均为自有 Rust 重写）：

| 项目 | 版本 / 提交 SHA | 阅读路径 | 许可 |
| --- | --- | --- | --- |
| boinkor-net/governor | `0.10.4` / `c14b7fff8c0dff52e4e337e683e976c488017051` (2026-08-24) | `governor/src/gcra.rs`、`governor/src/state.rs`、`governor/src/state/direct.rs`、`governor/src/quota.rs`、`governor/src/nanos.rs` | MIT |
| crustyrustacean/flux-limiter | `0.9.1` / `9350d23a4705a2fadd0c27d5aa4c3ab262b70316` (2026-11-26) | `src/flux_limiter.rs`、`src/clock.rs` | MIT |
| rclone/rclone | `8c7410122f23cd2f6e4681e5b5a3891a264b9b0a` (2026-12-21) | `fs/accounting/token_bucket.go`、`fs/accounting/accounting.go`（依赖 `golang.org/x/time v0.16.0` 的 `rate/rate.go`） | MIT |
| gosh-dl（既有依赖对照） | crates.io `0.7.0`（`Cargo.lock` sha256 `04ec78b3…`） | `src/limiter.rs` | 随 crate |

## 1. 逐项目可取之处、现状差异与取舍

### 1.1 governor（GCRA）

- 可取之处：
  - 用整数纳秒表示 `t`（单次补充间隔）与 `tau = t * (max_burst - 1)` 的 GCRA 容忍度，状态只存一个 TAT（理论到达时间），判定与更新在一个原子/临界区内完成。
  - 负结果返回 `NotUntil::earliest_possible()` / `wait_time_from(now)`，把“何时可再试”作为纯数据交给调用方；加减时间全部走 `saturating_sub`。
  - `check_n` 显式区分“当前不能通过”与 `InsufficientCapacity`（n 超过 burst 永远无法通过）。
- 我们 D76 现状差异：已有 TAT/虚拟日历与 `burst_time` 概念，但时间计算使用 `f64` 秒 + `Duration::from_secs_f64`，高/低速率与长时间累计存在浮点与纳秒截断误差；`set_limit` 直接重建为新突发，会丢弃旧余额并借出新突发；取消后 `watch` 广播唤醒全部等待者；时钟/溢出未统一饱和。
- 采纳与否：
  - **采纳**：整数定点时间（比 governor 的 u64 纳秒更进一步，见 §1.5）、TAT 与 `burst_time` 关系、所有时间运算饱和处理、极端值单元测试。
  - **不采纳**：原子 CAS 单 TAT 判定（我们还需要 FIFO 预约队列与按等待者唤醒，单 TAT 原子只适合非排队单决策）；`check_n` 拒绝 `n > burst`（下载单批/大缓冲可达 8 MiB，拒绝会破坏大请求语义，我们改为按 `bytes - burst` 差额等待）；`Quota::per_second` 的整数纳秒截断（rate > 1e9 cells/s 时 `t` 会变成 0/1ns，不适合我们的高字节速率目标）。governor 也没有动态 `set_limit`。

### 1.2 flux-limiter（纳秒 GCRA + 并发/精度）

- 可取之处：
  - 全部使用 `u64` 纳秒（`rate_nanos = 1e9 / rate`、`tolerance = burst * rate_nanos`），比较与更新用 `saturating_add`/`saturating_sub`，`cleanup` 也用饱和加法避免回绕误判。
  - 先校验速率/burst 再做浮点转整数，避免饱和转换悄悄成功；`MonotonicClock` 只读一次系统时钟作为锚点、之后仅用单调 elapsed，避免墙钟回退影响限速。
  - 读多写少的客户端状态用 CAS 快路径，失败最多自旋 64 次后落到锁，避免同一 key 一直竞争分片锁。
- 我们现状差异：D76 用 `Instant` + f64 秒，速率除零/极大值/长时累计精度不足；`set_limit` 会丢信用/借突发；取消广播。没有按 key 的客户端维度（全局共享桶）。
- 采纳与否：
  - **采纳**：单调时钟锚点（`Instant` 起点 + elapsed）、全路径饱和算术、极端速率/溢出的确定性单测。
  - **不采纳**：`1e9 / rate` 的整数纳秒截断（速率 > 1e9 B/s 时精度归零；我们采用 `1/2^64` 秒 u128 定点，见 §1.5）；DashMap 按客户端存储与 CAS 自旋（全局单桶 + FIFO 队列才是我们的公平语义）。

### 1.3 rclone `token_bucket.go` 与 `golang.org/x/time/rate`

- 可取之处：
  - **令牌桶 burst 上限/缩放**：`tokenBucketBurst` 以 4 MiB 为默认下限（保证大于最大请求），超过 256 MiB/s 后按 `rate/64` 缩放并以 `MaxInt` 封顶；`newEmptyTokenBucket` 通过 `WaitN(maxBurst)` 以“空桶”起步，避免刚配置/切换时凭空打出整桶突发。
  - **`SetLimitAt` 语义（Go `rate.Limiter`）**：先 `advance(t)` 把余额结算到当前时刻，再只替换 `limit`（并保留 tokens）；新 burst 在后续 refill 时自然封顶。也就是**保留既有余额、不丢不借**，而不是重置成满桶。
  - **取消回收**：`WaitN` 的 Reservation 在 context 取消时调用 `r.Cancel()` 归还预占额度，使其他事件可以更早通过。
- 我们现状差异：D76 的 `set_limit` 用新速率重建并把日历清成满突发（丢掉旧余额/欠额，等同借出免费突发）；突发固定 1 MiB 上限；取消只对单等待者做但通过全局 `watch` 广播；取消回收只移队列未显式说明余额；无 context 取消的等价能力由 drop future 实现。
- 采纳与否：
  - **采纳**：动态改限速时按旧速率结算到当前时刻、保留字节余额（正信用按新 burst 封顶、负欠额保留），再按 FIFO 重排；取消时回收自身预约时间片并只唤醒受影响等待者；burst 保持有界小值。
  - **不采纳**：4 MiB 起始突发（对 0.8 s 速度采样太粗，且 D58 起已确定 1 MiB/250ms 小突发语义）；`WaitN` 持有读锁阻塞期间等待（rclone 的 `LimitBandwidth` 在 RLock 内阻塞 `WaitN`，改限速可能被旧等待阻塞；我们 `set_limit` 只短暂持锁并立即唤醒）；`WaitN(n > burst)` 直接报错；production 用 `context.Background()` 导致不能及时取消；Go 实现 `tokens` 仍为 `float64`（我们改为整数定点）。

### 1.4 gosh-dl `0.7.0`（已被替换的旧实现）

- 旧实现为债务型令牌桶：1 秒突发、`f64` 余额、`acquire` 先记全批欠额再各自 sleep（最长 500 ms）、无 FIFO、`set_limit` 重置满桶、取消留下幽灵欠额、多任务可合计超限。仅作为历史基线与“不要回退到债务桶”的反例。

### 1.5 我们落地的改动（D78，`src/download/limiter.rs`）

1. **整数定点虚拟时间（消除 f64 累计误差与高/低速率截断）**
   - 时间单位 `1 / 2^64` 秒，用 `u128` 存储 TAT/deadline；单请求耗时 `(bytes << 64) / rate`（`bytes <= u64::MAX` 时 `bytes << 64` 不溢出 u128），每个请求最多向下截断 `< 1 unit`（约 `5.4e-20 s`）。
   - 即使 `rate = u64::MAX`，1 字节仍至少推进 1 unit（旧 `f64` + `Duration::from_secs_f64` 会舍入为 0 ns 并完全失去限速）；`rate = 1 B/s` 与 `bytes = u64::MAX` 也饱和安全、不 panic。
   - 从相对时间换算休眠时向上取整到纳秒（`units_to_duration_ceil`），单次休眠上限 1 小时（绝对 deadline 仍在循环中重算，避免 tokio 定时器上限与溢出）。
2. **TAT 与 burst 关系保持且更精确**
   - `burst_for(rate) = clamp(rate/4, 16 KiB, 1 MiB)`；`deadline = max(now, finish - burst_time)`，`finish = max(tat, now) + duration`。
   - 大于 burst 的请求不拒绝、不放行，按 `bytes - burst` 等待；迟到唤醒只延迟自己的请求，后续预约保持理想槽位。
3. **动态 `set_limit`：立即生效、不丢/不借旧信用**
   - 仅在有效速率变化时动作；先把旧队列的 pending 预约从 TAT 中扣回得到“已完成历史”的基准 TAT，再按旧速率结算出当前余额（byte × 2^64 的有符号定点）。
   - 新 burst 对正信用封顶（防止旧速率大桶泄漏），负欠额原样保留（提速不会凭空送满桶）；按新速率重建 FIFO 队列并写回 TAT，只对 deadline 提前的等待者发通知；速率不变时直接返回零开销。
   - 切到不限速：清空队列并唤醒所有等待者；若期间又恢复限速，被清掉的等待者会按当前速率重新预约而不是无记账放行。
4. **取消/暂停回收与定向唤醒**
   - 丢弃 `acquire` future 时 `Registration::drop` 移除等待者，将其槽位从 TAT 和后续 deadline 中减回（不早于 `now`），**只通知 deadline 变早的后续等待者**；不再使用全局 `watch` 广播，避免取消导致的惊群与不必要唤醒。
   - 每个等待者独立 `Arc<Notify>` + 精确剩余时间 sleep；`Notify` 的 permit 语义保证“唤醒先于 poll”不丢唤醒。
   - 立即满足的预约在单次加锁内完成并直接返回，不分配等待者、不二次加锁。
5. **边界/兼容/公平**
   - 所有时间运算 `saturating_*`，`origin: Instant` 单调时钟锚点，无墙钟回退问题；极端值/溢出/时钟回退均不会 panic。
   - 公共 API 保持 `new` / `limit` / `set_limit` / `acquire` / `burst_for` 不变，调用层（`mod.rs`、`segments.rs`、`transfer_exec`）无需修改；多任务、多连接仍共享同一 FIFO 桶，合计不超限。

## 2. 修复前后基准（本地 Windows，debug 测试二进制，`d76_probe_benchmarks`）

命令：`cargo test --offline --locked --lib d76_probe_benchmarks -- --ignored --nocapture`；96 MiB 传输，0.5 秒采样窗口（单位 MB/s），`raise5to50*` 在 3 秒处从 5 MB/s 升到 50 MB/s。

| 场景 | 修复前（D76 f64 日历） | 修复后（D78 整数定点） |
| --- | --- | --- |
| steady50 单连接 | 1.95 s；`[49.49, 50.20, 49.86]` | 1.95 s；`[48.72, 50.66, 49.44]` |
| steady50 自动/4 连接 | 1.96 s；`[48.71, 50.25, 50.02]` | 1.96 s；`[49.92, 49.45, 49.79]` |
| steady50 4 连接 buffer 4096 KiB | 1.97 s；`[49.72, 50.33, 50.30]` | 1.95 s；`[50.18, 49.30, 50.00]` |
| raise 5→50 单连接 | 4.67 s；`[6.76, 5.06, 4.91, 5.09, 4.93, 5.07, 49.68, 50.54, 50.15]` | 4.64 s；`[6.79, 5.00, 5.00, 5.04, 5.01, 4.99, 48.91, 49.85, 50.12]` |
| raise 5→50 自动/4 连接 | 4.64 s；`[6.88, 4.98, 4.93, 5.00, 4.96, 5.08, 50.51, 49.78, 50.10]` | 4.67 s；`[6.79, 5.00, 4.94, 5.02, 5.05, 4.87, 48.88, 50.00, 49.83]` |
| raise 5→50 4 连接 buffer 4096 KiB | 4.64 s；`[6.70, 4.99, 4.93, 5.06, 4.96, 5.40, 49.94, 48.85, 50.93]` | 4.66 s；`[6.70, 5.13, 4.91, 5.11, 4.93, 4.95, 51.16, 48.90, 48.36]` |

结论：总耗时与稳定阶段速率与修复前持平（稳态 50 MB/s 均值约 49.5–50.2 MB/s，提速后切换窗口数一致），未出现退化；本轮主要收益在长时间/极端速率数值稳定性、动态限速不丢不借信用与取消/唤醒定向化，均为确定性单测覆盖：

- 稳态 50 MB/s / 单流 / 4 连接 / 高缓冲 / 5→50 动态：`d76_tests` + `d76_probe_benchmarks`（上表）。
- 多任务合计：`d76_two_tasks_share_one_aggregate_limit_at_high_rate`、`fetch_to_part_shared_limiter_caps_aggregate_and_cancels_promptly`、`d58_two_multi_connection_tasks_share_limit_smoothly_and_balanced`、`transfers::exec::tests::download_limit_provider_is_shared_across_concurrent_tasks`。
- 取消/暂停：`dropping_waiter_releases_queue_for_next`、`cancellation_reclaims_only_its_slot_and_wakes_affected_waiters`、`cancel_before_network_and_during_transfer`、`d53_segmented_cancel_is_prompt`、`d53_interrupted_segments_resume_only_missing_ranges`。
- 极小/极大限速、溢出、长期累计精度：`tiny_and_extreme_rates_keep_precision_and_never_panic`、`long_run_fixed_point_accumulation_has_no_float_drift`（100 万次 1 KiB 预约，误差上界为请求数 × 1 unit，最终 20.48 s 精度在 1e-9 s 内）、`virtual_calendar_delivers_exact_long_run_rate_without_credit_loss`、`late_wakes_do_not_shift_later_reservations`。
- 动态余额：`set_limit_preserves_credit_without_borrowing_or_discarding_it`、`raising_an_empty_bucket_does_not_grant_a_fresh_burst`、`set_limit_reschedules_queued_waiters_in_order_without_double_charging`、`lowering_caps_old_credit_to_the_new_burst_and_keeps_debt`、`set_limit_same_value_is_a_noop`。

## 3. 本地验证结果

| 验证项 | 命令 | 结果 |
| --- | --- | --- |
| 格式 | `cargo fmt --check` | 通过 |
| 严格 clippy | `cargo clippy --offline --locked --all-targets -- -D warnings` | 通过 |
| Rust 全量测试 | `cargo test --offline --locked` | lib 185 passed / 1 ignored（`d76_probe_benchmarks` 手动基准）；bin 249 passed；`cloud_transport_prod` 1 passed；doc-test 0 |
| 限速/传输专项 | `cargo test --offline --locked --lib download::` | 47 passed / 1 ignored（基准） |
| 打包/发布守卫 | `python -m unittest -v tests.packaging_ci.test_verify_fpk tests.packaging_ci.test_deploy_compat` | 53 passed |
| 打包一致性 | `python -m unittest -v tests.packaging_parity.test_packaging_parity` | 12 passed |
| 独立打包审计 | `python -m unittest -v tests.packaging_audit.test_packaging_audit` | 1 passed |
| UI 回归 | `node tests/ui_parity/test_*.mjs`（9 个脚本） | 全部通过 |
| 版本/发布说明提取 | `PYTHONUTF8=1 python .github/scripts/extract_release_notes.py 1.3.13`；`check_release_version.py --manifest packaging/rust/manifest --existing-releases v1.3.12,v1.3.11 --existing-tags v1.3.12,v1.3.11 --auto` | 提取到 v1.3.13 小节；校验通过（将自动创建新 Release） |

## 4. 未验项

- 未部署/验证真实 fnOS 或 NAS 硬件，未访问真实光鸭云；限速行为通过本地单元、集成与本地 socket 传输测试验证。
- GitHub Actions 构建/发布（x86/arm FPK、SHA256SUMS、Release 创建与旧 Release 不变）需在推送 `main` 后由 CI 实际运行确认。
- 单次休眠上限 1 小时意味着极端低速（例如 1 B/s 传输数 GB）会按小时分段重算等待，但总截止时间仍按绝对日历保持；紧急取消/改限速由独立 `Notify` 立即打断。
