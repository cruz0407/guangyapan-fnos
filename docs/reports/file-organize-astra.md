# 文件整理与详情：隔离验收

基线：`git fetch origin` 后独立分支 `cruz0407/feat-file-organize-and`，`origin/main=f0c185f`。未改版本、发布流程、旧 Python 基线或其他工作区。没有部署、推送、用真实账号或访问真实云/NAS。

## 契约和行为

- [官方参考](../guangyapan-api-skill-reference.md) B.4/B.5、B.10 §7.2/7.8/7.10、C.5–7、C.11、D/E/F：沿用 Cloud Web POST 与 Skill 设备头，未混用 OpenAPI 凭据。重命名接受无 `data`，复制按来源逐个提交，拿到 `taskId` 仅报告 `submitted`，不虚构副本 ID。状态 0/1/2/3 对应等待、运行、完成、失败。未确认写入不重放；只有明确鉴权过期才允许刷新后重试一次；批次不跨账号切换。
- `src/cloud/organize.rs` 共用整批预校验、限频、固定错误信息、详情投影；Web 路由只记录计数。UI 在列表、网格、搜索和批量工具栏打开，显示逐项结果、支持停止等待或暂停/恢复查询；停止本地等待不保证云端停止。CLI 的 `copy-status` 单次查询，可凭任务 ID 独立复查。调用见 [Web/API](../cloud-web-routes.md#文件整理与详情) 与 [CLI](../rust-cli.md#文件整理与详情)。

## Windows 本地证据

- `cargo fmt --all --check`、`cargo clippy --offline --all-targets -- -D warnings`、`cargo build --offline --bin guangyapan-rs` 通过。`cargo test --offline --lib` 213 通过、3 忽略；`cargo test --offline --bin guangyapan-rs` 320 通过、6 忽略。一次并行回归中既有 D53 分段续传用例出现 `SEGMENT_SAVE_FAILED`，该例单跑和随后完整 bin 复跑均通过，未修改传输代码或断言。Windows 曾短暂拒绝替换调试二进制，原命令重试成功。
- `python -m unittest tests.test_file_organize -v`：5 通过，以隔离 TLS FakeCloud 驱动真实二进制的 HTTP 与 CLI；覆盖未授权零云调用、注销中断后续提交、刷新一次、参数与名称边界、冲突/不确定写入、部分失败、根目录、回执、详情和日志脱敏。
- `tests/ui_parity/*.mjs` 逐个运行 `node`：17 个脚本全通过；新增合成 DOM 脚本覆盖确认、取消、转义、详情、异步复制、停止和恢复、列表刷新。保留原文件夹图标与树点击契约；按最终 HTML 原始字节更新 `src/static_assets.rs` 的长度与 SHA-256 固定值，未放宽校验。
- 指向构建的 Rust 二进制，`REMAINING_TARGET_ARGS` 为空、`AUDIT_TARGET=rust`：`tests/remaining_parity/test_cloud_file_offline_contract.py` 4 通过，`tests/audit_fix_d45/test_d45_cloud_contract.py` 8 通过，`tests/cli_audit/test_external.py` 8 通过。

## 待验与整合

- 未打开用户窗口或进行真实浏览器布局验收。详情使用 C.7 SDK 的 Web 端点常量和 B.10 的请求/响应字段，F.7 指出 Skill 无独立详情操作；该组合、服务端实际同名处理、会员与权限返回、真实目录统计和转码数据仍需授权实测。批量 50 项是本地限制；大量项目串行执行，延迟随数量和云端响应增加，断开等待后需核对目录。
- 并行分支合入时保留各自的 CLI 命令、路由、页面入口和帮助文档，按合并后的 `assets/web/index.html` 重新计算 `src/static_assets.rs` 中长度与 SHA-256，复跑 UI 与 bin 回归。
