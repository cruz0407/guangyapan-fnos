# P1 打包器差分验证记录（脱敏）

- 基线：`origin/main` = `7e1fa31`（本地分支 `feat/rust-packager-p1`；旧版封存 `a422a06`）
- 环境：Windows 工作区，Rust 1.97.1 / Cargo 1.97.1，Python 3.12.10，GNU tar 1.35；所有构建与差分均在 `tempfile.TemporaryDirectory` 隔离目录内进行，临时路径在报告中以 `<TMP>` 代替，不含用户名/密钥/令牌。
- 命令：
  - `cargo test --offline --manifest-path packaging/fpk-packager/Cargo.toml`（12 个 Rust 单元测试通过）
  - `python -m unittest tests.packaging_parity.test_packaging_parity -v`（12 个用例通过）
  - `python -m tests.packaging_parity.run_parity`
  - `python -m tests.packaging_parity.run_negative_controls`

## 1. 隔离差分结果

| 检查 | 结果 | 关键观察 |
| --- | --- | --- |
| legacy vs 新工具 `legacy-python`，x86_64 | PASS（0 差异） | 外层 18 条目、内层 49 条目；条目/类型/mode(0755/0644)/uid=gid=0/root:root/大小/SHA-256 全部一致；`manifest` 原始字节一致（`platform="x86"`, `arch="x86_64"`, changelog 前缀 `[X86_64 架构] `） |
| legacy vs 新工具 `legacy-python`，arm | PASS（0 差异） | 同上 18/49 条目；`platform="arm"`, `arch="arm64 aarch64 arm"`, changelog 前缀 `[ARM 架构] `；输出名 `guangyapan-1.2.19-arm.fpk` |
| 新工具写出的 `app.tgz`（`--app-tgz-out`） | PASS | 与 FPK 内嵌 `app.tgz` 字节一致；解包条目与旧版内层 0 差异 |
| CRLF 输入夹具 | PASS（0 差异） | 输入改造 `cmd/main`、`cmd/install_callback`、`ui/config`、`guangyapan/ratelimit.py`、`config.example.json`、`manifest` 全为 CRLF；旧新输出 0 差异，载荷/脚本/utils/配置/manifest 均无 `\r`，与 LF 源字节一致 |
| `--arch all` | PASS | 同时产出 x86_64/arm 两个 FPK，分别与单独构建 SHA-256 一致 |
| 可复现性 | PASS | legacy-python 与 rust profile 各连续构建两次，FPK 与 `app.tgz` SHA-256 各自一致（固定 mtime=0、gzip 头固定、条目排序） |
| `config.json` 隔离 | PASS | 夹具根与 `guangyapan/config.json` 放入随机令牌后，两个 profile 的外层/内层均无 `config.json` 条目、无令牌字节；`config.example.json` 5 个密钥字段为空 |
| Rust profile 布局（x86_64 + arm，合成二进制） | PASS | 外层 18 条目、载荷 32 条目；`guangyapan-rs` mode 0755 且字节等于 `--binary`；无任何 `.py`/`config.json`；`ui/images` 27 项；9 个 `cmd/*` 全部 0755、LF、无 Python/pip 命令调用；`manifest` 与同架构旧版逐字节一致 |
| Rust profile 真实构建产物 | PASS（布局） | 使用本机 `cargo build --release --offline --bin guangyapan-rs` 产物（PE32+，2,761,216 字节）打包：外层 18 条目、载荷 32 条目，`guangyapan-rs` 0755 保留原字节；`gzip -t`、`tar -tvzf` 正常；**该产物为 Windows PE，Linux ELF 未验证** |
| 外部工具兼容 | PASS | `gzip -t` 通过；GNU tar 1.35 可列出外层与内层、读取 `ui/config`/`manifest` |

旧版 fixture 参考规模：外层 18 条目、`app.tgz` 49 条目（旧版 zlib 压缩 app.tgz 1,324,671 字节 / FPK 1,067,322 字节；新工具 stored-block gzip 对应约 2,004,653 / 2,128,567 字节，体积更大但合法可读）。

