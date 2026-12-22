# D20 · 剩余认证流程（设备码/轮询/SMS）与云认证路由

## 边界与基线

- 基线分支：`cruz0407/d20-auth-flows`，基于 `origin/main = 429a8b4`。
- 旧版封存行为基线：`a422a06`（根 `cli.py` 八命令、`guangyapan/web_server.py` 认证路由、
  `guangyapan/client.py` OAuth/SMS/设备码实现）。
- 仅新增/修改：`src/cloud/auth_flows.rs`、`src/cloud/auth_routes.rs`、`src/cloud/mod.rs`、
  `src/cloud/account.rs`、`src/cloud/README.md`、`src/web.rs`（仅模块声明 + `.merge`）、
  `tests/auth_parity/`。未改 `AppState`、既有路由语义、旧版包、归档、CI、D5/CLI 裁判断言或证据；
  未推送、未发布、未访问真实云/NAS/OSS，TLS 校验保持开启，无重定向和直连回退。
- 所有云流量都经一次性 CA + 回环 CONNECT TLS 假云（`tests/auth_parity/fake_cloud_auth.py`，
  只读复用 `tests.parity.mock_cloud.FakeCloud` 与 `tests.remaining_parity.fake_cloud_remaining`），
  上游只绑定 `127.0.0.1`。假云测试凭据全部为合成值；生产代码的 OAuth 应用身份已按 D26 恢复为封存旧版常量，假云不校验其具体值。

## 实现范围

- `src/cloud/auth_flows.rs`：在既有 `CloudClient` 上补齐
  - `create_device_authorization`：`POST /v1/auth/device/code`，成功载荷剔除 token/secret 字段但保留
    `verification_uri_complete`；HTTP/非 JSON/传输出错返回 `{"error": ...}`。
  - `poll_device_token`：`POST /v1/auth/token`（`urn:ietf:params:oauth:grant-type:device_code`），
    保留旧版 `pending` / `slow_down` / `expired`（“二维码已过期，请点击刷新”）/
    `denied`（“用户已取消或拒绝授权”）/`failed` /`success` 状态；令牌必须经 `/v1/user/me`
    校验后才提交，响应不带 token。
  - `send_sms_code`：旧版手机号校验与 `phone_prefix` 归一化、`/v1/shield/captcha/init` 滑块判定、
    `/v1/auth/verification` 发送、`verification_id`/`is_user` 返回与账号错误本地化映射。
  - `login_with_sms_code`：验证码校验（纯数字）/`verification_id` 校验、`/v1/auth/verification/verify`、
    登录用户走 captcha + `/v1/auth/signin`、新用户走 `/v1/auth/signup`（带生产 `client_secret`），
    成功后校验资料再持久化 `access_token`/`refresh_token`/`sub`/`expires_at`。
  - 错误/超时/脱敏：每次账号请求 10 秒超时；错误文本剔除调用方已知的手机号、验证码、
    `verification_token`、当前/候选 token、URL 及控制字符；配置不存验证码或 captcha token。
- `src/cloud/account.rs`：新增 `accept_with(access, refresh, ttl, sub)` 复用的“先校验后提交”路径，
  保留原有 401 轮换与持久化回滚语义。`login_with_tokens`/`logout` 行为不变。
- `src/cloud/auth_routes.rs`：独立路由模块，由 `web.rs` 最小 `.merge(auth_routes::routes())` 接入：
  - `POST /api/auth/device-code`、`/api/auth/poll-login`、`/api/auth/send-sms`、
    `/api/auth/sms-login`、`/api/auth/token-login`、`/api/auth/logout`
  - 全部沿用 `is_authenticated` + `unauthorized_response`（未授权 401
    `{"error":"需要验证 Web 访问密码","web_auth_required":true}`，不触达云端）；
    畸形 JSON 400 `{"error":"请求格式无效"}`；缺隔离环境/持久化失败显式 500，不伪造成功。

## 运行（仓库根目录）

