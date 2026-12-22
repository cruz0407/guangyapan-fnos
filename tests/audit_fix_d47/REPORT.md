# D47 修复报告：Rust 包版本显示 1.3.0-rust.1（不再显示 1.2.19）

- 分支：`cruz0407/d47-rust-version`（基于 `origin/main=fc15a22`）
- 提交：见 `git log -1`（本地提交，未 push、未发布、未部署 NAS）
- 范围：仅版本注入/显示及打包/CI/测试/文档；未改旧版 Python/archive `1.2.19` 契约，
  未访问真实云/NAS/GitHub，未弱化既有安全/CI 断言。

## 1. 实现映射（逐处版本显示）

| 用户可见位置 | 代码位置 | 行为 |
| --- | --- | --- |
| 版本来源解析（构建注入优先） | `src/web.rs` `COMPILED_PROFILE_VERSION` / `resolve_profile_version` / `runtime_profile_version` | `option_env!("GYP_RUNTIME_VERSION")` 编译期注入优先；无注入时首次读取并缓存运行时 `GYP_RUNTIME_VERSION`（trim/空值忽略）；均缺失回落 `APP_VERSION="1.2.19"` |
| 启动日志初始化行 | `src/web.rs` `init_log_message` + `local_admin_state` | 只输出 `🚀 光鸭网盘客户端核心引擎初始化 (版本: {runtime_profile_version()})`；注入时为 `版本: 1.3.0-rust.1`，不再并列显示 1.2.19 |
| `GET /api/settings.version`（设置页当前运行版本） | `src/web.rs` `settings_payload_with_aria2` / `settings_payload_with_version` | 使用 `runtime_profile_version()`；注入时 `1.3.0-rust.1`，无注入保持 `1.2.19` |
| `GET /api/version/check.current_version` / 离线 `latest_version` / `has_update` | `src/version_routes.rs` `base_payload_for` / `apply_release_for` / `failure_payload_for` | `current_version`/失败回退 `latest_version` 均为运行 profile 版本；`has_update` 用 `parse_version(tag) > parse_version(runtime_profile_version())` |
| 版本比较 `1.3.0-rust.1` vs `v1.2.19` | `src/version_routes.rs` `parse_version`（`ParsedVersion`/`PrereleasePart`） | 保留旧版数字分段顺序（`1.2.19 < 1.2.19.0`），支持 semver 预发布/构建元数据：`1.3.0-rust.1` 高于 `1.2.19`、低于 `1.3.0`、`1.3.0-rust.10 > 1.3.0-rust.2`；面对 GitHub `v1.2.19` 不会误报更新/降级 |
| 联动 `GET /api/integration/health.version` | `src/web.rs` `integration_response` -> `integration_http::RequestInput.app_version` | 传入 `runtime_profile_version()`；`api` 契约字段仍为 `guangyapan-download-integration/v1`，二者独立 |
| CLI `--version` | `src/cli.rs` clap `version = crate::web::runtime_profile_version()` + `parse()` 处理 `ErrorKind::DisplayVersion` 退出 0 | 输出 `guangyapan-rs <runtime_profile_version()>`；`-h/--help` 与既有子命令/错误文本契约不变 |
| 旧版 Python 归档 | 常量 `APP_VERSION="1.2.19"` 保留；无注入默认路径不变 | `/api/settings`、version check、启动日志、联动 health 在无注入时仍为 `1.2.19`；旧版 `guangyapan/1.2.19/8998` 包未改动 |
| 打包构建注入 | `packaging/build_fpk.sh build-rust` + `.github/workflows/packaging-ci.yml` `package-verify` | 从 `packaging/rust/manifest` 读取 `version="1.3.0-rust.1"` 导出 `GYP_RUNTIME_VERSION` 后 `cargo build --locked --release --bin guangyapan-rs`；CI 构建步骤改用该入口 |
| 打包产物验证 | `tests/packaging_ci/verify_fpk.py`（`--smoke-start` 宿主同架构）与 `tests/packaging_ci/debian12_smoke.sh`（Debian 12 容器 / arm64 QEMU） | 执行打包 `guangyapan-rs --version`（`verify_fpk` 清除环境变量以验证编译期注入）、启动日志初始化行、`GET /api/settings` 版本均须等于 FPK manifest 版本且不得出现旧版 `1.2.19` |

## 2. 本地验证证据

已运行命令与结果（Windows 工作区，Rust 1.97.x / Python 3.12）：

