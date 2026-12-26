// Transfer page list redesign regression (v1.3.22):
// compact scannable download/upload rows, clear status hierarchy, accessible
// actions, path wrap/copy, load-failure retry and responsive/mobile rules.
//
// Isolated: reads the real embedded HTML/JS from assets/web/index.html and
// runs the relevant real JS in a vm with minimal DOM stubs and synthetic
// payloads. No server, network, cloud, NAS or real account is touched.
//
// Run: node tests/ui_parity/test_transfer_list_redesign.mjs

import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import vm from "node:vm";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const htmlPath = path.resolve(here, "../../assets/web/index.html");
const html = fs.readFileSync(htmlPath, "utf8");

function functionSource(name) {
  const needle = `function ${name}(`;
  const index = html.indexOf(needle);
  assert.notEqual(index, -1, `missing JS function ${name}`);
  const asyncPrefix = html.slice(Math.max(0, index - 6), index) === "async " ? 6 : 0;
  const start = index - asyncPrefix;
  const open = html.indexOf("{", index);
  let depth = 0;
  for (let i = open; i < html.length; i += 1) {
    if (html[i] === "{") depth += 1;
    else if (html[i] === "}") {
      depth -= 1;
      if (depth === 0) return html.slice(start, i + 1);
    }
  }
  throw new Error(`unterminated JS function ${name}`);
}

function cssRuleStartingAt(selector) {
  const start = html.indexOf(selector);
  assert.notEqual(start, -1, `missing CSS selector: ${selector}`);
  const end = html.indexOf("}", start);
  assert.notEqual(end, -1, `unterminated CSS rule: ${selector}`);
  return html.slice(start, end + 1);
}

function makeElement(tag = "div") {
  const classes = new Set();
  const attrs = {};
  const el = {
    tagName: tag.toUpperCase(),
    id: "",
    className: "",
    _innerHTML: "",
    _innerText: "",
    innerHTMLWrites: 0,
    innerTextWrites: 0,
    value: "",
    checked: false,
    disabled: false,
    style: {},
    dataset: {},
    children: [],
    parentNode: null,
  };
  Object.defineProperty(el, "innerHTML", {
    get() { return this._innerHTML; },
    set(v) {
      this._innerHTML = String(v);
      this.innerHTMLWrites += 1;
    },
  });
  Object.defineProperty(el, "innerText", {
    get() { return this._innerText; },
    set(v) {
      this._innerText = String(v);
      this.innerTextWrites += 1;
    },
  });
  el.classList = {
    add(c) { classes.add(c); },
    remove(c) { classes.delete(c); },
    toggle(c, force) {
      const next = force === undefined ? !classes.has(c) : !!force;
      if (next) classes.add(c);
      else classes.delete(c);
      return next;
    },
    contains(c) { return classes.has(c); },
  };
  el.setAttribute = (k, v) => { attrs[k] = String(v); };
  el.getAttribute = (k) => attrs[k];
  el.appendChild = (child) => {
    if (child.parentNode && child.parentNode.removeChild) child.parentNode.removeChild(child);
    child.parentNode = el;
    el.children.push(child);
    return child;
  };
  el.insertBefore = (child, ref) => {
    if (child === ref) return child;
    const idx = el.children.indexOf(ref);
    if (child.parentNode && child.parentNode.removeChild) child.parentNode.removeChild(child);
    child.parentNode = el;
    if (idx === -1) el.children.push(child);
    else el.children.splice(idx, 0, child);
    return child;
  };
  el.removeChild = (child) => {
    const idx = el.children.indexOf(child);
    if (idx !== -1) el.children.splice(idx, 1);
    child.parentNode = null;
    return child;
  };
  el.querySelector = () => null;
  el.querySelectorAll = () => [];
  el.contains = (node) => node === el || el.children.some((c) => c === node || (c.contains && c.contains(node)));
  el.select = () => {};
  el.setSelectionRange = () => {};
  return el;
}

