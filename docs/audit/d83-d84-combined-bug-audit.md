# D83 + D84 合并缺陷审计报告（基线 v1.3.15 / `origin/main = 4a771b5`）

- **合并来源**：`C:/tmp/d83-ui-test-report.md`（D83，体验型 UI 审计，12 项 confirmed）与 `C:/tmp/d84-bug-hunter-report.md`（D84，Hunter/Skeptic/Referee，4 项 confirmed）。
- **基线**：`origin/main = 4a771b55225f2eb2ac0b16873c8f8a698bfb8eb1`（v1.3.15 tag = `110761d`，生产行为相同）。修复分支：`cruz0407/d83-d84-fixes`。
- **确认合计**：16 项，**High 4 / Medium 5 / Low 7**。D83 截图证据位于 `C:/tmp/d83-shots/`（42 张）与 `evidence/phase3-5.json`；D84 的隔离复现与临时测试见原报告及本分支回归测试。
- **边界**：审计与修复未访问 NAS、真实光鸭云、真实账号或 CDN；未修改/移动旧 tag 与旧 Release；真实 fnOS AppCenter/systemd-run、真实云/OSS/STS、真实 NAS 权限与真机浏览器渲染仍需上线后验证。

---

## 一、Confirmed 汇总

| ID | 严重度 | 标题 | 基线主要位置 |
|---|---|---|---|
| D84-1 | High | 更新进度回调覆盖已持久化 App Center `task_id`，恢复链失效 | `src/update.rs:1730-1738, 1987-2002, 2109-2140` |
| D84-2 | High | 联动启动先 reconcile 后装载 revoked 集合，历史已吊销作业导致启动失败 | `src/web.rs:349-364`, `src/integration/mod.rs:149, 248-274` |
| F-01 | High | 文件/回收站/日志加载失败被当作空数据或空白，无错误与重试 | `assets/web/index.html:5486-5505, 4994-5006, 10966-10968` |
| F-02 | High | 设置/STRM 保存失败仍提示成功并更新本地状态；空目录静默 | `assets/web/index.html:7983-8100, 8873-8903` |
| D84-3 | Medium | 过期/暂存包缺失的 `awaiting_confirmation` 仍禁用更新且确认必 409 | `src/update.rs:2300-2358`, `assets/web/index.html:7339-7376, 7485-7499` |
| F-03 | Medium | 主导航栏与分类标签不可键盘访问 | `assets/web/index.html:1788-1872, 2081-2093` |
| F-04 | Medium | 模态框无 dialog 语义、焦点不锁定、关闭不恢复焦点 | `assets/web/index.html:2822, 2853, 2924, 3102, 3287, 3639, 3725` |
| F-05 | Medium | 15 个表单控件缺少可访问名称 | `assets/web/index.html:2046-2155, 2592-2727, 3126, 3733` |
| F-06 | Medium | 设置页 320px 横向溢出 | `assets/web/index.html:1116-1122, 2586` |
| D84-4 | Low | 默认幂等键加入 `client_id` 后不兼容 v1.3.14 旧键 | `src/integration/commands.rs:125-138, 171-180, 319-323` |
| F-07 | Low | 移动端无主题切换入口 | `assets/web/index.html:1507-1509, 1873-1876` |
| F-08 | Low | 移动端多个常用点击目标小于 44px | `assets/web/index.html:1516-1519, 1572-1603, 1614-1615` |
| F-09 | Low | 云添加解析失败文案前缀重复叠加 | `assets/web/index.html:8218`, `src/cloud/routes.rs:1119` |
| F-10 | Low | 二维码获取失败时二维码区域空白、错误泛化 | `assets/web/index.html:10506-10520` |
| F-11 | Low | 上传失败卡片暴露云端英文错误且显示残留 15% 进度 | `assets/web/index.html:6450-6518`, `src/cloud/routes.rs:2566-2581` |
| F-12 | Low | 设置页错别字“批量吹桶” | `assets/web/index.html:2657` |