| 命令 | 结果 |
| --- | --- |
| `cargo fmt --all -- --check` | 通过 |
| `cargo clippy --locked --offline --all-targets -- -D warnings` | 通过 |
| `cargo test --locked --offline` | 通过：lib 134、bin 146、cloud_transport_prod 1 |
| `CARGO_TARGET_DIR=target/d47-injected GYP_RUNTIME_VERSION=1.3.0-rust.1 cargo test --locked --offline --release --bin guangyapan-rs` | 通过：146 passed（注入编译期版本下既有/新增测试全绿） |
| `CARGO_TARGET_DIR=target/d47-injected ./packaging/build_fpk.sh build-rust --offline` | 成功，入口自动注入 `GYP_RUNTIME_VERSION=1.3.0-rust.1` |
| `env -u GYP_RUNTIME_VERSION target/d47-injected/release/guangyapan-rs.exe --version` | `guangyapan-rs 1.3.0-rust.1`（编译期注入生效） |
| `GYP_RUNTIME_VERSION=9.9.9 target/d47-injected/release/guangyapan-rs.exe --version` | `guangyapan-rs 1.3.0-rust.1`（构建注入优先于运行时变量） |
| `env -u GYP_RUNTIME_VERSION target/debug/guangyapan-rs.exe --version` | `guangyapan-rs 1.2.19`（无注入保持 legacy 契约） |
| `python -m unittest -v tests.audit_fix_d47.test_d47_runtime_version`（默认 debug 二进制） | 2 passed：运行时注入时 CLI/启动日志/settings/version check/联动 health 均为 `1.3.0-rust.1`；无注入保持 `1.2.19` |
| 同上，`D47_TARGET_EXE=target/d47-injected/release/guangyapan-rs.exe` | 注入用例通过；legacy 用例按设计跳过（编译期注入二进制） |
| `cargo test --offline --manifest-path packaging/fpk-packager/Cargo.toml` | 14 passed |
| `python -m unittest -v tests.packaging_ci.test_verify_fpk tests.packaging_ci.test_deploy_compat` | 31 passed（含 D47 打包注入静态门禁） |
| `python -m unittest -v tests.packaging_parity.test_packaging_parity tests.packaging_parity.test_lifecycle_stop.LifecycleStaticTests` | 15 passed |
| `python -m unittest -v tests.cli_audit.test_public tests.cli_d21.test_d21_residuals` | 17 passed |
| `PARITY_TARGET_EXE=... python -m unittest -v tests.parity.test_startup_config tests.parity.test_auth_advanced tests.parity.test_recovery tests.parity.test_transfers` | 27 passed（3 POSIX-only skipped） |
| `AUTH_TARGET_EXE=... python -m unittest discover -s tests/auth_parity -p "test_auth_contract.py" -v` | 11 passed |
| `python -m unittest -v tests.remaining_parity.test_version_upload_contract` | 5 passed（含 HTTP-18 GitHub v1.3.0 更新与离线回退） |
| `python -m unittest -v tests.remaining_parity.test_local_http_contract` | 14/15 通过；1 项 `HTTP-11 non-dict JSON` 400 vs 旧版 200 失败，为既有基线差异，未触及版本代码路径 |
| `LOCAL_WEB_TARGET_EXE=... python -m unittest discover -s tests/local_web_parity -p "test_*.py" -v` | 11/14 通过；3 项既有类型/NUL 输入状态码差异，未触及版本代码路径 |
| `python -m unittest -v tests.parity.test_integration_http` | 3/10 通过；7 项 `POST /api/integration/jobs` 返回 502 失败（Windows 本机假云环境），未触及版本显示代码路径（本轮仅改 health `app_version` 取值） |
| `PyYAML` 解析 `.github/workflows/packaging-ci.yml`；`sh -n packaging/build_fpk.sh`；`bash -n tests/packaging_ci/debian12_smoke.sh` | 通过 |
| `./packaging/build_fpk.sh build --profile rust --binary target/d47-injected/release/guangyapan-rs.exe ...` | 成功产出 `guangyapan-1.3.0-rust.1-x86_64.fpk`（真实 ELF/GLIBC/Debian12 容器门槛由 packaging CI Linux 执行） |

## 3. 真机复测步骤

1. 在 Linux（或 GitHub Actions `packaging-ci`）执行：
   `./packaging/build_fpk.sh build-rust --target x86_64-unknown-linux-gnu`（arm 同理），
   再 `./packaging/build_fpk.sh build --repo . --profile rust --arch x86_64 \
   --binary target/x86_64-unknown-linux-gnu/release/guangyapan-rs --scripts packaging/rust/cmd --out-dir dist`。
2. 在 fnOS 安装 `guangyapan-1.3.0-rust.1-x86_64.fpk`，打开日志中心确认启动日志只有
   `🚀 光鸭网盘客户端核心引擎初始化 (版本: 1.3.0-rust.1)`，不再出现 1.2.19。
3. 打开设置页确认当前运行版本显示 `v1.3.0-rust.1`；浏览器/`curl` 访问
   `GET /api/settings`（如启用 Web 密码需带会话）确认 `version == "1.3.0-rust.1"`。
4. 访问 `GET /api/version/check`：确认 `current_version == "1.3.0-rust.1"`；
   断网时 `latest_version` 回退为 `1.3.0-rust.1` 且 `has_update=false`；
   GitHub 最新版为 `v1.2.19` 时同样 `has_update=false`（不误报更新/降级）。
5. 如启用联动接口，`GET /api/integration/health` 带 `X-Integration-Token` 确认
   `version == "1.3.0-rust.1"` 且 `api == "guangyapan-download-integration/v1"`。
6. 在安装目录执行 `./guangyapan-rs --version` 确认输出 `1.3.0-rust.1`；
   同时安装旧 Python 包（`guangyapan/1.2.19/8998`）并确认其启动日志/设置/version check 仍为 `1.2.19`。
