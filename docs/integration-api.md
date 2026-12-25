# 联动下载接口（配对授权，默认关闭）

光鸭提供一个通用的下载作业接口，供外部调度方（如 JavSP）提交磁链并查询落盘进度。光鸭本身不包含任何刮削/媒体库/预设逻辑。

从配对授权版本开始，**不再支持手工令牌**：没有 `token_hash`、`allowed_roots`、`GUANGYAPAN_INTEGRATION_TOKEN`，也没有“生成令牌哈希”的命令。连接只能由外部客户端发起配对、光鸭管理员在设置页“联动授权”区块点击同意后建立。旧配置中的 `token_hash`/`allowed_roots`/手工令牌字段会在启动迁移时被清除，旧手工令牌立即失效，直到重新完成配对。

## 配置

在持久化的 `config.json` 中保留 `integration` 段（`config.example.json` 已给出默认值）：

```json
"integration": {
  "enabled": false,
  "stability_seconds": 15,
  "max_attempts": 3,
  "reconcile_interval_seconds": 5
}
```

- `enabled` 缺省 `false`；关闭时所有 `/api/integration/*` 返回 `404`。开启后即可使用配对授权与作业接口，无需任何手工令牌。
- **推荐直接在设置页「🔗 联动授权」卡片操作**：卡片内的「启用联动接口」开关默认关闭，打开后即可配对，无需手动修改 `config.json` 或重启服务；关闭前会提示关闭期间外部配对与联动作业接口不可用，但已连接绑定与作业数据保留，重新开启后自动恢复。切换即时生效，也可由管理员直接调用接口：
  - `GET /api/integration-config`（沿用 Web 管理员会话鉴权）返回 `{"enabled": false}` 或 `{"enabled": true}`；
  - `POST /api/integration-config` 提交 `{"enabled": true}` 或 `{"enabled": false}`（严格布尔值，非布尔或缺失返回 `400`），原子写入 `config.json` 的 `integration.enabled`，保留 `stability_seconds`、`max_attempts`、`reconcile_interval_seconds`、`jobs_file` 等其它字段（缺失 `integration` 段时自动创建）；配置文件只读时返回清晰错误；
  - 开启时无需重启即可使用配对授权与作业接口；若联动授权或作业存储打开失败会返回错误并保持原状态；关闭时清空运行态与内存中的待确认请求，已持久化的已连接客户端（`integration_clients.json`）与作业（`integration_jobs.json`）保留，重新开启后恢复。
- 每个已授权客户端在批准时绑定**唯一一个联动目录**。批准会校验目录已存在、可写、不是符号链接路径、不包含 `..`/半成品隔离目录，并且位于允许的宿主范围内（配置的下载目录、STRM 输出目录或飞牛 `/volN` 卷/共享目录）。
- 每个作业落地到 `<联动目录>/<job_id>/`；失败/取消时移动到 `<联动目录>/.guangyapan-incomplete/<job_id>-<ts>/`，未校验文件不会出现在完成清单里。
- 已连接客户端持久化在配置文件同目录的 `integration_clients.json`（0600，原子写）。只保存 `client_id`、客户端名称/版本、凭据的加盐摘要、批准目录、来源 IP、连接/最后活动/撤销时间，**不保存明文凭据**。
- 作业持久化在 `integration_jobs.json`（0600，原子写）。重启后后台线程（`reconcile_interval_seconds`）会继续对账云端任务、恢复或补建本地下载、补判 `local_done`。
- 待确认配对请求只存在于内存中，有效期 5 分钟，按来源 IP 限流并限制最大待确认数量，过期后自动清理。

## 配对授权流程

1. 外部客户端（未登录）发起配对请求：

```http
POST /api/integration/pair/requests
Content-Type: application/json

{
  "client_name": "JavSP",
  "client_version": "1.0.0",
  "proposed_dir": "/vol1/1000/飞牛影视/11"
}
```

返回：

```json
{
  "request_id": "pair-...",
  "poll_token": "...",
  "expires_at": 1760000000.0
}
```

`poll_token` 只返回给发起方，不进入日志、管理页面或持久化文件；有效期为 5 分钟，同 IP 有限流。

