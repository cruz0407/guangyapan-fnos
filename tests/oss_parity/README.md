# OSS 物理上传独立裁判（tests/oss_parity/）

边界：基线封存 `a422a06a8f88b00b39f58ba5dd1643ad2b129e35`（v1.2.19）；工作副本 `cunner`（B13 裁判更新在 `ea99a05` 之后，旧记录与证据副本保留）；**仅写 `tests/oss_parity/`**；未改业务代码、共享夹具、既有测试、真实云、NAS、系统信任或远端；未推送发布；未运行 `deploy_to_nas.py`。

已读根 `cli.py` 八个子命令（server/list/download/magnet/torrent/tasks/upload/mkdir）与 `guangyapan/client.py` 上传链（`upload_file` → `_oss_upload_limited` → `_poll_uploaded_file`）。本组只判 `client.py` 上传链的旧版契约；CLI 的 `upload` 子命令只做阶段文案映射，物理上传内部没有独立分支，CLI 级上传成功/失败路径由 `cachalot/tests/cli_parity`（CLI-EXT-07 秒传与缺文件）负责，本组不重叠。

与 `cachalot` 的分工：**不测试云登录/短信/OAuth/账号接口，不测试 STS 申请（`get_res_center_token`）的请求字段、头与 401 refresh**。回环假云只实现上传链消费的三个端点（token / flash check / poll），`tearDown` 断言任何其它云路径都没有被调用；配置里 `refresh_token` 为空，`ACCOUNT_BASE` 指向不可达回环端口。用例从“取得 STS 响应之后”的物理上传字节、进度、失败/取消、156/轮询、重试/回退与完成条件开始。

## 运行（仓库根目录）

```bash
# 旧版契约全量（39 用例，默认 discover 只跑 test_*.py）
PYTHONDONTWRITEBYTECODE=1 python -m unittest discover -s tests/oss_parity -p "test_*.py" -v

# 负对照：干净→注错命中→还原复绿（只改系统临时目录的一次性 guangyapan/ 副本）
PYTHONIOENCODING=utf-8 PYTHONDONTWRITEBYTECODE=1 python tests/oss_parity/run_negative_controls.py \
  --json-out tests/oss_parity/evidence/negative_control_results.json

# 安全交付要求（显式运行；旧版已知失败基线，不计为通过）
PYTHONDONTWRITEBYTECODE=1 python -m unittest tests.oss_parity.audit_safety_contract -v

# Rust 安全交付目标（配合外部只读适配器/一次性副本；默认不设保持旧版契约）
OSS_PARITY_SAFE_DELIVERY=1 PYTHONDONTWRITEBYTECODE=1 python -m unittest discover -s tests/oss_parity -p "test_*.py" -v
OSS_PARITY_SAFE_DELIVERY=1 PYTHONDONTWRITEBYTECODE=1 python -m unittest tests.oss_parity.audit_safety_contract -v
```

被测模块可重定向到一次性副本：`OSS_PARITY_MODULE_ROOT=<含 guangyapan/ 的目录>`。负对照只用该机制，断言、期望、输入与仓库源码均不改。

旧 `ea99a05` 记录保留：原证据副本 `evidence/*_ea99a05.*` 与新证据并存；默认（不设环境变量）仍是旧版契约，`OSS_PARITY_SAFE_DELIVERY=1` 时 OSS-04/05/06 切到已批准安全交付断言（见下“B13 裁判更新”）。

## 隔离与替身（明确区分模拟 SDK 与真实 OSS）

