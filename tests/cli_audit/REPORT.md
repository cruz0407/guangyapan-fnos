# D10 独立复核报告：C14 CLI 八命令

## 基线、边界与 SHA

- 工作分支：`cruz0407/d10-cli-audit`（基于 `origin/main` 新建）。
- 基线：`origin/main` = `a193ddcd197e61965213ff1a29b5c2e278c7eab9`；功能基线封存 `a422a06a8f88b00b39f58ba5dd1643ad2b129e35`；C14 提交 `4a81fc9893cff60e19aa7a9c75a234796141a849`；B8 参考提交 `02fd08d6d12db1f5ce4f8f7c6a4594bd8ee631b3` / `be5b5e1050613b9365b8f87b415d10d0d1a83961`。
- 仅写 `tests/cli_audit/`；未改业务、旧版 `cli.py`/`guangyapan`、裁判断言、CI 或其他工作区；未推送、未触碰真实云/NAS/CDN/OSS，未关闭 TLS 校验。
- 环境：Windows NT 10.0.26300（MINGW64 bash），Python 3.12.10，Rust 1.97.1。
- 隔离：每个用例独立临时目录（HOME/USERPROFILE、CONFIG_PATH、TRIM_PKGVAR、日志）；本地拒绝代理记录外联；回环 TLS 假云 + 一次性独立 CA；随机端口（仅默认 8998 用例串行且先检查空闲）。**以下全部为隔离测试，不等于真实云验证。**

## 复现命令

```bash
cargo build --locked
PYTHONDONTWRITEBYTECODE=1 python tests/cli_audit/run_audit.py \
  --json-out tests/cli_audit/evidence/summary.json \
  --evidence-dir tests/cli_audit/evidence
```

本次真实构建命令 `cargo build --locked` 已成功（`Finished dev profile`，1m50s）；随后审计以 `--skip-build` 复用同一 `target/debug/guangyapan-rs.exe` 运行。

## 结果分母

| 项目 | 目标 | 用例数 | 通过 | 失败 | 证据 |
| --- | --- | --- | --- | --- | --- |
| 公共入口 + 外部命令 + 隔离安全 | 真实 Rust CLI（`target/debug/guangyapan-rs.exe`） | 23 | 23 | 0 | `evidence/rust_suite.out` |
| 同一套断言 | 封存旧版 `a422a06`（`git archive` 临时导出） | 23 | 23 | 0 | `evidence/legacy_suite.out` |
| 旧版关键注错负对照 | `a422a06` 临时副本，逐项注入缺陷后还原 | 10 | 10 命中 | 0 漏报 | `evidence/negative_controls.json` |
| 探索性异构探针 | Rust / 旧版各 9 项 | 9+9 | 已记录 | — | `evidence/probe_rust.json`、`evidence/probe_legacy.json` |

首轮真实 Rust 检查发现 2 项测试预期需要按实际语义修正（无 CA 提前拒绝、错误 Debug 文案），修正后 23/23 通过；旧版基线同套断言 23/23 通过。

覆盖范围：
- 帮助：顶层 `--help` 与八子命令 `--help`，退出 0、stderr 空、无外联。
- 参数错误：未知子命令、五个缺必填参数、非法端口、未知选项，退出 2、stdout 空、不建配置、无外联。
- 配置路径：`-c` 显式优先于 `CONFIG_PATH`；`config.json` 哨兵走默认解析；`CONFIG_PATH`、`TRIM_PKGVAR`；默认配置创建、`web_session_secret`、`.bak`；非 server 命令云调用前建配置。
- server 生命周期：显式端口/配置监听、`/api/web-auth/status`、`GET /` HTML、`/api/settings`、terminate 后端口释放、无外联；无子命令默认 8998；`PORT` 环境变量的目标差异。
- 八命令：`list`（根/子目录、请求体、云错误）、`tasks`（三状态、请求体、云错误）、`magnet`（成功/逻辑失败退出 0）、`torrent`（multipart 请求、两步 API、缺文件、逻辑失败）、`download`（目录/显式文件输出、字节与单次 GET、缺直链差异）、`upload`（秒传 3 步、156 直返、缺文件、非秒传 provider 0 明确失败）、`mkdir`（成功/失败退出 0/空名不发请求/名称 trim）。
- 安全：无 CA 提前拒绝、错误 CA 拒绝且无应用请求、匹配 CA 成功；所有命令输出与错误均断言不出现测试令牌。

负对照（10/10 命中，全部 `mutated_failed=true`、`expected_assertion_hit=true`、`restored_passed=true`）：help、argument-errors、config-priority、list、tasks、magnet、torrent、download、upload、mkdir。每项在独立临时副本注入后命中断言，还原原 `cli.py` 后同一测试复绿；详见 `evidence/negative_controls.json`。