const FUNCS = [
  "escapeHtml",
  "escapeJsAttr",
  "getFileIcon",
  "getFolderIcon",
  "setTextIfChanged",
  "setHtmlIfChanged",
  "incrementalSignature",
  "incrementalNodeKey",
  "incrementalRemoveNode",
  "incrementalKeyedPatch",
  "buildTransferCardHtml",
  "copyTransferPath",
  "renderTransfers",
  "buildUploadCardHtml",
  "localizeUploadStageText",
  "renderUploadTransfers",
  "loadTransfers",
  "renderGlobalSpeed",
  "updateGlobalSpeed",
  "loadUploadTransfers",
];

function createRuntime() {
  const elements = new Map();
  const getEl = (id) => {
    if (!elements.has(id)) {
      const el = makeElement("div");
      el.id = id;
      elements.set(id, el);
    }
    return elements.get(id);
  };
  const calls = { fetch: [], toasts: [], alerts: [], clipboard: [] };
  const body = makeElement("body");
  const sandbox = {
    console: { log: console.log, error: () => {}, warn: () => {} },
    document: {
      getElementById: (id) => getEl(id),
      createElement: (tag) => makeElement(tag),
      querySelectorAll: () => [],
      querySelector: () => null,
      addEventListener: () => {},
      body,
      execCommand: () => true,
    },
    window: { addEventListener: () => {}, isSecureContext: true },
    navigator: {
      clipboard: {
        writeText: async (text) => { calls.clipboard.push(String(text)); },
      },
    },
    showToast: (msg) => calls.toasts.push(String(msg)),
    alert: (msg) => calls.alerts.push(String(msg)),
    formatBytes: (bytes) => `${Number(bytes) || 0} B`,
    Date, String, Number, Array, Object, Map, Set, Math, JSON, parseInt, isNaN, encodeURIComponent, RegExp,
    fetch: async (url, opts) => {
      calls.fetch.push({ url: String(url), opts: opts || {} });
      const handler = sandbox.__fetchHandler;
      if (!handler) return { ok: true, status: 200, json: async () => ({}) };
      return handler(String(url), opts || {});
    },
  };
  Object.assign(sandbox, {
    FOLDER_ICON_SVG: (html.match(/const FOLDER_ICON_SVG = '([^']*)';/) || [])[1] || "",
    currentTransferTab: "active",
    transferPollSeq: 0, currentView: "transfers", currentTransferType: "download",
    isWebAuthLocked: false, hasBootstrappedData: true,
    localDownloadsMap: {},
    uploadTasksMap: {},
    currentUploadTransferTab: "active",
    transferLoadError: "",
    uploadTransferLoadError: "",
  });
  const source = FUNCS.map(functionSource).join("\n");
  vm.createContext(sandbox);
  vm.runInContext(source, sandbox);
  return { sandbox, getEl, calls };
}

const results = [];
async function check(name, fn) {
  try {
    await fn();
    results.push({ name, ok: true });
    console.log(`ok - ${name}`);
  } catch (error) {
    results.push({ name, ok: false });
    console.error(`FAIL - ${name}: ${error.stack || error.message}`);
  }
}

function okJson(payload, status = 200) {
  return { ok: status >= 200 && status < 300, status, json: async () => payload };
}

const dl = (id, extra = {}) => ({
  taskId: id,
  fileName: `${id}-movie.mkv`,
  status: "downloading",
  percent: 42,
  speed: "8.0 MB/s",
  speedBytes: 8388608,
  downloaded: "5.14 GB",
  total: "5.14 GB",
  eta: "1 分 20 秒",
  path: "/vol1/1000/下载/光鸭网盘/电影/超长文件名示例-2026-4K.mkv",
  seq: 1,
  ...extra,
});

