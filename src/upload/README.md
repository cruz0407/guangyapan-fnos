# Upload engine: verified scope and integration

Base `7e65fb8`; legacy `a422a06` root `cli.py upload` → `guangyapan/client.py:1144–1345`. Independent judge `ea99a05`. No production storage provider is linked. This module cannot transfer physical bytes until a caller explicitly supplies one.

## Wiring

- Export `pub mod upload;` alongside `crate::hash`. Use existing Tokio (runtime/time), serde_json, thiserror, and test tempfile. No Cargo or entrypoint changes in this branch.
- Implement `UploadCloud` for the authenticated client via its three async methods `upload_token(name,parent,size,md5)`, `check_flash(task,gcid,cid)`, `uploaded_file(task)` returning full JSON envelopes (`type Error = CloudError`). Default `wait_before_poll` sleeps 1 s; only the isolated test bridge injects the judge clock. Authentication, capacity 30 token POST, endpoint paths, refresh and timeouts are client responsibilities.
- `upload_flash(&cloud, path, parent, name, &cancel, callback)` remains the no-SDK entrypoint. For physical support call `upload_file(&cloud, path, parent, name, &cancel, Some(oss::Physical { provider, limiter }), callback)`. The provider and optional limiter are shared `Arc`s. The callback is `FnMut(Progress) + Send + 'static` and may run on Tokio blocking threads. Use `Progress::event(effective_name)` for legacy dictionaries. `Uploading` and `Verifying` are new variants: update exhaustive CLI matches. `FlashHit` now follows confirmation, never precedes it. Only `Ok(data)` with a nonblank string fileId is success; never infer success from events, a PUT, or a hash. Print the CLI start line before calling, map `Local(NotFound)` to FileNotFoundError and exit 1, and only display sanitized result metadata. Do not log envelopes, STS credentials or raw SDK errors.
- `oss::StsProvider::session(Target)` must scope the session to one bucket/object, validate an HTTPS host allowlist before sending secrets, use CNAME addressing and verified TLS, reject cross-host redirects, and avoid ambient credentials. No network code or real SDK is in `oss.rs`. A production `OssSession` must propagate callback errors, enforce bounded operation timeouts, and return actual confirmed byte counts, not progress or expected sizes. Use `Storage` only for ordinary SDK failures eligible for whole-file fallback during resumable; return `Cancelled` or `Integrity` for interrupts or invalid receipts. Session methods run synchronously on the blocking pool. The API replaces the earlier unused async OSS sketch, not the async cloud client.
- Cooperative cancellation: signal the shared hash `CancelToken` and await the job. Do not just drop its future: blocking I/O cannot be interrupted by dropping the waiter. An in-flight operation may finish before the next check. Multipart errors and cancellation attempt abort without masking the original error. A completed object is not deleted on poll failure.

## Behavior

- Code 156 needs `data.fileId`; flash hit waits for confirmed lookup. Lookup waits once per attempt, retries 147 or code 0 with no valid ID, fails on other codes or after 30 attempts. A nonzero flash check may still take the physical path with provider 1 and explicit transport (legacy OSS-12).
- Active limiter and size ≥100 KiB: sequential parts, `ceil(size/1000)` clamped to 1–8 MiB, charge each before send, check part number, byte count and nonempty ETag, then ordered completion. Reject >10,000 parts. No local resumable checkpoint on this path. Otherwise size >50 MiB delegates to `resumable(..., 2, ...)`; ordinary SDK errors fall back once to whole-file PUT, never on cancellation or integrity failure. Remaining sizes use PUT, including empty files. Short receipts fail before verification.

## Isolated evidence (Windows, synthetic only)

The working tree deliberately does not export this module. In a temporary crate export `pub mod hash; pub mod upload;` and copy both directories. Run `cargo test --offline --lib upload` and `cargo clippy --offline --lib --tests --no-deps`. Original 7e65fb8 self-test 1/1 before edits; new direct-hit test first failed with `DirectHitUnsupported`, then module suite 4/4. Includes malformed 156, 30 pending responses, short PUT/part/complete receipts, wrong part number or ETag, limiter cancellation, abort failure and no poll on incomplete bytes. Previous `be5b5e1` CLI-EXT-07 TLS-loopback adapter 1/1 after changes.

`ea99a05` was archived unchanged into a separate temporary directory. Its module loader imported a disposable Python adapter launching a Rust probe over stdio. Rust drove the decisions, event JSON, chunk reads and ordered PartInfo; the bridge forwarded POSTs, fake clock, cancel flags, limiter, fake SDK operations and raw multipart bytes. The fake whole-object SDK reads the path and its test adapter returns the final callback count after SDK success; the independent judge separately inspects received bytes. This is not proof of a real SDK receipt. Python exception text for SDK failures was retained by the temporary adapter, not exported by Rust. No test input/expectation edits, non-loopback requests or TLS bypasses.

From that directory: `python -m unittest discover -s tests/oss_parity -p 'test_*.py' -v` and separately `-p 'audit_safety_contract.py'`.

Follow-up on `1bfbfc8`: OSS-07 and OSS-14 now keep the legacy error prefixes, numeric code and exact allowlisted messages (`token denied`, `verify failed`). All other messages become `request rejected`; no raw server envelope or credentials are retained in these errors. `UploadError::Token` is new and `Verification` now carries the safe message as a second field. The denial test first failed on the old token prefix, then passed along with the original four tests (5/5). The results below are raw `ea99a05` counts, not a rerun of the pending B13 judge. Earlier mutation counts refer to `1bfbfc8`.

