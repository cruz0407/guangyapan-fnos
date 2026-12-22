# D21 CLI 残余差异自测

隔离回环测试：复用 `tests/cli_audit/harness.py` 的一次性 CA 与回环 TLS 假云，
不访问真实云、NAS 或公网，不改系统信任库。默认针对 `target/debug/guangyapan-rs(.exe)`，
先执行 `cargo build --locked`。

```bash
PYTHONDONTWRITEBYTECODE=1 PYTHONIOENCODING=utf-8 \
  python -m unittest tests.cli_d21.test_d21_residuals -v
```

覆盖 D21 修复点：

- JSON 浮点整值数值比较：`tasks` 的 `status: 2.0` / `progress: 100.0` 显示已完成，
  `list` 的 `resType: 2.0` 显示目录，`mkdir` 的 `code: 0.0` 视为成功。
- 顶层错误以 `Error: <Display>` 输出，不含 Rust `Debug`（`Api("...")`、`ParseIntError { ... }`），
  `Isolation` 保留 `Error: Isolation` 前缀并附中文提示，云端回显令牌仍为 `[redacted]`。
- 端口诊断：`PORT=not-a-number` 退出 1 且文案可读；`server -p 65536` 维持退出 2 的越界参数校验。

## D26 测试适配补记

- D26（`7cfa6bb`）后生产 Rust 不再读取通用 `HTTPS_PROXY`/`SSL_CERT_FILE`，回环假云仅通过
  `GUANGYAPAN_TEST_CLOUD_PROXY` + `GUANGYAPAN_TEST_CLOUD_CA_FILE` 显式注入；本自测的
  `cloud_env` 现在同时设置旧版通用变量与 Rust 显式测试变量，保证不绕过 fake cloud、不直连真实官方域名。
- 顶层错误用例的 isolation 分支改为显式注入“测试代理 + 空 CA”的不完整测试对，断言 fail-closed、
  0 CONNECT、仍使用可读的 `Error: Isolation` Display（非 Debug）；另以无任何测试 CA/代理注入的
  默认生产配置启动服务并调用本地 `/api/auth/logout`，断言 200 且响应不出现“回环/TLS/Isolation/证书”
  旧隔离文案。错 CA 拒绝与官方域名白名单由 `SEC_02` 与 Rust cloud 单测/集成测试覆盖。
- 原有 float JSON、upload 错误文案、端口诊断断言保持不变；`tests.queue_persistence` 与
  `tests.parity.harness` 同步仅做显式测试变量注入。