- 每个用例独立临时目录；合成文件按 1 MiB 单元递变，字节可逐字节比对，50 MiB+ 用例只存哈希/大小。
- 假凭据固定值：`AK-OSS-PARITY-FAKE` / `SK-OSS-PARITY-FAKE-SECRET` / `STS-OSS-PARITY-FAKE-TOKEN`，无任何真实录制。
- 回环假云（`http://127.0.0.1:<随机端口>`，仅 HTTP，不生成 CA、不改系统信任/`SSL_CERT_FILE`）：客户端实例的 `API_BASE` 指向回环地址，走真实 `urllib` 请求/响应序列化。
- 回环最小 OSS 端点（PUT object、`?uploads`、`?partNumber/uploadId`、complete XML、DELETE abort）+ 注入的 fake `oss2` 模块（`FakeOss2Controller`）。fake SDK 用 fake STS 凭据把对象/分片经回环 HTTP 发送，并记录调用顺序、参数、进度回调、PartInfo 与 abort。
- `NetworkGuard` 拦截并记录任何非回环 `connect()`；客户端模块的 `time` 被替换为假时钟，轮询的 `sleep(1)` 被记录但不真实等待。
- **fake `oss2` 能证明的是**：旧版上传链传给 oss2 API 面的实参、分支选择、字节/分片顺序、ETag 传递、回调/取消/abort 与回退行为；**不能证明**真实阿里云 oss2/OSS 行为（签名、TLS、SDK 内部重试/退避、`resumable_upload` 的 checkpoint/并发续传、真实分片上限与错误码），详见“未验”。

## 行为矩阵（裁判用例 ID 与行为 ID）

