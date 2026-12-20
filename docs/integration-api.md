# 联动下载接口（默认关闭）

光鸭提供一个通用的、带令牌保护的下载作业接口，供外部调度方（例如 JavSP）提交磁链并查询落盘进度。光鸭本身不包含任何刮削/媒体库/预设逻辑。

## 配置

在持久化的 `config.json` 中增加（`config.example.json` 已给出默认值）：

```json
"integration": {
  "enabled": false,
  "token_hash": "",
  "allowed_roots": ["/vol1/1000/Downloads/guangya"],
  "stability_seconds": 15,
  "max_attempts": 3,
  "reconcile_interval_seconds": 5
}
```

- `enabled` 缺省 `false`；关闭时所有 `/api/integration/*` 返回 `404`。
- 生成令牌哈希（不要把明文令牌写入 config 或日志）：

```sh
python -c "from guangyapan.integration import hash_token; print(hash_token('请替换为足够长的随机令牌'))"
```

把输出填入 `token_hash`。也可在仅测试环境使用环境变量 `GUANGYAPAN_INTEGRATION_TOKEN`（仅当 `token_hash` 为空时生效）。
- `allowed_roots` 必填（启用时）；所有作业 `target_dir` 必须位于其内，拒绝 `..`、符号链接逃逸和半成品隔离目录。
- 每个作业落地到 `<target_dir>/<job_id>/`；失败/取消时移动到 `<target_dir>/.guangyapan-incomplete/<job_id>-<ts>/`，未校验文件不会出现在完成清单里。
- 作业持久化在配置文件同目录的 `integration_jobs.json`（0600，原子写）。重启后后台线程（`reconcile_interval_seconds`）会继续对账云端任务、恢复或补建本地下载、补判 `local_done`。

## 接口

所有请求需带 `X-Integration-Token` 头（独立于 Web 密码/Cookie 会话）。

- `GET /api/integration/health`
- `POST /api/integration/jobs`
- `GET /api/integration/jobs`
- `GET /api/integration/jobs/{job_id}`
- `POST /api/integration/jobs/{job_id}/retry`
- `POST /api/integration/jobs/{job_id}/cancel`

请求/响应字段与状态机见 JavSP 仓库 `docs/reports/229-javsp-guangyapan-download-contract.md`。

## 测试

```sh
python -m unittest tests.test_integration_jobs -v
python -m unittest discover -s tests
```