| Suite | Result | Differences and B13 disposition |
| --- | --- | --- |
D33 follow-up: `token_error` now keeps a bounded ASCII business code (numeric, or a short string such as `"112"`) instead of collapsing string codes to `unknown`, and preserves the cloud's own safe business phrases (`参数错误`, `请求被拒绝`, `request rejected`, plus the existing `token denied`/`verify failed`). Any other text (unrecognized, control characters, URLs, secrets) still becomes `request rejected`, so no envelope or credential can leak. Example: `{"code":"112","msg":"参数错误"}` → `Failed to get upload token: code 112: 参数错误`; missing/unsafe code → `code unknown`. Covered by `token_rejections_keep_safe_code_and_cloud_message` in `src/upload/tests.rs`.

| Legacy OSS | 35/39 passed; 3 failures, 1 error | OSS-07/14 now pass. OSS-04 missing ID rejected and 05/06 no premature completion are approved safety changes; 09 Python pip installation hint is environment-specific. |
| SAFE-OSS | 3/4 passed (02–04), 1 error | SAFE-01 expects to call `.get` on a returned dictionary and cannot catch a rejection. Rust returns `Err(Invalid("156 fileId"))` with no completion. Self-test covers this approved safety change; the original judge still reports an error. |
| Rust disposable negative controls against judge | 5/5 caught and restored | Part-byte flip (20), removed abort (22), 29 polls (15), premature completion (SAFE-02), verifying 100 (01). Not the judge author's 17 legacy mutations. |
| Additional disposable self-test mutations | 4/4 caught and restored | Removed PUT count check, removed part size check, accepted 147 with ID, forged fallback ID on malformed 156. |

No production SDK, signing, STS refresh, checkpoint recovery, actual concurrent uploads, real rate timing, large part-size limits, real service, integrated CLI physical path, web jobs, NAS or independent release acceptance verified. Candidate SDKs for a separate integration review: OpenDAL OSS or aliyun-oss-client, subject to explicit multipart, STS, cancellation, confirmed receipts and checkpoint support. There is no fallback that claims success when a provider is absent.

## D16: OSS v1 STS 签名与物理上传端口（`oss_http.rs`）

本节在 `e1f0b04` 基线上新增生产物理传输实现，仍由调用方显式传入 `oss::Physical`；CLI/Web/二进制入口未接线，未修改旧版、裁判、CI、共享业务或 `tests/oss_parity` 断言。直接依赖只复用 `Cargo.lock` 中已有版本：`reqwest 0.13.5`（原依赖，`rustls`）、`aws-lc-rs 1.20.0`、`httpdate 1.0.4`、`base64 0.23.1`；未新增 crate、未启用新 feature（`Cargo.lock` 仅把三者加入 `guangyapan-rs` 直接依赖列表）。

### 实现与安全边界

