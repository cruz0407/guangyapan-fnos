# D47 Rust 运行版本显示回归（1.3.0-rust.1）

目标：Rust FPK/运行包（`packaging/rust/manifest` 版本 `1.3.0-rust.1`）的用户可见版本在
CLI `--version`、启动日志初始化行、`GET /api/settings.version`、
`GET /api/version/check`（`current_version`/离线 `latest_version` 回退/`has_update`）与
`GET /api/integration/health.version` 一致显示 `1.3.0-rust.1`，不再显示旧版 `1.2.19`；
无注入时保持旧契约 `1.2.19`，旧版 Python 归档不变。

运行（先 `cargo build --locked --offline --bin guangyapan-rs`）：

```sh
python -m unittest -v tests.audit_fix_d47.test_d47_runtime_version
# 指定二进制（可选）：D47_TARGET_EXE=/path/to/guangyapan-rs
```

- `test_runtime_profile_version_visible_everywhere`：通过进程环境 `GYP_RUNTIME_VERSION=1.3.0-rust.1`
  启动二进制（无注入构建也可覆盖），检查 `--version`、启动日志、`/api/settings`、
  `/api/integration/health` 与离线 `/api/version/check`（使用关闭的本地代理，不访问真实外网/云/NAS）。
- `test_default_without_injection_keeps_legacy_1_2_19_contract`：未注入且非编译期注入构建时，
  CLI 与 API/日志保持 `1.2.19`；若二进制本身以编译期注入构建则跳过该用例。
- 编译期注入验证（本地产物）：`CARGO_TARGET_DIR=target/d47-injected ./packaging/build_fpk.sh build-rust --offline`
  后不带任何环境变量执行 `target/d47-injected/release/guangyapan-rs --version`，应输出
  `1.3.0-rust.1`。