---

## 二、High

### D84-1 更新进度回调覆盖已持久化 App Center `task_id`（High）

- **来源**：D84-1；`src/update.rs:1730-1738, 1987-2002, 2109-2140, 1592-1623, 2452-2458`。
- **触发条件**：`AutoSubmit`/确认分支先以 `state.clone()` 创建 `progress`（此时 `task_id==""`），随后 `record_task_id` 落盘；之后任一次 `poll_update_task` 进度回调（运行态 progress 或 `restarting` 98%）用旧副本全量覆盖 `state.json`，之后崩溃/重启。
- **证据/复现**：D84 在临时副本加入 `d84_progress_updater_clobbers_persisted_task_id`，按顺序模拟“创建 progress → 写 task_id → 进度回调”，断言 `task_id=="task-abc"` 失败（实际 `""`）；原 D82 测试使用空 progress 闭包，未覆盖真实回调。
- **影响**：崩溃后磁盘变为 `installing + task_id=""`，`recover_interrupted_update` 不进入 resume 而标 failed；App Center 任务可能仍在执行，用户被误导重试，H-2 恢复验收在真实路径失效。
- **修复**：`make_progress_updater` 每次回调读取最新状态文件，只合并 `stage/progress/updated_at`（保留 `task_id`/目标版本/包元数据）；恢复逻辑同时接受带 `task_id` 的 `installing/restarting` 状态。
- **验收/回归**：`update::tests::d84_progress_updater_preserves_persisted_task_id_and_resume_path`（断言进度回调后 task_id/目标版本保留，并走通 resume 路径）；现有 `d80_submit_hook_records_task_id_before_polling`、`d80_stale_active_status_is_retryable_and_startup_recovers_interrupted` 通过。

### D84-2 联动启动顺序：历史 revoked 作业导致 JobStore 打开失败（High）

- **来源**：D84-2；`src/web.rs:349-364, 393-426`，`src/integration/mod.rs:64-150, 248-274`，`src/integration/verify.rs`，`src/web.rs:1012-1025, 1120-1133`。
- **触发条件**：从 v1.3.14 升级时被吊销客户端残留 `cloud_done`/`downloading` 作业；或 v1.3.15 吊销持久化后、清理作业前崩溃。`all_client_dirs()` 已过滤 revoked 目录，`JobStore::open` 立即 `reconcile_all()`，此时 revoked 集合为空，`verify::landing` 因目录不在 roots 返回 `target outside allowed roots`，`open` 失败，`initialize_integration` 不安装运行时，联动整体不可用。
- **证据/复现**：D84 临时测试 `d84_revoked_client_history_blocks_store_open` 以空 `approved_roots` 打开含 revoked 客户端 `downloading + cloud_done=true` 的 jobs 文件，返回 `Err`（复现启动失败路径）。
- **影响**：升级/异常重启后 `/api/integration/*` 不可用且无法自动清理历史作业；管理员只能手工编辑 `integration_jobs.json` 或恢复目录。
- **修复**：新增 `JobStore::open_with_revoked_clients(config, integration, approved_roots, revoked_clients)`，在 `reconcile_all()` 前初始化 revoked 集合；`open_integration_resources` 先调用它再 `enforce_revoked_clients()`；历史 revoked 的活跃/`cloud_done` 作业被安全取消、`can_retry=false`、清理 `live`，不因目录移出 roots 失败；吊销失败记录 ERROR 日志；`finish` 先停止受管下载再做落地校验。
- **验收/回归**：`integration::commands::tests::d84_revoked_client_history_does_not_block_store_open`（open 成功、enforce 后 cancelled/no retry/live 清空/roots 不含 revoked 目录）；现有 `d80_revoke_client_stops_live_job_and_blocks_background_refresh`、`pairing_*` 通过。

### F-01 数据加载失败被当作空数据/空白（High）

