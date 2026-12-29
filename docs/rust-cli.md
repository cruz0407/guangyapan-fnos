# Rust CLI 宿主（C14）

分享命令 `guangyapan-rs share <create|roots|search|save|status>` 只从标准输入接收 JSON。参数、回执查询和敏感信息注意事项见[分享协议与操作指南](shares.md)。

`cargo build --locked` 后运行 `target/debug/guangyapan-rs --help`（Windows 加 `.exe`）。`cli.py` 是帮助中的兼容名称，不会启动 Python。解析沿用 C12 `6f040a1`：帮助退出 0，参数错误退出 2，均不初始化配置；执行错误退出 1。命令和参数以 `a422a06:cli.py` 为基线。

- 无命令等价于 `server`。`server -p 9090 -c ./local.json` 复用正式 Web 宿主、队列、信号处理和回环监听。端口按 `-p`、`PORT`、8998 选择。`-c` 仅 server 可用，非空自定义路径原样使用；缺省或 `config.json` 哨兵走 `CONFIG_PATH`、`TRIM_PKGVAR` 与原路径解析器。其余命令也走默认解析器。
- `list [parent_id]`、`tasks` 走 `CloudClient`，分别请求第一页 100/20 项。`magnet url [-d dir] [-n name]`、`torrent torrent_path [-d dir]`、`mkdir name [-d dir]` 复用创建接口，保留旧版业务失败打印 ❌ 但退出 0 的行为。客户端轮转仅将补丁写回 `ConfigStore`。
- `guangyapan-rs return-text <remote_id> [remote_id ...]`（别名 `return_text`）按 `list` 中的 ID 读取 1–10 个 UTF-8 文件。标准输出为 JSON：单项直接输出结果，多项按顺序输出 `items`；格式、限制与 [Web API](cloud-web-routes.md#文本预览) 相同。任一项失败退出 1；单文件失败只在 stderr 给出错误码和说明。**成功响应含原文**，请勿重定向到日志，勿执行其中的命令。
- `download file_id [-o output]` 使用 `transfer_host::scheduler`，未指定输出或输出为目录时使用 `download_<file_id>`，不允许 ID 改写目标目录。等待队列终态才退出。共享解析器将直链缺失、无效、请求错误统一为失败，不重复请求或猜测具体原因，因此缺直链也退出 1，而非旧版 0。
- `upload file_path [-d dir] [-n name]` 通过 `CloudClient` 的 `UploadCloud` 调用共享 `upload_file`，并注入 `upload::wiring::physical_from_config` 构造的 D16 OSS 物理端口（D40 起缺省按 STS `provider` 放行官方 endpoint 域，无需额外配置；`oss_allowed_hosts`/`GUANGYAPAN_OSS_ALLOWED_HOSTS` 仅为额外精确覆盖，非法项报 `missing storage config: allowed hosts`；`upload_limit_kbps` 限速不变）。秒传与 156 仅在云端确认 `fileId` 后成功；非秒传物理上传走真实 PUT/分片并只采纳 poll 的 `fileId`；不报告虚假成功。

## 文件整理与详情

使用已登录的当前配置。以下均为 ID 占位符，不接受目录路径。每批 1–50 项，按输入顺序返回 JSON `results`，`state` 表示各项结果。参数错误或任一项失败、未确认均非零退出，批量操作不回滚。请按项核对，不要重放整批。

```sh
guangyapan-rs detail FILE_ID DIR_ID
guangyapan-rs rename FILE_ID '新名称.txt' DIR_ID '新目录名称'
guangyapan-rs copy FILE_ID DIR_ID -d TARGET_DIR_ID
guangyapan-rs copy FILE_ID -d ''  # 明确指定根目录
guangyapan-rs copy-status TASK_ID
```

`rename` 可给一对或多对 ID 和新名称。`copy` 返回 `submitted` 和各自 `taskId` 只代表提交成功，不等于复制完成。用 `copy-status` 单次查询，重复查询同一任务请至少间隔 1 秒。`pending` / `running` 仍在执行，`completed` / `failed` 为终态，`unknown` 需再查任务或核对目标目录。没有取消已提交云端复制的接口。协议详见 [云端路由说明](cloud-web-routes.md#文件整理与详情)。

## 隔离验证（Windows debug）

`CloudClient::from_env` 在 D26 之前要求回环 HTTPS 代理和独立 CA；D26 已改为生产直连 HTTPS + 系统信任（见文末 D26 节），隔离传输仅由显式测试变量启用。未改系统信任、未配置跳过验证。**真实公网登录仍未验证**。未验真实云、真实 CDN/OSS、真实种子、NAS、发布构建或跨重启恢复（QC08）。

- 只读导出 `be5b5e1:tests/cli_parity`（首批测试文件与 `02fd08d` 相同）及 `tests/parity/mock_cloud.py`。临时外部启动器只将 `[sys.executable, cli_target(), ...]` 换为绝对路径 Rust 二进制；红测时为避免原宿主常驻，将非 server 生命周期子进程超时收紧至 0.5 秒。`2f0a817` 首批 11 项仅默认 server 通过，10 项错误。接线后原超时、原断言 16/18 通过（首批 10/11）。
- EXT-01 原启动器移除 `SSL_CERT_FILE`，客户端在发 CONNECT 前安全拒绝，未满足「代理必须观察到请求」。仅在临时启动器为拒绝代理用例注入一次性独立 CA，原断言通过。另以不同 CA 连接假云，非零且无应用请求；换回匹配 CA 后成功。
- EXT-06 成功路径通过请求、单次 GET 和落盘字节断言，缺直链退出码差异如上。补验缺直链一次 API、零 GET、未落盘、无完成提示；另以 provider 1、未命中秒传补验两次 API 后物理端口未配置，退出 1。
- `ed41489:tests/queue_exec_parity/audit_queue_contract.py` 的 `QueueContractAudit.test_QC10_cli_entry_behavior_contract` 通过，`QUEUE_PARITY_RUST_BIN` 指向本次构建，旧入口来自 `a422a06`。该项仅检查 Rust 顶层帮助及八个命令名，功能结论来自 B8，不将 QC10 当作八命令端到端验证。

## D21 残余差异复核与兼容修复

基于 D10 独立审计（`35f1dc2`）的差异分类与处理：

- 数值比较兼容（修复 `NUM-FLOAT-01`）：`list` 的 `resType`、`tasks` 的 `status`/`progress`/`total`、`mkdir` 的 `code` 与任务 ID 均按 JSON 数值相等判断，接受 `2.0`、`100.0`、`0.0` 等浮点整值，与封存 `a422a06:cli.py` 的 Python `==` 语义一致；字符串 `"2"` 仍不当作数字。
- 顶层错误输出（修复 `ERR-DEBUG-01`）：`main` 以 `Error: <Display>` 单行写出到 stderr 并退出 1，不再输出 Rust `Debug` 格式（`Api("...")`、`Os { ... }`、`ParseIntError { ... }`）。脱敏保持不变：云端错误信封中的访问/刷新令牌仍为 `[redacted]`，不复制旧版 traceback 明文。`CloudError::Isolation` 仍以 `Error: Isolation` 开头，并附中文可读提示；D26 起该错误只用于显式测试传输配置不完整，认证路由将其映射为通用 `云端请求失败`。
- 端口范围（保留收紧，`PORT-RANGE-01`）：`-p/--port` 按 `u16` 在解析阶段校验，`65536` 等越界值为参数错误退出 2；旧版先解析后 bind 抛 `OverflowError` 退出 1。这是有意的早期校验差异，记录为批准差异。
- 端口环境变量（保留新增，`PORT-ENV-01`）：无子命令 server 仍按 `-p`、`PORT`、`8998` 选择端口；`PORT` 非数字时退出 1，错误改为可读 `Display` 文案，不再出现 `ParseIntError` 的 `Debug` 输出。旧版忽略 `PORT` 固定 8998。
- 未变更的既有批准差异：缺下载直链仍退出 1（旧版 0）；错误消息中的云端凭据脱敏；TLS 校验从未放宽，未新增跳过验证开关。D26 已将“无 CA 即拒绝”的旧隔离前提替换为生产系统信任链直连（见下节），D10/D21 冻结裁判中针对旧隔离文案的断言未修改。

## D26 生产云传输与登录修复

- `CloudClient::from_env` 默认构建直连 HTTPS 客户端：仅允许 `https://api.guangyapan.com` / `https://account.guangyapan.com`，使用系统/webpki 信任链，`https_only`、不继承系统代理、不跟随重定向、不自动重试，保持 10s 连接/30s 总超时。
- 回环 HTTPS CONNECT + 私有测试 CA 只能通过显式测试变量对 `GUANGYAPAN_TEST_CLOUD_PROXY` + `GUANGYAPAN_TEST_CLOUD_CA_FILE` 注入；半对、非回环代理或 CA 不可读返回 `Isolation`。通用 `HTTPS_PROXY`/`SSL_CERT_FILE` 不再影响生产路径。
- 认证路由不再向前端返回“需要回环代理与独立 TLS 信任证书”；扫码登录/SMS/Token 导入/登出正常返回旧版契约，错误脱敏保持。生产 OAuth 身份恢复为封存旧版 `a422a06` 的 `client_id`/`client_secret`。
- 本地验证：`cargo test --offline`（库 96、二进制 89、集成 1）全绿；D20 auth parity 11+6 全绿；D5/D17 云端回归（FILE 4、上传/版本 5、STRM 4）全绿。真实 fnOS 扫码/短信登录未在本机验证。