- `OssHttpProvider` 实现 `oss::StsProvider`，`OssHttpSession` 实现 `oss::OssSession`；`session(Target)` 在发送任何 STS 凭据前校验：`OssConfig::new` 必须有非空精确主机白名单（拒绝空、通配、scheme/路径/空白），端点必须 HTTPS（仅 `cfg(test)` 且主机为回环 IP/`localhost` 时才允许 HTTP 回环测试）、无 userinfo/query/fragment/非根路径、主机命中白名单；bucket 按 OSS 命名规则校验；object 拒绝空、绝对路径、`.`/`..` 段、控制字符及 `?`/`#`/`\`；AK/STS token 经 `HeaderValue` 校验且禁止控制字符；secret 仅参与 HMAC，不进入错误或 Debug。
- `reqwest` 客户端：`no_proxy()` 避免环境代理/环境凭据，`redirect(Policy::none())` 拒绝重定向（含跨主机），`retry(reqwest::retry::never())` 关闭自动重试，保留默认 `rustls` 证书校验（未调用任何无效证书/自定义危险开关），默认连接超时 10s、请求超时 30s，可按配置收紧；`https_only` 在非测试构建强制开启。
- OSS v1 签名：`VERB \n Content-MD5 \n Content-Type \n Date \n CanonicalizedOSSHeaders + CanonicalizedResource`；`x-oss-security-token` 大小写归一、去空白、按名排序后加入 canonical headers；HMAC-SHA1 使用 `aws-lc-rs`（`HMAC_SHA1_FOR_LEGACY_USE_ONLY`）后标准 base64；`Authorization: OSS <AccessKeyID>:<Signature>`。CanonicalizedResource 始终为 `/<Bucket>/<Object>`（含分片/完成/abort 的排序子资源 `?partNumber=..&uploadId=..`、`?uploads`、`?uploadId=..`），请求 URL 使用 CNAME 寻址（路径 `/<Object>`）。
- 物理请求：PUT 整对象/分片、POST `?uploads` 发起、POST `?uploadId=..` 完成（`<CompleteMultipartUpload><Part><PartNumber>..</PartNumber><ETag>..</ETag></Part>..`）、DELETE `?uploadId=..` abort；整对象/分片 PUT 与 abort 可对超时/连接错误有界重试，发起/完成非幂等请求只尝试一次。PUT 与分片响应必须有非空 `ETag`，完成响应必须含非空 `<ETag>` 且非 `<Error>` 才算确认；缺 ETag/畸形 XML/无效 uploadId 返回 `Integrity`（不触发整文件回退），普通 HTTP/传输失败返回 `Storage`。分片 `Part` 保留响应 ETag 原文（含引号）与真实字节数；完成返回各已确认分片字节之和，`put` 返回实际发送并收到成功回执的字节数。
- 分片与取消：`Physical` 原有顺序分片/限速/abort 语义未改；`OssHttpSession::resumable` 按同一 `max(1MiB, min(8MiB, ceil(size/1000)))` 公式做顺序多段上传（`threads` 参数仅为兼容契约，当前实现不并发），任何错误/取消先 abort 再返回，原错误不被 abort 失败掩盖；>50MiB 无活动限速的回退逻辑仍由 `Physical` 按 `Storage` 触发。空文件走 PUT 且不产生 `uploading` 事件。`OssSession` 方法在阻塞池线程内用每会话 current-thread Tokio runtime 驱动 `reqwest`，不阻塞异步执行器；不新增线程池。
- 缺失配置明确失败：白名单为空/非法返回 `UploadError::Config("allowed hosts")`，主机/协议/路径/凭据/bucket/object 校验失败返回对应 `Config(..)`；云返回缺 `bucketName/objectPath/creds` 字段仍为 `Invalid(..)`；错误文案不含任何 STS 凭据或服务器响应体。

### 独立签名向量（Python 3.12 `hmac`/`hashlib`/`base64` 独立计算）

固定 `Date: Mon, 22 Dec 2025 00:00:00 GMT`（Unix 1766361600），fake secret `SK-OSS-PARITY-FAKE-SECRET`，token `STS-OSS-PARITY-FAKE-TOKEN`：

| 方法 | Content-Type | CanonicalizedResource | 期望签名 |
| --- | --- | --- | --- |
| PUT | `application/octet-stream` | `/test-bucket/objects/obj-1.bin` | `uDtzEy9+wrEl94heMugaCA+diF4=` |
| POST | `application/xml` | `/test-bucket/objects/obj-1.bin?uploadId=upload-1` | `HP3a2OriZDVHfM4VAwdRKBt8Pyw=` |
| PUT（两个 x-oss 头排序） | `application/octet-stream` | `/bucket/path/file.txt?partNumber=2&uploadId=abc` | `nV/j9ZsID0kQ9jZYybK4zALqvOc=` |

Rust 测试 `http_tests.rs` 直接断言上述向量，并在固定时间配置下比对真实回环请求的 `Authorization`、`Date`、`x-oss-security-token` 与 CNAME 路径。

### 本地验证（Windows，合成数据/回环 HTTP，无真实云/NAS）

- `cargo fmt --all -- --check`：通过。
- `cargo clippy --offline --all-targets -- -D warnings`：通过（0 warning）。
- `cargo test --offline`：通过（当前 79 个 lib 测试 + 58 个 bin 测试 + 0 doc；其中 `upload` 19 个测试含回环 OSS/STS 模拟）。
- 回环 OSS 覆盖：整对象 PUT/空文件、`?uploads` 发起、分片编号/字节/ETag/PartInfo 顺序、完成 XML、abort；限速每片扣桶与取消 abort；分片失败连 abort 也失败时保留原 `Storage("part")`；缺 ETag 的 PUT/分片/完成返回 `Integrity` 且不 poll；`resumable` 返回真实字节总数、失败 abort；156 带 fileId 不触达 OSS；flash 非 0 仍走物理路径；poll 147 重试到 fileId；poll 30 次空响应超时且全程无 `FlashHit`；物理上传超时/已完成字节后仍不伪造成功；PUT 超时重试有界、非幂等发起不重试；缺配置/主机未允许/HTTP 非回环/坏凭据明确失败；生产构建拒绝 HTTP 且未使用任何 TLS 校验绕过开关（真实 TLS 握手未在回环实跑）。
- B13 裁判未修改：默认旧版契约 `python -m unittest discover -s tests/oss_parity -p "test_*.py"` 39/39 通过；安全交付契约 `audit_safety_contract` 在旧版 Python 上仍为已记录的 1/4 通过（SAFE-OSS-01..03 旧版缺陷基线，非回归）。Rust 侧以单元测试对应 SAFE-OSS-01..04：156 缺 fileId 拒绝且无完成事件（`direct_requires_id_before_success`）、flash 命中在 poll 确认前无 `FlashHit`（`flash_completion_event_only_after_poll_confirmation`）、flash poll 超时无 `FlashHit`（`pending_never_completes_before_timeout`）、物理上传后 poll 超时无 `FlashHit` 且字节确已上传（`instant_156_never_touches_oss_and_poll_timeout_never_fakes_completion`）。
- 注错还原（临时改源码→目标测试失败→还原复绿）：M1 签名漏 canonical `x-oss-*` 头→签名向量失败；M2 `put` 接受缺失 ETag→ETag 测试失败；M3 分片失败不 abort→取消/失败 abort 测试失败；3/3 命中并还原通过。
- 未验/边界：真实阿里云 OSS/STS 服务、真实 SDK、真实 TLS 握手与证书链、真实分片限制/ETag 规则、真实 `resumable` 并发（当前顺序实现）、>8GiB 分片公式、CLI/Web 入口接线与完整 B13 `OSS_PARITY_SAFE_DELIVERY=1` Python 适配器全量结果均未在本分支实跑；未触碰 NAS/真实云，未推送。

## D18：D16 OSS 物理上传端口接入 D17 上传路由与 CLI

本节在 `origin/main = 429a8b4` 之上接线，新增 `src/upload/wiring.rs`，未改 `oss_http.rs` 的签名、TLS 校验、重定向拒绝、重试或回环 HTTP 测试限制，也未改旧版、归档、CI 或任何 B13 裁判断言。

### 配置与接线

- 配置快照键 `oss_allowed_hosts`（精确主机名数组或逗号/空白分隔字符串），也可用环境变量 `GUANGYAPAN_OSS_ALLOWED_HOSTS` 追加；两者都只给 `OssConfig::new` 的额外精确白名单，不支持通配。D40 起缺省/空列表不再失败：默认放行 STS 响应里 provider 对应的官方域（4.1 见 D40），仅含 scheme/路径/通配的非法项在物理上传开始前返回 `UploadError::Config("allowed hosts")`，不发送任何 OSS 请求；秒传 156 与 flash 命中不需要 OSS 配置，仍可正常完成。
- `upload_limit_kbps`（Web 既有设置）> 0 时构造与旧版同语义的阻塞令牌桶 `max(16 KiB, rate * 0.25 s)`，取消等待最多 50 ms 响应一次；`physical_from_config` 同时返回 `Arc<dyn StsProvider>` 与可选 `Arc<dyn RateLimiter>`，`Physical` 因此可跨文件夹多文件克隆复用。`wiring` 不改变 D16 已实现的单写 PUT / `?uploads` 分片 / 顺序 ETag 校验 / complete / abort / 重试边界。
- `src/cloud/upload.rs` 新增内部 `upload_transfer_token`：只保留 `taskId/provider/fileId/bucketName/endPoint/fullEndPoint/objectPath` 与 `creds{accessKeyID,secretAccessKey,sessionToken}`，`msg` 只保留旧版白名单可读词且截断/脱敏账号令牌；该信封只进入 `UploadCloud`，不打印、不落盘、不返回给 Web/CLI 输出。`UploadCloud for CloudClient` 改用它，D17 单文件、NAS 文件夹与 CLI `upload` 的物理路径因此能拿到 STS 与对象寻址；成功判定仍只依据 poll 返回的非空 `fileId`。
- `src/cloud/routes.rs` 的 `run_file_upload` 与 `run_folder_upload` 均改为 `Some(upload::wiring::physical_from_config(...))`；取消仍共享 `CancelToken` 并在阻塞池等待分片 abort。`/api/upload/folder/init-browser`、`/browser-file`、`/finish-browser` 由 501 改为真实实现：初始化创建云端目录树并返回 `dirMap/skipList`（同名同大小文件跳过）、逐文件接收 multipart 后经共享上传模块物理上传并更新任务进度/计数、结束时按取消/失败/成功落终态，不伪造完成。为保持边界，单请求仍受现有 60 MiB body 上限约束。
- `src/cli/dispatch.rs` 删除仅秒传的本地适配器，`upload` 直接走 `CloudClient` 的 `UploadCloud` 与配置构造的物理端口；控制台 `[1/3]`/`[2/3]`/`[3/3]`/秒传文案与 B13 输出脱敏不变，缺文件仍先打印开始行并报 `FileNotFoundError` 退出 1。

### 本地验证（Windows，回环模拟 OSS，无真实云/NAS）

- `cargo fmt --all -- --check`、`cargo clippy --offline --all-targets -- -D warnings`、`cargo test --offline`：通过（lib 84 + bin 69 + doc 0；上传 lib 22 项含 D16 原有 19 + D18 新增 3 项与 cloud 信封单测）。
- 新增回环接线断言（`src/upload/http_tests.rs` 内 `wiring_*`）：缺失/非法白名单在零 OSS 请求下报 `Config("allowed hosts")` 且不 poll；配置化 provider 的整对象 PUT 校验独立 `OSS` 签名头、`x-oss-security-token`、CNAME 路径、逐字节 body、`Verifying` 与 uploading 进度及 poll 一次；`upload_limit_kbps` 生效时走 `?uploads` + 3 个顺序分片（1 MiB/1 MiB/123 B）+ ETag complete XML 并逐字节还原；进度回调内取消触发 DELETE abort、无 complete、无 poll、对象为空。
- 注错还原 2/2：M1 `physical_from_config` 丢弃 limiter → `wiring_rate_limit_uses_multipart_and_cancel_aborts_without_polling` 失败（分片数 0 != 3），还原复绿；M2 `transfer_envelope` 丢弃 `creds` → 信封单测失败（`secretAccessKey` 为 Null），还原复绿。
- 既有裁判回归：D16 `cargo test --offline --lib upload::` 22/22；D17 `cargo test --offline` 路由与上传任务单测全通过；D5 `tests/remaining_parity/test_cloud_file_offline_contract` 4/4，`test_version_upload_contract` 上传 3/3 通过、版本检查 2/2 仍为 D17 已记录 404 缺口；D10 `run_audit.py --skip-build` Rust 23/23、旧版 23/23、负对照 10/10。D10 生成的证据文件改动已还原，未提交裁判文件变更。
- 未验/边界：真实阿里云 OSS/STS 服务、真实 TLS 握手与证书链、真实公网代理/网络、浏览器文件夹大文件（>60 MiB）流式上传、真实 NAS/FPK/服务重启未实跑；`cargo test` 的 bin 目标中 `guangyapan_hash` 库按非 `cfg(test)` 编译，`http://` 回环 OSS 只在 lib 测试路径可用，因此路由/CLI 的物理 HTTP 字节未在本机 bin 进程内经回环复跑（接线共享同一 `physical_from_config` 与 `UploadCloud` 实现，路由/CLI 侧仅验证编译、既有 D5/D10 行为与单测）；未触碰旧版/归档/其他分支/CI/真实云/NAS，未推送。