- **来源**：D83 F-01；`assets/web/index.html:5486-5505`（`loadFiles`）、`4994-5006`（`loadTrashFiles`）、`10966-10968`（`loadLogs`）。
- **触发条件/复现**：在文件主页、回收站、日志页分别注入对应接口 500 JSON（`{"error":"..."}`）；文件目录仍显示“暂无相关文件”，回收站显示“回收站空空如也/数据均安全在库”，日志控制台空白。
- **证据**：`15-files-load-error-as-empty.png`、`17-trash-load-error-as-empty.png`、`61-logs-load-error-blank.png`；phase3/4 证据中 `errorVisible=false`/`errorShown=false`。
- **影响**：后端故障被伪装为“无数据/数据安全”，用户无法区分故障并缺少恢复入口；日志页完全无反馈。
- **修复**：三处均校验 `res.ok` 与响应 `error`；失败时保留当前目录/DOM 并显示明确错误文案与“重试”按钮（文件失败重试当前目录、回收站重试、日志重试）；日志增加 `logLoadError` 状态渲染。
- **验收/回归**：`tests/ui_parity/test_d83_ui_audit.mjs` 检查错误文案、重试入口与 `logLoadError`；注入 500 时显示“加载…失败 + 重试”，重试成功后恢复列表；现有 D50/D69 增量更新测试通过。

### F-02 配置保存失败仍提示成功并更新本地状态（High）

- **来源**：D83 F-02；`assets/web/index.html:7983-8014`（`applyTransferLimits`）、`8034-8069`、`8071-8100`（`saveDownloadDirSetting`）、`8873-8903`（`saveStrmConfig`）。
- **触发条件/复现**：设置页限速/下载目录保存注入 `POST /api/settings` 500 `{"success":false,"error":"配置持久化失败"}`，STRM 保存注入 `POST /api/strm/config` 500；清空下载目录后保存。
- **证据**：`41-settings-save-limit-false-success.png`、`46-strm-save-false-success.png`；phase3 `failedRequests` 记录 500，但界面出现“已保存”并更新本地值；空目录无任何提示。
- **影响**：用户在配置未持久化时被误导为已生效，刷新后配置回退；空目录保存静默失败。
- **修复**：所有配置保存统一检查 `res.ok`/`success===false`/`error`；失败抛出错误并提示，限速失败调用 `restoreTransferLimitInputs()` 恢复旧 UI 值，只有成功才更新本地状态；空下载目录弹出“下载目录路径不能为空…”并聚焦输入框；STRM 成功后才更新 `strmState`。
- **验收/回归**：`test_d83_ui_audit.mjs` 断言响应校验、回滚与空路径校验；注入 500 时无“已保存”、旧值保持；空目录出现明确错误提示。

---

## 三、Medium

### D84-3 过期/暂存包缺失的 `awaiting_confirmation` 死锁（Medium）

- **来源**：D84-3；`src/update.rs:2300-2316, 2328-2358`，`src/update_routes.rs:122-170`，`assets/web/index.html:7339-7376, 7485-7499`。
- **触发条件/复现**：运行中状态超过 `CONFIRM_TTL_SECS=3600`，或确认态下暂存包缺失。`GET /api/update/status` 返回 `stage=awaiting_confirmation, stale=true, needs_confirmation=true, fingerprint=旧值`；`POST /api/update/confirm` 返回 409“确认已过期/暂存包失效”；前端因 `needs_confirmation && fingerprint` 将按钮永久置为“等待确认”且禁用。
- **证据**：D84 回环 HTTP 复现（status 200 + confirm 409）；`needs_confirmation=true` 与旧指纹长期暴露。
- **影响**：自动更新卡死，既不能确认也不能重新开始，只能重启服务触发 recover。
- **修复**：`effective_state_for` 对过期或暂存包不存在的确认态自动清理 `needs_confirmation/fingerprint/staged_path/package_sha256/task_id` 并落为 `failed` 可重试；`public_status_for` 仅对有效确认返回 `needs_confirmation=true`；`run_confirm` 校验失败会清理状态并返回 409 错误，随后 `/api/update/start` 不再被阻塞。
- **验收/回归**：`update::tests::d84_expired_or_missing_confirmation_clears_state_and_allows_retry`（过期与缺失两种路径：status `needs_confirmation=false`、`fingerprint=""`、`can_retry=true`、`start_block_reason=None`、确认失败后状态 failed）；更新 D80 回归断言并全部通过。