## 独立发现与分类

### A. B8 EXT-01 无 CA 安全拒绝（分类：符合 C14 隔离设计的预期差异，非缺陷）

- Rust：设置拒绝代理但移除 `SSL_CERT_FILE`，`list` 退出 1、stdout 空、代理记录 **0 次 CONNECT**，stderr 为 `Error: Isolation`，且仍先创建默认配置。
- 旧版：同样环境会向代理发出 `CONNECT api.guangyapan.com:443`，被本地 502 拒绝后退出 1。
- 结论：B8 EXT-01 原断言「代理必须观察到请求」不能直接套用到无 CA 的 Rust 调用；Rust 在发 CONNECT 前安全拒绝。注入一次性匹配 CA 后 Rust 能到达假云（`AUDIT-SEC-02`）；错误 CA 时退出非 0 且假云应用请求为 0。该差异属已记录隔离边界，不是缺陷。

### B. B8 EXT-06 缺直链退出码差异（分类：已记录契约差异，非缺陷但影响脚本兼容）

- 两边均只发 1 次 `get_res_download_url`、0 次 signedURL GET、不落盘。
- 旧版：stdout 打印 `❌ 获取下载直链失败:`，**退出 0**（B8 基线）。
- Rust：stdout 先打印 `⬇️ 开始下载:`，stderr 报 `未能获取到下载直链 (请检查网盘账号或文件是否存在)`，**退出 1**（C14 文档已记录）。
- 分类：有意安全收紧/契约变更；依赖旧版退出 0 的调用方需适配。不是回归缺陷。

### C. 未覆盖差异/缺陷

1. **`NUM-FLOAT-01`（真实差异，建议修复；中低严重度）**：云响应数字为 JSON 浮点时，Rust 严格整数比较与旧版不同。
   - 假云 `progress: 100.0` 且 `status: 2`：旧版显示「已完成」，Rust 显示「进行中」。
   - 假云 `resType: 2.0`：旧版显示「目录 / --」，Rust 显示「文件 / 0.0MB」。
   - 原因：Rust 使用 `row["progress"] == 100`、`row["resType"] == 2` 等严格 `Value` 比较，`serde_json` 不把 `100.0` 当作整数 `100`；旧版 Python 数值相等。真实云通常返回整数，但该类型假设未在 B8 覆盖。
2. **`ERR-DEBUG-01`（诊断质量差异，建议修复；低严重度）**：顶层 `main` 返回 `Result<(), Box<dyn Error>>`，终止时输出 `Debug` 而非 `thiserror` 的 `Display`。
   - `CloudError::Isolation` 实际 stderr 为 `Error: Isolation`，而非中文可读提示；`Http`/`Transport`/`Os`/`ParseIntError` 同样显示枚举/Debug（如 `Error: ParseIntError { kind: InvalidDigit }`、`Error: Os { code: 5, ... }`）。
   - 映射到 `String` 的错误保留文本但带引号，如 `Error: "HTTP 404"`、`Error: "Failed to get upload token: code 401: token denied"`。
   - 不泄露凭据，退出码正确；与旧版 traceback/可读文案不同，属于诊断契约差异。
3. **`PORT-RANGE-01`（已记录的验证收紧，非缺陷但退出码不同）**：`server -p 65536` Rust 在解析阶段以退出码 2 拒绝（`not in 0..=65535`）；旧版 argparse 接受后在 bind 抛 `OverflowError` 退出 1。C14 未单独写明超范围端口退出码。
4. **`PORT-ENV-01`（C14 新增行为，已记录）**：无子命令 server 时 Rust 读取 `PORT`（`AUDIT-SRV-03` 已验证监听该端口），旧版忽略 `PORT` 固定 8998；`PORT=not-a-number` 时 Rust 退出 1 并打印 `Error: ParseIntError { kind: InvalidDigit }`，旧版不读取该变量。属 `docs/rust-cli.md` 已声明的端口选择差异，但错误文案受第 2 条影响。
5. **`DL-EXISTING-01`（已验通过，仅文案差异）**：目标文件已存在时 Rust 与旧版都覆盖且字节正确；无 `-o` 时都落盘 `download_f1`，stdout 路径显示 `.\download_f1`（Rust/Windows）与 `./download_f1`（旧版）差异，仅为路径分隔符展示。
6. **`DL-HTTP404-01`**：signedURL GET 返回 404 时两边退出 1、1 次 GET、输出目录无残留临时文件；Rust 报 `Error: "HTTP 404"`。
7. **`TORRENT-DIR-01`**：把目录作为种子路径时两边退出 1、0 次云请求；Rust 为 `Os { code: 5, PermissionDenied }`，旧版为 `PermissionError`，仅诊断差异。
8. **`UPLOAD-TOKEN-ERR-01`**：上传 token 返回 401 时两边退出 1、1 次 API、无成功输出、无令牌泄露；Rust 文案带 Debug 引号。
9. **安全正向差异（非缺陷）**：假云在错误消息中回显测试访问/刷新令牌时，Rust 输出 `Error: Api("[redacted]")` 且不泄露令牌；旧版 traceback 原样打印了测试令牌。Rust 的响应清理覆盖了错误信封，旧版没有。