## D36：上传链路按官方 Skill 协议对齐（窄范围）

基线与范围：基于 `origin/main=c74cc9b`，只改上传相关 Rust（`src/upload/mod.rs`、`src/cloud/{upload,business,mod,account}.rs` 与自测/说明）；未改下载/搜索/分享/其他扩展/旧版/归档/CI/`tests/oss_parity` 裁判断言，未接真实云/NAS/账号，未引入 Node。

### Skill 协议 vs 当前 Rust 矩阵

| 上传协议项 | 官方 Skill / upload-sdk | 当前 Rust 处理 | D36 结论 |
| --- | --- | --- | --- |
| token 请求 | POST `/userres/v2/get_res_center_token`，`capacity:30,name,parentId`；`res` 在 `<1MiB` 发 `md5`，`>=1MiB` 发 `gcid/cid` | 只发 `fileSize+md5`；`gcid/cid` 仅在 flash 请求 | 采纳：新增 `upload_token_hashed`，按大小分流 `md5`/`gcid+cid`，旧 `upload_token` 保留 |
| token 响应/秒传 156 | 接受 code 156；要求非空 `data.taskId`；有内联 `fileInfo` 或轮询确认 `fileId` | 156 只接受 `data.fileId` 直接成功；缺 ID 拒绝且不报完成（OSS-04/SAFE-OSS-01 安全修正） | 保留安全拒绝；采纳：156 有 `taskId` 无内联信息时轮询确认；缺两者归 `ResultUnknown`；有 `fileId` 的旧 OSS-03 直接成功保留 |
| flash 请求/响应 | POST `/userres/v1/check_can_flash_upload` `{taskId,gcid,cid}`；命中可用响应 `taskId` 覆盖轮询任务；非 0 code 仍可走 OSS | 请求一致；忽略响应 `taskId` | 采纳：`check_flash` 项目保留 `taskId`，命中时轮询覆盖任务；非 0 code 继续物理路径/错误语义保留 |
| resume-token / checkpoint | POST `/userres/v1/get_res_center_resume_token`，`taskId,capacity,res{fileSize,gcid?,cid?},object{objectPath,provider}`；SDK checkpoint 持久化 `uploadId/objectName/fileSize/partSize/provider/doneParts` | 无 resume-token、无持久化 checkpoint；顺序分片/断点=单次任务内重试 | 采纳：新增云端 resume/STS 刷新请求与 trait 接口（已单测请求体）；保留 D16/D18 已验证顺序分片、AT-most 重试、abort；**未接入跨进程 checkpoint 持久化**（矩阵显式保留缺口） |
| required headers/参数 | SDK agent 头 `dt:13,x-platform-version:13,x-device-name/model`，Bearer、`Content-Type:application/json`、`did`（UUIDv5 时附带 `x-device-id`） | D33 发 `did/smid/accept/traceparent/av/vc/dt:5` | 采纳并交集：上传路径改用 `dt:13` 并补 `x-platform-version/x-device-name/x-device-model`（UUID 时 `x-device-id`），**保留** D33 `did/smid/accept/traceparent/av/vc` 防线上 v2 拒绝；其他 API 保持 `dt:5` 不动 |
| 取消清理远端任务 | 预提交取消且 `deleteRemoteOnCancel=true` 时调用 POST `/userres/v1/file/delete_upload_task` `{taskIds:[task]}`；已提交/保留远端不删 | 只 abort OSS multipart，不删除服务器上传任务 | 采纳：新增 `delete_upload_task`；token/flash/物理传输预提交阶段的取消 best-effort 清理远端任务，已提交轮询阶段不删；原错误不被清理掩盖 |
| 轮询响应/Skill 错误语义 | `/userres/v1/file/get_info_by_task_id` 接受 147；`code 160` 冲突；`fileSize` 与本地不一致拒绝；`156` 缺必要信息为未知结果 | 30 次×1s、`fileId` 真值即成功，未校验大小，160 走 Verification | 采纳：轮询 `code 160 → Conflict`；`fileSize` 非 0 且不等于源大小时 `SizeMismatch`；保留 30 次上限/`147` 重试/非 0 `Verification` 文案（既有裁判契约）；新增 `ResultUnknown` 用于零字节 token 传输失败/156 缺 `taskId` |
| 零字节文件 | 官方要求 token 返回 156；token 传输异常/非 156 为 `upload_result_unknown`，物理 PUT 不应发生 | 既有 D16/OSS-02 测试允许服务端未报 156 时走空对象 PUT | 保留已验证空对象 PUT 路径（不替换已验证传输）；采纳：零字节 token 传输失败归 `ResultUnknown`，零字节 156 走安全确认 |
| 目录/文件重复冲突 | `create_dir` 带 `failIfNameExist`；目录上传远端同名返回 `REMOTE_NAME_CONFLICT`，不合并/不自动清理；token/轮询冲突码 160 | `create_folder` 未带 `failIfNameExist`；token 160 归 Token 错误 | 采纳：`create_dir` 请求补 `failIfNameExist:false`；token/轮询 `160 → Conflict`（明确同名冲突错误）；目录流程的既有 `get_or_create_folder` 复用语义保留，未改 Web 目录树行为 |
| OSS v1 签名/TLS/限流/复用 | 官方 SDK 多厂商签名 | D16/D18 已验 OSS v1 HMAC-SHA1、精确主机白名单、HTTPS/CNAME、无重定向/无环境代理、ETag/complete XML 校验、abort、令牌桶、原子限流分片 | 全量保留，不因协议对齐改动传输与安全边界 |