const up = (id, extra = {}) => ({
  id,
  taskType: "file",
  fileName: `${id}-upload.mp4`,
  status: "uploading",
  percent: 30,
  uploadedBytes: 5,
  fileSize: 10,
  stageText: "上传中",
  ...extra,
});

await check("CSS: compact desktop grid rows, status/theme colors, path wrapping and mobile 44px targets", () => {
  const rowCss = cssRuleStartingAt(".transfer-row {");
  assert.ok(rowCss.includes("display: grid;"), rowCss);
  assert.ok(rowCss.includes("grid-template-columns: minmax(0, 1fr) auto;"), rowCss);
  assert.ok(rowCss.includes("border-left-width: 3px;"), rowCss);
  assert.ok(rowCss.includes("padding: 10px 12px;"), "rows must be compact, not full-size cards");

  const cardCss = cssRuleStartingAt(".task-card.transfer-list-card {");
  assert.ok(cardCss.includes("padding: 0;"), cardCss);
  assert.ok(cardCss.includes("border: none;"), cardCss);
  assert.ok(cardCss.includes("background: transparent;"), cardCss);

  const listCss = cssRuleStartingAt("#transfersListContainer,\n    #uploadTransfersListContainer {");
  assert.ok(listCss.includes("padding: 12px 14px;"), listCss);
  assert.ok(listCss.includes("gap: 8px;"), listCss);

  const nameCss = cssRuleStartingAt(".transfer-row__name {");
  assert.ok(nameCss.includes("overflow: hidden;"), nameCss);
  assert.ok(nameCss.includes("text-overflow: ellipsis;"), nameCss);
  assert.ok(nameCss.includes("white-space: nowrap;"), nameCss);

  const pathCss = cssRuleStartingAt(".transfer-row__path code {");
  assert.ok(pathCss.includes("overflow-wrap: anywhere;"), pathCss);
  assert.ok(pathCss.includes("word-break: break-all;"), pathCss);
  assert.ok(pathCss.includes("user-select: text;"), pathCss);

  for (const cls of [".status-active {", ".status-success {", ".status-warning {", ".status-failed, .status-danger {", ".status-dim {"]) {
    assert.ok(html.includes(cls), `missing status style ${cls}`);
  }
  assert.ok(html.includes('body[data-theme="dark"] .status-success {'));
  assert.ok(html.includes('body[data-theme="dark"] .transfer-row--failed .transfer-row__pct'));
  assert.ok(html.includes(".transfer-row--failed,"));
  assert.ok(html.includes(".transfer-row--completed { border-left-color: #10b981; }"));
  assert.ok(html.includes(".transfer-row__actions .btn-sm {"));
  assert.ok(html.includes(".transfer-action-btn--delete {"));
  assert.ok(html.includes(".transfer-state--error .transfer-state__title"));

  const mobileMarker = "/* Transfer list: stacked compact cards with 44px touch targets */";
  const mobileAt = html.indexOf(mobileMarker);
  assert.notEqual(mobileAt, -1, "missing mobile transfer list block");
  const mobileChunk = html.slice(mobileAt, mobileAt + 1600);
  assert.ok(mobileChunk.includes("grid-template-columns: minmax(0, 1fr);"), mobileChunk);
  assert.ok(mobileChunk.includes("height: 44px !important;"), mobileChunk);
  assert.ok(mobileChunk.includes("min-height: 44px !important;"), mobileChunk);
  assert.ok(mobileChunk.includes("width: 44px;"), mobileChunk);
  assert.ok(mobileChunk.includes("-webkit-line-clamp: 2;"), mobileChunk);
});

