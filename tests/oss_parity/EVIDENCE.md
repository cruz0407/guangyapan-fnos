# B · OSS 物理上传独立裁判证据（tests/oss_parity/）

## 结论与范围

- 结论：已交付**可复现旧版契约**（39 用例，全绿）+ **24/24 负对照命中并还原复绿**（原 17 + B13 新增 safe 7）+ **安全交付要求与旧版实测分离基线**（SAFE-OSS-01..03 旧版已知失败，SAFE-OSS-04 通过；safe fixture 39/39 + SAFE 4/4）。B13 经批准裁判更新已完成并保留旧 `ea99a05` 记录；不判 Rust 整体、不自签等价、不构成发布授权。
- 范围：基线封存 `a422a06a8f88b00b39f58ba5dd1643ad2b129e35`（v1.2.19）；工作副本 `cunner`（B13 更新提交在 `ea99a052843a0e19ced299f93952ceddd186ba3e` 之后，见 `git log`；旧证据副本 `*_ea99a05.*` 保留）；仅写 `tests/oss_parity/`；未改业务代码、共享夹具、既有测试、真实云、NAS、系统信任或远端；未推送发布；未运行 `deploy_to_nas.py`。
- 读取基线：根 `cli.py` 八子命令、`guangyapan/client.py` 上传链（`upload_file` / `_oss_upload_limited` / `_poll_uploaded_file`）、`hash_utils.py`、`ratelimit.py`。CLI 基线（`cli.py` 八命令公开面与退出码）保留未改，归属 `cachalot/tests/cli_parity/`；本目录不复制/不修改它。
- 分工：云登录/账号/OAuth/短信与 STS 申请（`get_res_center_token` 请求字段/头/401 refresh）留给 cachalot；本组从假云返回 STS 后进入物理上传/156/轮询/取消/回退契约，`tearDown` 断言未出现上传链三端点之外的云路径。

## 版本与环境

| 项 | 值 |
| --- | --- |
| 封存基线 | `a422a06a8f88b00b39f58ba5dd1643ad2b129e35` |
| 原裁判提交 | `ea99a052843a0e19ced299f93952ceddd186ba3e`（保留） |
| 本次更新 | `cunner` 新提交（`git log` `ea99a05` 之后，本地未推送） |
| Python / 平台 | Python 3.12.10 / Windows NT（MINGW64 bash） |
| 真实 oss2 | 本机未安装（`ModuleNotFoundError: No module named 'oss2'`）；全部 OSS 行为经 fake `oss2` + 回环最小 OSS 端点 |
| 隔离 | 每用例独立临时目录；回环 HTTP 假云 + 回环 OSS；`NetworkGuard` 拒绝非回环；假 `time` 记录 sleep；无真实凭据、无 CA/系统信任改动 |

## 本地 SHA256

| 文件 | SHA256 |
| --- | --- |
| `cli.py` | `2122360cc315c063f902fbd6092490e01b84de68d9202e2eda598528b533a2e5` |
| `guangyapan/client.py` | `cb433d27ed6b2b4a410626a8b89e96d14a747e143166e370eaa232d7e3cb9231` |
| `tests/oss_parity/harness.py` | `bbf0e0b94944571f182233a7290214f534b28ed02419ae83a697c971d38438c2` |
| `tests/oss_parity/test_oss_direct.py` | `cf2c86d44698fffcaf0e0b73e1ebd71e01410e20e31ad6056dc6394adabd13e5` |
| `tests/oss_parity/test_oss_poll.py` | `f983c0ee8983758e7b9c996afa705d57a1a3b7c93d511c4511e9bddd6ad7a7c7` |
| `tests/oss_parity/test_oss_multipart.py` | `5abda87db1c8d0106b5866e79b648b063bb253e9412d8aee1d1bdc6d09ee3afc` |
| `tests/oss_parity/test_oss_resumable.py` | `11ecf154d2e68c6dd7fd7ca17fa2ce59f68f351d66217e8ac8dde58be5acff74` |
| `tests/oss_parity/audit_safety_contract.py` | `3f79efe498337230039469aadb1d591e78d2b5b9e70b8d739353e470357f340a` |
| `tests/oss_parity/run_negative_controls.py` | `346241d03f66629c3f6574502afac6c44db46fa9f20610967a3d9953a8a3f860` |
| `evidence/clean_tests.out` | `fbd5af7ba7ee86cd21fe3af1c110cc555787ce1418ed8a135800c4eb534af03d` |
| `evidence/legacy_safety_contract.out` | `3db14d40cce1a819600b994480f4df4db530ca6e6ef736cf0440dfa3730607e8` |
| `evidence/negative_control_results.json` | `bce22f897138219c886245f2091cc1e86476e5a50ece41c7ca91293b68c3ef2c` |
| `evidence/clean_tests_ea99a05.out`（保留旧记录） | `60327d027bf6facaf323ff36967a99f01869b049e1b78d83e78252be474e08af` |
| `evidence/legacy_safety_contract_ea99a05.out`（保留旧记录） | `3a8c1fc2d1dd3a3578fd1f19ebe7e5276f244f5e97f27ea419ce937c0c91a536` |
| `evidence/negative_control_results_ea99a05.json`（保留旧记录） | `9cafe80e00339057f79dedcedb940c3da678afdd0d443354ce67d2fc7245758a` |