## 旧版基线观察（未在本次执行验证）

- 配置目录回退顺序源码差异：旧版 `resolve_config_path` 先查 `/var/apps/guangyapan/var` 再查 `/vol*/@appdata/guangyapan`；Rust `fallback_config_dir` 先查 `/vol*/@appdata/guangyapan` 再查 `/var/apps/guangyapan/var`。若 fnOS 上两者同时存在，解析结果可能不同；Windows 无法构造 `/vol*`、`/var` 目录，**未运行验证**。

## 未验清单

- 真实公网云、真实账号/令牌刷新、真实 CDN/大文件/断点续传/aria2、真实 torrent 资产、真实 OSS 物理上传（含 provider 1）、限流与服务端真实错误码。
- 真实 NAS / FPK 部署 / `guangyapan.service` 重启与跨重启恢复。
- POSIX SIGTERM 优雅退出及退出码、server 启动横幅逐字文案；Windows 上仅验证 terminate 后进程退出且端口释放，未断言退出码具体值。
- `server -c <相对路径>` 的旧版/Rust 逐字行为（本次只覆盖绝对路径与 `config.json` 哨兵）。
- fnOS Linux 上 `/vol*` 与 `/var/apps` 并存时的配置目录回退顺序（仅源码观察）。
- `PORT=not-a-number` 的旧版运行行为未执行（旧版会忽略 `PORT` 并在 8998 常驻，仅源码观察与 `AUDIT-SRV-03` 的正向对照）。

---

## D26 测试适配补记（生产 TLS/登录契约变更）

- 背景：D26（`7cfa6bb`）将生产 `CloudClient` 改为直连官方 HTTPS + 系统/webpki 证书校验；回环代理/私有 CA 只在显式设置
  `GUANGYAPAN_TEST_CLOUD_PROXY` 与 `GUANGYAPAN_TEST_CLOUD_CA_FILE` 时启用，通用 `HTTPS_PROXY`/`SSL_CERT_FILE` 仅保留给封存旧版。
- `tests/cli_audit/harness.py`：`isolated_env` 清除新的测试变量并保留旧版通用代理行为；Rust guard 模式改为显式测试代理 + 空 CA，使任何云调用在 CONNECT 前 fail-closed，
  不再绕过 fake cloud 直连官方域名；`cloud_env` 同时设置旧版通用变量与 Rust 显式测试变量，确保假云路径不绕过。
- `tests/cli_audit/test_security.py`：
  - `SEC_01`：Rust 显式测试对不完整时断言 fail-closed、代理 0 CONNECT、可读 `Error: Isolation` Display 文案；另在无任何测试 CA/代理注入的默认生产配置下，
    `POST /api/auth/logout` 返回 200 `{"code":0,"msg":"已退出登录"}`，响应不出现“回环/TLS/Isolation/证书”旧隔离文案，证明生产默认不依赖测试 CA/代理且 UI 不受旧隔离错误影响。
    旧版分支仍断言无 CA 时会尝试代理 CONNECT。
  - `SEC_02`：保持错误 CA 拒绝且假云应用请求为 0、匹配 CA 成功；Rust 错误 CA 通过 `GUANGYAPAN_TEST_CLOUD_CA_FILE` 注入，旧版通过 `SSL_CERT_FILE`。
  - 官方 HTTPS 域名白名单与正常证书校验由 Rust 测试 `src/cloud/tests.rs::only_official_https_hosts_are_allowed`、
    `injected_test_root_accepts_valid_certificate_and_rejects_wrong_root` 与 `tests/cloud_transport_prod.rs` 覆盖（本轮 `cargo test --offline --locked` 96 lib + 89 bin + 1 集成全过）。
- `tests/parity/harness.py` 同步为 Rust 假云/guard 注入显式测试变量（旧版仍用通用变量），防止 CI 的 Rust POSIX/integration parity 绕过 fake cloud。
- 其余断言未修改、未删除安全负例；旧版套件 23/23、负对照 10/10、Rust 套件 23/23 复验通过。本报告前文保留为 D10 初始审计依据。