### F-03 导航栏与分类标签不可键盘访问（Medium）

- **来源**：D83 F-03；`assets/web/index.html:1788-1872, 2081-2093, 4276-4284`。
- **触发条件/证据**：Tab 顺序 22 次无任何 `nav*`/`cat-tab-item`；7 个 `.rail-btn` 与 7 个 `.cat-tab-item` 均为 `DIV`/`tabIndex=-1`/无 `role`/`aria-selected`（phase3 `a11y_static`/`a11y_tab_order`）。
- **影响**：仅键盘/读屏用户无法切换主要视图与文件分类。
- **修复**：7 个导航项加 `role="button"`、`tabindex="0"`、`aria-label`、`aria-current` 与 Enter/Space 处理；7 个分类项加 `role="tab"`、`tabindex="0"`、`aria-selected`、Enter/Space/方向键/Home/End 与 `syncCategoryBarUI` 同步；增加可见 `:focus-visible` 样式。
- **验收/回归**：`test_d83_ui_audit.mjs` 校验 7+7 语义属性、键盘处理与焦点 CSS；Tab/Enter/Space/方向键可切换视图与分类。

### F-04 模态框缺少 dialog 语义与焦点陷阱（Medium）

- **来源**：D83 F-04；统一 `.modal-backdrop` 结构（基线行 2822/2853/2924/3102/3287/3639/3725 等 16 个弹窗）。
- **触发条件/证据**：云添加弹窗聚焦 `#magnetInput` 后 Tab 25 次，第 3 次起焦点逃逸到 `BODY`/背景页面；主要 modal 的 `role`/`aria-modal`/`aria-labelledby` 全为 null（phase3 `a11y_static.modalAttrs`/`a11y_modal_focus_trap`）。
- **影响**：键盘焦点可操作背景页面，读屏无法识别对话框标题与模态边界。
- **修复**：16 个 `.modal` 增加 `role="dialog" aria-modal="true" aria-labelledby="…Title" tabindex="-1"` 与标题 id；`openModal` 保存触发元素并聚焦首个可交互控件，全局 Tab 在顶层弹窗内循环，Escape 关闭（`webAuthModal` 保持不可关闭）并同步 close 回调，`closeModal` 恢复焦点并处理嵌套弹窗。
- **验收/回归**：`test_d83_ui_audit.mjs` 校验全部 dialog 属性与标题 id、`modalFocusableElements`/`focusFirstInModal`/`modalReturnFocus`/Tab trap/Escape 路径；`test_d66_auto_update.mjs` 通过。

### F-05 表单控件缺少可访问标签（Medium）

- **来源**：D83 F-05；`assets/web/index.html` 文件搜索/分页、设置页输入、`magnetInput`、锁屏密码等。
- **触发条件/证据**：自动遍历排除 checkbox/radio/file/hidden 后，设置页 10 个、文件页 4 个、云添加 1 个、锁屏密码 1 个控件无 `label/aria-label/aria-labelledby/title`（phase3/phase4 证据）。
- **影响**：读屏无法播报控件用途，语音/键盘辅助用户难以定位输入项。
- **修复**：为审计列出的全部控件补静态 `aria-label`（并覆盖下载确认/传输限速/短信/Token/STRM 等控件）；启动时 `ensureAccessibleFormLabels()` 对仍无名称的可见输入/下拉/文本域按 placeholder/id 补 `aria-label`。
- **验收/回归**：`test_d83_ui_audit.mjs` 对 16 个关键控件标签属性与启动调用断言；所有可见文本/数字/password/select/textarea 均有可访问名称。