| 行为ID | 旧版位置 | 前置与触发 | 可观察结果 / 禁止副作用 | 裁判用例 | 旧版结果 | A 映射候选 |
| --- | --- | --- | --- | --- | --- | --- |
| OSS-01 | `client.py:1227-1266,1332` | provider=1、非秒传、≤50MiB、无限速 | token→flash→poll 顺序；put_object 一次；回环 OSS 收到精确合成字节；进度 `hashing/hash_ready/uploading*4/verifying`（无 `completed`）；结果=poll data | `test_OSS_01...` | 通过 | GYP-UP-01/10/12 |
| OSS-02 | 同上 | 0 字节文件 | put_object 空对象；无 hashing/uploading 百分比；仅 `hash_ready,verifying` | `test_OSS_02...` | 通过 | GYP-UP-01/10 |
| OSS-03 | `client.py:1197-1200` | token `code=156` 带 fileId | 直接返回 `{fileId, instant:true}`；不发 flash/OSS/poll；进度 `completed` 100 instant | `test_OSS_03...` | 通过 | GYP-UP-01 |
| OSS-04 | 同上 | token `code=156` 无 data.fileId | 默认旧版：仍返回 `{fileId:null, instant:true}` 并 `completed`（LEGACY-DEFECT，见 SAFE-OSS-01）；`OSS_PARITY_SAFE_DELIVERY=1`：必须拒绝且无 `completed`/无 OSS/poll | `test_OSS_04...`（safe 分支另见 NC-SAFE-01/04/05） | 旧版契约通过；安全分支为获批差异 | GYP-UP-01 |
| OSS-05 | `client.py:1217-1220` | `canFlashUpload=true` | 默认旧版：轮询确认前先发 `completed`（LEGACY-DEFECT/SAFE-OSS-02）；`OSS_PARITY_SAFE_DELIVERY=1`：poll 调用瞬间不得有 `completed`，确认后才允许 | `test_OSS_05...` | 旧版契约通过；safe 分支为获批差异 | GYP-UP-12 |
| OSS-06 | `client.py:1219,1332` | 秒传命中但 poll 30 次无 fileId | 默认旧版：抛 TimeoutError 但此前已发 `completed`（LEGACY-DEFECT/SAFE-OSS-03）；`OSS_PARITY_SAFE_DELIVERY=1`：30 次后 TimeoutError 且全程无 `completed` | `test_OSS_06...` | 旧版契约通过；safe 分支为获批差异 | GYP-UP-12 |
| OSS-07 | `client.py:1202-1204` | token 响应缺 taskId/code!=0 | RuntimeError 含 `Failed to get upload token:` 与 cloud `msg`；停在 token（B13：Rust 侧待修文案，裁判前缀断言不降） | `test_OSS_07...` | 旧版通过；Rust 待修 | GYP-UP-01 |
| OSS-08 | `client.py:1226-1271` | 非秒传 provider!=1（0） | `NotImplementedError("Unsupported storage provider: 0")`；不 import oss2、不 poll | `test_OSS_08...` | 通过 | GYP-UP-01/10 |
| OSS-09 | `client.py:1229,1268-1269` | oss2/物理传输不可用 | 默认旧版：精确中文安装提示；`OSS_PARITY_SAFE_DELIVERY=1`：允许环境错误文案归一化但必须非成功、不 poll、不传字节、无 `completed`，不伪造 pip 文案 | `test_OSS_09...` | 旧版通过；safe 分支为获批环境差异 | GYP-UP-10 |
| OSS-10 | `client.py:1165` | 本地文件不存在 | FileNotFoundError；零云请求、零进度、零 OSS | `test_OSS_10...` | 通过 | GYP-UP-01 |
| OSS-11 | `client.py:1167-1168` | 入口预取消 cancel_event 已置 | `InterruptedError("上传任务已取消")`；零云/进度/OSS | `test_OSS_11...` | 通过 | GYP-UP-13 |
| OSS-12 | `client.py:1215-1217` | flash check 返回 code=500/data={} | 旧版不检查 code，继续走 OSS 并 poll 成功（记录基线） | `test_OSS_12...` | 通过 | GYP-UP-01 |
| OSS-13 | `client.py:1332-1345` | poll 依次 147、code0 data{}、fileId | 重试至真值 fileId；3 次 sleep(1)；verifying 一次 | `test_OSS_13...` | 通过 | GYP-UP-12 |
| OSS-14 | 同上 | poll code=148 | RuntimeError `Upload verification failed with code 148: ...`；不重试；此前 OSS 字节已传 | `test_OSS_14...` | 通过 | GYP-UP-12 |
| OSS-15 | 同上 | poll 30 次 code0 data{} | TimeoutError 指定 task；30 次请求/30 次 sleep(1)；无 completed | `test_OSS_15...` | 通过 | GYP-UP-12 |
| OSS-16 | 同上 | 首个 poll 返回 147 时置 cancel_event | 下一轮开头抛 InterruptedError；不再发第二次 poll；已传 OSS 对象保留 | `test_OSS_16...` | 通过 | GYP-UP-12/13 |
| OSS-17 | `client.py:1339` | fileId 为 `""`/`None` 两次后真值 | 空/None 不算完成，继续轮询到真值 fileId | `test_OSS_17...` | 通过 | GYP-UP-12 |
| OSS-18 | `client.py:1206` | token 响应时置 cancel_event | 抛 InterruptedError；仅 token 调用；无 flash/OSS/poll | `test_OSS_18...` | 通过 | GYP-UP-13 |
| OSS-19 | `client.py:1222` | flash 响应时置 cancel_event | 抛 InterruptedError；仅 token+flash；无 OSS/poll | `test_OSS_19...` | 通过 | GYP-UP-13 |
| OSS-20 | `client.py:1279-1330` | 限速 active、2MiB+123 | 自有分片 init→part1/2/3(1MiB,1MiB,123)→complete；每片先 consume；PartInfo 序号/大小/ETag 一致；进度 49/99/100→verifying；回环字节逐字节相等 | `test_OSS_20...` | 通过 | GYP-UP-09 |
| OSS-21 | `client.py:1242-1243` | 100KiB-1 / 100KiB / inactive limiter | `<100KiB` 或 inactive 走 put_object；恰 100KiB active 走 1 片 multipart | `test_OSS_21...` | 通过 | GYP-UP-09/10 |
| OSS-22 | `client.py:1317,1325-1330` | part2 upload_part 抛错 | 原错误上浮；调用 abort(upload_id)；不 complete、不生成对象、不 poll；进度停在 part1 后 | `test_OSS_22...` | 通过 | GYP-UP-09 |
| OSS-23 | 同上 | complete 抛错 | 原错误上浮；finally 仍 abort；无对象；不 poll | `test_OSS_23...` | 通过 | GYP-UP-09 |
| OSS-24 | `client.py:1327-1330` | part 失败且 abort 也抛错 | abort 异常被吞，原始 part 错误上浮；不发布对象 | `test_OSS_24...` | 通过 | GYP-UP-09 |
| OSS-25 | `client.py:1308-1316` | part1 后置 cancel_event | 下一轮/进度回调抛 InterruptedError；abort(upload_id)；不再传后续片；不 complete；不 emit uploading（取消在进度回调前置位） | `test_OSS_25...` | 通过 | GYP-UP-09/13 |
| OSS-26 | `client.py:1313-1314` | limiter.consume 返回 False（并置取消） | 抛 InterruptedError；未调用 upload_part；abort(upload_id) | `test_OSS_26...` | 通过 | GYP-UP-09/13 |
| OSS-27 | `client.py:1301-1302` | init_multipart_upload 抛错 | 原错误上浮；无 upload_id 故不 abort；不 consume 令牌桶 | `test_OSS_27...` | 通过 | GYP-UP-09 |
| OSS-28 | `client.py:1296` | 限速 active、10MiB | part_size 仍为 1MiB 下限→10 片；每片扣桶；进度 10..100；组装 sha256 一致 | `test_OSS_28...` | 通过 | GYP-UP-09 |
| OSS-29 | `client.py:1243,1289` | 0 字节且 limiter active | 公共入口因 <100KiB 走 put_object（`_oss_upload_limited` 的 `<=0` 分支在公共入口不可达）；对象 size 0 | `test_OSS_29...` | 通过 | GYP-UP-09/10 |
| OSS-30 | `client.py:1254-1256` | >50MiB 不传限速 | 调 `oss2.resumable_upload(key, file_path, progress_callback, num_threads=2)`；不调 put_object；回环对象 sha256 一致；进度末 100→verifying | `test_OSS_30...` | 通过 | GYP-UP-10 |
| OSS-31 | `client.py:1257-1263` | >50MiB resumable 抛普通异常 | 回退一次全量 put_object 成功并继续 poll；全文件字节一致；进度累计到 100 | `test_OSS_31...` | 通过 | GYP-UP-10 |
| OSS-32 | 同上 | resumable 抛 InterruptedError | 原样上浮；不回退 put_object；不传 OSS 字节；不 poll | `test_OSS_32...` | 通过 | GYP-UP-10/13 |
| OSS-33 | `client.py:1259-1261` | resumable 抛普通异常且 cancel_event 已置 | 转抛 InterruptedError；不回退；不 poll | `test_OSS_33...` | 通过 | GYP-UP-10/13 |
| OSS-34 | `client.py:1254` | 恰好 50MiB | 阈值严格 `>`，走 put_object，不调 resumable | `test_OSS_34...` | 通过 | GYP-UP-10 |
| OSS-35 | `client.py:1256,1235-1237` | resumable 进度回调内置 cancel | InterruptedError 上浮；不回退 put_object；已出现 1 个 uploading 事件；无 OSS 字节 | `test_OSS_35...` | 通过 | GYP-UP-10/13 |
| OSS-36 | `client.py:1235-1237` | put_object 首次进度后置 cancel | 下一次进度回调抛 InterruptedError；不回环 OSS PUT；不 poll；进度停在首个 25% uploading | `test_OSS_36...` | 通过 | GYP-UP-13 |
| OSS-37 | `client.py:1266` | put_object 抛异常 | 异常原样上浮；不 verifying、不 poll、无 OSS 对象 | `test_OSS_37...` | 通过 | GYP-UP-10 |
| OSS-38 | `client.py:1232` | token 无 `fullEndPoint` | Bucket endpoint 退化为 `https://<bucket>.<endPoint>`；fake SDK 仍经回环传输（仅证明构造参数） | `test_OSS_38...` | 通过 | GYP-UP-10 |
| OSS-39 | `client.py:1167` | ToggleEvent 第 1 次 is_set 即真 | 入口取消只检查 1 次即中断；零云/OSS | `test_OSS_39...` | 通过 | GYP-UP-13 |

