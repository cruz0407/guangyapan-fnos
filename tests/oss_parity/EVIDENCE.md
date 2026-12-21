# B · OSS 物理上传独立裁判证据（tests/oss_parity/）

## 结论与范围

- 结论：已交付**可复现旧版契约**（39 用例，全绿）+ **17/17 负对照命中并还原复绿** + **安全交付要求与旧版实测分离基线**（SAFE-OSS-01..03 旧版已知失败，SAFE-OSS-04 通过）。本组只判 `client.py` 上传链，不判 Rust 实现，不自签等价，不构成发布授权。
- 范围：基线封存 `a422a06a8f88b00b39f58ba5dd1643ad2b129e35`（v1.2.19）；工作副本 `cunner` HEAD `8be22483cc669453bcb2526f62306ee822af9274`；仅写 `tests/oss_parity/`；未改业务代码、共享夹具、既有测试、真实云、NAS、系统信任或远端；未推送发布；未运行 `deploy_to_nas.py`。
- 读取基线：根 `cli.py` 八子命令、`guangyapan/client.py` 上传链（`upload_file` / `_oss_upload_limited` / `_poll_uploaded_file`）、`hash_utils.py`、`ratelimit.py`。CLI 基线（`cli.py` 八命令公开面与退出码）保留未改，归属 `cachalot/tests/cli_parity/`；本目录不复制/不修改它。
- 分工：云登录/账号/OAuth/短信与 STS 申请（`get_res_center_token` 请求字段/头/401 refresh）留给 cachalot；本组从假云返回 STS 后进入物理上传/156/轮询/取消/回退契约，`tearDown` 断言未出现上传链三端点之外的云路径。

## 版本与环境

| 项 | 值 |
| --- | --- |
| 封存基线 | `a422a06a8f88b00b39f58ba5dd1643ad2b129e35` |
| 工作副本 HEAD | `8be22483cc669453bcb2526f62306ee822af9274` |
| Python / 平台 | Python 3.12.10 / Windows NT（MINGW64 bash） |
| 真实 oss2 | 本机未安装（`ModuleNotFoundError: No module named 'oss2'`）；全部 OSS 行为经 fake `oss2` + 回环最小 OSS 端点 |
| 隔离 | 每用例独立临时目录；回环 HTTP 假云 + 回环 OSS；`NetworkGuard` 拒绝非回环；假 `time` 记录 sleep；无真实凭据、无 CA/系统信任改动 |

## 本地 SHA256

| 文件 | SHA256 |
| --- | --- |
| `cli.py` | `2122360cc315c063f902fbd6092490e01b84de68d9202e2eda598528b533a2e5` |
| `guangyapan/client.py` | `cb433d27ed6b2b4a410626a8b89e96d14a747e143166e370eaa232d7e3cb9231` |
| `tests/oss_parity/harness.py` | `01b9bc7fff7624629c373b3ba67f232d6e582d36188fbd3331e135cbbef67978` |
| `tests/oss_parity/test_oss_direct.py` | `f9d8d53efd36a6c4fd978d15026bc123a150761542585040c7094b26532afcf6` |
| `tests/oss_parity/test_oss_poll.py` | `f983c0ee8983758e7b9c996afa705d57a1a3b7c93d511c4511e9bddd6ad7a7c7` |
| `tests/oss_parity/test_oss_multipart.py` | `5abda87db1c8d0106b5866e79b648b063bb253e9412d8aee1d1bdc6d09ee3afc` |
| `tests/oss_parity/test_oss_resumable.py` | `11ecf154d2e68c6dd7fd7ca17fa2ce59f68f351d66217e8ac8dde58be5acff74` |
| `tests/oss_parity/audit_safety_contract.py` | `ff703f868ce6ef20bf47a7c953379c79e05356dbd3ea5075e1c8d9674139987f` |
| `tests/oss_parity/run_negative_controls.py` | `4b8d19c9bfc1273657716f92a01774a704c01efea822b2c7e342026134e5b641` |
| `evidence/clean_tests.out` | `60327d027bf6facaf323ff36967a99f01869b049e1b78d83e78252be474e08af` |
| `evidence/legacy_safety_contract.out` | `3a8c1fc2d1dd3a3578fd1f19ebe7e5276f244f5e97f27ea419ce937c0c91a536` |
| `evidence/negative_control_results.json` | `9cafe80e00339057f79dedcedb940c3da678afdd0d443354ce67d2fc7245758a` |

## 分母与结果

| 项目 | 用例/控制数 | 通过 | 失败 | 跳过 | 证据 |
| --- | --- | --- | --- | --- | --- |
| 旧版上传链契约（默认 discover） | 39 | 39 | 0 | 0 | `evidence/clean_tests.out` |
| 负对照（干净→注错命中→还原复绿） | 17 | 17 命中 | 0 漏报 | 0 | `evidence/negative_control_results.json` |
| 安全交付要求（显式运行，不计入通过） | 4 | 1 正对照（SAFE-04） | 3 旧版已知风险（SAFE-01..03） | 0 | `evidence/legacy_safety_contract.out` |

