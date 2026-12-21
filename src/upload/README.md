# Upload integration boundary (6d97a71)

Scope approved: `a422a06:cli.py` upload → `guangyapan/client.py:1144` → first successful task lookup, plus missing file. Not a physical transfer engine. No changes to shared entrypoints. `src/hash` matches 374d665; reuse `crate::hash::CancelToken`. Existing serde_json, tokio (rt/time), thiserror and test tempfile suffice.

## Wiring for sweetlips

Expose `pub mod upload;` alongside `hash`. Implement `UploadCloud` on the P0-A client with `type Error = CloudError` and `async fn` forwarding its three same-named inherent methods (full envelopes, Send futures). The client owns authenticated HTTPS and request formatting: token capacity 30, name, parentId, res.{fileSize,md5}; flash taskId/gcid/cid; lookup taskId. Never log envelopes, STS data, or raw errors.

Print `⬆️ 开始上传: {path}` before awaiting `upload_flash(&client, path, parent, name, &cancel, callback)`. Ignore Hashing in CLI; map HashReady to `[1/3] 哈希计算完成 (GCID/CID)` and FlashHit to `✅ 秒传命中! 100%`. Only Ok(data) allows `✅ 上传成功! 文件信息:` with sanitized file metadata. Local(NotFound) → stderr FileNotFoundError and exit 1. Progress callbacks may run on a blocking thread. Cancellation is cooperative, not an in-flight HTTP interrupt. Direct hit 156, physical miss and unconfirmed first lookup fail closed; no retry or fallback.

## Evidence and limits

Windows isolated temporary crate (copy hash + upload, export both), `cargo test --offline --lib upload` 1 passed. In a separate copy of be5b5e1 tests/cli_parity + tests/parity, `cd tests/cli_parity` then `python -m unittest test_cli_external.CliExternalParityTest.test_CLI_EXT_07_upload_flash_success_and_missing_local_file`: start-only executable failed missing HashReady; wired probe passed 1 test. Probe used temporary Python launcher → Rust CLI adapter → this module → stub UploadCloud constructing JSON → Python HTTPSConnection CONNECT restricted to 127.0.0.1 with fake CA and hostname verification. No production auth, SDK or shared CLI exercised. Rerun with integrated binary and real P0-A transport before acceptance. No independent review or full behavior count claimed.

## Pending independent gates (a163bcd GYP-UP-09/10/12, UNK-04)

`oss.rs` is interface only. First evaluate Apache OpenDAL OSS service against STS, custom bucket CNAME, verified TLS, streaming and externally controllable upload ID/list-parts/resume/abort. If insufficient, evaluate `aliyun-oss-client` for explicit multipart operations. Neither dependency/version nor those capabilities verified here; do not substitute generic S3 signing or enable ambient credentials.

Require old Python pass → injected fault detected → restored pass, isolated synthetic TLS only:

- Token 156 no flash/OSS/lookup; missing task, unsupported provider, incomplete/expired STS, fullEndPoint vs bucket + endPoint, wrong host/cert, no secrets in output/checkpoints.
- Verify PUT bytes including empty, exactly 50 MiB and +1; resumable two-worker path, failed resumable fallback except cancellation, progress bytes, no premature success.
- Limited 100 KiB −1/exact/+1, 1–8 MiB dynamic parts, shared rate charge before send (T-TL-01/02); ordered ETags, abort once on failure/cancel, abort failure must not mask original error.
- Drop connection mid-part, retry budget, restart with paginated remote parts, changed source or object, no duplicated completion, cancel during throttle/PUT/complete. Distinguish legacy behavior from proposed changes.
- Poll 147 then fileId, 30 empty attempts, terminal error, cancellation during wait, no lookup on failed physical write; assert progress and cleanup separately. CLI-EXT-07 does not establish any of these.