## 旧版是否实际分片续传（结论）

- **限速且 ≥100KiB**：旧版自己顺序分片（`init_multipart_upload` → 每片 `rate_limiter.consume` → `upload_part` → `complete_multipart_upload`；任何异常/取消 `finally` abort）。**这不是续传**：没有 checkpoint/本地状态、不持久化 upload_id/已传分片；失败/取消即 abort，调用方重试会重新哈希、重新申请 token、从第 1 片重传。
- **不限速且 >50MiB**：委托 `oss2.resumable_upload(..., num_threads=2)`；普通异常回退整文件 `put_object`；`InterruptedError` 直接上浮。是否真正断点续传、并发与 SDK 内部重试属于**真实 oss2 能力，未验**。
- **其余（≤50MiB，或限速但 <100KiB / limiter inactive）**：单次 `put_object` 整文件。
- `part_size = max(1MiB, min(8MiB, ceil(file_size/1000)))` 源码公式；实测覆盖 100KiB..10MiB 均为 1MiB 片，>8GiB 才升到 8MiB 的分支未实跑（未验）。

## 旧版实际表现 vs 安全交付要求（不得以 completed 事件单独判定成功）

旧版实测（可复跑）：

- `code=156` 且缺 `data.fileId` 时返回 `{fileId: null, instant: true}` 并上报 `completed`（OSS-04）；
- 秒传命中在 poll 确认 fileId **之前**就先发 `completed`（OSS-05），poll 超时失败时也早已发过 `completed`（OSS-06）；
- flash check 返回非 0 code 时旧版忽略并继续上传（OSS-12）；
- 非秒传物理路径反而**不**发 `completed` 事件，仅以 poll 返回 `data.fileId` 作为成功结果（OSS-01/13/15/17）。

