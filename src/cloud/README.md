# Native cloud port (isolated transport)

Review of the recovered WIP on 6d97a71: checked a422a06 CLI's eight commands and client calls against a163bcd, B6/B8 and B9 (f616ca2). The original session was immutable, with no expiry, profile validation, rotation, persistence, logout or usable STS grant. Signature-only tests cannot establish B9 compatibility. The B9 Python oss2 import and byte-transfer assertions require a separate transfer adapter.

Wiring for the integrator, not a change to the executable: add `pub mod cloud;` to `src/lib.rs` and `reqwest = { version = "0.13.5", default-features = false, features = ["rustls"] }` to dependencies. `serde_json`, `thiserror`, `getrandom` and Tokio already exist on 6d97a71. Regenerate the lockfile in the integrating tree. No Python/curl subprocess in the Rust client.

`guangyapan_hash::cloud::CloudClient::from_env(&config)` takes a full `serde_json::Value`, not a path. Load a snapshot under the config lock, release the lock, then construct/await the client. Production requests go directly over HTTPS to the official `api.guangyapan.com` / `account.guangyapan.com` origins and verify certificates against the operating system/webpki trust store. No redirects, automatic request retries, arbitrary hosts, certificate-verification bypass or system-trust modification are allowed. The client sets the normal Bearer header on API requests. Client methods return `Result<Value, CloudError>` unless otherwise stated.

| Legacy entry | Async calls | Result and caller responsibilities |
|---|---|---|
| server | reuse the client from Web state | host handles routing, authorization and config lifecycle |
| list | `list_files(parent, 0, 100, 3, 1)` | data; one page, not `list_all_files` |
| tasks | `list_cloud_tasks(0, 20, 0)` | data; Web can request another page |
| download | `get_download_url(file_id)` | data contains `signedURL`/`urlDuration` or is empty. Transfer callers keep it internal; Web `/api/download-url` validates the origin before returning it. Transfer layer handles bytes, path and cancellation |
| magnet | `cloud_add_magnet(url, parent, None, name)` | envelope; inspect `data.taskId` or safe message, do not print raw JSON. `resolve_res` is separate for selection callers |
| torrent | `cloud_add_torrent(bytes, filename, parent, None, None)` | multipart resolution, then creation; envelope. Caller reads the file first |
| upload | `upload_token(name, parent, size, md5)` → `check_flash(task, gcid, cid)` → `uploaded_file(task)` | projected envelopes; caller supplies hashes, checks business codes and polls only after flash hit or real upload. Each poll is one request. Never treat preflight as delivery |
| mkdir | `create_folder(name, parent)` | envelope, inspect `code`, `msg`, `data.fileId` |

## Auth and transfer integration

- Construct once per account: `CloudClient::from_env(&snapshot)?.with_persistence(save)` then clone into Web/CLI tasks. `save: Fn(&Value) -> Result<(), CloudError> + Send + Sync + 'static` must merge the private patch into current config atomically under its own lock. Never hold that lock over an await. Without this callback changes are memory-only. Production uses the sealed legacy OAuth application identity (`a422a06` `guangyapan/client.py`) because the official account endpoints reject any other client; the values live in `src/cloud/mod.rs` and are never logged or returned in payloads.
- `login_with_tokens(access, refresh).await?` validates before publishing and returns the legacy success/failed JSON; `get_user_profile().await` returns the user or logged-out JSON; `logout().await?` clears tokens, sub and expiry. The client handles pre-expiry and one 401 retry. Account changes prevent replay across identities. For explicit invalidation use `contracts::AccountPort::refresh` with an observed `session_version().await`. Failed refresh emits a fixed, non-sensitive stdout diagnostic.
- Prefer `prepare_upload(name, parent, size, md5, gcid, cid).await?` over the projected preflight calls for non-instant transfer. Match `UploadPlan::Instant {file_id}`, `Flash {task_id}` or `Transfer(pending)`. Only `pending.transfer(&adapter, path).await?` releases the task ID after successful `StsPort::upload`; poll `uploaded_file(task_id)` after Flash or successful transfer. The host owns scheduling, cancellation and completion checks. Never print the private grant, config patch, raw provider data or download URL.
- D17 adds the remaining cloud Web routes and upload task layer (`src/cloud/business.rs`, `src/cloud/routes.rs`), merged by `src/web.rs` without changing `AppState`, auth or existing routes. See `docs/cloud-web-routes.md` for the route contract, download-origin validator, test matrix and remaining gaps.
- D18 wires the D16 signed OSS transport into those upload routes and the CLI via `src/upload/wiring.rs` and the internal `CloudClient::upload_transfer_token` envelope. `UploadCloud::upload_token` now returns the full internal STS/bucket/object fields (never logged, persisted or exposed) so physical transfers can run; missing `oss_allowed_hosts` fails explicitly before OSS requests. Browser folder upload endpoints are implemented instead of returning 501; see `src/upload/README.md` D18.
- D20 adds the remaining account flows (`src/cloud/auth_flows.rs`) and an independent auth router (`src/cloud/auth_routes.rs`) merged by `src/web.rs`: `POST /api/auth/device-code`, `/api/auth/poll-login`, `/api/auth/send-sms`, `/api/auth/sms-login`, `/api/auth/token-login`, `/api/auth/logout`. Device polling preserves legacy `pending`/`slow_down`/`expired`/`denied`/`failed`/`success` statuses; SMS follows captcha init -> verification -> signin/signup; every token response is validated through `/v1/user/me` and committed only after the profile check passes. Error text and device payloads strip tokens, secrets, control characters and URLs. See `tests/auth_parity/README.md` for the legacy baseline, red/green tests, negative controls and remaining gaps.
- D26 fixes the fnOS login failure (`需要回环代理与独立 TLS 信任证书`). `CloudClient::from_env` no longer requires `HTTPS_PROXY` or `SSL_CERT_FILE`: the production transport is direct HTTPS to the official hosts with platform trust verification, `https_only`, no proxy inheritance, no redirects, no automatic retries and 10s/30s timeouts. Every cloud URL is validated against the two official hosts before sending; other hosts, credentials, custom ports, fragments and plain HTTP are rejected. The isolated loopback-CONNECT + pinned-test-CA transport is reachable only when the explicit test-only pair `GUANGYAPAN_TEST_CLOUD_PROXY=http://<loopback IP>:<port>` and `GUANGYAPAN_TEST_CLOUD_CA_FILE=<test CA PEM>` is set; half a pair or a non-loopback proxy fails closed with `Isolation`, and auth routes map that internal diagnostic to `云端请求失败` so the login UI never displays test-transport wording. Generic proxy/CA environment variables on a real NAS cannot select the test transport. Production OAuth requests now use the sealed legacy `client_id`/`client_secret`; legacy request paths, account headers, response parsing, status mapping and secret/URL/phone/code redaction are unchanged.
- Not covered: real production network/TLS/OSS, real public OAuth/OTP endpoints (`AUTH-01..04` only verified against the loopback fake cloud), OSS physical bytes/network, browser folder end-to-end parity (`UP-03/04/05`), late logout vs in-flight response races, restart recovery, or final independent review.