2. 光鸭管理员在设置页“联动授权”区块看到待确认请求（来源 IP、客户端名/版本、申请时间、建议目录、剩余有效期），点击 **同意** 或 **拒绝**。
   同意默认使用客户端建议的现有刮削目录（如 NAS 宿主机 `/vol1/1000/飞牛影视/11`，JavSP 容器通过路径映射提交 `/video`）；管理员也可以显式指定批准目录，但越权/不存在/不可写/符号链接目录会被拒绝。

3. 外部客户端用 `X-Pair-Token` 轮询自己的请求：

```http
GET /api/integration/pair/requests/{request_id}
X-Pair-Token: <poll_token>
```

- 待确认：`200 {"status":"pending", ...}`；
- 已拒绝：`403 {"status":"rejected","code":"rejected",...}`；
- 已过期：`410 {"status":"expired","code":"expired",...}`；
- 已同意后的**第一次**轮询：`200`，一次性返回：

```json
{
  "status": "approved",
  "request_id": "pair-...",
  "client_id": "client-...",
  "credential": "...",
  "approved_dir": "/vol1/1000/飞牛影视/11",
  "target_dir": "/vol1/1000/飞牛影视/11"
}
```

- 已取回后再次轮询：`410 {"status":"consumed","code":"consumed",...}`；请求被消费，不能重复领取凭据。
- 错误的 `X-Pair-Token` 返回 `403`。

4. 管理员端点（沿用现有光鸭 Web 管理员会话鉴权，Cookie 或 `X-Web-Session`；JavSP 自己不能批准）：

- `GET /api/integration/pair/requests`：列出待确认请求；
- `POST /api/integration/pair/requests/{request_id}/approve`：同意（请求体可选 `{"approved_dir":"..."}`，默认使用申请中的建议目录）；
- `POST /api/integration/pair/requests/{request_id}/reject`：拒绝；
- `GET /api/integration/clients`：列出已连接客户端（名称、版本、来源 IP、批准目录、连接/最后活动时间，不含凭据/哈希）；
- `DELETE /api/integration/clients/{client_id}` 或 `POST /api/integration/clients/{client_id}/revoke`：管理员断开并吊销任意客户端凭据，立即失效。

### 客户端自助吊销（断开连接）

外部客户端（如 JavSP 的“断开连接”）没有光鸭管理员会话，可使用自己的配对凭据自助吊销自己：

- `POST /api/integration/clients/self/revoke`
- `DELETE /api/integration/clients/self`

请求头：`X-Integration-Token: <pairing credential>`。不需要也不接受光鸭 Web 管理员会话（仅带 `X-Web-Session` 或缺少/错误凭据均为 `401`）。该接口只吊销调用者自己的 `client_id`，请求体中的任何 `client_id` 都会被忽略，不能吊销其他客户端。

成功返回 `200`：

```json
{"success": true, "client_id": "client-...", "revoked": true}
```

成功吊销后，该客户端的旧凭据调用作业接口、`GET /api/integration/health` 以及自助吊销接口均返回 `401`；客户端从管理员 `GET /api/integration/clients` 列表中消失（撤销状态持久化到 `integration_clients.json` 的 `revoked_at`）。其他已连接客户端的凭据不受影响。

## 云端通道与账号要求

联动作业（创建、重试、查询对账与目录展开）使用光鸭当前已登录账号的官方云端通道，与设置页登录、云添加和云下载共用同一个账号客户端：同一 `cloudcollection` 接口、同一 token 刷新与持久化、官方 HTTPS/TLS 校验、设备头以及响应脱敏。提交的云端任务会直接出现在光鸭「云添加」任务列表（`/api/cloud-add/tasks`）中，并按正常云端任务下载进入光鸭任务/队列，不另建隐藏任务。

- **无需配置隔离代理**：生产环境不需要设置 `HTTPS_PROXY` 或 `SSL_CERT_FILE`；联动作业默认使用已登录光鸭账号云通道。
- **未登录时**：创建/重试联动作业返回 `502`：`{"code":"upstream","error":"光鸭账号未登录，请先在光鸭登录账号后再提交联动作业"}`；查询与后台对账在缺少登录态或云端暂不可用时不会崩溃，作业保持原状态并可稍后重试。
- **隔离校验环境**：`HTTPS_PROXY`（回环代理）与 `SSL_CERT_FILE` 组合的隔离代理通道仅保留给自动化隔离校验环境；只有没有已登录账号凭据且显式配置了这两个变量时才会使用，不属于生产配置路径。
- **受控端点**：账号云通道只允许固定的 `cloudcollection` 端点（`v1/resolve_res`、`v1/create_task`、`v2/retry_task`、`v1/list_task`），不接受任意 URL 或路径；业务码非 0 或 HTTP 错误统一返回脱敏错误，不外泄 token 或原始敏感响应。