安全交付要求（`tests/oss_parity/audit_safety_contract.py`，显式运行；旧版基线 3 失败 1 通过，**不计入通过数**）：

- SAFE-OSS-01：`code=156` 无 fileId 不得报告成功；
- SAFE-OSS-02：`completed` 不得早于 poll 确认 fileId；
- SAFE-OSS-03：flash poll 超时不得已经发出 `completed`/成功；
- SAFE-OSS-04（旧版正对照通过）：物理上传 poll 超时抛 TimeoutError 且无 `completed` 成功事件。

Rust 交付必须满足 SAFE-OSS-01..04，成功判定只能依据 poll 确认的 fileId/任务终态，不能只看 `completed` 事件、hash 完成或 OSS 字节已发出。旧版上述 quirk 只作为可复现基线，不自动等于获批变化。

## 负对照（24/24 命中：原 17 + B13 新增 safe 7；`evidence/negative_control_results.json`）

每个对照只复制 `guangyapan/` 到系统临时目录并注入 1 处可观察错误；断言/期望/输入/仓库源码不改。步骤：干净副本通过 → 注错副本对应 AssertionError 命中 → 还原干净副本通过。

| 对照ID | 类别 | 注入错误（一次性副本 `client.py`） | 命中断言 | 结果 |
| --- | --- | --- | --- | --- |
| NC-OSS-01 | 真实字节/漏传 | 非秒传 put_object 只传 size-1 字节 | `OSS-01: put_object size mismatch` | 命中/还原复绿 |
| NC-OSS-02 | 分片截断 | 每片 upload_part 少 1 字节 | `OSS-20: 2MiB+123 must split into 1MiB/1MiB/123 byte parts` | 命中/还原复绿 |
| NC-OSS-03 | 分片顺序 | part_number 步长 2（1,3,5） | `OSS-20: part numbers must be sequential from 1` | 命中/还原复绿 |
| NC-OSS-04 | PartInfo/ETag 列表顺序 | complete 收到逆序 PartInfo | `OSS-20: complete must pass PartInfo list with part_number/etag/size` | 命中/还原复绿 |
| NC-OSS-05 | PartInfo 元数据 | PartInfo.size 置 0 | `OSS-20: PartInfo sizes must match each uploaded part` | 命中/还原复绿 |
| NC-OSS-06 | 失败后 abort | 去掉 abort_multipart_upload 调用 | `OSS-22: part 2 failure must abort the multipart upload without completing` | 命中/还原复绿 |
| NC-OSS-07 | 取消后 abort | 去掉 abort_multipart_upload 调用 | `OSS-25: cancel after part 1 must abort before part 2 and never complete` | 命中/还原复绿 |
| NC-OSS-08 | 取消检测 | oss_progress 忽略 cancel_event（延后到轮询前才取消并已发完整 PUT） | `OSS-36: cancelled upload must not send a completed OSS PUT through the fake SDK` | 命中/还原复绿 |
| NC-OSS-09 | 轮询超时误报成功 | TimeoutError 改为返回 fake fileId 成功 | `TimeoutError not raised` | 命中/还原复绿 |
| NC-OSS-10 | 156 缺 fileId | 缺 fileId 时伪造 fallback-file-id | `OSS-04: legacy code 156 without data.fileId still returns instant with fileId None` | 命中/还原复绿 |
| NC-OSS-11 | 限速阈值 | `>=100KiB` 改 `>100KiB` | `OSS-21: exactly 100KiB with active limiter must use multipart with one part` | 命中/还原复绿 |
| NC-OSS-12 | 限速扣桶 | 跳过 rate_limiter.consume | `OSS-20: every part must pay the rate limiter before upload_part` | 命中/还原复绿 |
| NC-OSS-13 | 大文件回退漏字节 | >50MiB 回退 put_object 传空字节 | `OSS-31: fallback put_object must send full file size` | 命中/还原复绿 |
| NC-OSS-14 | 进度字段 | verifying 百分比 99→100 | `OSS-01: verifying progress must be percent 99` | 命中/还原复绿 |
| NC-OSS-15 | 缺 SDK 文案 | 缺 oss2 的 RuntimeError 文案漂移 | `OSS-09: missing oss2 must raise the exact legacy install-hint RuntimeError` | 命中/还原复绿 |
| NC-OSS-16 | 秒传提前 completed | 秒传分支不发 completed | `OSS-05: legacy emits completed before the poll confirms fileId` | 命中/还原复绿 |
| NC-OSS-17 | 147 待完成误报完成 | code=147 直接返回 fake fileId | `OSS-13: poll must retry code 147 and missing fileId until fileId appears` | 命中/还原复绿 |
| NC-SAFE-01 | safe 156 缺 fileId | 一次性 safe 副本移除 156 缺 ID 拒绝守卫（回旧版成功+completed） | `OSS-04: safe delivery must not return success for 156 without fileId` | 命中/还原复绿 |
| NC-SAFE-02 | safe 秒传提前 completed | safe 副本把秒传 completed 挪回 poll 前 | `OSS-05: safe delivery must not emit completed before poll confirms fileId` | 命中/还原复绿 |
| NC-SAFE-03 | safe 超时提前 completed | safe 副本在 poll 超时前先发 completed | `OSS-06: safe delivery timeout must not have emitted completed` | 命中/还原复绿 |
| NC-SAFE-04 | SAFE-01 缺 ID 成功 | safe 副本移除 156 缺 ID 守卫 | `SAFE-OSS-01: code 156 without data.fileId must not report success without a fileId` | 命中/还原复绿 |
| NC-SAFE-05 | SAFE-01 拒绝时 completed | safe 副本拒绝前先发 completed | `SAFE-OSS-01: rejected 156 must not emit completed` | 命中/还原复绿 |
| NC-SAFE-06 | safe 缺传输仍 poll | safe 副本吞 ImportError 继续 poll 成功 | `OSS-09: missing OSS transport must not report success` | 命中/还原复绿 |
| NC-SAFE-07 | safe 错误文案失真 | safe 副本缺传输错误改为无关 `boom` | `OSS-09: error must indicate missing OSS transport/SDK` | 命中/还原复绿 |