```bash
# Rust 目标共享契约（11 用例）
PYTHONDONTWRITEBYTECODE=1 PYTHONIOENCODING=utf-8 \
  AUTH_TARGET_EXE="$(pwd -W)/target/debug/guangyapan-rs.exe" AUTH_TARGET_ARGS="" \
  python -m unittest discover -s tests/auth_parity -p "test_auth_contract.py" -v

# Rust 目标加固契约（6 用例，含 10 秒超时用例）
PYTHONDONTWRITEBYTECODE=1 PYTHONIOENCODING=utf-8 \
  AUTH_TARGET_EXE="$(pwd -W)/target/debug/guangyapan-rs.exe" AUTH_TARGET_ARGS="" \
  python -m unittest discover -s tests/auth_parity -p "test_auth_hardening.py" -v

# 旧版封存可观察行为基线（不设置 AUTH_TARGET_*，默认 python main.py）
PYTHONDONTWRITEBYTECODE=1 PYTHONIOENCODING=utf-8 \
  python -m unittest discover -s tests/auth_parity -p "test_auth_contract.py" -v

# 5 个注错负对照（临时修改源文件 -> 重建 -> 运行对应断言 -> 还原并重建干净二进制）
PYTHONIOENCODING=utf-8 PYTHONDONTWRITEBYTECODE=1 \
  python tests/auth_parity/run_negative_controls.py
```

Windows Git Bash 用 `pwd -W`；Unix 用 `pwd` 且去掉 `.exe`。

## 覆盖矩阵

| 测试方法 | 行为 | 主要断言 |
| --- | --- | --- |
| `test_AUTH_01_device_code_success_and_error_contract` | AUTH-01 设备码 | account 主机/POST/`client_id`/JSON 头；成功载荷透传；JSON 错误与 `HTTP 502` 非 JSON 错误；失败不写 token |
| `test_AUTH_02_poll_login_status_mapping` | AUTH-02 轮询错误/超时/取消 | `authorization_pending`/`slow_down`/`expired_token`/`access_denied`/通用错误/非 JSON；`grant_type`/`device_code` 转发 |
| `test_AUTH_02_poll_login_success_persists_validated_session` | AUTH-02 成功登录 | 返回 `success` + `is_logged_in` 用户；响应无 token；持久化 access/refresh/sub/`expires_at`（按 `expires_in`）；`/v1/user/me` 用新 Bearer 校验一次 |
| `test_AUTH_03_send_sms_validation_and_slider_captcha` | AUTH-03 校验/滑块 | 非法手机号零网络；`phone_prefix` 归一化；captcha `action`/`meta`/账号头（`x-device-id`/`x-device-name`/`x-device-model`/`x-sdk-version`/`x-protocol-version`/`accept-language`）；滑块错误文案且不发短信 |
| `test_AUTH_03_send_sms_success_and_error_mapping` | AUTH-03 发送/错误映射 | 成功 `verification_id`/`is_user`；`x-captcha-token` 透传；`device_id` 持久化；缺会话 ID 错误；`too frequent`/details/`verification_code`/`captcha_required` 中文本地化 |
| `test_AUTH_04_sms_login_validation_and_verify_errors` | AUTH-04 校验/验证 | 手机号/会话 ID/验证码校验零网络；验证码纯数字清洗；缺 `verification_token` 错误；`invalid_verification_code` 映射 |
| `test_AUTH_04_sms_login_success_persists_validated_session` | AUTH-04 登录成功 | verify -> captcha -> signin -> user/me 顺序；signin body/headers；持久化 token/sub；响应与配置不泄露验证码/`verification_token`/captcha token |
| `test_AUTH_04_sms_signup_flow_without_captcha` | AUTH-04 新用户注册 | verify -> signup -> user/me（无 captcha）；signup body 含 `client_secret`；持久化 token/sub |
| `test_AUTH_ROUTES_require_web_password` | 路由鉴权 | 六个认证路由未授权均 401 + `web_auth_required`，零云端请求；密码登录后可用 |
| `test_AUTH_ROUTES_malformed_json_returns_400_without_cloud` | 畸形 JSON | 四个解析路由 400 且含“请求格式无效”，零云端请求 |
| `test_TOKEN_login_and_logout_routes` | AUTH-04 资料/登出 | token 登录校验并持久化、响应不泄露 token；logout 返回 `{"code":0,"msg":"已退出登录"}` 并清空 access/refresh/sub/`expires_at` |
| `test_HARD_01_explicit_test_transport_without_ca_fails_closed` | 显式测试传输缺 CA | 仅设置 `GUANGYAPAN_TEST_CLOUD_PROXY` 而缺 `GUANGYAPAN_TEST_CLOUD_CA_FILE` 时六路由 500 `云端请求失败`，不出现“回环/TLS/Isolation/证书”字样，黑盒代理 0 CONNECT，配置不变 |
| `test_HARD_02_unvalidated_profile_rolls_back_old_session` | 校验回滚 | 资料校验失败返回 `failed` 且旧会话保留；200 无 `access_token` 不提交且不调 profile；旧会话仍可用 |
| `test_HARD_03_error_messages_never_echo_secrets_or_urls` | 脱敏 | 设备码/SMS 发送/SMS 校验/轮询错误回显 URL、手机号、验证码、会话 ID、当前 token 时均输出 `请求失败，已隐藏敏感信息` |
| `test_HARD_04_device_code_strips_unexpected_secret_fields` | 载荷脱敏 | 设备码响应保留 `verification_uri_complete`，剔除意外 `access_token`/嵌套 `client_secret` |
| `test_HARD_05_transport_drop_maps_to_safe_failure` | 传输错误 | 上游断开连接快速返回 `failed`/`云端请求失败`，旧会话保留 |
| `test_HARD_06_timeout_maps_to_safe_failure_and_preserves_state` | 超时 | 上游延迟 11.5s 时约 10s 超时返回 `failed`/`云端请求失败`，旧会话保留；超时后重试仍可成功 |