### 本次实际改动
- `src/cloud/upload.rs`：token 请求按官方 hash 分流；新增 `upload_transfer_token_hashed`、`upload_resume_token`、`delete_upload_task`；`check_flash` 透出 `taskId`。
- `src/cloud/business.rs`：`UploadCloud` 转发上述新能力。
- `src/cloud/account.rs`：上传协议路径发送官方 `dt:13` 与设备头（保留 D33 头），其他 API 维持原头。
- `src/upload/mod.rs`：接入 hashed token、156 无内联轮询、flash `taskId` 覆盖、预提交取消清理远端任务、`ResultUnknown/Conflict/SizeMismatch` 语义与轮询大小校验。
- `src/cloud/mod.rs`：`check_flash` 保留 `taskId`；`create_dir` 补 `failIfNameExist:false`。
- 自测：`src/upload/tests.rs` 新增 6 项隔离 mock（hashed token+flash taskId 覆盖、预提交取消删除远端任务、零字节 token 未知结果、轮询大小不一致/160 冲突、156 无内联轮询）；`src/cloud/tests.rs` 更新 D33 上传头断言并新增 hashed token/resume/delete 精确请求行与 body 断言（回环 TLS，无真实云）。

### 本地验证与未验
- 本地运行：`cargo fmt --all -- --check`、`cargo clippy --offline --all-targets -- -D warnings`、`cargo test --offline`、D33/oss parity 相关 Python 测试（旧版契约默认模式）与 D10/D5/CLI 回归；结果见提交说明。
- 未验/真机复测步骤：未连真实云/NAS/账号、未做真实上传/真实 STS/真实 OSS 分片/跨进程 checkpoint 续传/真实目录同名冲突服务端码；真机复测：部署后登录 NAS Web，依次上传 0 字节文件、小文件（<1MiB，期望 token body 仅 md5）、>1MiB 文件（期望 token body gcid/cid 且无 md5）、秒传命中、非秒传真实 OSS 物理文件、取消上传后核对服务端任务已清理、目标目录同名文件/目录冲突、断网重试；观察服务日志不得含 STS 凭据。