## 可复用契约（Rust 接入）

- 输入：`upload_file(file_path, parent_id, custom_name, progress_callback, cancel_event, rate_limiter)`；合成文件真实字节；token 响应字段 `taskId/provider/creds{accessKeyID,secretAccessKey,sessionToken}/bucketName/endPoint/fullEndPoint/objectPath`；`provider==1` 才进入 OSS；`code==156` 即完成响应（但安全要求还需 `data.fileId`）。
- 分支：限速 `rate_limiter.active` 且 `file_size >= 100*1024` → 顺序分片；否则 `file_size > 50*1024*1024` → resumable 委托，普通异常回退整文件 put_object；否则整文件 put_object；endpoint 取 `fullEndPoint` 否则 `https://<bucket>.<endPoint>`；`is_cname=True`。
- 进度事件（dict，仅这些键被消费）：
  - `hashing`：`{stage, percent=int(hashed/total*15), file, hashed, total}`（总大小 0 不产事件；大文件按 16MiB 或末尾回调）
  - `hash_ready`：`{stage, percent:15, file}`
  - `uploading`：`{stage, percent=int(uploaded/total*100), file, uploaded, total}`
  - `verifying`：`{stage, percent:99, file}`（仅非秒传物理路径）
  - `completed`：`{stage, percent:100, file, instant:true}`（旧版仅 156/秒传命中发出；Rust 安全要求见上，不得据此单独判成功）