await check("markup: existing IDs, bindings, loading states and list headers preserved", () => {
  for (const id of [
    "transferTypeDlBtn", "transferTypeUpBtn", "transferDlControls", "transferUpControls",
    "transferDownloadSection", "transferUploadSection",
    "tabDlActiveBtn", "tabDlDoneBtn", "countActiveDl", "countDoneDl",
    "tabUpActiveBtn", "tabUpDoneBtn", "countActiveUp", "countDoneUp",
    "transfersListContainer", "uploadTransfersListContainer",
    "cancelAllDlBtn", "cancelAllUpBtn", "transferMaxConcurrentInput",
  ]) {
    assert.ok(html.includes(`id="${id}"`), `missing id=${id}`);
  }
  for (const binding of [
    'switchTransferType(\'download\')', 'switchTransferType(\'upload\')',
    'switchTransferTab(\'active\')', 'switchTransferTab(\'done\')',
    'switchUploadTransferTab(\'active\')', 'switchUploadTransferTab(\'done\')',
    'cancelAllTransfers()', 'cancelAllUploads()',
    'clearCompletedDownloads()', 'clearCompletedUploads()',
    'updateMaxConcurrentSetting(this.value)',
  ]) {
    assert.ok(html.includes(binding), `missing binding ${binding}`);
  }
  assert.ok(html.includes("正在加载下载任务..."));
  assert.ok(html.includes("正在加载上传任务..."));
  assert.equal((html.match(/class="transfer-list-head"/g) || []).length, 2);
});

await check("download row states: hierarchy, progressbar, status actions, path copy and keyboard labels", () => {
  const { sandbox } = createRuntime();
  const of = (t, pos = "") => sandbox.buildTransferCardHtml(t, pos);

  const active = of(dl("a"));
  assert.ok(active.includes("transfer-row--downloading"));
  assert.ok(active.includes('role="progressbar"'));
  assert.ok(active.includes('aria-valuenow="42"'));
  assert.ok(active.includes('aria-label="下载进度"'));
  assert.ok(active.includes("5.14 GB / 5.14 GB"));
  assert.ok(active.includes("42%"));
  assert.ok(active.includes("⚡ 速度:"));
  assert.ok(active.includes("剩余: 1 分 20 秒"));
  assert.ok(active.includes("保存路径:"));
  assert.ok(active.includes("copyTransferPath("));
  assert.ok(active.includes('aria-label="复制保存路径"'));
  assert.ok(active.includes("⏸️ 暂停") && active.includes("⏹️ 取消") && active.includes("🗑️ 删除"));
  assert.ok(!active.includes("▶️ 继续") && !active.includes("已暂停"));
  for (const label of ["暂停下载", "取消下载", "删除任务"]) {
    assert.ok(active.includes(`aria-label="${label} `), `missing aria-label ${label}`);
  }
  assert.ok(active.includes('title="暂停下载"') && active.includes('title="删除任务"'));

  const pending = of(dl("p", { status: "pending", speed: "排队等待中", speedBytes: 0, eta: "--" }), "3");
  assert.ok(pending.includes("transfer-row--pending"));
  assert.ok(pending.includes("排队中 (#3)"));
  assert.ok(pending.includes("⏸️ 暂停"));
  assert.ok(!pending.includes("⚡ 速度:"), "pending row should not pretend to have speed");

  const getting = of(dl("g", { status: "getting_url" }));
  assert.ok(getting.includes("transfer-row--getting"));
  assert.ok(getting.includes("获取直链中"));
  assert.ok(getting.includes("⏸️ 暂停"));

  const paused = of(dl("q", { status: "paused", speed: "已暂停", speedBytes: 0, eta: "--" }));
  assert.ok(paused.includes("transfer-row--paused"));
  assert.ok(paused.includes("已暂停"));
  assert.ok(paused.includes("▶️ 继续") && paused.includes("⏹️ 取消") && paused.includes("🗑️ 删除"));
  assert.ok(!paused.includes("⏸️ 暂停"));
  assert.ok(!paused.includes("⚡ 速度") && !paused.includes("剩余:"));
  assert.ok(paused.includes("42%"));
  assert.ok(paused.includes('title="继续下载"') && paused.includes('title="取消下载"'));

  const done = of(dl("d", { status: "completed", percent: 100, speed: "完成", speedBytes: 0, eta: "--" }));
  assert.ok(done.includes("transfer-row--completed"));
  assert.ok(done.includes("已完成"));
  assert.ok(done.includes("100%"));
  assert.ok(done.includes("🗑️ 删除"));
  assert.ok(!done.includes("⏸️ 暂停") && !done.includes("▶️ 继续") && !done.includes("⏹️ 取消") && !done.includes("🔄 重试"));
  // Completed rows must not show live speed/ETA noise.
  assert.ok(!done.includes("⚡ 速度") && !done.includes("剩余:"));

  const failed = of(dl("f", { status: "failed", error: "连接被重置" }));
  assert.ok(failed.includes("transfer-row--failed"));
  assert.ok(failed.includes("下载失败"));
  assert.ok(failed.includes("原因: 连接被重置"));
  assert.ok(failed.includes("🔄 重试") && failed.includes("🗑️ 删除"));
  assert.ok(!failed.includes("⏸️ 暂停") && !failed.includes("▶️ 继续") && !failed.includes("⏹️ 取消"));

  const cancelled = of(dl("c", { status: "cancelled" }));
  assert.ok(cancelled.includes("transfer-row--cancelled"));
  assert.ok(cancelled.includes("已取消"));
  assert.ok(cancelled.includes("🔄 重试") && cancelled.includes("🗑️ 删除"));
  assert.ok(!cancelled.includes("⏹️ 取消"));

  // Long names are escaped and keep a readable full title tooltip.
  const tricky = of(dl("x", { fileName: '<script>"long"&name.mkv' }));
  assert.ok(tricky.includes('title="&lt;script&gt;&quot;long&quot;&amp;name.mkv"'));
  assert.ok(!tricky.includes("<script>"));
});

