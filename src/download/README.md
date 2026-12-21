# C7 下载适配与隔离验证

基线 molly `8a4327f`。未改主 crate、队列、CLI 或裁判。Rust ≥1.89；在临时 crate `c7`（edition 2024）的 `src/lib.rs` 中声明 `pub mod download;`，复制 `mod.rs` 与 `tests.rs` 到 `src/download/`，仅测试时将 `probe.rs` 复制为 `src/main.rs`。依赖：

```toml
[dependencies]
gosh-dl = { version = "=0.7.0", default-features = false, features = ["http"] }
tokio = { version = "1", features = ["full"] }
tokio-util = "0.7"
thiserror = "2"
tempfile = "3"
serde_json = "1" # 仅探针
```

`download` 默认不覆盖；`run` 提供 Options。新下载使用 gosh-dl 0.7.0 的 ConnectionPool 客户端和 acquire_download，直接 GET，不探测或主动重试。仅接受无 Content-Range 的 200，按块写入并核对长度；未知长度仍需正常 EOF。只有已验证的非空前缀续传使用 HttpDownloader（保留其 HEAD/Range 探测行为，关闭内部重试）。两条路径都使用 reqwest/rustls 并校验证书。目标同目录私有暂存，成功后再核对引擎长度及可选外部长度，最后 persist；未知/零长度不产生百分比。进度在发布前最多 99%，不把带签名 URL 的引擎错误直接传给 UI。不要在生产开启含 URL 的上游 trace。超时/取消丢弃传输 future，临时目录析构清理；异常断电后的残留清理由宿主补充，当前启动扫描不保证覆盖随机暂存目录。

## C13 回环复测（b1c39cb）

- 无 HEAD/Range 源，原版记录 HEAD 405 → GET bytes=0-0 → 普通 GET。修复后完整响应、500、短流、意外 206 均仅一次普通 GET，后三者失败不发布。已有 524288 字节可信前缀时，支持 Range 的源仅一次 GET 从 524288 开始取后半，最终 1 MiB 逐字节一致。
- 临时复制 B11 回环宿主（核对 transfer_exec 源码同 23eb802），替换下载模块；`cargo test --offline --lib download` 10/10，`cargo clippy --offline --lib -- -D warnings` 通过。依 B11.md 选 Rust 运行 QC04、QC07，分别记录 `/flaky` 三轮共 3 GET、`/file` 重复入队共 1 GET，均无 Range，2/2 通过。
- 原样复跑 17bae8c E/R 共 11 项，原始三处失败与下方 C7 记录相同：E04/E07 启动前 cwd 不存在，按原独立启动器补目录后 2/2 通过；E-R2 仅 legacy-builtin 失败，Rust 子项无失败。自签 HTTPS 拒绝及旧文件保护通过。未跑全量 Rust 队列或可信 TLS 正例。

## 宿主边界

队列持有目标路径独占权、并发槽、任务取消令牌、重试次数和冲突决策。每次尝试重新解析 signedURL，传可信长度、限速和截止时长，进度回调只做轻量状态更新；仅 Ok 才 completed，Cancelled 单独归类，其他错误 failed。全局共享限速尚未接线，目前限速按单次调用。替换须显式 replace；仅在已验证相同对象版本和前缀时同时开启 resume_verified_prefix，否则从头取。探针按裁判 resume 输入信任种子，不可用作生产入口；普通已有文件并非可信断点。还需队列层持久化版本验证信息及处理取消与发布竞争。测试桥无跨进程取消。

封存 `a422a06:cli.py` 八命令：无命令或 server 进入 Web 宿主；list 调 list_files；download 调 get_download_url 后与 Web 共用上述任务执行器，进度转终端输出，退出码区分失败/取消；magnet、torrent 分别调用 cloud_add_magnet、cloud_add_torrent（读取本地种子）；tasks 调 list_cloud_tasks，非本地队列；upload 调 upload_file 并桥接进度；mkdir 调 create_folder。尚需共享配置/登录上下文、命令参数及输出适配、云 API 绑定、任务取消与退出码映射，不另造下载器。

## 脱敏验证记录

- 保留原 WIP 单测，临时空模块首次 `cargo test` 红（33 个未定义类型/函数错误），接线后 `cargo fmt --check`、`cargo test`（7/7）、`cargo clippy --all-targets -- -D warnings` 通过。覆盖已知长度短流、坏 chunk、已有 GOOD 保护、无残留、无提前 100、未知长度、取消、超时、错误与重试。
- 临时解出 `17bae8c:tests/download_parity` 和 `a422a06:guangyapan`，`cargo build`，设置 DOWNLOAD_PARITY_ENGINE_CMD 为探针绝对路径；`python -B -m unittest tests.download_parity.test_dlp_http_resume tests.download_parity.audit_engine_http_contract tests.download_parity.test_dlp_queue -v`。原始 19 项、3 个失败：E04/E07 engine-command 均 `ok=False raised=NotADirectoryError(20, ..., None, 267, None) events=0`（adapters.py 启动前 cwd 尚不存在）；E-R2 legacy-builtin `AssertionError: True is not false`，属 LEGACY-DEFECT-01。E01–03、05–06、E-R1 通过，E-R2 的 engine-command 子项无失败；E08–09 仅验证源，Q01–08 仅旧版队列通过，不代表 Rust 队列已接线。
- 获批独立取证启动器仅对 E04/E07 在 subprocess.run 前核验命令及隔离临时目录，执行 `Path(kwargs['cwd']).mkdir(parents=True, exist_ok=True)` 再原样调用，未改裁判或断言。`Ran 2 tests in 4.626s / OK`，待裁判所有者复核。
- `python -B src/download/https_probe.py <探针绝对路径>`（需 openssl）：回环自签 IP SAN，Python 显式信任后读取成功，Rust 默认信任拒绝、原文件不变且无残留。未改系统根证书；Rust 可信证书正向下载仍未验证。未访问真实云或 NAS。