## D38：真机上传失败修复（缺失业务码按成功处理 / UUIDv5 did / 嵌套 fileInfo）

基线 `123b0e5`；仅改上传/token/lookup 协议、错误判定与自测/说明，未改下载、搜索、旧版、归档、CI 与既有裁判断言，未连真实云账号。

### 根因（对照官方 Skill）

- 官方 `guangyapan-drive/src/api-client.mjs` 与 `upload-sdk-node-multioss/dist/index.js` 都按“业务码缺省/为 null 即成功”处理：`if(!(!f.code||f.code===0||allowed.includes(f.code)))`，轮询循环为 `(l.code??0)===0`；`src/transfer.mjs` 的 token/flash/lookup 成功信封可以不带 `code`，只有 `156/147/160/112` 等业务码才显式返回。
- 原 Rust 上传路径（`src/upload/mod.rs`）在 token、flash、lookup 三处都要求 `reply["code"]` 为数值 `0`；缺省/`null` 时 token 走 `token_error` → `Failed to get upload token: code unknown: request rejected`（小文件与大文件均在 `HashReady` 15% 失败），lookup 走 `Invalid("lookup")`（0 字节 156 后轮询报 `invalid response at lookup`，此时远端秒传文件其实已创建）。这就是“云端已成功但本地报失败”的原因。
- 官方 Skill 的上传请求头来自 `agentRequestHeaders`：`User-Agent`（含 `guangyapan-drive/1.0.3`）、`x-device-name/model=Agent`、`x-platform-version: 13`、`dt: 13`、`av: 1.0.3`、`vc: 28`，以及仅对 UUIDv5 设备 ID 发送 `did` 与 `x-device-id`；上传接口不带 web 专用的 `smid`/`traceparent`/`accept`。原 Rust 对上传路径发送的是 32 位十六进制 `did`（非 UUIDv5、无 `x-device-id`）、伪造 `smid-...`、`traceparent`/`accept` 以及旧 `av/vc`。
- 官方 lookup 响应支持 `data.fileInfo` 嵌套与 `data` 平铺两种形状（`extractInlineFileInfo`/`Sp`）；原 `uploaded_file` 的投影会丢弃嵌套对象。

### 修复

- `src/upload/mod.rs`：新增 `reply_code`（缺省/`null` → 0；数值、整数值浮点、数字字符串可识别；其余 `None`）与 `reply_file`（优先 `data.fileInfo`）。token（含 `156`）、flash、lookup 统一使用；`156` 缺内联 `fileId` 时按 `taskId` 轮询；轮询成功返回 `data.fileInfo` 或 `data` 并保留文件大小校验；拒绝码文案/脱敏规则不变。
- `src/cloud/account.rs`：上传协议路径改用官方 `agentRequestHeaders`（含 `User-Agent`、`x-device-name/model`、`dt=13`、`x-platform-version=13`、`av=1.0.3`、`vc=28`）；`did`/`x-device-id` 使用确定性 UUIDv5（对已有 UUIDv5 原样小写，否则按官方 `sha1(namespace ∥ "guangyapan-drive:" ∥ device_id)` 派生并设置版本/variant 位）；移除上传路径的 `smid`/`traceparent`/`accept`。其他 API 路径保持 D33 头不变。
- `src/cloud/mod.rs`：`uploaded_file` 将 `data.fileInfo` 平铺为 `fileId/fileName/fileSize/resType/parentId` 后再投影，兼容两种响应形状。
- 失败语义保持安全：非 156 的 token 拒绝仍映射安全 code/msg；物理上传后轮询失败不删除已提交远端对象；预提交取消的 `delete_upload_task` 清理不变。

### 本地回归（合成/回环，无真实云）

- `cargo test --offline --lib`：107 passed（新增 `absent_or_string_business_codes_are_success_like_official_sdk`、`zero_byte_156_lookup_without_code_confirms_remote_file`、`uploaded_file_flattens_nested_file_info_and_keeps_missing_code`；更新 D33 上传头断言为官方 `agentRequestHeaders`）。
- `cargo test --offline --bins`：110 passed；`cargo test --offline --test cloud_transport_prod`：1 passed；`cargo fmt --all -- --check` 与 `cargo clippy --offline --all-targets -- -D warnings` 通过。
- 未验：真实云端点上的头/响应（未写真实云）；真机复测：部署后依次上传 0 字节、<1MiB、>=1MiB 文件，确认 0 字节 156 后轮询成功且无重复文件、小文件请求体只含 `md5`、大文件只含 `gcid/cid`，并在服务日志确认无 token/did/凭据输出。

## D39：真机上传 flash 阶段 invalid response 及空文件下载 URL 502 修复

基线 `4ec999e`（D38）；仅改 upload 的 flash/lookup 响应解析与 download-url 响应解析/来源校验及自测/说明，未改旧版、归档、其他分支、CI、裁判断言，未访问真实云/NAS/账号。

### 根因（对照官方 Skill）

