// D83 regression: static/behavioral assertions for the 12 UX/a11y findings.
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import vm from "node:vm";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const html = fs.readFileSync(path.resolve(here, "../../assets/web/index.html"), "utf8");

function functionSource(name) {
  const needle = `function ${name}(`;
  const index = html.indexOf(needle);
  assert.notEqual(index, -1, `missing JS function ${name}`);
  const open = html.indexOf("{", index);
  let depth = 0;
  for (let i = open; i < html.length; i += 1) {
    if (html[i] === "{") depth += 1;
    else if (html[i] === "}") {
      depth -= 1;
      if (depth === 0) return html.slice(index, i + 1);
    }
  }
  throw new Error(`unterminated JS function ${name}`);
}

// F-01 load failure errors + retry (files/trash/logs)
assert.ok(html.includes("加载目录文件失败") && html.includes('onclick="loadFiles(currentParentId, { reset: true })"'));
assert.ok(html.includes("加载回收站失败") && html.includes('onclick="loadTrashFiles()"'));
assert.ok(html.includes("加载日志失败") && html.includes('onclick="loadLogs(true, false)"'));
assert.ok(html.includes("if (!res.ok || json.error)") || html.includes("!res.open"));
assert.ok(html.includes("let logLoadError") && html.includes("if (logLoadError)"));

// F-02 save failure rollback + empty dir validation
assert.ok(html.includes("if (!res.ok || d.success === false || d.error)"));
assert.ok(html.includes("throw new Error(d.error || `保存限速失败 (HTTP ${res.status})`)"));
assert.ok(html.includes("restoreTransferLimitInputs();"));
assert.ok(html.includes("下载目录路径不能为空"));
assert.ok(html.includes("throw new Error(d.error || `保存 STRM 配置失败 (HTTP ${res.status})`)"));
assert.ok(html.includes("if (!res.ok || d.error || d.success === false || d.ok === false)"));

// F-03 keyboard navigation/category tabs
assert.equal((html.match(/class="rail-btn[^"]*"[^>]*role="button"/g) || []).length, 7);
assert.ok(html.includes('onkeydown="railBtnKeydown(event'));
assert.equal((html.match(/class="cat-tab-item[^"]*"[^>]*role="tab"/g) || []).length, 7);
assert.ok(html.includes('aria-selected="true"') && html.includes('aria-selected="false"'));
assert.ok(html.includes("function railBtnKeydown(") && html.includes("function catTabKeydown("));
assert.ok(html.includes("el.setAttribute(\"aria-current\", \"page\")"));
assert.ok(html.includes(".rail-btn:focus-visible") && html.includes(".cat-tab-item:focus-visible"));

// F-04 dialog semantics/focus trap/Escape/focus restore
const labelled = [...html.matchAll(/<div class="modal" role="dialog" aria-modal="true" aria-labelledby="([^"]+)"/g)];
assert.ok(labelled.length >= 16, `expected >=16 dialogs, got ${labelled.length}`);
for (const match of labelled) {
  assert.ok(html.includes(`id="${match[1]}"`), `missing dialog title id ${match[1]}`);
}
assert.ok(html.includes("function modalFocusableElements("));
assert.ok(html.includes("function focusFirstInModal("));
assert.ok(html.includes("let modalReturnFocus = null"));
assert.ok(html.includes("modalReturnFocus = trigger || document.activeElement"));
assert.ok(html.includes("if (e.key === 'Tab')") && html.includes("modalFocusableElements(topModal)"));
assert.ok(html.includes("if (e.key === 'Escape')") && html.includes("closeUpdateConfirmModal()"));

// F-05 accessible names for audited controls
const labeledIds = [
  "settingDownloadDirInput", "settingMaxConcurrentInput", "settingFilePageSizeInput",
  "settingDownloadLimitInput", "settingUploadLimitInput", "settingDownloadBufferInput",
  "settingDownloadConnectionsInput", "settingWebCurrentPwdInput", "settingWebNewPwdInput",
  "settingWebConfirmPwdInput", "fileSearchInput", "filePageSizeSelect", "filePageSizeCustomInput",
  "filePageJumpInput", "magnetInput", "webAuthPasswordInput",
];
for (const id of labeledIds) {
  const tag = html.match(new RegExp(`<[^>]*id="${id}"[^>]*>`));
  assert.ok(tag, `missing control ${id}`);
  assert.ok(/aria-label=|aria-labelledby=/.test(tag[0]), `${id} must have an accessible name`);
}
assert.ok(html.includes("function ensureAccessibleFormLabels("));
assert.ok(html.includes("ensureAccessibleFormLabels();"));

// F-06 320px settings containment
assert.ok(html.includes("minmax(min(100%, 340px), 1fr)"));
assert.ok(html.includes("@media (max-width: 420px)"));
assert.ok(html.includes("grid-template-columns: minmax(0, 1fr);"));
assert.ok(html.includes("min-width: 0;"));

// F-07 mobile theme entry + F-08 touch targets
assert.ok(html.includes('id="mobileThemeToggleBtn"'));
assert.ok(html.includes("for (const el of [btn, mobileBtn])"));
assert.ok(html.includes(".mobile-theme-toggle {"));
assert.ok(html.includes("min-height: 44px;"));
assert.ok(html.includes("min-width: 44px;"));

// F-09 cloud add error prefix dedup
assert.ok(html.includes("function cleanCloudAddError("));
assert.ok(html.includes('alert(cleanCloudAddError(d.error || (d && d.msg), "解析失败"));'));
assert.ok(!html.includes('alert("解析失败: " + (d.error'));

// F-10 QR failure placeholder + retry
assert.ok(html.includes("function renderQrCodeError("));
assert.ok(html.includes("重试获取二维码"));
assert.ok(html.includes("renderQrCodeError(message)"));
assert.ok(html.includes("网络异常，请检查 NAS 网络后重试"));

// F-11 localized upload errors and failed progress state
assert.ok(html.includes("function localizeUploadStageText("));
assert.ok(html.includes("if (isFailed || isCancelled) pct = 0;"));
assert.ok(html.includes('const pctLabel = (isFailed || isCancelled) ? "—" : `${pct}%`;'));
const localize = functionSource("localizeUploadStageText");
const sandbox = { String, RegExp };
vm.createContext(sandbox);
vm.runInContext(localize, sandbox);
const localized = sandbox.localizeUploadStageText("❌ 上传失败: Failed to get upload token: code 1: request rejected");
assert.ok(localized.includes("获取上传凭证失败"), localized);
assert.ok(!/request rejected|Failed to get/i.test(localized), localized);
const generic = sandbox.localizeUploadStageText("some raw english cloud failure");
assert.ok(generic.includes("上传失败"), generic);

// F-12 typo/copy
assert.ok(!html.includes("吹桶"));
assert.ok(html.includes("批量令牌桶上限"));

console.log("D83 UI audit checks passed");
