# D267 光鸭联动云添加默认父文件夹「来自：云添加」并准备 1.3.18

- 基线：`origin/main @ 820db269`（v1.3.17，含 D86 本地 landing 同名文件夹）
- 工作分支：`cruz0407/cloud-default-parent`
- 范围：只改光鸭（Rust）联动实现/文档/测试与本地版本准备；未改 JavSP、其他工作区、生产 NAS、真实云与凭据；本地 commit，未 push、未发布、未部署。
- 参考：只读查看候选 `18a8a32c` 的默认父文件夹与 ProxyCloud 夹具思路；在 `820db269` 上重新实现最小差异，D86 的 `wrap_folder_name`/landing/冲突/幂等/隔离/校验语义保持不变。

## 默认父文件夹规则（与 `assets/web/index.html` 一致）

`assets/web/index.html` 手动云添加默认目录发现为 `list.find(item => item.resType === 2 && (item.fileName.includes("来自：云添加") || item.fileName.includes("来自: 云添加") || item.fileName === "云添加"))`。联动实现严格沿用：

- 仅匹配文件夹（`resType == 2`/`"2"`，并兼容 `isDir=true`）；忽略同名文件。
- 匹配任一：名称包含 `来自：云添加`、包含 `来自: 云添加`，或完整等于 `云添加`。
- **不按变体优先级重排**：取根目录列表顺序中第一个匹配文件夹（与前端 `list.find` 一致）；跳过 `fileId` 为空的项。
- `cloud_parent_id` 为空/省略时：列出账号根目录（`parentId=""`），找到即复用其 `fileId`（不创建）；找不到则通过当前账号客户端在根目录创建 `来自：云添加`。
- `wrap_folder_name` 非空时：wrapper folder 创建/复用在最终父目录（显式 `cloud_parent_id` 或默认父文件夹）下，`create_task.parentId` 指向 wrapper。
- 显式非空 `cloud_parent_id` 始终优先，不列出根目录、不查找/创建默认文件夹。
- 解析/创建出的真实 folderId 写回作业 `cloud_parent_id` 并在成功/失败分支都持久化；失败重试与服务重启直接复用，不重复列出根目录/create_dir。
- 失败安全：根目录列表失败、默认文件夹创建失败或返回空 folderId 均返回脱敏 `502 {"code":"upstream","error":"解析默认云文件夹失败: ..."/"创建默认云文件夹失败: ..."}`，不泄露 token/凭据，作业按既有状态机 `failed`/`can_retry=true` 持久化，`cloud_parent_id` 保持空且绝不调用 `create_task(parentId="")` 或回退根目录。

## 改动文件

- `src/integration/cloud.rs`：`Cloud` trait 新增 `list_children`；`AccountCloud` 复用 `CloudClient::list_all_files`；`ProxyCloud` 补齐用户线 `get_file_list`/`create_dir`（供隔离夹具与 parity 使用）；新增 `DEFAULT_PARENT_NAME`、`default_parent_matches`、`find_default_parent`、`resolve_default_parent`；`submit` 在 `cloud_parent_id` 为空时解析/持久化父目录，再做 wrap folder/`create_task`；新增匹配/顺序/空 id 单测。
- `src/integration/commands.rs`：`JobCloud::list_children`/`ensure_folder` 统一走当前 transport（账号通道优先、隔离夹具兼容）；`submit` 将 `attempt["cloud_parent_id"]` 回写当前作业（成功与失败都持久化，重试复用）。
- `src/integration/commands/tests.rs`：现有 D77/D86/Fake 夹具补根目录默认文件夹发现，保持 D86 全套 wrap/landing/冲突/幂等/校验测试通过；新增 D267 假云测试。
- `docs/integration-api.md`：补充默认父文件夹发现/复建/显式 parent 优先/持久化重试/失败脱敏语义与 `cloud_parent_id` 持久化说明。
- `README.md`、`docs/部署说明.md`、`RELEASE_NOTES.md`、`packaging/rust/manifest`、`packaging/CI.md`、`packaging/README.md`、`packaging/build_fpk.sh`、`.github/workflows/packaging-ci.yml`、`.github/workflows/release.yml`、`tests/packaging_ci/test_deploy_compat.py`、`tests/packaging_ci/test_verify_fpk.py`、`src/version_routes.rs`：准备版本 **1.3.18**（manifest/changelog、RELEASE_NOTES 新 1.3.18 小节并保留 v1.3.17 小节、README/部署/打包/CI 文档、工作流注释、测试期望、产物名 `guangyapan-1.3.18-x86_64.fpk` / `guangyapan-1.3.18-arm.fpk`）；不修改旧 Release。
- `tests/parity/mock_cloud.py`：新增 `file_list_error` 注入与独立 `_folder_seq`（文件夹 id 不再与任务序号共用）。
- `tests/parity/test_integration_http.py`：INT-06 展开顺序断言适配默认目录发现（folder 列表调用可发生在 create_task 前）；D77 wrap 的 create_dir 计数按 `parentId=parent-root` 过滤；新增 D267_01/02 覆盖复用已有「来自：云添加」变体（含同名文件干扰）、缺失创建、后续复用、wrap 在默认父目录下、显式 parent 优先、创建/列表失败脱敏 502 且不回退根/可重试。