- 旧行为/用例总数：本组 39 个旧版契约行为 ID（OSS-01..OSS-39）+ 4 个安全要求 ID（SAFE-OSS-01..04）。
- A 矩阵映射候选：GYP-UP-01/09/10/12/13 的 `client.py` 上传链部分；旧测试相关 `tests/test_transfer_limit.py`（2 条，GYP-UP-09/10 候选）保持未改。GYP-UP-02..08/11 等 web_server 接收/文件夹/并发/清理层未在本组覆盖，标未验。
- 旧测试映射：本组裁判用例 39/39 通过；A 阶段总映射 33 条中与上传相关旧测 2 条仍指向原测试文件，未改判分规则。
- 负对照命中：17/17（`verdict=ALL_CONTROLS_CAUGHT`，每项 `clean.passed=true`、`mutated.assertion_failure=true`、`mutated.expected_fragment_found=true`、`restored.passed=true`）。

## 关键矛盾：旧版实际表现 vs 安全交付要求

- 旧版实测：`code=156` 缺 `data.fileId` 仍返回 `{fileId:null, instant:true}` 并 `completed`（OSS-04）；秒传命中在 poll 确认前提早 `completed`（OSS-05），poll 超时仍已发 `completed`（OSS-06）；flash 非 0 code 被忽略继续上传（OSS-12）；非秒传物理路径不发 `completed`，成功仅由 poll 返回 `data.fileId` 决定（OSS-01/13/15/17）。
- 安全要求（`audit_safety_contract.py`）：SAFE-OSS-01 无 fileId 不得报成功；SAFE-OSS-02 `completed` 不得早于 poll 确认；SAFE-OSS-03 poll 超时不得已发 `completed`；SAFE-OSS-04 物理超时无 `completed`。旧版 3 失败为**已知旧版风险基线**，不是裁判漏报；Rust 必须按安全要求实现，**不得以 completed 事件单独判定成功**。
- 旧版分片续传核实：限速 ≥100KiB 路径是旧版自有顺序分片（init/upload_part/complete/abort），**不实现续传**（无 checkpoint/upload_id 持久化，失败即 abort，重试从头再来）；仅 >50MiB 不限速时委托 `oss2.resumable_upload(num_threads=2)`，普通异常回退整文件 `put_object`，`InterruptedError` 上浮。真实 oss2 的续传/并发/重试能力未验，不能由 fake SDK 推断。

## 差异与阻断

- 无获批变化（本轮未出现需要协调者批准的旧版差异）；上述旧版 quirk 已登记为风险基线，等待协调者/独立复核裁定 Rust 安全修正口径。
- 未实现 Rust 上传模块，未在目标实现上跑本裁判；本组只完成 B 关卡旧版契约与负对照。
- 独立复核人：待协调者安排；裁判未自签整体等价。

## 重跑命令（仓库根目录）

```bash
PYTHONDONTWRITEBYTECODE=1 python -m unittest discover -s tests/oss_parity -p "test_*.py" -v
PYTHONIOENCODING=utf-8 PYTHONDONTWRITEBYTECODE=1 python tests/oss_parity/run_negative_controls.py \
  --json-out tests/oss_parity/evidence/negative_control_results.json
PYTHONDONTWRITEBYTECODE=1 python -m unittest tests.oss_parity.audit_safety_contract -v
```

脱敏证据文件：`evidence/clean_tests.out`、`evidence/legacy_safety_contract.out`、`evidence/negative_control_results.json`（仅假 token/假凭据/回环地址；无真实云响应或凭据）。

## 未验清单（摘要，详见 README.md）

1. 真实 Aliyun oss2/OSS：签名、STS 鉴权、TLS、SDK 重试/退避、真实 checkpoint/断点续传/并发分片、真实分片上限/ETag/错误码未验。
2. >8GiB 的 8MiB part_size 分支未实跑（只验 100KiB..10MiB 为 1MiB 片，公式为源码观察）。
3. >50MiB 真实 SDK 传输字节/续传未验；fake SDK 仅验证旧版调用参数、路径与回退逻辑（文件内容经 fake SDK 读取回环验证 sha256）。
4. 云登录/账号/STS 申请字段与 401 refresh 按分工未验（cachalot）。
5. CLI 非秒传物理上传进程级未跑（CLI-EXT-07 只验秒传/缺文件；CLI 仅做进度文案映射）。
6. web_server `/api/upload` streaming 接收、文件夹上传、并发上限、上传任务取消/清理未验（GYP-UP-01..07/11/13 部分）。
7. 真实限速耗时/并发未验（用确定性 StubRateLimiter 验扣桶/取消；真实 TokenBucket 计时在既有 `tests/test_transfer_limit.py`）。
8. 真实文件系统/信号/断电恢复/POSIX 权限未验；未接触真实 NAS、系统服务、系统信任或远端。
9. fake SDK 与真实 SDK 在取消/异常时的部分发送与并发重试差异未验。