## 分母与结果

| 项目 | 用例/控制数 | 通过 | 失败 | 跳过 | 证据 |
| --- | --- | --- | --- | --- | --- |
| 旧版上传链契约（默认 discover） | 39 | 39 | 0 | 0 | `evidence/clean_tests.out` |
| 负对照（干净→注错命中→还原复绿） | 24 | 24 命中（原 17 + B13 safe 7） | 0 漏报 | 0 | `evidence/negative_control_results.json` |
| 临时 safe fixture（仅本地一次性副本 39+4 验证，非 Rust 全量） | 43 | 43 | 0 | 0 | 本次 B13 复核记录（临时目录，不改仓库） |
| 安全交付要求（显式运行，不计入通过） | 4 | 1 正对照（SAFE-04） | 3 旧版已知风险（SAFE-01..03） | 0 | `evidence/legacy_safety_contract.out` |

- 旧行为/用例总数：本组 39 个旧版契约行为 ID（OSS-01..OSS-39）+ 4 个安全要求 ID（SAFE-OSS-01..04）。
- A 矩阵映射候选：GYP-UP-01/09/10/12/13 的 `client.py` 上传链部分；旧测试相关 `tests/test_transfer_limit.py`（2 条，GYP-UP-09/10 候选）保持未改。GYP-UP-02..08/11 等 web_server 接收/文件夹/并发/清理层未在本组覆盖，标未验。
- 旧测试映射：本组裁判用例 39/39 通过；A 阶段总映射 33 条中与上传相关旧测 2 条仍指向原测试文件，未改判分规则。
- 负对照命中：24/24（`verdict=ALL_CONTROLS_CAUGHT`，每项 `clean.passed=true`、`mutated.assertion_failure=true`、`mutated.expected_fragment_found=true`、`restored.passed=true`）。旧版默认模式 17/17 不变，新增 safe 模式 7/7（NC-SAFE-01..07）。

## 关键矛盾：旧版实际表现 vs 安全交付要求

- 旧版实测：`code=156` 缺 `data.fileId` 仍返回 `{fileId:null, instant:true}` 并 `completed`（OSS-04）；秒传命中在 poll 确认前提早 `completed`（OSS-05），poll 超时仍已发 `completed`（OSS-06）；flash 非 0 code 被忽略继续上传（OSS-12）；非秒传物理路径不发 `completed`，成功仅由 poll 返回 `data.fileId` 决定（OSS-01/13/15/17）。
- 安全要求（`audit_safety_contract.py`）：SAFE-OSS-01 无 fileId 不得报成功；SAFE-OSS-02 `completed` 不得早于 poll 确认；SAFE-OSS-03 poll 超时不得已发 `completed`；SAFE-OSS-04 物理超时无 `completed`。旧版 3 失败为**已知旧版风险基线**，不是裁判漏报；Rust 必须按安全要求实现，**不得以 completed 事件单独判定成功**。
- 旧版分片续传核实：限速 ≥100KiB 路径是旧版自有顺序分片（init/upload_part/complete/abort），**不实现续传**（无 checkpoint/upload_id 持久化，失败即 abort，重试从头再来）；仅 >50MiB 不限速时委托 `oss2.resumable_upload(num_threads=2)`，普通异常回退整文件 `put_object`，`InterruptedError` 上浮。真实 oss2 的续传/并发/重试能力未验，不能由 fake SDK 推断。

## B13 复核 P0-C `coho` `1bfbfc8` 与裁判更新（经批准）