## 2. 负对照（断言能抓错）

差分断言负对照（对已知正确的旧版 FPK 做定点篡改后，用同一比较器对照）：

| 负对照 | 期望被抓到 | 结果 |
| --- | --- | --- |
| 漏外层文件（删除 `cmd/upgrade_init`） | `missing entry: cmd/upgrade_init` | CAUGHT |
| 漏载荷文件（删除 `guangyapan/web_server.py`） | `app.tgz: missing entry: guangyapan/web_server.py` | CAUGHT |
| 改 `cmd/main` 权限 0755→0644 | `mode mismatch for cmd/main` | CAUGHT |
| 改载荷 `guangyapan/client.py` 权限 0755→0644 | `app.tgz: mode mismatch for guangyapan/client.py` | CAUGHT |
| 改属主（`icon.png` uid/gid=1000 user:user） | `owner mismatch for icon.png` | CAUGHT |
| 载荷注入 CRLF（`ui/config`） | `app.tgz: content mismatch for ui/config` | CAUGHT |
| 外层脚本注入 CRLF（`cmd/main`） | `content mismatch for cmd/main` | CAUGHT |
| 错 manifest 版本（1.2.19→9.9.9） | `manifest: value mismatch for version: expected '1.2.19', got '9.9.9'` | CAUGHT |
| 错 manifest 平台（x86→arm） | `manifest: value mismatch for platform` | CAUGHT |
| manifest 缺字段（删除 `service_port`） | `manifest: missing field: service_port` | CAUGHT |
| 多余载荷条目（`__pycache__/*.pyc`） | `app.tgz: unexpected entry: ...` | CAUGHT |
| 改 `app.tgz` 外层权限 0644→0755 | `outer app.tgz mode mismatch: expected 0o644, got 0o755` | CAUGHT |

打包器级负对照（输入/参数缺失必须显式失败，不得产出半成品）：

| 负对照 | 期望 | 结果 |
| --- | --- | --- |
| 缺 `icon.png`（且无 `guangyapan_real_icon_256.png`） | 非 0 退出并提及图标 | CAUGHT |
| 缺 `guangyapan/web_server.py` | 非 0 退出并提及缺失源文件 | CAUGHT |
| rust profile 未传 `--binary` | 非 0 退出并提及 `--binary` | CAUGHT |
| rust profile `--binary` 路径不存在 | 非 0 退出并提及 `missing Rust build artifact` | CAUGHT |
| 缺 `cmd/` 目录 | 非 0 退出并提及 `cmd directory` | CAUGHT |
| 正常夹具基线 | exit 0 且生成版本化 FPK | PASS（confirm baseline） |

## 3. 未验证 / 后续项（不得据此宣称可上线）

1. Linux 目标上构建 ELF `guangyapan-rs`（x86_64 与 `aarch64-unknown-linux-gnu`）并打包、解包校验。
2. 真实 fnOS 的安装 / 覆盖升级（`10236` 更新流程）/ 回滚 / 卸载；`packaging/rust/cmd/*` 中的 `bash /dev/tcp` 探测、`useradd`、`fuser`、`pkill`、`chown`、`TRIM_*` 解析均未在 Linux 执行。
3. `ui/config` 微应用入口与 `guangyapan-rs` 在 fnOS 桌面/服务管理下的实际启动、停止、日志轮转与端口释放。
4. Rust 核心 `src/main.rs` 当前绑定 `127.0.0.1`（旧 Python 服务监听 `0.0.0.0`），本打包任务未改核心；如需真机浏览器访问，需另行处理核心绑定并在真机验证。
5. gzip 压缩优化（当前 stored block 未压缩）、大文件流式处理（当前整包内存组装）。
6. 旧版 `verify_frontend_javascript()` node 门禁未包含在新工具中；legacy-python 发布流程若继续使用，需在调用侧保留该门禁。
7. CI 未接入（按边界要求未修改 CI）、未执行 `git push` / Release / NAS 部署。