await check("upload rows: consistent compact layout, folder icon and localized failure state", () => {
  const { sandbox } = createRuntime();
  const of = (t) => sandbox.buildUploadCardHtml(t);

  const folder = of({
    id: "uf", taskType: "folder", name: "剧集目录", source: "nas", status: "uploading",
    overallPercent: 25, finishedFiles: 1, totalFiles: 4, finishedBytes: 10, totalBytes: 40,
    speed: "2.0 MB/s", currentFile: "EP01.mkv",
  });
  assert.ok(folder.includes("transfer-row transfer-row--uploading transfer-row--upload"));
  assert.ok(folder.includes('<span style="font-size: 22px; flex-shrink: 0;"><svg class="folder-icon"'));
  assert.ok(folder.includes("🖥️ NAS 磁盘"));
  assert.ok(folder.includes('role="progressbar"'));
  assert.ok(folder.includes('aria-valuenow="25"'));
  assert.ok(folder.includes('aria-label="上传进度"'));
  assert.ok(folder.includes("已同步: <strong>1 / 4</strong> 文件"));
  assert.ok(folder.includes("当前文件: EP01.mkv"));
  assert.ok(folder.includes("⏹️ 取消") && folder.includes('aria-label="取消上传 剧集目录"'));
  assert.ok(folder.includes("cancelUploadTask('uf')"));

  const failed = of(up("bad", {
    status: "failed",
    stageText: "❌ 上传失败: Failed to get upload token: code 1: request rejected",
  }));
  assert.ok(failed.includes("transfer-row--failed"));
  assert.ok(failed.includes("失败"));
  assert.ok(failed.includes("获取上传凭证失败"), "raw cloud error must stay localized");
  assert.ok(failed.includes(">—<"), "failed upload keeps the dash percentage");
  assert.ok(failed.includes('aria-valuenow="0"'));
  assert.ok(!failed.includes("⏹️ 取消"), "failed upload has no cancel action");
  assert.ok(!failed.includes("request rejected") && !failed.includes("Failed to get"));

  const done = of(up("ok", { status: "completed", percent: 100 }));
  assert.ok(done.includes("transfer-row--completed"));
  assert.ok(done.includes("已完成"));
  assert.ok(done.includes("100%"));
  assert.ok(!done.includes("⏹️ 取消"));
});