### F-06 设置页 320px 横向溢出（Medium）

- **来源**：D83 F-06；`assets/web/index.html:1116-1122, 2586`。
- **触发条件/证据**：320×700 下 `.settings-grid scrollWidth=376 / clientWidth=300`，卡片右边界 368>320，12+ 元素越界；375px 亦不对称（phase4 `mobile_320_settings`、`60-mobile-320-settings.png`）。
- **影响**：窄屏移动端设置项被裁切/需横向滚动，无法完整操作。
- **修复**：`.settings-grid` 使用 `repeat(auto-fit, minmax(min(100%, 340px), 1fr))` 并加 `width/max-width/box-sizing`；`.setting-card` 加 `min-width:0/max-width:100%`；`@media (max-width:420px)` 单列 `minmax(0,1fr)`、缩小内边距并允许设置行换行/长文本换行。
- **验收/回归**：`test_d83_ui_audit.mjs` 校验网格/媒体查询/最小宽度；320px 下 `scrollWidth <= clientWidth`，所有元素右边界不超过视口。

---

## 四、Low

### D84-4 默认幂等键升级兼容（Low）

- **来源**：D84-4；`src/integration/commands.rs:125-138, 171-180, 319-323`。
- **触发条件/复现**：v1.3.14 旧默认键公式 `digest("{hash}|{encoded}|{target}")`；v1.3.15 改为含 `client_id`，升级后同客户端同请求重试不再命中旧作业。D84 临时测试 `d84_legacy_default_key_job_is_not_deduplicated_after_upgrade` 返回 201 新作业（期望 200 旧 job_id）。
- **影响**：升级后重复提交云端任务/下载同一磁力；显式 `idempotency_key` 不受影响。
- **修复**：新增 `legacy_key_pre_client(hash, selection, target)`；`duplicate(key, client_id, legacy_default)` 仅对“请求未显式提供幂等键”的默认路径在同 `client_id` 范围内同时匹配新键与旧公式键；显式键继续精确匹配，跨客户端仍隔离。
- **验收/回归**：`integration::commands::tests::d84_legacy_v1314_default_key_still_deduplicates_same_client_only`（同客户端旧默认键返回 200 dedup 旧 job_id；不同客户端返回 201 新 job/新键）；现有 `d80_client_scoped_idempotency_*` 与 `default_key_matches_python_non_ascii_selection` 通过。

### F-07 移动端无主题切换入口（Low）

- **来源**：D83 F-07；基线 `.rail-bottom` 在 `max-width:768px` 隐藏，`#themeToggleBtn` 不可见。
- **证据/影响**：`phase3.json` 中主题按钮 rect 0×0；移动端无法切换亮/暗主题。
- **修复**：页头新增 `#mobileThemeToggleBtn`（桌面隐藏、移动 `display:inline-flex`），点击调用 `toggleTheme()`；`applyTheme` 同步桌面与移动按钮图标/`aria-label`。
- **验收/回归**：`test_d83_ui_audit.mjs` 校验按钮与同步逻辑；移动端可见可点击并切换 `body[data-theme]`。

### F-08 移动端常用点击目标小于 44px（Low）

- **来源**：D83 F-08；基线移动文件行操作 38×28、分类标签高 31、云添加底部高 36、底部导航宽 43。
- **证据/影响**：`phase3.json` `mobile_files.actionBtns/catRects/railRects`、`mobile_cloud_add.btns`；触控易误点。
- **修复**：`@media (max-width:768px)` 下导航项 44×48、分类标签/操作按钮/云添加底部按钮/图标按钮 `min-height:44px`，文件行操作按钮高度 44px。
- **验收/回归**：`test_d83_ui_audit.mjs` 校验 `min-width/min-height:44px` 与移动规则；移动端关键操作实测 ≥44px。

### F-09 云添加解析失败文案前缀重复（Low）

