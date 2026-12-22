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
