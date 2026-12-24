# auto_download 桥接：隔离复验

基线 `2f0a817`。Windows 本地 debug，正式宿主 SHA256 `61892a47dcf43344b8b7317b8ea297dde28c59ac79e1fecf9109c533169b4af8`。使用 tests/parity 自建的 HTTPS CONNECT 回环代理、临时 CA 和合成下载文件；不禁用 TLS 验证。Windows 如系统 curl 使用不兼容的 Schannel，需把 `GUANGYAPAN_CURL` 指向支持 `--cacert` 的 OpenSSL curl.exe 绝对路径。未改裁判。

```bash
cargo build --offline
# Windows Git Bash 用 $(pwd -W)/target/debug/guangyapan-rs.exe
export PARITY_TARGET_EXE="$PWD/target/debug/guangyapan-rs" PARITY_TARGET_ARGS=''
python -m unittest -v tests.parity.test_integration_http tests.parity.test_transfers
```

接线前 integration 10 项中 4 项 20s 超时：06 文件夹未展开，08/10 仅有 pending 清单，09 无已完成队列任务。接线后 integration 10/10、transfers 2/2，合计 `Ran 12 tests in 55.014s / OK`。

- INT-06：按云端清单展开两项，5 和 7 字节均 verified；第二个 job 选 B 时提交 fileIndexes=[1]，仅交付 B。
- INT-08：失败隔离后可重试，修复源后 local_done；签名 URL 累计 2 次，未重新解析或提交云任务。
- INT-09：一条 completed 传输、一次 URL；3600s 稳定窗内 downloading 且不暴露路径，调整 mtime 后 local_done / 100%。
- INT-10：两次失败两次 URL，尝试次数 0→1，超限返回 409，不再请求 URL。
- 额外回环检查：对账间隔 1s，创建 cloud_pending 后才设置云任务完成，仅观察持久化 jobs 文件，不 GET job，定时器独立推进至 local_done，URL 一次。
- B11 `ed41489` 使用同 `src/transfer_exec/B11-host.md` 隔离 TLS 桥。QC01–07、09、LG02/06 通过；QC04 三轮各一次 GET、QC07 共一次 GET。QC08 重启队列为空和 QC10 无 CLI 分派仍失败。未增加启动自动重放，仅本进程新建或显式重试的联动作业可调度。

未验真实云/NAS、Linux CI、嵌套目录递归及跨进程恢复。文件夹仅处理直接子文件，清单缺失或不明确时不发布。Web 普通队列仍要求账号；D75 起生产联动作业使用已登录光鸭账号云通道（与云添加共用同一 CloudClient/cloudcollection 端点），仅在无账号凭据且显式配置隔离校验变量时才使用隔离代理夹具，云端拒绝时不会伪造成功。
