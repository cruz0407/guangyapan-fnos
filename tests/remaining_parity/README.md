# D5 · 剩余接口独立裁判扩充（tests/remaining_parity/）

## 边界与基线

- 基线分支：`cruz0407/whiting-d5`，基于 `origin/main` = `d031a8f`。
- 旧版封存行为基线：`a422a06`（v1.2.19，根 `cli.py` 八命令、`guangyapan/web_server.py`、`client.py`）。
- 仅写 `tests/remaining_parity/`；未改业务代码、旧版包、既有 `tests/parity`、`cli_parity`、
  `download_parity`、`hash_parity`、`cloud_parity`、`oss_parity`、`queue_exec_parity`、
  CI 或其他工作区；未推送、未访问真实云/OSS/NAS、未运行 `deploy_to_nas.py`。
- 所有云流量经一次性 CA + 回环 CONNECT TLS 假云（只读复用 `tests/parity/mock_cloud.FakeCloud`，
  在 `fake_cloud_remaining.py` 扩展剩余端点）；回环上游只绑定 `127.0.0.1`。

## 运行（仓库根目录）

```bash
# 本轮全部旧版基线（23 用例，旧版应全绿）
PYTHONDONTWRITEBYTECODE=1 PYTHONIOENCODING=utf-8 \
  python -m unittest discover -s tests/remaining_parity -p "test_*.py" -v

# 负对照：干净副本通过 -> 注错对应断言失败 -> 还原复绿（只改临时 copy）
PYTHONIOENCODING=utf-8 PYTHONDONTWRITEBYTECODE=1 \
  python tests/remaining_parity/run_negative_controls.py \
  --json-out tests/remaining_parity/evidence/negative_control_results.json
```

可替换目标适配入口（`harness.py`）：

```bash
REMAINING_TARGET_EXE=/path/to/target-server REMAINING_TARGET_ARGS= \
REMAINING_TARGET_CWD=/optional/cwd \
  python -m unittest discover -s tests/remaining_parity -p "test_*.py" -v
```

未设置时默认 `sys.executable main.py`。兼容 `PARITY_TARGET_EXE` / `PARITY_TARGET_ARGS` /
`PARITY_TARGET_CWD`。测试只通过 HTTP 公共面带断言，不内嵌 Python 业务调用，也不修改目标实现。

## 分母与行为 ID 映射（23 个测试方法）

| 测试文件 | 方法数 | 覆盖 A 矩阵行为 ID | 主要输入/输出/副作用断言 |
| --- | --- | --- | --- |
| `test_local_http_contract.py` | 10 | `GYP-HTTP-01..09/11/12/19`、`LOG-01..06`、`CFG-13/15/19`、`RATE-06/09/10/11`、`FILE-09/10/11/17`、`LOG-07` 部分 | 静态资源类型/缓存/字节长度；HEAD/OPTIONS/404；畸形 JSON 400 与非 dict `{}`；日志过滤/尾部 limit/导出附件/清空截断 `app.log`；设置启动钳制、POST 子集更新并持久化、非法数值回退；`download_dir` 自动创建且空值不覆盖；`fs/browse` dot/@ 过滤、排序、400；`fs/check-file` 清洗/递增建议名且零写入；`fs/mkdir` 空路径、幂等、文件冲突 500 |
| `test_cloud_file_offline_contract.py` | 4 | `GYP-FILE-01..08/12`、`GYP-OFF-01..07/09/10/11` | 用户资料合并 `assets`；云盘多页合并去重；下载直链透传；建目录/移动（含备用路由）/删除与错误码；回收站分页/还原/彻底删除/清空；resolve bt/url/generic/torrent 与 `excludeIndices`；磁链/种子提交、同名包裹目录、逻辑错误透传；离线删除 `taskIds+deleteFile`、重试、暂停 128 透传、任务列表分页参数 |
| `test_strm_contract.py` | 4 | `GYP-STRM-01..06/08`、`GYP-HTTP-13..17`、`GYP-AUTH-22` 部分 | config/status 字段集与合并保存/持久化/开关禁用阻止同步与网关 403；302 重定向、缓存命中计数、清缓存、缺 fileId 400、取链失败 502 与日志；代理模式 Range 206、HEAD、上游 415/416 透传；同步扫描生成 `.strm` 内容/嵌套目录、字幕下载、孤儿 `.strm` 清理、非 `.strm` 保留、二次同步跳过、`clear-files` 非 `/volN` 拒绝且零删除 |
| `test_version_upload_contract.py` | 5 | `GYP-HTTP-18`、`GYP-UP-01/02/06/07/13`（部分） | 版本检查成功/更新/缓存/force 刷新；离线 GitHub 失败 error/error_hint/15s 失败缓存/force 重试；上传 NAS JSON 校验、秒传任务生命周期（capacity 30/文件名/md5/父目录）、状态/列表/清理、令牌失败落 failed；multipart 流接收/文件名/父目录/临时文件清理/非法 Content-Type 与 boundary；NAS 文件夹扫描、忽略 `.DS_Store`、云端目录树创建、嵌套文件上传与完成计数 |

首组 `test_local_http_contract.py` 的 10 用例先落在本地提交 `700ae4d`；其余 13 用例、负对照与
证据在后续本地提交。