await check("one snapshot updates header and card, ignoring delayed responses", async () => {
  const { sandbox, getEl, calls } = createRuntime();
  const pending = [];
  sandbox.__fetchHandler = url => url.endsWith('/uploads') ? okJson({}) : new Promise(resolve => pending.push(resolve));
  await sandbox.updateGlobalSpeed();
  assert.equal(calls.fetch.length, 0);
  sandbox.currentView = 'files';
  const header = sandbox.updateGlobalSpeed();
  sandbox.currentView = 'transfers';
  const older = sandbox.loadTransfers();
  const latest = sandbox.loadTransfers();
  const speed = '18.8 MB/s';
  pending[2](okJson({ downloadSpeed: speed, etaText: '剩余 1.10 GB · 预计 59 秒', downloads: { a: dl('a', { status:'downloading', speed, eta:'59 秒' }) } }));
  await latest;
  pending[1](okJson({ downloadSpeed: '26.4 MB/s', downloads: {} }));
  pending[0](okJson({ downloadSpeed: '48.8 MB/s' }));
  await Promise.all([older, header]);
  assert.equal(getEl('globalDownSpeed').innerText, speed);
  assert.equal(getEl('globalEtaText').innerText, '剩余 1.10 GB · 预计 59 秒');
  const card = getEl('transfersListContainer').children[0].innerHTML;
  assert.ok(card.includes(speed) && card.includes('59 秒'));
});

await check("empty/error states: retry buttons and loadTransfers/loadUploadTransfers recovery", async () => {
  const { sandbox, getEl, calls } = createRuntime();
  const dlContainer = getEl("transfersListContainer");
  const upContainer = getEl("uploadTransfersListContainer");

  vm.runInContext("renderTransfers(); renderUploadTransfers();", sandbox);
  assert.ok(dlContainer.innerHTML.includes("transfer-state--empty"));
  assert.ok(dlContainer.innerHTML.includes("暂无正在进行的下载任务"));
  assert.ok(dlContainer.innerHTML.includes('role="status"'));
  assert.ok(upContainer.innerHTML.includes("transfer-state--empty"));
  assert.ok(upContainer.innerHTML.includes("暂无正在进行的上传任务"));

  sandbox.transferLoadError = "加载下载任务失败 (HTTP 500)";
  sandbox.uploadTransferLoadError = "加载上传任务失败 (HTTP 503)";
  vm.runInContext("renderTransfers(); renderUploadTransfers();", sandbox);
  assert.ok(dlContainer.innerHTML.includes("transfer-state--error"));
  assert.ok(dlContainer.innerHTML.includes('role="alert"'));
  assert.ok(dlContainer.innerHTML.includes("加载下载任务失败"));
  assert.ok(dlContainer.innerHTML.includes('onclick="loadTransfers()"'));
  assert.ok(dlContainer.innerHTML.includes(">重试<"));
  assert.ok(upContainer.innerHTML.includes("加载上传任务失败"));
  assert.ok(upContainer.innerHTML.includes('onclick="loadUploadTransfers()"'));

  // Network/HTTP failure surfaces an error instead of pretending the list is empty.
  sandbox.transferLoadError = "";
  sandbox.uploadTransferLoadError = "";
  sandbox.__fetchHandler = async (url) => {
    if (url === "/api/transfers/summary?downloads=1") return okJson({ error: "boom" }, 500);
    if (url === "/api/transfers/uploads") return okJson({ error: "boom" }, 503);
    return okJson({});
  };
  await vm.runInContext("loadTransfers()", sandbox);
  assert.ok(sandbox.transferLoadError.includes("HTTP 500"), sandbox.transferLoadError);
  assert.ok(dlContainer.innerHTML.includes("加载下载任务失败"));
  assert.ok(upContainer.innerHTML.includes("加载上传任务失败"));

  // Successful retry clears the error and renders real rows.
  sandbox.__fetchHandler = async (url) => {
    if (url === "/api/transfers/summary?downloads=1") return okJson({ downloads: { t1: dl("t1", { seq: 1 }) } });
    if (url === "/api/transfers/uploads") return okJson({ u1: up("u1") });
    return okJson({});
  };
  await vm.runInContext("loadTransfers()", sandbox);
  await new Promise((resolve) => setTimeout(resolve, 5));
  assert.equal(sandbox.transferLoadError, "");
  assert.equal(sandbox.uploadTransferLoadError, "");
  assert.equal(dlContainer.children.length, 1);
  assert.ok(dlContainer.children[0].innerHTML.includes("t1-movie.mkv"));
  assert.ok(dlContainer.children[0].innerHTML.includes("transfer-row--downloading"));
  assert.equal(upContainer.children.length, 1);
  assert.ok(upContainer.children[0].innerHTML.includes("u1-upload.mp4"));
  assert.ok(calls.fetch.some((f) => f.url === "/api/transfers/summary?downloads=1"));
  assert.ok(calls.fetch.some((f) => f.url === "/api/transfers/uploads"));
});