- **来源**：D83 F-09；`assets/web/index.html:8218` 与 `src/cloud/routes.rs:1119`/`CloudError` 展示层叠加。
- **触发条件/证据**：磁力解析返回 `解析失败：链接已失效或资源不存在` 时，弹窗显示 `解析失败: 解析资源失败: 云端请求失败: 解析失败：…`（截图 `23-cloud-add-resolve-error.png`）。
- **影响**：错误提示冗长重复，用户难以抓取有效信息。
- **修复**：前端新增 `cleanCloudAddError(raw, fallbackLabel)`，剥离后端包装前缀并保留单次“解析失败/解析种子失败：…”，磁力与种子解析均使用。
- **验收/回归**：`test_d83_ui_audit.mjs` 断言 helper 与 alert 调用并移除重复前缀拼接；失败弹窗只出现一次“解析失败”。

### F-10 二维码获取失败空白白框（Low）

- **来源**：D83 F-10；`assets/web/index.html:10506-10520`。
- **触发条件/证据**：`POST /api/auth/device-code` 失败时仅更新状态徽标，`#qrCodeCanvas` 子节点/innerHTML 为 0（截图 `47-login-modal-qr.png`，phase3 `login_modal_qr`）；徽标仅泛化“网络异常”。
- **影响**：用户面对空白二维码区域，不知道可重试及失败原因。
- **修复**：新增 `renderQrCodeError(message)` 渲染失败图标、具体原因与“重试获取二维码”按钮；失败分支与 catch 均调用，区分锁屏 401、授权服务不可用与网络异常提示。
- **验收/回归**：`test_d83_ui_audit.mjs` 校验占位函数、重试按钮与错误渲染调用；失败时二维码区域显示占位与重试，点击可重新请求。

### F-11 上传失败卡片暴露英文云错误与残留 15% 进度（Low）

- **来源**：D83 F-11；`assets/web/index.html:6450-6518`，`src/cloud/routes.rs:2566-2581`。
- **触发条件/证据**：FakeCloud 上传初始化返回 `code:1 request rejected`，卡片显示 `❌ 上传失败: Failed to get upload token: code 1: request rejected 失败 15%`（截图 `55-upload-task-failed.png`，phase5 证据）。
- **影响**：暴露底层英文/错误码，失败状态仍像有进度，误导用户等待。
- **修复**：后端 `user_upload_error` 将上传/文件夹/浏览器上传错误映射为用户态中文提示，任务用户态 `stageText` 使用中文化摘要、原始详情仅进日志（任务 `error` 字段保留兼容契约）；前端 `localizeUploadStageText` 二次兜底，失败/取消时进度归零并显示“—”，进度条置 0。
- **验收/回归**：`web::cloud_routes::d69_tests::d83_upload_errors_are_localized_and_hide_raw_cloud_text` 断言中文映射且不含原始英文/错误码；`test_d83_ui_audit.mjs` 用 VM 断言 `localizeUploadStageText` 与失败 pct=0/`—`；`remaining_parity` UP-01 契约回归保持通过，D83 前端回归断言失败卡片无英文/残留进度。

### F-12 设置页错别字“批量吹桶”（Low）

- **来源**：D83 F-12；`assets/web/index.html:2657`。
- **证据/影响**：设置页下载缓冲说明出现“批量吹桶”，术语错误（截图 `40-settings-desktop.png`）。
- **修复**：改为“仅限速时作为每任务批量令牌桶上限；…”。
- **验收/回归**：`test_d83_ui_audit.mjs` 断言页面不含“吹桶”且包含“批量令牌桶上限”；设置页文案检查通过。

---

## 五、D84 Leads / 待验证（不混入 confirmed，未在本轮强制修复）

