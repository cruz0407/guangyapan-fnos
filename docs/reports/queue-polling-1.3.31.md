# 1.3.31 联动查询与限速校验复核

对照 1.3.30（4fffb55）。数据来自隔离 HTTP 夹具、本机测试构建与 GitHub Actions 日志；不使用真实账号、存储服务或 NAS 服务。分位数按最近秩，容量按 1024 进制。

## 旧联动 HTTP 契约

- 现象：v1.3.30 的 Rust CI（run 52301561064）中，`tests.parity.test_integration_http` 的 INT-07 与 D75_02 失败。创建或重试后首次 `list_task` 失败时，作业的 `last_error` 被写入「云任务查询：上游暂时不可用，稍后重查」，违反旧的 HTTP 契约（临时查询失败不得记为任务错误）；随后立即 `GET` 查询仍在退避窗口内，状态停在 `cloud_pending`，未能在第二次 `list_task` 后恢复为 `cloud_done`。
- 根因：合流扫描把待完成查询提示写入终态字段 `last_error`；首次上游失败后为整个账号域设置 2 秒退避窗口并把当前作业代次一并记入，紧随其后的刷新请求被窗口直接短路。
- 修复：待完成提示改存非终态字段 `poll_notice`；更早快照里同前缀的 `last_error` 在下一次轮询时自动清除，读取接口在 `cloud_pending` 时也不会把该前缀当作终态错误返回。首次提交/重试后的上游失败只豁免当前作业当前代次的窗口记录，允许立即进行的第一次 `GET` 重新查询；其余作业、后续代次与重试继续共用同一账号域的合流和退避。查询提示仍区分上游暂时不可用、前 2000 项未找到和超过一天未找到，`attempts` 不因查询失败增加，不重新提交作业。
- 修前/修后：修前 `INT-07` 断言 `last_error == ""` 实际为「云任务查询：上游暂时不可用，稍后重查」，`D75_02` 断言刷新后 `cloud_done` 实际为 `cloud_pending`；修后同一命令 23 项全部通过（`tests.parity.test_integration_http` 与 `tests.parity.test_session_lifecycle`）。
- 回归：旧契约测试保持原样；新增 `pending_legacy_notice_migrates_and_clears_after_a_successful_poll`、`initial_disconnect_leaves_one_immediate_refresh_before_backoff`，并把 D89 诊断测试 `missing_window_and_upstream_are_distinct_and_back_out_without_resubmit` 改为校验 `poll_notice` 携带诊断、`last_error` 为空。

## 限速聚合压力项 5.74/8

- 现象：同一 CI 运行的 `cargo test --locked` 默认并行下，`d76_two_tasks_share_one_aggregate_limit_at_high_rate` 报 `shared aggregate 5.74 MB/s fell below 0.75x limit 8.00 MB/s`。
- 根因：该用例以两个任务共享 8 MiB/s 合计限速，用完成时间反推聚合速率，阈值保留 0.75 倍下限与 1.05 倍加起始突发的上限、完成时间相差不超过 1.5 倍。v1.3.30 到修复前 `src/download` 除诊断输出外没有代码变化；CI 以默认测试线程并发执行 200 多项含网络、磁盘和 Tokio 线程的用例，共享 2–4 vCPU runner 时探针被挤到下限之外，属于共享主机抖动而非限速器回归。
- 修复：`rust-ci.yml` 的测试步骤设置 `RUST_TEST_THREADS=1`，吞吐探针与其它网络/磁盘用例不再重叠；每个用例内部的 4 个 Tokio 工作线程、两任务并发和限速阈值保持不变。另加单测记录步骤，在独立进程重跑并输出聚合速率、目标与完成时刻。未放宽任何断言。
- 修前/修后数据：

| 条件 | 聚合速率 | 完成时刻 s | 结果 |
| --- | ---: | --- | --- |
| v1.3.30 CI 52301561064，默认并行 `cargo test --locked` | 5.74 MiB/s | — | 低于 0.75 倍下限 |
| 本机隔离单测（1.3.31，默认线程） | 8.805 MiB/s | 0.851 / 0.909 | 通过 |
| 本机单进程 `RUST_TEST_THREADS=1` 套件 | 8.918 / 8.906 MiB/s | 0.837 / 0.897；0.898 / 0.836 | 通过 |
| 本机 `RUST_TEST_THREADS=4` 套件 | 8.760 / 8.726 MiB/s | 0.913 / 0.851；0.917 / 0.733 | 通过 |
| 本机 4 个忙循环干扰下重跑 | 8.726 MiB/s | 0.917 / 0.721 | 通过 |
| 本机无干扰复跑 | 8.767 MiB/s | 0.845 / 0.912 | 通过 |

沿用 1 MiB 起始突发时，1.05 倍上限对应的最短完成时间为 0.833 秒；以上各次完成时间均在该上下限内。

## 打包生命周期审计

- 4fffb55 与本版的打包器、生命周期脚本和审计代码均未改动。
- 一次与其它测试套件并行运行时，B12 审计的 51 项生命周期行为检查中 1 项受共享主机时序影响未通过；随后单独复跑通过 51/51，生命周期负向对照 10/10 命中且恢复一致。整套打包检查在无并行干扰下重新执行并记录。