await check("keyed incremental updates: only the changed row is rewritten; paused filtering kept", () => {
  const { sandbox, getEl } = createRuntime();
  sandbox.localDownloadsMap = {
    a: dl("a", { seq: 1, percent: 10 }),
    b: dl("b", { seq: 2, status: "pending" }),
    p: dl("p", { seq: 3, status: "paused" }),
  };
  vm.runInContext("renderTransfers()", sandbox);
  const c = getEl("transfersListContainer");
  const keys = c.children.map((n) => n.dataset.incrementalKey);
  assert.deepEqual(keys, ["a", "b", "p"]);
  const nodeA = c.children[0];
  const nodeB = c.children[1];
  const containerWrites = c.innerHTMLWrites;
  const writesA = nodeA.innerHTMLWrites;
  const writesB = nodeB.innerHTMLWrites;

  vm.runInContext("renderTransfers()", sandbox);
  assert.equal(nodeA.innerHTMLWrites, writesA);
  assert.equal(nodeB.innerHTMLWrites, writesB);
  assert.equal(c.innerHTMLWrites, containerWrites);

  sandbox.localDownloadsMap.a = dl("a", { seq: 1, percent: 44 });
  vm.runInContext("renderTransfers()", sandbox);
  assert.equal(nodeA.innerHTMLWrites, writesA + 1);
  assert.ok(nodeA.innerHTML.includes('aria-valuenow="44"'));
  assert.equal(nodeB.innerHTMLWrites, writesB, "unchanged row stays untouched");
  assert.equal(c.innerHTMLWrites, containerWrites, "container is never wiped");

  sandbox.currentTransferTab = "done";
  vm.runInContext("renderTransfers()", sandbox);
  assert.equal(c.children.length, 0);
  assert.ok(c.innerHTML.includes("暂无已完成任务"));
});

await check("copyTransferPath writes the exact path and confirms with toast", async () => {
  const { sandbox, calls } = createRuntime();
  const pathText = "/vol1/1000/下载/光鸭网盘/a b.mkv";
  await vm.runInContext(`copyTransferPath(${JSON.stringify(pathText)})`, sandbox);
  assert.deepEqual(calls.clipboard, [pathText]);
  assert.ok(calls.toasts.some((t) => t.includes("已复制保存路径")));
});

const failed = results.filter((r) => !r.ok);
console.log(`\n${results.length - failed.length}/${results.length} checks passed`);
if (failed.length) process.exitCode = 1;