## 资源解析接口

`POST /api/integration/resolve` 供已配对客户端在提交作业前解析磁链或 HTTP 资源，需带 `X-Integration-Token: <pairing credential>` 并受联动接口启用开关门控（未启用返回 `404 disabled`，缺少/错误凭据返回 `401`）。请求体：

```json
{"url": "magnet:?xt=urn:btih:..."}
```

使用已登录光鸭账号云通道调用官方 `v1/resolve_res`，并复用云添加 `/api/cloud-add/resolve` 的 `bt_payload`/`json_url_payload` 计算逻辑，返回与云添加完全一致的 success 负载：

```json
{
  "success": true,
  "type": "bt",
  "title": "Pack",
  "totalSize": 60,
  "formattedTotalSize": "60 B",
  "url": "magnet:?xt=urn:btih:...",
  "hasSubfiles": true,
  "files": [
    {"fileIndex": 0, "fileName": "A-001.mp4", "fileSize": 10, "formattedSize": "10 B", "selected": true},
    {"fileIndex": 1, "fileName": "B-002.mp4", "fileSize": 20, "formattedSize": "20 B", "selected": false}
  ]
}
```

- 支持 `magnet:` 与 `http://`/`https://` 资源；URL 类型返回 `type: "url"` 且 `hasSubfiles: false`。
- `files[].selected` 来自云端解析结果的 `excludeIndices`，与光鸭云添加默认选择一致。
- `url` 为空返回 `400 {"code":"bad_request","error":"URL 不能为空"}`；上游解析失败返回安全脱敏的 `502 {"code":"upstream","error":"..."}`；未登录且无可用云通道返回明确登录提示。

## 作业接口

所有作业请求需带 `X-Integration-Token: <pairing credential>` 头（独立于 Web 密码/Cookie 会话；不再有手工令牌）。作业的 `target_dir` 由服务器按该客户端批准的唯一目录强制生成/校验：可省略（默认使用批准目录），传入其他目录（越权、路径穿越、符号链接或非批准目录）直接 `403` 拒绝。返回的 `files.path` 仍是宿主机绝对路径。

- `GET /api/integration/health`（返回 `enabled`/`version`/`api`/`clients_count`）
- `POST /api/integration/resolve`（解析磁链/HTTP 资源，返回与 `/api/cloud-add/resolve` 相同的 success 负载）
- `POST /api/integration/jobs`
- `GET /api/integration/jobs`
- `GET /api/integration/jobs/{job_id}`
- `POST /api/integration/jobs/{job_id}/retry`
- `POST /api/integration/jobs/{job_id}/cancel`

作业只会出现在所属客户端请求的列表/查询中；其他客户端的 `job_id` 返回 `404`。撤销后旧凭据调用任何作业接口返回 `401`。请求/响应字段与状态机详见 `src/integration/commands.rs` 与 `src/integration_http.rs` 中的契约实现。

### 创建作业的选择与同名文件夹