- 官方 `upload-sdk-node-multioss/dist/index.js` 的 `markFlashIfPossible` 只做 `if(!o.canFlashUpload)` 真值判断：字段类型为 bool、0/1、字符串或嵌套对象时按 JS truthiness 决定，且 flash 失败/异常只记录 `hit:false` 并继续 token 的物理上传；`src/transfer.mjs` 也不把 flash 当成必成功步骤。原 Rust（D38）在 `Some(0)` 分支要求 `canFlashUpload.as_bool()`，`None`（缺省/`null`/空串等不产生整数）直接 `Invalid("flash")`，且 `check_flash` 的投影会丢弃对象/数组形态的嵌套字段。真机因此 token 已成功后，在 15% flash 阶段被本地判成 `invalid response at flash`（小文件与大文件同因；0 字节走 156 不经过 flash 所以成功）。
- lookup 侧同类：成功码缺省/`null`/字符串或嵌套 `data.fileInfo`、`fileSize` 为数字字符串时需统一识别；命中前仍不提前报完成。
- `/api/download-url` 的 502 只来自 `trusted_download_url`。官方上传 SDK 支持四家云厂商，其端点白名单为 `aliyuncs.com`、`myqcloud.com`、`myhuaweicloud.com`、`volces.com` 及 `guangyapan.com`；原 Rust 只放行阿里云与光鸭域名，0 字节文件（156 秒传后唯一留存文件）返回的腾讯 COS/华为 OBS/火山 TOS 签名直链被来源校验拒绝，遂映射为 502（响应体 `下载地址未通过来源校验`）。同时 `get_res_download_url` 原走严格 `checked()`，只接受数值 0/`null`，`"0"`/空串等成功码会变成云端错误；现单独用 `checked_download` 接受缺省/`null`/`false`/空串/数值 0/数字字符串 0，非 0 业务码仍映射安全 `msg`。

### 修复

- `src/upload/mod.rs`：`reply_code` 接受缺省/`null`/`false`/空串/数值 0/数字字符串；新增 `flash_flag`/`flash_hit`（bool、0/1、显式 true/false 字符串、嵌套 `data/result/flash` 与对象字段；未知/缺失不认作命中）与 `flash_task`（嵌套 `taskId`）；flash 只有成功码且显式真值才走秒传轮询，其余情况按官方语义回退 token 的物理上传，不再抛 `Invalid("flash")`；`file_size` 兼容数字字符串，lookup 继续要求非空 `fileId` 确认并校验大小。
- `src/cloud/mod.rs`：`check_flash` 改用 `project_flash`，保留嵌套 `canFlashUpload`/`taskId` 且丢弃其他字段；`get_download_url`/`get_download_url_with_request` 改用 `checked_download`（缺省/`null`/字符串零成功码；非零业务码只保留安全 `msg`）。
- `src/cloud/routes.rs`：`trusted_download_url` 按官方 SDK 四厂商端点补齐 `myqcloud.com`、`myhuaweicloud.com`、`volces.com`（仍拒绝凭据、IP 字面量、任意主机、非回环 HTTP 与后缀伪造）；抽出 `download_url_payload` 统一空直链/来源校验，未通过仍 502。
- 自测：`src/upload/tests.rs` 新增 `flash_truthiness_accepts_scalar_nested_and_missing_code_variants`、`flash_missing_or_malformed_flag_falls_back_without_invalid_flash`、`lookup_accepts_missing_null_string_codes_and_nested_or_string_sizes`、`zero_byte_156_lookup_accepts_missing_null_string_and_nested_variants`；`src/cloud/tests.rs` 新增 `check_flash_keeps_nested_flags_string_codes_and_drops_unrelated_fields`、`download_url_accepts_missing_null_string_codes_and_empty_file_envelopes`；`src/cloud/routes.rs` 扩展来源白名单测试与 `zero_byte_download_payload_never_maps_missing_url_or_provider_host_to_502`。所有 mock 均隔离合成，不含真实凭据/URL 原文。

### 本地验证（隔离，无真实云/NAS）

- `cargo fmt --all -- --check`、`cargo clippy --offline --all-targets -- -D warnings`、`cargo test --offline`：通过（lib 114 + bin 111 + cloud_transport_prod 1）。
- 注错还原：恢复旧 `Some(0) → as_bool().ok_or(Invalid("flash"))` 分支→`flash_truthiness_accepts_scalar_nested_and_missing_code_variants` 以 `invalid response at flash` 失败；从来源白名单移除 `myqcloud.com`→`zero_byte_download_payload_never_maps_missing_url_or_provider_host_to_502` 报“下载地址未通过来源校验”失败；均还原复绿。
- 回归：D5 `tests/remaining_parity/test_cloud_file_offline_contract.py` 4/4、`test_version_upload_contract.py` 5/5；D26/auth `test_auth_contract.py` 11/11、`test_auth_hardening.py` 6/6；D36/D38/oss parity 旧版 39/39；D10 CLI 审计 Rust 23/23、旧版 23/23、负对照 10/10；队列重启 3/3；打包 parity 全通过。
- 真机复测：部署后上传 0 字节（156 后轮询确认）、<1MiB（小文件）、>1MiB（大文件），确认不再报 `invalid response at flash`；对 0 字节文件请求 `/api/download-url?fileId=…` 应返回 200 且带 `signedURL`（第三方厂商域名）或合法 `{}`，不再 502；覆盖勾选用户后核对文件可下载/删除清理无残留；日志不得出现 token/STS/签名直链。

## D40：真机 OSS allowed hosts 缺省失败与下载 URL 来源校验 502 修复

基线 `origin/main = 8e39773`（D39）；仅改上传 storage allowed hosts 默认策略/校验与下载 URL 来源校验、自测与文档，未改旧版/归档/其他分支/CI/裁判断言，未推送发布，未访问真实云/NAS/账号。

### 根因（对照官方 Skill）