## 负对照（10/10 命中）

`run_negative_controls.py` 每次只复制 `main.py` + `guangyapan/` 到系统临时目录并注入 1 处可观察错误，
断言/期望/输入与仓库源码均不改：

| 对照ID | 注错点 | 命中行为 |
| --- | --- | --- |
| NC-REM-01 | 日志 limit 取最早 N 条而非最新 N 条 | `LOG-03` |
| NC-REM-02 | `check-file` 建议名格式去掉空格 | `FILE-17` |
| NC-REM-03 | 下载并发钳制上限 16→8 | `RATE-09` |
| NC-REM-04 | `fs/browse` 目录降序 | `FILE-09` |
| NC-REM-05 | `delete_cloud_task` 的 `deleteFile` 取反 | `OFF-05` |
| NC-REM-06 | `resolve` 的 `selected` 对 `excludeIndices` 反向 | `OFF-11` |
| NC-REM-07 | STRM 直链缓存命中被禁用 | `HTTP-13` |
| NC-REM-08 | `.strm` URL 的 id/name 顺序对调 | `STRM-04` |
| NC-REM-09 | 版本检查成功缓存命中失效 | `HTTP-18` |
| NC-REM-10 | 上传令牌 capacity 30→20 | `UP-01` |

结果见 `evidence/negative_control_results.json`（脱敏：仅 ID/类别/注入说明/返回码/耗时/命中标记，
不含令牌、临时绝对路径或真实主机信息）。

## 未覆盖 / 未验（不得自签放行）

1. **已有模块已覆盖、本组不重复**：启动/配置/Web 密码/恢复（`tests/parity`）、集成联动接口
   （`tests/parity/test_integration_http.py`）、CLI 八命令（`cli_parity`）、云登录/令牌刷新/非秒传 STS
   （`cloud_parity`）、OSS 物理上传链（`oss_parity`）、下载队列执行（`download_parity` /
   `queue_exec_parity`）、三哈希（`hash_parity`）、打包（`packaging_parity`）。
2. **AUTH-01..04 设备码/轮询/短信登录**：本轮未接回环假云端点，留待后续组；不得伪造成功。
3. **上传浏览器文件夹层 `UP-03/04/05`、上传并发信号量 `UP-11`、真实上传完成轮询 `UP-12`**：
   `/api/upload/folder/init-browser|browser-file|finish-browser` 流水线、多文件并发上限与真实云端
   轮询未覆盖；本轮只覆盖单文件 JSON/multipart、NAS 文件夹与上传任务状态/清理。
4. **版本检查真实 GitHub API**：本轮用回环 TLS 假 released 响应与本地拒绝代理验证字段/缓存/离线错误；
   真实 GitHub 网络、企业代理与私有仓库行为未验。
5. **超限 body**：>10MiB JSON 与 >50MiB torrent 的关闭连接行为未实测（避免资源/时序抖动）。
6. **真实依赖行为**：真实 aria2c、真实阿里云 OSS/oss2 签名与断点续传、真实 CDN/TLS、真实网盘账号、
   `provider!=1`、真实 fnOS `/volN` 权限与 `/api/strm/clear-files` 成功删除路径、`/api/fs/browse`
   的 403 权限分支（当前进程可读测试目录）均未验。
7. **STRM 同步并发/定时调度/取消竞态**：只验证单次/二次同步完成与基本计数；后台调度线程、取消与
   大目录压力未验。
8. **悬浮边界**：`/api/cloud-add/resolve` 的 `btResInfo` 仅按源码字段手写契约，未录制真实云端响应；
   `pause` 的 HTTP 410 仅在 JSON body 模拟 `code=128`（假云保持 HTTP 200），未模拟真实 HTTP 410。
9. **跨目标**：本轮只在旧版封存实现跑通；Rust/其他目标可通过适配器运行，但本轮未构建/验证其通过。

## 证据

- `evidence/baseline_legacy.out`：本轮 23 用例旧版全绿输出（Ran 23 tests ... OK）。
- `evidence/baseline_legacy_local.out`：首组 10 用例旧版全绿输出。
- `evidence/negative_control_results.json`：10/10 负对照命中记录。
## D32 复核更新（基于 `origin/main=45d3b92`）

- 旧版基线保持 **23/23 OK**。
- Rust 目标现为 **22/23 通过、1 项批准差异失败**（证据 `tests/gap_audit/evidence/remaining_parity_rust.out`）：
  - `test_HTTP_06_08_head_options_unknown_404` **转绿**：HEAD 非根路径空 200 + `Content-Length: 0`，通用 OPTIONS 200 + 旧版 Allow-Methods/Headers（仅 STRM 加 `Allow-Origin: *`），JSON 响应头带 `charset=utf-8`。
  - `test_HTTP_11_12_malformed_and_non_dict_json_body` 仍为批准差异：非 dict JSON 旧版按 `{}` 200，Rust 保留安全 400，避免静默伪造默认日志。
  - `test_field_type_handling_on_report_and_mkdir`（D9 套件）中 `message/details` 数值字符串化、`category` 假值回退已恢复旧版兼容；仅旧版 500 崩溃类输入保留安全 400。