- `selection` 可带 `file_indexes` / `file_names`；**省略或为空时默认采用解析结果中 `selected=true` 的文件索引**（与光鸭云添加默认选择一致，不再默认全选），显式 `file_indexes`/`file_names` 优先。`expected_files` 与提交云端 `create_task` 的 `fileIndexes` 只包含所选文件。
- **默认父文件夹（与手工云添加一致）**：`cloud_parent_id` 为空或省略时，不再把云端 `create_task` 的 `parentId` 传空（真实云盘根目录），而是按 Web 端手动云添加（`assets/web/index.html`）相同的发现规则读取账号根目录（`parentId=""`）：取列表顺序中第一个文件夹（`resType=2`，忽略同名文件）且文件夹名包含 `来自：云添加` 或 `来自: 云添加`，或等于 `云添加` 的目录，直接复用其 `fileId`（不重复创建）；根目录不存在时通过账号客户端在根目录创建 `来自：云添加`。解析/创建出的真实 folderId 写回作业并持久化到 `cloud_parent_id`，后续失败重试与重启直接复用同一父文件夹；显式传入的非空 `cloud_parent_id` 始终优先，跳过根目录查找/默认文件夹创建。
- **默认父文件夹失败安全**：根目录列表失败、默认文件夹创建失败或返回空 folderId 均返回脱敏的 `502 {"code":"upstream","error":"..."}`（含「解析默认云文件夹失败」/「创建默认云文件夹失败」前缀，不泄露 token/凭据），作业按既有状态机落为 `failed`/`can_retry=true` 且 `cloud_parent_id` 保持空，**绝不静默回退到根目录 `parentId=""`** 或提交云端任务。
- `wrap_folder_name`（非空字符串）同时用于云端同名文件夹与本地落盘目录：在解析出的父文件夹（显式 `cloud_parent_id` 或上述默认父文件夹）下通过已登录账号客户端的 `get_or_create_folder` 创建/复用同名文件夹，并将云端 `create_task` 的 `parentId` 指向该文件夹；**仅当解析结果无子文件或恰好选中 1 个文件时允许**，多选返回 `400 {"code":"bad_request","error":"同名文件夹仅支持无子文件或仅选择 1 个文件"}`。
- 名称校验：合法名称（如 `LAFBD-41`）保持不变；与云添加一致的非法字符（`:`、`*`、`?`、`"`、`<`、`>`、`|` 及空白段等）按云添加规则折叠为 `_`、去除首尾空格和点、最多 120 字符；显式空值/纯空白、路径分隔符（`/`、`\`）、`..`、控制字符（含 NUL/TAB/CR/LF）及 `.guangyapan-incomplete` 半成品目录名直接 `400 {"code":"bad_request","error":"wrap_folder_name ..."}`，清理后非法同样拒绝。
- 本地 landing：提供有效 `wrap_folder_name` 时，作业 `landing_dir` 为 `<approved_target>/<wrap_folder_name>`（与云端文件夹同名），`files[].path` 指向该目录内文件；未提供 `wrap_folder_name` 时保持旧 `<approved_target>/<job_id>` 兼容。旧版本已持久化且使用 `<approved_target>/<job_id>` 的 wrap 作业仍可按原路径恢复/对账。
- 目录冲突与隔离：新作业要求 `<approved_target>/<wrap_folder_name>` 尚不存在；目标路径已存在（即使是空目录）、不是目录、为符号链接或已被其他未取消作业占用时，`409 {"code":"conflict"}` 或 `403 {"code":"forbidden"}` 明确拒绝，绝不复用会互相 quarantine 的目录。仅本作业失败重试/恢复可复用其专属落地目录；取消/失败时 quarantine 仅移动本作业目录到 `<approved_target>/.guangyapan-incomplete/`。作业 `public_job` 保留合法的 `wrap_folder_name`/`landing_dir` 视图。
- 幂等：默认幂等键纳入 `client_id`、magnet、selection、`target_dir` 与 `wrap_folder_name`，同客户端同参数重试去重、不同 `wrap_folder_name` 不误去重；未提供 wrap 时继续兼容 v1.3.14/v1.3.15 旧默认键，跨客户端始终隔离；显式 `idempotency_key` 保持原有同客户端按键去重语义。
- 作业持久化 `cloud_parent_id`、`wrap_folder_name` 与 `cloud_wrap_folder_id`，失败重试复用已解析的默认父文件夹、已创建的云端同名文件夹与本地专属目录，不重复查找/创建默认父文件夹或云端任务文件夹，不破坏同名文件夹语义。
- 联动作业提交的云端任务仍走已登录账号云通道，可在光鸭「云添加」任务列表（`/api/cloud-add/tasks`）中查看并正常进入任务/下载队列。

## 迁移与回滚

- 启动时旧 `integration.token_hash`、`allowed_roots`、手工令牌字段被移除并写回配置（主配置与 `.bak` 均不再保留），旧手工令牌无法通过作业认证；旧环境中已创建的作业仍按原批准目录继续对账/下载，但不再暴露给新客户端。
- 回滚到旧版本需恢复旧配置中的 `token_hash`/`allowed_roots`；配对生成的客户端文件 `integration_clients.json` 旧版会忽略。配对凭据只能通过 `integration_clients.json` 的哈希验证，旧版本不会读取。

## 测试

```sh
cargo test
```