- 结果/错误：物理上传成功返回 poll 的 `data` 字典（需 `data.fileId` 为真值）；`code=156` 旧版返回 `{fileId: data.get("fileId"), instant:true}`；404 本地缺文件 `FileNotFoundError`；取消 `InterruptedError("上传任务已取消")`；provider 非 1 `NotImplementedError("Unsupported storage provider: <p>")`；缺 oss2 上述精确 RuntimeError；token 缺 taskId `RuntimeError("Failed to get upload token: ...")`；poll 非 0/非 147 `RuntimeError("Upload verification failed with code <c>: <msg>")`；poll 30 次超时 `TimeoutError("Timed out polling upload completion for task <taskId>")`。
- 轮询：每次先检查取消再 `sleep(1)` 再 POST `get_info_by_task_id`；`code==147` 或 `data` 无真值 `fileId` 继续；最多 30 次；`data.fileId` 真值即返回 `data`。
- 分片：`part_size=max(1MiB, min(8MiB, ceil(file_size/1000)))`；每片先 `rate_limiter.consume(len(data), is_cancelled)`，再 `upload_part`，PartInfo(part_number, etag, size=len(data))；complete 传按序 PartInfo；任何错误/取消 finally abort(upload_id)，abort 自身异常吞掉。

## B13 裁判更新（经协调者批准；旧 ea99a05 记录保留）

- 分类（只读复核 P0-C `coho` `1bfbfc8`，临时隔离 crate 独立复现）：
  - **LEGACY-DEFECT / 已批准安全差异**：OSS-04（`156` 缺 fileId 旧版仍 instant）、OSS-05/OSS-06（秒传提前 `completed` 与超时仍已 completed）、SAFE-OSS-01 旧断言只接受 dict 不接受明确 Err。Rust 行为正确，不要求复刻旧缺陷；默认旧版契约仍保留原行为断言（旧记录/注错不变），`OSS_PARITY_SAFE_DELIVERY=1` 时切到硬安全断言。
  - **可修文案差异（Rust 侧，P0-C 修复项）**：OSS-07 旧前缀 `Failed to get upload token:` 与 sanitized cloud `msg`（如 `token denied`）不得丢；OSS-14 需 `Upload verification failed with code 148: verify failed` 保留 cloud `msg`。不得输出整包信封/STS 凭据；裁判旧前缀断言不降低。
  - **环境相关差异归一化**：OSS-09 Rust 无 Python `oss2`/pip 环境，允许错误文案归一化为物理传输/OSS 组件未配置类提示；仍硬断言非成功、仅 token+flash、不 poll、不传字节、无 `completed`，不伪造 pip 文案。