| Lead | 位置/证据 | 状态/建议 |
|---|---|---|
| 吊销失败回退未停止 managed 传输 | `src/integration/commands.rs` `finish` 先 landing 后 `delivery::stop` | **已顺带修复**：`finish` 已前置 `delivery::stop`，降低落地校验失败时残留传输风险 |
| 启动 resume worker 与 `update_start` 竞态 | `src/update.rs` + `update_routes.rs` | 待真机验证 systemd-run 时序；建议后续持久化 resume pending 或持锁窗口 |
| GET status 清理过期状态时写盘/清理暂存包 | `effective_state_for` / `public_status_for` | 低概率并发 lead；已由更新串行锁/单测覆盖主路径，待进一步评估读路径严格只读 |
| fixture 代理判定与生产传输不一致 | `src/transfer_host.rs` | 隔离环境 lead，不影响生产直连；后续统一夹具判据 |
| 登出后部分只读路由仍发匿名请求 | `src/cloud/routes.rs` | 旧行为，属 D80 H-1 范围外；建议共享 client 层集中 `has_credentials` 守卫 |
| 仅有 refresh_token 时 `/api/user` 显示未登录 | `src/cloud/account.rs` | 配置兼容 lead；建议 profile 先走 authorized 刷新 |
| `max_concurrent_uploads` 无设置页控件；小文件绕过限速 | `assets/web/index.html`、`src/upload/oss.rs` | 产品确认项，不在 D83/D84 confirmed 内 |
| `JobCloud::ensure_folder` 绕过 `cloud::select` 传输选择 | `src/integration/commands.rs` | 隔离夹具遗留 lead；后续统一传输选择 |
| `revoke_client_jobs` 错误静默忽略 | `src/web.rs` | **已顺带修复**：两处调用失败已写 ERROR 系统日志 |
| 配置目录权限被 `write_json_atomic` 置 0755 | `src/config.rs` | 需真机属主/权限确认 |
| `update_confirm` 校验失败不落失败态 | `src/update.rs`/`update_routes.rs` | 已并入 D84-3 修复并回归 |
| Web logout 撤销写盘失败静默 | `src/web.rs` | 只读/满盘配置目录时待确认；建议后续记录日志/报错 |

---

## 六、回归与验证证据

- **D84 Rust 回归**：`d84_progress_updater_preserves_persisted_task_id_and_resume_path`、`d84_expired_or_missing_confirmation_clears_state_and_allows_retry`、`d84_revoked_client_history_does_not_block_store_open`、`d84_legacy_v1314_default_key_still_deduplicates_same_client_only` 全部通过；lib/bin 全量测试通过。
- **D83 前端回归**：新增 `tests/ui_parity/test_d83_ui_audit.mjs`，覆盖 F-01..F-12 静态/VM 断言；全部 `tests/ui_parity/test_*.mjs` 通过；`src/static_assets.rs` 的嵌入 HTML 长度/SHA256 已同步更新。
- **D83 后端回归**：`d83_upload_errors_are_localized_and_hide_raw_cloud_text` 通过；`remaining_parity` UP-01 上传失败断言已升级为本地化中文且禁止泄露原始英文/上游细节。
- **验证范围**：`cargo fmt --all -- --check`、严格 clippy、`cargo test --offline --locked`（lib/bin）、cloud_transport_prod、UI Node 脚本、packaging_ci/parity/audit、D82 会话/联动/更新回归；详见交付记录与 CI 结果。
- **真机浏览器静态复核**：本机无 Playwright 模块，使用系统 Chrome headless + CDP 在 320×700 视口复核：16/16 弹窗具备 dialog/aria-modal/aria-labelledby；7/7 导航与 7/7 分类标签键盘语义就绪；40 个表单控件 0 个缺少可访问名称；设置页 `scrollWidth=300 <= clientWidth=300` 且最大右边界 310<320；移动主题按钮可见；模态框打开焦点在框内、关闭恢复到触发按钮；二维码失败占位含“重试获取二维码”；上传失败文案已本地化为中文且无“吹桶”错别字；导航 Enter 键可切换并同步 `aria-current=page`。
- **仍需真机验证**：fnOS AppCenter Unix socket/systemd-run 更新恢复、真实 NAS 权限与目录、真实光鸭云/OSS/STS、真实浏览器移动端 320/375 渲染与触控体验。
