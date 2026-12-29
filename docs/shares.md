# 分享、分享内搜索与转存

协议依据：[光鸭协议参考](guangyapan-api-skill-reference.md) B.10 §7.10、C.5、C.6、C.9、D.2、E 和 F.12；补充核对官方 Skill 1.0.3 的 `references/operations.md`、`protocol.mjs`、`commands.mjs`、`api-client.mjs`、`file-operations.mjs`。沿用 Rust Cloud Web 的认证、设备头、HTTPS、禁跳转和响应大小限制，未接入 Node 运行时。

## 文件页

- 勾选 1–100 个文件或文件夹，点 **创建分享**。可直接使用默认设置，也可指定标题、有效秒数、提取方式和免登录下载。生成后复制分享信息；浏览器不支持剪贴板时可手动复制。链接创建并不代表内容已经可见，不要因搜索暂时没有结果而反复创建。
- 点 **转存分享**，粘贴 HTTPS 链接和可选提取码。不填关键词查看分享根目录；输入关键词在分享内搜索，可加载更多、跨页勾选。更改链接、提取码或关键词会重置选择。检查目标目录（默认为当前网盘目录，可点选更改），点 **转存所选**。只提交勾选的文件 ID，不追加后来出现的项目。
- 转存提交后按任务 ID 每秒查询。查询异常时可继续查询原任务，不重新提交。关闭窗口会清除分享信息、停止本地等待，**不能撤销云端任务**。如需稍后查询，请先记下任务 ID；本功能不将分享链接、提取码或轮询记录持久化。提交结果不确定时请先检查网盘，不要直接重试。

## Web API 与 CLI

**Web**：`POST /api/share/{action}`，`Content-Type: application/json`，最大 64 KiB；沿用 Web 密码会话（Cookie 或 `X-Web-Session`）并要求已登录云账号。只在可信环境经安全连接提交，不把链接、提取码或会话放进 URL。响应 `Cache-Control: no-store`。仅创建成功响应包含用于交付的链接和可选提取码。

**CLI**：`guangyapan-rs share <action>` 从标准输入读取同一个 JSON 对象（直到 EOF），成功时标准输出一行 JSON，失败时非零退出并在标准错误输出安全错误码和说明。不要在命令行参数、共享终端日志或流水线中传递或记录分享信息。示例：可信调用方经私有管道向 `guangyapan-rs share create` 写入 `{"remote_ids":["<文件ID>"]}`。`share save` 返回提交回执，请用 `share status` 和 `{"task_id":"<回执ID>"}` 查询，不要把提交当完成。

| action | JSON 请求（可选字段不用时省略，不传 null） | 成功结果 |
| --- | --- | --- |
| `create` | 必填 `remote_ids`；可选 `title`、`share_type`、`code`、`validity_seconds`、`download_type` | 实际提交的 `title`、`shareUrl`、可选 `code`，不把 `shareCode` 当作提取码 |
| `roots` | `share_url`，可选 `code` | 根目录全部可见项，最多 100 项；超过时改用 `search` |
| `search` | `share_url`、`keyword`（1–512），可选 `code`、`page`（0–10000000，默认 0）、`page_size`（1–100，默认 100） | 与 `roots` 一样，`items` 含 `id/name/type/size/parent_id`，另有 `page/page_size/total/has_more`；未知总数为 null |
| `save` | `share_url`、`target_parent_id`（空串为根，最长 512，不允许 `*`），可选 `code`、`remote_ids` | `state: SUBMITTED`、`task_id`、提交项数 `count` |
| `status` | `task_id` | `task_id` 及 `state: PENDING / RUNNING / COMPLETED`，失败为 `REMOTE_OPERATION_FAILED` |

- `remote_ids` 为 1–100 个互不重复的非空字符串，每个最长 40。`save` 省略该字段时按游标固定首次预检的可见根项；显式传入时校验分享文件详情。`share_url` 最长 2048，须为 `https://guangyapan.com` 或 `https://www.guangyapan.com` 下含 `/s/<分享ID>` 的链接，不访问用户提供的地址。访问分享时显式 `code`（1–64）优先于链接的 `code`，链接内 `shareCode` 只用于转存。
- `title` 长度 1–255；默认取首项名称前 112 个 UTF-16 单元，不拆代理对，多项追加 `等N个文件`。`share_type`: 0 无提取码、1 随机（默认）、2 自定义（仅此模式必须传 4 位英文字母或数字 `code`）。`validity_seconds` 为 0–31536000 整数，默认 0 永久；`download_type` 默认 1 普通流量，仅明确需要免登录下载传 0。固定 `maxRestoreCount:0`，不支持限制转存次数。
- API 错误包含 `error`、`code`、`retryable`，有数字业务码时可附 `api_code`。`SHARE_INVALID`（200/201/202）失效，`SHARE_CODE_INVALID`（203/209）需修正提取码，`SHARE_SELF_RESTORE`（同账号或 204）不支持自转存，`SHARE_FILE_REJECTED` 文件不允许分享，`SHARE_FILE_NOT_FOUND` 所选项已不可用。`SHARE_CONTENT_UNAVAILABLE` 暂无可见项，稍后可重试；`TOO_MANY_SHARE_ROOTS` 应搜索后显式选择。限频返回 HTTP 429；`REMOTE_RESULT_UNKNOWN` 不自动重发。API 不提供跨调用幂等键，外部调用方应保存回执、避免并发重复写入。

## 隔离验证

- `cargo test --offline --lib share`；`cargo build --offline --bin guangyapan-rs` 后运行 `python -m unittest tests.parity.test_shares`（临时配置、回环 TLS FakeCloud）。
- `node tests/ui_parity/test_share_panel.mjs`（开发测试，独立临时无头 Chrome、阻断外部网络、模拟 fetch）；覆盖小屏、选择、分页、重复点击、失败续查和关闭后的迟到响应。
- 不包含真实账号、分享审核时间、NAS 或公网云接口实测。新分享搜索没有可见结果不证明分享为空、失败或失效。