- 只读复核对象：`coho` HEAD `1bfbfc866ef76a412972fbac89e2cf19e280a0b7`（仅 `src/upload`）；`coho` 工作树干净；未改 P0-C 代码/其他工作区。独立探针：把 `coho/src/{hash,upload}` 只读复制到系统临时 crate `AppData/Local/Temp/b13_upload_review_0t_e25rc`，`cargo test --offline --lib upload` **4/4 通过**；临时只读探针复现关键行为与请求记录（token_args name/parent/size/md5、flash args taskId/gcid/cid、poll taskId、147 重试、取消文案、OSS-12 继续物理路径）。
- 逐项独立最小证据与分类（对应 P0-C 报 33/39 旧契约、3/4 安全）：
  - **OSS-04 / SAFE-01（LEGACY-DEFECT / 已批准安全差异）**：Rust 返回 `Err(Invalid("156 fileId"))`（显示 `invalid response at 156 fileId`），仅调用 token，事件仅 `hashing+hash_ready`，无 `completed`；不满足旧版「缺 fileId 仍 `{fileId:null,instant:true}`+completed」。Rust 行为正确，不要求复刻旧缺陷；旧 OSS-04 默认仍记录旧版 quirk，safe 模式 + 更新后的 SAFE-01 接受明确 Err 或带真 fileId 的成功，并硬断言拒绝时无 `completed`、无 flash/OSS/poll。
  - **OSS-05（LEGACY-DEFECT / SAFE-OSS-02）**：Rust 顺序 `token→flash→poll`；poll 调用瞬间事件只有 `hashing+hash_ready`，`completed` 在 poll 返回 fileId 后才发出。Rust 行为正确；默认旧测试保留旧版「提前 completed」记录，safe 模式硬断言 poll 前无 `completed`。
  - **OSS-06（LEGACY-DEFECT / SAFE-OSS-03）**：Rust `wait/poll` 各 30 次后返回 `Timed out polling upload completion for task task-1`，事件全程只有 `hashing+hash_ready`，无 `completed`。Rust 行为正确；safe 模式硬断言超时无 `completed`。
  - **OSS-07（可修文案差异，Rust 侧）**：Rust token code1 或缺失 taskId 均返回 `invalid response at token`（只调 token、停在 hash_ready）；旧契约要求 `Failed to get upload token:` 前缀与 cloud `msg`（如 `token denied`）。Rust 侧应保留 sanitized `code/msg`（绝不含整包信封/STS 凭据）并匹配旧前缀；裁决：不降低旧前缀断言，作为 P0-C 修复项。
  - **OSS-14（可修文案差异，Rust 侧）**：Rust poll code148 返回 `Upload verification failed with code 148`（wait=1、poll=1，不重试）；旧契约要求 `Upload verification failed with code 148: verify failed`。Rust 侧应保留 sanitized `msg` 拼入旧文案；裁判不变，作为 P0-C 修复项。
  - **OSS-09（环境相关差异归一化，经批准）**：Rust provider=1 无 physical 返回 `physical transport not configured`（仅 token+flash，不 poll、不传字节）；旧版依赖 Python `oss2` 精确 pip 安装提示。safe 模式允许环境错误文案归一化（需含 oss2/SDK/storage/transport/physical/对象存储/未配置/missing 迹象），仍硬断言非成功、不 poll、不传字节、无 completed；不伪造 pip 文案。
- 经批准裁判更新（仅 `tests/oss_parity/`，保留 `ea99a05` 旧记录）：新增 `OSS_PARITY_SAFE_DELIVERY=1`；OSS-04/05/06 在 safe 模式改断安全行为；OSS-09 safe 模式按上述归一化；OSS-07/14 断言保持；SAFE-01 更新为接受明确 Err 或真 fileId 成功、拒绝时断言无 completed；新增 `NC-SAFE-01..07` 注错还原对照。
- 重跑结果（更新后）：默认旧版契约 39/39 通过；旧版安全基线 4 条中 3 条已知失败（SAFE-01 文案更新后仍失败，SAFE-04 通过）；负对照 24/24 命中；临时 safe fixture（一次性副本叠加批准安全行为）39/39 + SAFE 4/4 全绿。旧 `ea99a05` 证据副本 `*_ea99a05.*` 保留未改。
- 给 P0-C 修复项：① OSS-07 token 拒绝错误保留 sanitized `code/msg` 与 `Failed to get upload token:` 前缀；② OSS-14 poll 非 0 错误保留 sanitized `msg` 并输出 `Upload verification failed with code <c>: <msg>`；其余 OSS-04/05/06/SAFE-01/OSS-09 无需复刻旧缺陷/pip 文案，但 Rust 集成 CLI 时应保证非成功提示可操作且不泄露凭据。
- 未验（B13）：未改/未运行 P0-C 临时适配器全量组合（其报告作为背景，本组只跑独立临时 crate 探针与 safe fixture）；Rust OSS-07/14 修复待 P0-C 落地后以 `OSS_PARITY_SAFE_DELIVERY=1` 重跑；真实 SDK/OSS/CLI/web 集成、并发、真实限速与 8GiB 分片公式仍按 README 未验清单保留。

## 差异与阻断

- 无获批变化（本轮未出现需要协调者批准的旧版差异）；上述旧版 quirk 已登记为风险基线，等待协调者/独立复核裁定 Rust 安全修正口径。
- 未在 cunner 内实现/运行 Rust 上传模块；本组只完成 B 关卡旧版契约、approved safe 断言与负对照；P0-C Rust 侧 OSS-07/14 文案修复与真实适配器全量重跑待定。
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
10. B13：未改 P0-C `coho`/`src/upload`；未在 cunner 实跑 P0-C 临时适配器；仅临时隔离 crate 探针 + safe fixture 验证裁判更新；Rust OSS-07/14 修复尚未回归。
11. B13：Rust 适配器全量 `OSS_PARITY_SAFE_DELIVERY=1` 结果需 P0-C 修复后重跑；其他真实环境/并发/限速/真实 SDK 项继续未验。