## 测试证据

- `cargo test --locked`：lib `187 passed; 0 failed; 1 ignored`；bin `281 passed; 0 failed`；`tests/cloud_transport_prod.rs` `1 passed`；doc-tests `0 passed`。
- `cargo fmt --all -- --check`：通过（FMT_OK）。
- `cargo clippy --locked --all-targets -- -D warnings`：通过。
- Rust D267 假云测试覆盖：变体文件夹复用（`d267_empty_parent_reuses_existing_variant_folder_without_wrap`）、缺失创建 + wrap 在默认父目录下（`d267_missing_default_parent_is_created_and_wrap_folder_below_it`）、显式 parent 优先跳过查找/创建（`d267_explicit_parent_takes_priority_and_skips_default_lookup`）、列表失败/创建失败/空 id 安全 502 且不提交 `create_task`（`d267_default_parent_failures_are_safe_upstream_errors_without_root_fallback`）、失败后重试与重启复用持久 parent（`d267_retry_after_restart_reuses_persisted_default_parent`）、默认创建成功但 wrap 失败后持久 parent 并仅重试 wrap（`d267_created_default_parent_persists_when_wrap_fails_and_retry_reuses_it`）；D86 原有 wrap/landing/冲突/幂等/校验测试全部通过。
- Python packaging CI 测试：`python -m unittest tests.packaging_ci.test_deploy_compat tests.packaging_ci.test_verify_fpk` -> `53 passed`。
- Release notes 提取：`PYTHONUTF8=1 python .github/scripts/extract_release_notes.py 1.3.18` 输出以 `## 光鸭网盘 fnOS 原生适配版 v1.3.18（Rust 正式版）` 开头。
- `check_release_version.py --auto` 离线校验（已有 `v1.3.17,v1.3.16`）：exit 0，`OK: v1.3.18 是高于现有最新版本（v1.3.17）的新版本...`，输出 `should_release=true`、`target_tag=v1.3.18`、`version=1.3.18`。
- Python parity 本机（Windows debug 二进制 + 假云）：`test_D267_01`、`test_D267_02`、`test_D75_01`、`test_D75_02`、`test_D77_04` 通过；`test_INT_06_multi_file_manifest_and_name_selection` 在本机 Windows 隔离代理通道仍因既有 curl `--cacert` 平台限制返回 502（未真正请求假云），仅按新契约调整了调用顺序断言，需 Linux CI 运行。

## 未验证项与发布状态

- 未连接真实光鸭云盘/账号/生产 NAS，默认文件夹在真实云端的具体列表分页/权限/变体名称仅通过离线假云验证。
- 未在 Linux CI 上运行完整 `tests.parity.test_integration_http`（本机 Windows 隔离代理用例存在基线限制）。
- 未 `git push`、未创建 tag/Release、未部署 NAS；由协调者核对后推送 `main` 触发 v1.3.18 Release 并校验双架构 FPK 与旧 Release 保留。
