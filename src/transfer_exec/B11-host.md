# 763047d 正式 Web 宿主接线复验

`molly-host-763047d` 从 `763047d` 顺序移植 `f6dd864`、`23eb802`、`11d0bd5`、`82821df`，调度、路由、下载核心与原分支一致。`main.rs` 启动时构造单个 Scheduler；`web.rs` 沿用原鉴权、快照和单文件入口，合并六个控制路由。`transfer_host.rs` 在锁内取配置快照和并发上限，释放锁后构建共享 CloudClient；刷新补丁通过与 Web 共用的 ConfigStore 合并保存，不以启动快照覆盖设置。每次尝试只用 fileId 获取签名地址，不把 URL 或云异常写入任务。并发上限仍在启动时读取。

无账号或缺少 P0-A 所需的隔离传输配置时，任务失败，不发起直连。CloudClient 仍仅允许回环 HTTPS CONNECT 代理与独立 CA，未添加生产假解析器、域名覆盖或禁用 TLS 验证的选项。此次验证覆盖正式二进制和真实 CloudClient 代码路径，但上游全部模拟，不代表直连生产云已开放。

## Windows debug / offline

- `cargo fmt --check`、`cargo clippy --offline --all-targets -- -D warnings`、`cargo test --offline` 通过：库 33、二进制 53。初次本地 checkout 的 index.html 因旧 CRLF 与当前 `-text` blob 不同，确认只有换行差异后恢复到 HEAD 字节再测；资产无提交差异。
- 正式 EXE SHA256 `546dc65b5543e2999b9e5435309a12c402ddb3de729f72893b79971795e6452f`。导出 `ed41489` B11、`f616ca2` 隔离 TLS fixture、`a422a06` 根 CLI 和 Python 模块。独立启动器为 Rust 进程传入 fixture 的回环代理和 CA，代理仅将 `POST /userres/v1/get_res_download_url` 转至每例 B11 MockCloudApi；文件字节仍来自 MockFileSource。未修改裁判或临时改写宿主。选择 Rust QC01–10，另转接 LG02/06。两轮均仅 QC08、10 失败，末轮 `Ran 12 tests in 23.500s / FAILED (failures=2)`，18 次云 API 请求均经隔离 TLS 代理。
- QC01 字节和进度通过；QC02 取消清理通过；QC03 失败保护通过；QC04 三轮各 1 GET，failed → failed → completed；QC05 双槽四文件通过；QC06 skip/rename/overwrite 共 2 GET；QC07 同 ID 共 1 GET；QC09 截断失败、好文件及目录保护通过。所有源 GET 无 Range。LG02 活动和排队取消、LG06 批量和删除通过。
- QC08 重启后快照仍为空，沿用 B11.md 仅设计、未重放。QC10 旧 CLI 帮助通过后 Rust `--help` 启动 Web，2 秒超时，八子命令未接。
- 追加隔离检查：错误 CA 失败且无上游应用请求；过期合成凭据刷新一次后成功下载，重读配置确认新令牌和无关字段均保留；启用密码时八个入口匿名均 401；缺少 CA 时明确失败、无文件。未接触真实云、NAS，未验 CDN HTTPS、发布构建或真实令牌。