## D26 transport verification (local, no real account)

- Rust unit tests (`src/cloud/tests.rs`): production client builds without `Isolation` when no test env is set; a full explicit test pair selects the loopback transport; half a pair, non-loopback proxy or unreadable CA returns `Isolation`; official URL allowlist accepts only `https://api.guangyapan.com` / `https://account.guangyapan.com` (rejects plain HTTP, port overrides, userinfo, fragments, suffix tricks and other hosts); a local rustls listener with an injected throwaway root verifies a valid certificate and rejects a wrong root without delivering a request; non-official request URLs are rejected before any connection.
- Integration test (`tests/cloud_transport_prod.rs`): in a clean process environment `CloudClient::from_env` succeeds without loopback proxy or test CA; generic `HTTPS_PROXY`/`SSL_CERT_FILE` are ignored by the production path; the dedicated test pair is required and half a pair fails closed.
- Isolated black-box suites: D20 auth parity (`tests/auth_parity`: contract 11/11, hardening 6/6) and D17/D5 cloud regressions (`tests/remaining_parity`: cloud file contract 4/4, upload/version 5/5, STRM 4/4) pass against the Rust binary through the explicit test pair. The test harnesses inject that pair only for cloud fixtures; generic env vars remain for the sealed legacy Python target.
- Still unverified: real fnOS/NAS deployment, real QR/SMS login against `account.guangyapan.com`, real token refresh, real certificate chain on the NAS, and the FPK build. No real account, cloud or NAS was contacted and nothing was pushed or released.

## Reproduce client checks

In a disposable copy wired as above, export unmodified `tests/parity` from 6e7ca09, `tests/cli_parity` from be5b5e1 and `tests/cloud_parity` from f616ca2 into the same tree. The example adapters are **test only**, never add them to a shipping target. In Git Bash:

```sh
mkdir -p examples && cp src/cloud/*probe.rs examples/
cargo test --offline --lib cloud::
cargo clippy --offline --lib --tests --examples -- -D warnings
cargo build --offline --examples
export PYTHONDONTWRITEBYTECODE=1
python src/cloud/tls_probe.py target/debug/examples/probe.exe
export CLOUD_CLI_EXE="$(pwd -W)/target/debug/examples/b9_probe.exe"
export CLOUD_SERVER_EXE="$CLOUD_CLI_EXE"
python -m unittest discover -s tests/cloud_parity -v
```

On Unix omit `.exe` and replace `pwd -W` with `pwd`. Windows isolated verification: recovered WIP failed CLOUD-REFRESH-01 at the list exit-code assertion (1 instead of 0). After implementation, the unchanged B9 suite passed 9/9 via the temporary Rust CLI/Axum adapter (LOGIN-01/02, REFRESH-01..05, UPLOAD-01/02). Only the test `StsPort` bridge runs Python in isolated mode with the two frozen B9 stub sources hash-checked; no production SDK or OSS calls. The separate B6/B8 module probe checked 11 success calls, 5 error calls, wrong CA rejection, plus B9 concurrent stale-401 rotation and failed persistence rollback. These are not full product or B6/B8 executable judge results. B9 negative controls are prior judge evidence, not rerun here.
