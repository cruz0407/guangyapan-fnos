# tests/audit_fix_d46

D46 独立契约冒烟测试（不改共享 parity 断言文件）。

- 运行：先 `cargo build --offline --locked`，再 `python -m unittest discover -s tests/audit_fix_d46 -p "test_*.py" -v`；可用 `D46_TARGET_EXE` 指定二进制路径（默认 `target/debug/guangyapan-rs.exe` / `target/debug/guangyapan-rs`）。
- 覆盖：G-01 默认下载目录（`光鸭网盘` 末尾）、G-02 `detected_ip` 与默认 `base_url` 非写死 `127.0.0.1:8998`、G-03R 批量空 items 200、G-04/G-07/G-08 控制路由返回、G-12 日志/导出本地时间格式与附件名、G-14 非字符串新密码 400、G-15 容量字段为整数、G-17 `use_aria2` 布尔、G-27 联动禁用优先于 body 解析、D44 P3 `version` 仍为 `1.2.19`。
- 限制：只用回环与临时目录，无云账号、无 NAS `/volN`、无外网；真机项见 `docs/audit/d46-fix-report.md`。