- 新增对照 `NC-SAFE-01..07` 证明 safe 分支与 SAFE-01 接受拒绝/拒绝时断言无 `completed` 均能抓错并还原复绿；原 17 对照默认旧版全部保持命中（合计 24/24）。
- 旧记录：提交 `ea99a05` 与 `evidence/*_ea99a05.*` 保留；本次更新单独提交新 SHA，不重写历史、未推送。
- 给 P0-C 的修复项：`UploadError` 的 token 拒绝路径补 sanitized `code/msg` 与旧前缀；`Verification` 保留 `msg` 并拼成旧版文案；其余 OSS-04/05/06/SAFE-01/OSS-09 为已批准安全/环境差异，Rust 侧无需复刻旧缺陷或 pip 文案（集成 CLI 时保证可操作提示）。

## 未验 / 缺口

1. **真实 Aliyun oss2/OSS 未验**：签名/STS 鉴权、TLS、SDK 内部重试与退避、`resumable_upload` 的真实 checkpoint/断点续传/并发分片、真实分片数量上限与错误码/ETag 规则均未验证；本组全部 OSS 行为经 fake `oss2` + 回环最小 OSS 端点观测。
2. **>8GiB 的 part_size=8MiB 分支未实跑**（仅源码公式与 ≤10MiB 的 1MiB 片实测）。
3. **真实断点续传**：旧版自有代码不实现续传；仅 >50MiB 委托 SDK，未用真实 oss2 验证续传/重试是否有效。
4. **>50MiB 字节**：fake SDK 读取真实合成文件经回环验证 sha256；真实 SDK 的分片传输字节未验。
5. **云登录/账号/STS 申请/401 refresh**：按分工留给 cachalot，本组未断言 token 请求体/头、未触发 refresh；仅验证上传链消费的响应。
6. **CLI 物理上传链路未单跑**：`cli.py upload` 只映射进度文案并调用 `client.upload_file`；CLI-EXT-07 已验证秒传/缺文件，非秒传 CLI 进程级未跑。
7. **web_server 上传任务层未验**：`/api/upload` streaming 接收、`cancel_upload_task`、`max_concurrent_uploads`、文件夹上传、任务状态字段不在本组范围（A 矩阵 GYP-UP-01..07/11/13 部分）。
8. **真实限速耗时/并发**：本组用确定性 `StubRateLimiter` 验证每片扣桶与取消；真实 TokenBucket 计时由既有 `tests/test_transfer_limit.py` 覆盖，本组不重复。
9. **真实文件系统/信号/平台**：仅 Windows 本机临时目录；POSIX 权限/信号/断电恢复未验；未接触真实 NAS、系统服务、系统信任或远端。
10. **fake SDK 的传输差异**：fake `put_object` 先缓冲后发送、fake `resumable_upload` 是简化替身；真实 SDK 在取消/异常时的部分发送、并发与重试语义未验。
11. **B13 复核范围**：只读检查 `coho` `1bfbfc8`；未运行 P0-C 的临时适配器全链路（其报告可复现，本组用临时隔离 Rust crate 探针核实关键行为/请求记录/错误文案）；未改 P0-C 代码、`src/upload` 或真实云/NAS；Rust OSS-07/14 文案修复尚未验证，待 P0-C 修复后重跑 safe 模式。
12. **B13 未验**：真实 Rust 适配器与 `OSS_PARITY_SAFE_DELIVERY=1` 的组合全量结果未在本工作区实跑（仅临时安全副本 fixture 验证 39/39 + SAFE 4/4，及独立 Rust 探针验证关键点）；真实 SDK/OSS、CLI/web 集成、并发与真实限速仍按上文未验。