- 真机 `small.txt`/`large.bin` 在 15% 失败为 `missing storage config: allowed hosts`：`OssConfig::new` 强制要求非空的 `oss_allowed_hosts`/`GUANGYAPAN_OSS_ALLOWED_HOSTS` 精确白名单，干净安装必然为空，物理 PUT 在发出前即 `UploadError::Config("allowed hosts")`；token/flash/156 不走物理端口所以通过。官方 `upload-sdk-node-multioss` 并不要求用户配置 host：它按 STS 响应的 `provider`（1 阿里云 / 2 腾讯 COS / 3 华为 OBS / 4 火山 TOS）校验 `fullEndPoint`/`endPoint`（缺 `fullEndPoint` 时由 `bucketName` + `endPoint` 组合，强制 `https://`）是否属于对应厂商官方域 `aliyuncs.com`/`myqcloud.com`/`myhuaweicloud.com`（含 `hw.guangyapan.com`）/`volces.com` 及 `guangyapan.com` 子域，并禁止重定向（S3 风格客户端 `Protocol:"https:"`、`FollowRedirect:false`、`StrictSsl:true`、`AutoSwitchHost:false`）。
- `empty.txt` 的 `/api/download-url` 仍 502（`下载地址未通过来源校验`）：官方 `src/transfer.mjs` 对 `get_res_download_url` 返回的 `signedURL` 不做静态域名白名单，只校验非空字符串后以 `fetch(signedURL,{redirect:"error"})` 直取（可信 TLS 云端响应 + 禁止重定向）；D39 的 `trusted_download_url` 仍用固定 7 个域名静态表，云端动态下发的签名 host（非表内官方 CDN/自定义域）被拒。

### 修复（与官方一致的严格安全校验，缺省无需配置）

- `src/upload/oss.rs`：`Target` 增加 `provider: Option<u8>`（读取 upload token `data.provider`，数字或数字字符串）。
- `src/upload/oss_http.rs`：`OssConfig::new` 空列表合法（不再返回 `Config("allowed hosts")`）；仍拒绝含 scheme/路径/凭据/通配/空白的非法项。新增 `OssConfig::allows_host(provider, host)`：先精确匹配显式覆盖白名单（兼容回环测试夹具），再拒绝 IP 字面量，最后按 provider 官方域名表（1: `aliyuncs.com`+`guangyapan.com`；2: `myqcloud.com`+`guangyapan.com`；3: `myhuaweicloud.com`+`guangyapan.com`；4: `volces.com`+`guangyapan.com`；provider 缺失/未知回退四厂商官方域并集）做标签边界后缀匹配，`myqcloud.com.evil.example`/`evilaliyuncs.com`/`169.254.169.254` 均拒绝；`https` 强制、路径/查询/片段/凭据/重定向拒绝保持 D16 不变。
- `src/upload/wiring.rs`：`physical_from_config` 仍透传可选 `oss_allowed_hosts`/`GUANGYAPAN_OSS_ALLOWED_HOSTS` 作为额外精确覆盖，缺省/默认配置直接走官方 provider 域，不再出现 `missing storage config: allowed hosts`；`upload_limit_kbps` 不变。
- `src/cloud/routes.rs` `trusted_download_url`：官方域扩展为 `guangyapan.com/cn`、`aliyuncs.com`、`aliyun.com`、`myqcloud.com`、`qcloud.com`、`myhuaweicloud.com`、`huaweicloud.com`、`volces.com`、`volcengine.com`（标签边界后缀）；非官方域按可信云端动态返回 host 校验：仅 `https`、无凭据、无 IP 字面量、非回环、默认端口、合法多标签公共 DNS、排除 RFC 2606/内网后缀（`local/localhost/internal/lan/home/arpa/test/invalid/example`），并拒绝内嵌官方域名的伪造形状（`myqcloud.com.evil.example`、`evilmyqcloud.com`）；非回环 `http://`、`file:`/`javascript:` 与控制字符仍拒绝。回环显式端口 HTTP 仅作隔离夹具。代理/STRM 侧 HTTP 客户端保持 `Policy::none()` 不跟随重定向；签名直链仍不写日志/快照/状态。
- 自测：`src/upload/http_tests.rs` 新增 `default_config_accepts_official_provider_endpoints_without_user_config`（四厂商 + `hw.guangyapan.com`、缺省 provider、默认配置接线）、`wiring_default_config_accepts_official_provider_endpoints`，更新 D18 缺配置失败断言为非法项仍失败 + 默认官方 endpoint 通过；`src/cloud/routes.rs` 扩展 `download_url_validation_allows_cloud_https_and_loopback_fixtures_only`（动态 CDN host、官方域、spoof/内网/端口/userinfo/HTTP 拒绝）与空文件 download-url 断言。

### 本地验证（隔离，无真实云/NAS）

- `cargo fmt --all -- --check`、`cargo clippy --offline --all-targets -- -D warnings`、`cargo test --offline --lib`（116 passed）、`cargo test --offline --bin guangyapan-rs`（111 passed）：通过。
- 注错还原：在 `OssConfig::new` 恢复空列表 `Err(Config("allowed hosts"))`→`default_config_accepts_official_provider_endpoints_without_user_config` 与 `wiring_default_config_accepts_official_provider_endpoints` 失败（红），还原复绿；将 `trusted_download_url` 的动态 host 分支改为恒 `false`→`download_url_validation_allows_cloud_https_and_loopback_fixtures_only` 报 `cdn.gy-pan-cdn.net` 失败，还原复绿。
- 回归（隔离）：D5 `tests/remaining_parity/test_cloud_file_offline_contract.py` 4/4、`test_version_upload_contract.py` 5/5；D26/auth `test_auth_contract.py` 11/11；`tests/oss_parity` 39/39；队列重启 `tests/queue_persistence` 3/3；打包 `tests/packaging_parity|packaging_ci|packaging_audit` 47 passed/1 skipped；D10 `tests/cli_audit/run_audit.py --skip-build` Rust 23/23、旧版 23/23、负对照 10/10。`tests/auth_parity/test_auth_hardening.py` 在本机环境（含基线 `8e39773` 未改代码）HARD-01 即 200 != 500 失败，属既有环境差异，与本次改动无关（已用 `git stash` 基线复现）。
- 真机复测：部署后无需配置 `oss_allowed_hosts`，上传 <1MiB 与 >1MiB 文件应直达完成（日志无 token/STS/签名直链）；对 0 字节 `empty.txt` 请求 `/api/download-url?fileId=…` 应 200 且返回 `signedURL`（官方厂商/光鸭 CDN 动态域）或合法 `{}`，不再 502；无残留文件/目录与失败任务。