## D26 更新（生产 TLS / 登录修复）

- 生产 `CloudClient::from_env` 不再读取通用 `HTTPS_PROXY`/`SSL_CERT_FILE` 作为必填隔离配置：默认直连 `api.guangyapan.com` / `account.guangyapan.com`，使用系统/webpki 证书链校验，保持 `https_only`、无重定向、无自动重试与 10s/30s 超时；请求前校验官方 HTTPS 域名。
- 回环 CONNECT + 私有测试 CA 传输只在显式提供 `GUANGYAPAN_TEST_CLOUD_PROXY=http://<loopback IP>:<port>` 与 `GUANGYAPAN_TEST_CLOUD_CA_FILE=<PEM>` 这一对测试变量时启用；半对、非回环代理或不可读 CA 返回内部 `Isolation`，认证路由统一映射为 `云端请求失败`，不再向前端返回“需要回环代理与独立 TLS 信任证书”。
- 本目录 `harness.py` 仅为假云 fixture 注入这对显式测试变量；旧版 Python 目标继续通过原有 `HTTPS_PROXY`/`SSL_CERT_FILE` 隔离。`HARD-01` 相应改为验证显式测试传输缺 CA 时 fail-closed 且不泄露测试文案。
- 生产 OAuth 身份改为封存旧版 `a422a06` 的 `client_id`/`client_secret`（官方账号端会拒绝合成身份）；请求路径、账号头、响应解析、状态映射与手机号/验证码/token/URL 脱敏保持不变。
- 新增 Rust 单测与 `tests/cloud_transport_prod.rs`：无测试环境变量时生产 builder 不报 `Isolation`；完整显式测试对可用；官方域名允许/非官方拒绝；注入测试根时正常证书通过、错误证书拒绝。
- D26 回归结果：`cargo test --offline`（库 96 + 二进制 89 + 集成 1）全绿；本目录契约 11/11、加固 6/6；`tests/remaining_parity` 云端 FILE 4/4、上传/版本 5/5、STRM 4/4（Rust 目标）。真实 fnOS/NAS 登录与真实公网 TLS 仍未验证。

## 结果（本机隔离运行）

| 验证 | 结果 |
| --- | --- |
| 旧版基线 `test_auth_contract.py` | 11/11 通过（`evidence/baseline_legacy.out`） |
| Rust 契约 `test_auth_contract.py` | 11/11 通过（`evidence/rust_contract.out`） |
| Rust 加固 `test_auth_hardening.py` | 6/6 通过（`evidence/rust_hardening.out`） |
| 注错负对照 | 5/5 命中（`evidence/negative_control_results.json`） |
| `cargo fmt --all -- --check` | 通过 |
| `cargo clippy --offline --all-targets -- -D warnings` | 通过 |
| `cargo test --offline --lib` | 84 passed |
| `cargo test --offline --bin guangyapan-rs` | 71 passed（含 auth_routes 2 项） |
| D5 云端契约 `tests.remaining_parity.test_cloud_file_offline_contract`（Rust 目标） | 4/4 通过 |
| D10 CLI 审计 `run_audit.py --skip-build`（Rust/旧版） | Rust 23/23、旧版 23/23、负对照 10/10 |

关键红绿记录：
- 首轮单测 `sensitive_text_and_payload_are_masked` 红：含控制字符的错误文本在去控制字符后与后续文本拼接，
  未整体脱敏；改为先判定控制字符直接返回隐藏文案后转绿。
- 首轮 `cargo clippy -D warnings` 红：`or_else(|| ...)` 可简化为 `or(...)`；修正后通过。
- 负对照 `NC-AUTH-01..05` 每次仅注入 1 处可观察错误，对应共享/加固断言均变红后还原复绿。

## 与旧版基线差异（不复刻旧缺陷）

1. 设备码/SMS 登录成功但资料校验失败或上游未返回 `access_token` 时：旧版仍写配置并回报成功；
   Rust 返回 `failed` 且保留旧会话（`HARD-02`）。
2. 上游错误回显 URL/token/手机号/验证码时：旧版原样返回；Rust 脱敏为
   `请求失败，已隐藏敏感信息`（`HARD-03`）。
3. 设备码成功载荷含意外 token/secret 字段时：旧版透传；Rust 剔除（`HARD-04`）。
4. 传输断开/超时：旧版返回包含底层异常的 `str(e)`；Rust 返回固定 `云端请求失败`。

上述加固项仅在 Rust 目标运行（`test_auth_hardening.py`）；旧版共享契约 11/11 仍通过。

## 未验 / 明确缺口

1. 真实公网 `account.guangyapan.com` 设备码、滑块/短信下发、真实短信到达与真实 OAuth
   应用凭据未验；D26 已将生产身份恢复为封存旧版常量并保留 TLS 校验，但真实公网登录仍待真机验证。
2. 真实 NAS/FPK 部署、`guangyapan.service` 重启与浏览器登录弹窗 UI 渲染未验；本轮限定本地隔离。
3. 客户端在半途断开单次请求时的服务端在途取消回滚未实测；取消语义覆盖旧版
   `access_denied` 状态、transport drop 与超时回滚。
4. 设备码 `slow_down` 的轮询间隔调整由前端负责，本轮只验证服务端状态透传。
5. 真实登录态的后续文件/上传/传输操作未在本组重跑（D5/D17 既有契约保持通过）。
6. 未执行 `git push`、未发布 FPK、未运行 `deploy_to_nas.py`（任务边界要求不碰真实 NAS）。

## 证据

- `evidence/baseline_legacy.out`：旧版封存目标 11 用例全绿。
- `evidence/rust_contract.out`：Rust 目标 11 用例全绿。
- `evidence/rust_hardening.out`：Rust 加固 6 用例全绿。
- `evidence/negative_control_results.json`：5 项注错命中记录（脱敏，仅 ID/说明/退出码/耗时/命中标记）。