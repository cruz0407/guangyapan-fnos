// D50 regression: list/operation views must update incrementally instead of
// clearing the whole container / rebuilding every card (which made cloud-add,
// file deletes, trash, transfers, logs and polling visibly flash and lose
// scroll/selection state). Also covers the files-view category filter bar (tabs
// moved out of the global header, and since D56 a persistent single-row bar
// below the file toolbar with all 7 categories always visible and no drawer)
// and the settings download_buffer_kb field.
//
// Isolated: reads the real embedded HTML/JS from assets/web/index.html and
// runs the relevant real JS in a vm with minimal DOM stubs and synthetic API
// payloads. No server, network, cloud, NAS or real account is touched.
//
// Run: node tests/ui_parity/test_d50_incremental_updates.mjs

import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import vm from "node:vm";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const htmlPath = path.resolve(here, "../../assets/web/index.html");
const html = fs.readFileSync(htmlPath, "utf8");

// Returns the full `<div ...> ... </div>` block starting at startIndex by
// counting nested div tags, so structural assertions don't rely on comments.
function divBlockAt(source, startIndex) {
  assert.ok(startIndex >= 0, "div start index missing");
  const re = /<\/?div\b/g;
  re.lastIndex = startIndex;
  let depth = 0;
  let match;
  while ((match = re.exec(source))) {
    if (match[0].startsWith("</")) {
      depth -= 1;
      if (depth === 0) return source.slice(startIndex, re.lastIndex);
    } else {
      depth += 1;
    }
  }
  throw new Error("unterminated div");
}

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

function tagFor(id) {
  const match = html.match(new RegExp(`<[^>]*\\bid="${id}"[^>]*>`));
  return match ? match[0] : "";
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
    get() {
      return this._innerHTML;
    },
    set(v) {
      this._innerHTML = String(v);
      this.innerHTMLWrites += 1;
    },
  });
  Object.defineProperty(el, "innerText", {
    get() {
      return this._innerText;
    },
    set(v) {
      this._innerText = String(v);
      this.innerTextWrites += 1;
    },
  });
  el.classList = {
    add(c) {
      classes.add(c);
    },
    remove(c) {
      classes.delete(c);
    },
    toggle(c, force) {
      const next = force === undefined ? !classes.has(c) : !!force;
      if (next) classes.add(c);
      else classes.delete(c);
      return next;
    },
    contains(c) {
      return classes.has(c);
    },
  };
  el.setAttribute = (k, v) => {
    attrs[k] = String(v);
  };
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
  return el;
}

const HELPERS = [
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
];

const CLOUD_FUNCS = [
  "offlineTaskNumber",
  "offlineTaskIdOf",
  "normalizeOfflineTask",
  "offlineTaskListOf",
  "offlineTaskView",
  "offlineTaskCounts",
  "updateOfflineSummary",
  "loadCloudTasks",
  "offlineLoadErrorState",
  "findOfflineTask",
  "upsertOfflineTask",
  "removeOfflineTaskLocal",
  "restoreOfflineTasks",
  "buildOfflineTaskCardHtml",
  "renderOfflineTasks",
  "filterOfflineTasks",
  "clearOfflineTaskRecords",
  "pauseOfflineTask",
  "retryOfflineTask",
  "confirmDeleteCloudTask",
  "confirmSubmitCloudAdd",
  "switchView",
];

const CATEGORY_FUNCS = [
  "syncCategoryBarUI",
  "switchCategory",
];

const FILE_FUNCS = [
  "isFileSelected",
  "fileDisplayNameHtml",
  "buildFileRowHtml",
  "syncFileRowSelection",
  "buildFileGridCardHtml",
  "applyFileGridCard",
  "syncFileSelectionPass",
  "renderFileList",
  "loadFiles",
  "snapshotFileListState",
  "restoreFileListState",
  "removeFileRowsInPlace",
  "deleteFile",
  "promptBatchDelete",
];

const TRASH_FUNCS = [
  "buildTrashRowHtml",
  "isTrashItemSelected",
  "syncTrashRowSelection",
  "updateTrashSelectAllState",
  "updateTrashSelectionUI",
  "renderTrashList",
  "removeTrashItemsOptimistically",
  "restoreTrashSnapshot",
  "deleteSingleTrash",
  "restoreSingleTrash",
];

const TRANSFER_FUNCS = [
  "updateTransferRow",
  "buildTransferCardHtml",
  "renderTransfers",
  "buildUploadCardHtml",
  "renderUploadTransfers",
];

const SETTINGS_FUNCS = [
  "formatTransferLimit",
  "normalizeDownloadBufferKb",
  "parseDownloadBufferKbInput",
  "normalizeDownloadConnections",
  "parseDownloadConnectionsInput",
  "formatDownloadConnections",
  "updateTransferLimitStatus",
  "syncTransferLimitInputs",
  "applyTransferLimits",
  "saveTransferLimitSetting",
];

function createRuntime() {
  const elements = new Map();
  const listeners = { click: [], keydown: [], windowKeydown: [] };
  const tabs = [
    "all",
    "recent",
    "video",
    "img",
    "doc",
    "audio",
    "installer",
  ].map((cat) => {
    const el = makeElement("div");
    el.dataset.cat = cat;
    el.classList.add("cat-tab-item");
    if (cat === "all") el.classList.add("active");
    return el;
  });
  const getEl = (id) => {
    if (!elements.has(id)) {
      const el = makeElement("div");
      el.id = id;
      elements.set(id, el);
    }
    return elements.get(id);
  };
  const calls = { fetch: [], alerts: [], toasts: [], confirms: [], navigations: [] };
  const sandbox = {
    console,
    document: {
      getElementById: (id) => getEl(id),
      createElement: (tag) => makeElement(tag),
      querySelectorAll: (sel) => (sel === ".cat-tab-item" ? tabs : []),
      querySelector: () => null,
      addEventListener: (type, fn) => {
        if (!listeners[type]) listeners[type] = [];
        listeners[type].push(fn);
      },
    },
    window: {
      addEventListener: (type, fn) => {
        if (type === "keydown") listeners.windowKeydown.push(fn);
      },
      location: { protocol: "http:", hostname: "192.168.1.10", port: "8999", origin: "http://192.168.1.10:8999" },
    },
    formatBytes: (bytes) => `${Number(bytes) || 0} B`,
    formatDate: (ts) => `date:${ts || 0}`,
    isVideoFile: (name) => /\.(mp4|mkv|mov|avi)$/i.test(String(name || "")),
    getTotalFilePages: () => {
      if (!sandbox.filePageSize || sandbox.filePageSize <= 0) return 1;
      return Math.max(1, Math.ceil(sandbox.currentFilteredFiles.length / sandbox.filePageSize));
    },
    renderFilePaginationBar: () => {},
    updateBatchSelectionUI: () => {},
    FOLDER_ICON_SVG: (html.match(/const FOLDER_ICON_SVG = '([^']*)';/) || [])[1] || "",
    showToast: (msg) => calls.toasts.push(String(msg)),
    alert: (msg) => calls.alerts.push(String(msg)),
    confirm: () => {
      calls.confirms.push(true);
      return true;
    },
    openModal: (id) => {
      getEl(id).style.display = "flex";
    },
    closeModal: (id) => {
      getEl(id).style.display = "none";
    },
    navigateTo: (id, name) => calls.navigations.push(`nav:${id}:${name}`),
    promptStartDownload: () => {},
    promptMoveItem: () => {},
    openQuickStrmModal: () => {},
    copyLink: () => {},
    refreshStrmQuickActionVisibility: undefined,
    Date,
    String,
    Number,
    Array,
    Object,
    Map,
    Set,
    Math,
    JSON,
    parseInt,
    isNaN,
    encodeURIComponent,
    fetch: async (url, opts) => {
      calls.fetch.push({ url: String(url), opts: opts || {} });
      const handler = sandbox.__fetchHandler;
      if (!handler) return { ok: true, status: 200, json: async () => ({}) };
      return handler(String(url), opts || {});
    },
  };
  // Mutable UI state used by the extracted functions.
  Object.assign(sandbox, {
    currentView: "files",
    currentParentId: "",
    breadcrumbStack: [{ id: "", name: "网盘文件" }],
    isLoggedIn: true,
    allOfflineTasks: [],
    offlineFilter: "all",
    currentRawFiles: [],
    activeCategory: "all",
    searchQuery: "",
    currentViewMode: "list",
    selectedFileIds: new Set(),
    currentFilteredFiles: [],
    currentPageFiles: [],
    filePageSize: 20,
    currentFilePage: 1,
    VIDEO_EXTS: ["mp4", "mkv", "avi", "mov"],
    IMG_EXTS: ["jpg", "jpeg", "png"],
    DOC_EXTS: ["pdf", "doc", "txt"],
    AUDIO_EXTS: ["mp3", "flac"],
    INSTALL_EXTS: ["apk", "exe"],
    currentRawTrash: [],
    selectedTrashIds: new Set(),
    trashSearchQuery: "",
    currentTransferTab: "active",
    localDownloadsMap: {},
    uploadTasksMap: {},
    currentUploadTransferTab: "active",
    downloadLimitKbps: 0,
    uploadLimitKbps: 0,
    downloadBufferKb: 512,
    DOWNLOAD_BUFFER_KB_MIN: 64,
    DOWNLOAD_BUFFER_KB_MAX: 8192,
    DOWNLOAD_BUFFER_KB_DEFAULT: 512,
    downloadConnections: 0,
    DOWNLOAD_CONNECTIONS_MIN: 0,
    DOWNLOAD_CONNECTIONS_MAX: 16,
    DOWNLOAD_CONNECTIONS_DEFAULT: 0,
    resolvedCloudData: null,
    cloudAddTargetParentId: "",
    cloudAddTargetFolderPath: "全部文件",
    cloudAddWrapFolder: false,
    pendingDeleteCloudTaskId: null,
  });

  const source = [...HELPERS, ...CLOUD_FUNCS, ...CATEGORY_FUNCS, ...FILE_FUNCS, ...TRASH_FUNCS, ...TRANSFER_FUNCS, ...SETTINGS_FUNCS]
    .map(functionSource)
    .join("\n");
  vm.createContext(sandbox);
  vm.runInContext(source, sandbox);
  return { sandbox, getEl, calls, listeners, tabs };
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

function okJson(payload) {
  return { ok: true, status: 200, json: async () => payload };
}

const offlineTask = (id, extra = {}) => ({
  taskId: id,
  fileName: `${id}.mp4`,
  status: 1,
  progress: 10,
  totalSize: 1024,
  createTime: 1700000000,
  ...extra,
});

await check("markup: incremental helpers exist and cloud/file/trash renders use keyed patch (no container wipe)", () => {
  for (const needle of [
    "function incrementalKeyedPatch(",
    "function upsertOfflineTask(",
    "function removeOfflineTaskLocal(",
    "function removeFileRowsInPlace(",
    "function removeTrashItemsOptimistically(",
  ]) {
    assert.ok(html.includes(needle), `missing helper ${needle}`);
  }
  const renderOffline = functionSource("renderOfflineTasks");
  assert.ok(renderOffline.includes("incrementalKeyedPatch(container"), "cloud list must patch by key");
  assert.ok(!renderOffline.includes('container.innerHTML = ""'), "cloud list must not wipe the container");
  const renderTrash = functionSource("renderTrashList");
  assert.ok(renderTrash.includes("incrementalKeyedPatch(tbody"), "trash list must patch by key");
  assert.ok(!renderTrash.includes('tbody.innerHTML = "";\n      filtered.forEach'), "trash list must not rebuild all rows");
  const renderFiles = functionSource("renderFileList");
  assert.ok(renderFiles.includes("incrementalKeyedPatch(tbody"), "file table must patch by key");
  assert.ok(renderFiles.includes("incrementalKeyedPatch(grid"), "file grid must patch by key");
  assert.ok(!renderFiles.includes('tbody.innerHTML = "";'), "file table must not wipe the container");
  const renderTransfers = functionSource("renderTransfers");
  assert.ok(renderTransfers.includes("incrementalKeyedPatch(c, rows"), "download queue must patch by key");
  const renderUploads = functionSource("renderUploadTransfers");
  assert.ok(renderUploads.includes("incrementalKeyedPatch(c, displayList"), "upload queue must patch by key");
  // Cloud add submit: inserts the returned taskId immediately, single request.
  const submit = functionSource("confirmSubmitCloudAdd");
  assert.ok(submit.includes('switchView("offline", { skipLoad: true })'), submit);
  assert.ok(submit.includes("upsertOfflineTask({"), submit);
  assert.ok(submit.includes("taskId: d.data.taskId"), submit);
  assert.ok(!submit.includes("loadCloudTasks();"), "submit must not trigger a second full load");
  // File delete path: local removal via helper, never loadFiles().
  const del = functionSource("deleteFile");
  assert.ok(del.includes("removeFileRowsInPlace([fileId])"), del);
  assert.ok(!del.includes("loadFiles("), "deleteFile must not reload the directory");
  assert.ok(del.includes("restoreFileListState(snapshot)"), "deleteFile must roll back on failure");
  const batchDel = functionSource("promptBatchDelete");
  assert.ok(batchDel.includes("removeFileRowsInPlace(ids)"), batchDel);
  assert.ok(!batchDel.includes("loadFiles("), "batch delete must not reload the directory");
  assert.ok(batchDel.includes("restoreFileListState(snapshot)"), batchDel);
  // Trash delete/restore: optimistic removal + rollback, no full reload.
  for (const name of ["deleteSingleTrash", "restoreSingleTrash"]) {
    const src = functionSource(name);
    assert.ok(src.includes("removeTrashItemsOptimistically") && src.includes("restoreTrashSnapshot"), src);
  }
});

await check("cloud add: success inserts returned taskId immediately, single request, no container clear", async () => {
  const { sandbox, getEl, calls } = createRuntime();
  sandbox.resolvedCloudData = { url: "magnet:?xt=test", title: "新资源", totalSize: 2048, hasSubfiles: false };
  sandbox.__fetchHandler = async (url) => {
    if (url === "/api/cloud-add/magnet") return okJson({ data: { taskId: "t-new-1" } });
    return okJson({});
  };
  await vm.runInContext("confirmSubmitCloudAdd()", sandbox);
  assert.equal(calls.fetch.length, 1, `expected 1 request, got ${JSON.stringify(calls.fetch.map((f) => f.url))}`);
  assert.equal(calls.fetch[0].url, "/api/cloud-add/magnet");
  assert.equal(sandbox.currentView, "offline");
  assert.equal(sandbox.allOfflineTasks[0].taskId, "t-new-1");
  assert.equal(sandbox.allOfflineTasks[0].fileName, "新资源");
  const container = getEl("offlineListContainer");
  assert.equal(container.children.length, 1, "new task card must be inserted immediately");
  assert.equal(container.children[0].dataset.incrementalKey, "t-new-1");
  assert.equal(container.innerHTMLWrites, 0, "container must not be cleared/rebuilt");
  assert.ok(container.children[0].innerHTML.includes("新资源"));
  assert.equal(getEl("checkOfflineAll").innerText, "");
  assert.equal(getEl("countOfflineAll").innerText, "1");
  assert.ok(calls.toasts.some((t) => t.includes("离线任务添加成功")));
});

await check("cloud poll diff: identical data leaves DOM untouched, changed progress patches only that card", async () => {
  const { sandbox, getEl, calls } = createRuntime();
  const list = [offlineTask("t1", { progress: 10 }), offlineTask("t2", { progress: 20, fileName: "b.mp4" })];
  sandbox.__fetchHandler = async () => okJson({ list: JSON.parse(JSON.stringify(list)) });
  await vm.runInContext("loadCloudTasks()", sandbox);
  const container = getEl("offlineListContainer");
  assert.equal(container.children.length, 2);
  assert.equal(container.innerHTMLWrites, 0);
  const [node1, node2] = container.children;
  const node1Writes = node1.innerHTMLWrites;
  const node2Writes = node2.innerHTMLWrites;
  const containerWrites = container.innerHTMLWrites;
  const countWrites = getEl("countOfflineAll").innerTextWrites;
  // Same payload again (5s poll): zero DOM writes.
  await vm.runInContext("loadCloudTasks()", sandbox);
  assert.equal(container.children[0], node1, "unchanged card node must be preserved");
  assert.equal(container.children[1], node2);
  assert.equal(node1.innerHTMLWrites, node1Writes, "unchanged card must not be rewritten");
  assert.equal(node2.innerHTMLWrites, node2Writes);
  assert.equal(container.innerHTMLWrites, containerWrites);
  assert.equal(getEl("countOfflineAll").innerTextWrites, countWrites, "unchanged counters must not be rewritten");
  // Progress of t2 changed: only t2's card is updated, container untouched.
  const changed = [offlineTask("t1", { progress: 10 }), offlineTask("t2", { progress: 55, fileName: "b.mp4" })];
  sandbox.__fetchHandler = async () => okJson({ list: changed });
  await vm.runInContext("loadCloudTasks()", sandbox);
  assert.equal(container.children[0], node1);
  assert.equal(container.children[1], node2);
  assert.equal(node1.innerHTMLWrites, node1Writes, "other card must stay untouched");
  assert.equal(node2.innerHTMLWrites, node2Writes + 1, "changed card patched in place");
  assert.ok(node2.innerHTML.includes("下载中 55%"));
  assert.equal(container.innerHTMLWrites, containerWrites);
  assert.equal(calls.fetch.filter((f) => f.url === "/api/cloud-add/tasks").length, 3);
});

await check("cloud filters/counts/buttons stay accurate after diff render", async () => {
  const { sandbox, getEl } = createRuntime();
  sandbox.allOfflineTasks = [
    offlineTask("r1", { status: 1, progress: 30 }),
    offlineTask("d1", { status: 2, progress: 100, fileId: "f-done" }),
    offlineTask("f1", { status: 3, errCode: 7, errMsg: "失败原因" }),
  ];
  vm.runInContext("updateOfflineSummary(); renderOfflineTasks()", sandbox);
  assert.equal(getEl("countOfflineAll").innerText, "3");
  assert.equal(getEl("countOfflineRunning").innerText, "1");
  assert.equal(getEl("countOfflineDone").innerText, "1");
  assert.equal(getEl("countOfflineFailed").innerText, "1");
  const container = getEl("offlineListContainer");
  assert.equal(container.children.length, 3);
  const runningCard = container.children.find((c) => c.dataset.incrementalKey === "r1");
  const doneCard = container.children.find((c) => c.dataset.incrementalKey === "d1");
  assert.ok(runningCard.innerHTML.includes("⏸️ 暂停"), "running task keeps pause button");
  assert.ok(doneCard.innerHTML.includes("下载到NAS"), "finished task keeps download button");
  assert.ok(!doneCard.innerHTML.includes("⏸️ 暂停"));
  // Filter to running only: list narrows without rebuilding the visible card.
  vm.runInContext("filterOfflineTasks('running')", sandbox);
  assert.equal(container.children.length, 1);
  assert.equal(container.children[0].dataset.incrementalKey, "r1");
  assert.equal(container.children[0], runningCard, "filtered-in card keeps its node");
  vm.runInContext("filterOfflineTasks('failed')", sandbox);
  assert.equal(container.children.length, 1);
  assert.ok(container.children[0].innerHTML.includes("失败原因"));
});

await check("cloud pause/retry: optimistic card update with rollback on failure", async () => {
  const { sandbox, getEl, calls } = createRuntime();
  sandbox.allOfflineTasks = [offlineTask("t1", { status: 1, progress: 40 })];
  vm.runInContext("renderOfflineTasks()", sandbox);
  const container = getEl("offlineListContainer");
  const node = container.children[0];
  // Pause success: card flips to paused in place.
  sandbox.__fetchHandler = async () => okJson({ code: 0 });
  await vm.runInContext("pauseOfflineTask('t1')", sandbox);
  assert.equal(sandbox.allOfflineTasks[0].status, 4);
  assert.equal(container.children[0], node, "same card node reused");
  assert.ok(node.innerHTML.includes("已暂停"));
  assert.ok(node.innerHTML.includes("▶️ 继续"));
  assert.equal(container.innerHTMLWrites, 0);
  // Pause failure (cloud 128) from a downloading state: rolls back to downloading.
  sandbox.allOfflineTasks[0].status = 1;
  vm.runInContext("renderOfflineTasks()", sandbox);
  sandbox.__fetchHandler = async () => okJson({ code: 128, error: "128" });
  await vm.runInContext("pauseOfflineTask('t1')", sandbox);
  assert.equal(sandbox.allOfflineTasks[0].status, 1, "failed pause must roll back status");
  assert.ok(node.innerHTML.includes("下载中 40%"));
  assert.ok(calls.alerts.some((a) => a.includes("不支持客户端主动暂停")));
  // Retry success on a failed task: flips to downloading in place.
  sandbox.allOfflineTasks = [offlineTask("t2", { status: 3, errCode: 9, errMsg: "boom" })];
  vm.runInContext("renderOfflineTasks()", sandbox);
  sandbox.__fetchHandler = async () => okJson({ code: 0 });
  await vm.runInContext("retryOfflineTask('t2')", sandbox);
  assert.equal(sandbox.allOfflineTasks[0].status, 1);
  assert.equal(sandbox.allOfflineTasks[0].errCode, 0);
  // Retry failure restores failed state.
  sandbox.allOfflineTasks = [offlineTask("t3", { status: 3, errCode: 9, errMsg: "boom" })];
  vm.runInContext("renderOfflineTasks()", sandbox);
  sandbox.__fetchHandler = async () => okJson({ error: "重试被拒绝" });
  await vm.runInContext("retryOfflineTask('t3')", sandbox);
  assert.equal(sandbox.allOfflineTasks[0].status, 3);
  assert.equal(sandbox.allOfflineTasks[0].errCode, 9);
});

await check("cloud delete/clear: in-place card removal with rollback, container never wiped", async () => {
  const { sandbox, getEl, calls } = createRuntime();
  sandbox.allOfflineTasks = [offlineTask("t1"), offlineTask("t2", { status: 2, fileId: "f2" })];
  vm.runInContext("renderOfflineTasks()", sandbox);
  const container = getEl("offlineListContainer");
  const node1 = container.children.find((c) => c.dataset.incrementalKey === "t1");
  // Delete success: t2 node removed, t1 node untouched.
  sandbox.pendingDeleteCloudTaskId = "t2";
  sandbox.__fetchHandler = async () => okJson({ code: 0 });
  await vm.runInContext("confirmDeleteCloudTask()", sandbox);
  assert.equal(sandbox.allOfflineTasks.length, 1);
  assert.equal(container.children.length, 1);
  assert.equal(container.children[0], node1);
  assert.equal(container.innerHTMLWrites, 0);
  assert.equal(getEl("countOfflineAll").innerText, "1");
  // Delete failure: card restored with the same data.
  sandbox.pendingDeleteCloudTaskId = "t1";
  sandbox.__fetchHandler = async () => okJson({ error: "云端拒绝" });
  await vm.runInContext("confirmDeleteCloudTask()", sandbox);
  assert.equal(sandbox.allOfflineTasks.length, 1);
  assert.equal(sandbox.allOfflineTasks[0].taskId, "t1");
  assert.equal(container.children.length, 1);
  assert.ok(container.children[0].innerHTML.includes("t1.mp4"));
  assert.ok(calls.alerts.some((a) => a.includes("删除失败")));
  // Clear finished/failed records: only finished card removed.
  sandbox.allOfflineTasks = [offlineTask("r1"), offlineTask("d1", { status: 2, fileId: "f-d1" }), offlineTask("f1", { status: 3, errCode: 3 })];
  vm.runInContext("renderOfflineTasks()", sandbox);
  const clearBaseWrites = container.innerHTMLWrites;
  sandbox.__fetchHandler = async () => okJson({ cleared: 2, failed: 0 });
  await vm.runInContext("clearOfflineTaskRecords()", sandbox);
  assert.deepEqual(sandbox.allOfflineTasks.map((t) => t.taskId), ["r1"]);
  assert.equal(container.children.length, 1);
  assert.equal(container.children[0].dataset.incrementalKey, "r1");
  assert.equal(container.innerHTMLWrites, clearBaseWrites, "clear must patch in place, not wipe the container");
  // Clear failure rolls the finished records back.
  sandbox.allOfflineTasks = [offlineTask("r1"), offlineTask("d1", { status: 2, fileId: "f-d1" })];
  vm.runInContext("renderOfflineTasks()", sandbox);
  sandbox.__fetchHandler = async () => okJson({ error: "清理被拒" });
  await vm.runInContext("clearOfflineTaskRecords()", sandbox);
  assert.equal(sandbox.allOfflineTasks.length, 2, "failed clear must restore records");
  assert.equal(container.children.length, 2);
});

await check("file list: identical render touches nothing, selection keeps nodes, delete is in-place with rollback", async () => {
  const { sandbox, getEl, calls } = createRuntime();
  const files = [
    { fileId: "f1", fileName: "a.mp4", resType: 1, fileSize: 10, utime: 1 },
    { fileId: "f2", fileName: "b.mp4", resType: 1, fileSize: 20, utime: 2 },
    { fileId: "f3", fileName: "c.mp4", resType: 1, fileSize: 30, utime: 3 },
  ];
  sandbox.currentRawFiles = JSON.parse(JSON.stringify(files));
  vm.runInContext("renderFileList()", sandbox);
  const tbody = getEl("fileTableBody");
  assert.equal(tbody.children.length, 3);
  const [row1, row2, row3] = tbody.children;
  const writes1 = row1.innerHTMLWrites;
  const writes2 = row2.innerHTMLWrites;
  const containerWrites = tbody.innerHTMLWrites;
  // Same data re-render (e.g. silent refresh): no DOM writes at all.
  vm.runInContext("renderFileList()", sandbox);
  assert.equal(tbody.children[0], row1);
  assert.equal(tbody.children[1], row2);
  assert.equal(tbody.children[2], row3);
  assert.equal(row1.innerHTMLWrites, writes1);
  assert.equal(row2.innerHTMLWrites, writes2);
  assert.equal(tbody.innerHTMLWrites, containerWrites);
  // Selection toggle re-renders via patch and keeps row nodes.
  sandbox.selectedFileIds.add("f2");
  vm.runInContext("renderFileList()", sandbox);
  assert.equal(tbody.children[0], row1);
  assert.equal(tbody.children[1], row2);
  assert.equal(row1.innerHTMLWrites, writes1);
  // deleteFile success: row removed in place, no /api/files reload, no loading row.
  sandbox.__fetchHandler = async () => okJson({ code: 0, msg: "删除成功" });
  await vm.runInContext("deleteFile('f1', 'a.mp4')", sandbox);
  assert.deepEqual(sandbox.currentRawFiles.map((f) => f.fileId), ["f2", "f3"]);
  assert.equal(tbody.children.length, 2);
  assert.equal(tbody.children[0], row2, "surviving row keeps its DOM node");
  assert.equal(tbody.children[1], row3);
  assert.equal(tbody.innerHTMLWrites, containerWrites, "container must not be cleared/reset");
  assert.ok(!calls.fetch.some((f) => f.url.startsWith("/api/files")), "delete must not reload the directory");
  assert.equal(sandbox.selectedFileIds.has("f1"), false, "deleted id removed from selection");
  assert.equal(sandbox.selectedFileIds.has("f2"), true, "other selected ids stay selected");
  // deleteFile failure: exact rollback + error alert.
  sandbox.__fetchHandler = async () => okJson({ error: "权限不足" });
  await vm.runInContext("deleteFile('f2', 'b.mp4')", sandbox);
  assert.deepEqual(sandbox.currentRawFiles.map((f) => f.fileId), ["f2", "f3"], "failed delete must roll back");
  assert.equal(tbody.children.length, 2);
  assert.equal(tbody.children[0].dataset.incrementalKey, "f2", "rolled back row is restored in place");
  assert.ok(tbody.children[0].innerHTML.includes("b.mp4"));
  assert.equal(tbody.children[1], row3, "untouched row node kept");
  assert.ok(calls.alerts.some((a) => a.includes("删除失败")));
  assert.equal(tbody.innerHTMLWrites, containerWrites, "rollback also patches instead of wiping");
});

await check("file batch delete: in-place removal, page clamp refill without loading placeholder", async () => {
  const { sandbox, getEl } = createRuntime();
  sandbox.filePageSize = 2;
  sandbox.currentRawFiles = [
    { fileId: "f1", fileName: "1.mp4", resType: 1, fileSize: 1 },
    { fileId: "f2", fileName: "2.mp4", resType: 1, fileSize: 1 },
    { fileId: "f3", fileName: "3.mp4", resType: 1, fileSize: 1 },
  ];
  sandbox.currentFilePage = 2;
  vm.runInContext("renderFileList()", sandbox);
  const tbody = getEl("fileTableBody");
  assert.equal(tbody.children.length, 1);
  assert.equal(tbody.children[0].dataset.incrementalKey, "f3");
  const containerWrites = tbody.innerHTMLWrites;
  sandbox.selectedFileIds = new Set(["f3"]);
  sandbox.__fetchHandler = async () => okJson({ code: 0, msg: "删除成功" });
  await vm.runInContext("promptBatchDelete()", sandbox);
  assert.deepEqual(sandbox.currentRawFiles.map((f) => f.fileId), ["f1", "f2"]);
  assert.equal(sandbox.currentFilePage, 1, "empty page clamps to the previous page");
  assert.equal(tbody.children.length, 2, "remaining page rows rendered from loaded data");
  assert.equal(tbody.innerHTMLWrites, containerWrites, "no loading placeholder / container wipe");
  assert.equal(sandbox.selectedFileIds.size, 0);
  assert.ok(tbody.children.every((c) => !c.innerHTML.includes("正在加载目录文件")));
  // Batch failure rolls back the removed rows.
  sandbox.selectedFileIds = new Set(["f1"]);
  sandbox.__fetchHandler = async () => okJson({ error: "批量被拒" });
  await vm.runInContext("promptBatchDelete()", sandbox);
  assert.deepEqual(sandbox.currentRawFiles.map((f) => f.fileId), ["f1", "f2"]);
  assert.equal(sandbox.selectedFileIds.has("f1"), true, "selection restored on failure");
  assert.equal(tbody.innerHTMLWrites, containerWrites);
});

await check("loadFiles same-dir refresh stays silent (no loading row) and keeps nodes", async () => {
  const { sandbox, getEl } = createRuntime();
  const files = [{ fileId: "f1", fileName: "a.mp4", resType: 1, fileSize: 1 }];
  sandbox.currentRawFiles = JSON.parse(JSON.stringify(files));
  vm.runInContext("renderFileList()", sandbox);
  const tbody = getEl("fileTableBody");
  const node = tbody.children[0];
  const containerWrites = tbody.innerHTMLWrites;
  sandbox.__fetchHandler = async () => okJson({ list: JSON.parse(JSON.stringify(files)) });
  await vm.runInContext('loadFiles("", undefined)', sandbox);
  assert.equal(tbody.innerHTMLWrites, containerWrites, "same-dir refresh must not write a loading placeholder");
  assert.equal(tbody.children[0], node, "unchanged row keeps its node");
  assert.ok(!tbody.children.some((c) => c.innerHTML.includes("正在加载目录文件")));
});

await check("trash: named toolbar, selection counts and disabled states", () => {
  const { sandbox, getEl } = createRuntime();
  assert.ok(html.includes('aria-label="回收站操作"'));
  assert.ok(html.includes('id="trashSearchInput" aria-label="搜索回收站文件"'));
  // Grouped toolbar reuses the transfer control sizing/focus ring and drops
  // the old emoji buttons; the retention hint sits on its own line.
  const toolbar = html.slice(html.indexOf('class="trash-toolbar"'), html.indexOf('id="trashTableWrap"'));
  assert.ok(toolbar.length > 0, "trash toolbar block must exist");
  for (const needle of [
    '<div class="trash-tools">',
    '<div class="trash-actions">',
    '<div class="trash-query">',
    'onclick="batchRestoreTrash()" disabled',
    'onclick="batchDeleteTrash()" disabled',
    'onclick="confirmClearTrash()"',
    'onclick="loadTrashFiles(true)" title="刷新回收站列表"',
    'oninput="handleTrashSearch(this.value)"',
    '<p>文件保留约 100 天后自动清理</p>',
  ]) {
    assert.ok(toolbar.includes(needle), `trash toolbar missing ${needle}`);
  }
  assert.ok(html.includes('aria-label="全选当前回收站列表"'), "select-all checkbox needs an aria label");
  assert.ok(html.includes('id="trashSelectedInfo" aria-live="polite"'), "selected count lives in an aria-live region");
  for (const banned of ["♻️", "🗑️", "🧹", "🔄"]) {
    assert.ok(!toolbar.includes(banned), `trash toolbar still contains ${banned}`);
  }
  for (const css of [
    '#view-trash button, #trashSearchInput,',
    '#view-trash :focus-visible, #view-transfers :focus-visible { outline: 2px solid var(--accent-ink); outline-offset: -2px; }',
    '#view-trash .trash-danger { color: var(--danger-ink); }',
    '#view-trash button:disabled { color: var(--text-muted); background: var(--bg-input); cursor: not-allowed; }',
    '#trashTableWrap label { display: grid; place-items: center; width: 44px; height: 44px; cursor: pointer; }',
    '#trashTableWrap tr { display: grid; grid-template-columns: 44px minmax(0, 1fr) auto;',
  ]) {
    assert.ok(html.includes(css), `recycle-bin CSS missing ${css}`);
  }
  // Rows: labelled checkbox, danger delete, no emoji labels, bindings kept.
  const rowHtml = vm.runInContext(
    'buildTrashRowHtml({ fileId: "tr9", fileName: "a<b>.mp4", resType: 1, fileSize: 2048, utime: 1797000000, leftTime: 86400 * 3 }, true)',
    sandbox
  );
  assert.ok(rowHtml.includes('aria-label="选择 a&lt;b&gt;.mp4"'));
  assert.ok(rowHtml.includes('onclick="restoreSingleTrash(\'tr9\''));
  assert.ok(rowHtml.includes('<button class="trash-danger" onclick="deleteSingleTrash(\'tr9\''));
  assert.ok(rowHtml.includes("checked"));
  assert.ok(!rowHtml.includes("♻️") && !rowHtml.includes("🗑️"));
  for (const count of [0, 2, 0]) {
    sandbox.selectedTrashIds = new Set(["a", "b"].slice(0, count));
    vm.runInContext("updateTrashSelectionUI()", sandbox);
    for (const action of ["Restore", "Delete"]) {
      assert.equal(getEl(`trashBatch${action}Btn`).disabled, count === 0);
      assert.equal(Number(getEl(`trashSelected${action}Count`).innerText), count);
    }
  }
});

await check("trash: identical render no writes; delete/restore update in place with rollback", async () => {
  const { sandbox, getEl, calls } = createRuntime();
  sandbox.currentRawTrash = [
    { fileId: "tr1", fileName: "old1.mp4", resType: 1, fileSize: 1, leftTime: 86400 },
    { fileId: "tr2", fileName: "old2.mp4", resType: 1, fileSize: 2, leftTime: 0 },
    { fileId: "tr3", fileName: "old3.mp4", resType: 1, fileSize: 3, leftTime: 0 },
  ];
  vm.runInContext("renderTrashList()", sandbox);
  const tbody = getEl("trashTableBody");
  assert.equal(tbody.children.length, 3);
  const [row1, row2, row3] = tbody.children;
  const containerWrites = tbody.innerHTMLWrites;
  const writes1 = row1.innerHTMLWrites;
  vm.runInContext("renderTrashList()", sandbox);
  assert.equal(tbody.children[0], row1);
  assert.equal(row1.innerHTMLWrites, writes1, "unchanged trash row must not be rewritten");
  assert.equal(tbody.innerHTMLWrites, containerWrites);
  // Delete success: row removed in place, surviving row node unchanged.
  sandbox.__fetchHandler = async () => okJson({ code: 0 });
  await vm.runInContext("deleteSingleTrash('tr1', 'old1.mp4')", sandbox);
  assert.deepEqual(sandbox.currentRawTrash.map((t) => t.fileId), ["tr2", "tr3"]);
  assert.equal(tbody.children.length, 2);
  assert.equal(tbody.children[0], row2);
  assert.equal(tbody.children[1], row3);
  assert.equal(tbody.innerHTMLWrites, containerWrites);
  // Restore failure: row restored + alert.
  sandbox.__fetchHandler = async () => okJson({ error: "还原失败测试" });
  await vm.runInContext("restoreSingleTrash('tr2', 'old2.mp4')", sandbox);
  assert.deepEqual(sandbox.currentRawTrash.map((t) => t.fileId), ["tr2", "tr3"], "failed restore rolls back");
  assert.equal(tbody.children.length, 2);
  assert.equal(tbody.children[0].dataset.incrementalKey, "tr2", "rolled back trash row is restored in place");
  assert.ok(tbody.children[0].innerHTML.includes("old2.mp4"));
  assert.equal(tbody.children[1], row3, "untouched trash row node kept");
  assert.equal(tbody.innerHTMLWrites, containerWrites);
  assert.ok(calls.alerts.some((a) => a.includes("还原失败")));
});

await check("transfer/upload queues: poll diff patches only changed cards", () => {
  const { sandbox, getEl } = createRuntime();
  sandbox.localDownloadsMap = {
    t1: { taskId: "t1", fileName: "a.mp4", status: "downloading", percent: 10, speed: "1 MB/s", downloaded: "1 MB", total: "10 MB" },
    t2: { taskId: "t2", fileName: "b.mp4", status: "pending", seq: 2 },
  };
  vm.runInContext("renderTransfers()", sandbox);
  const c = getEl("transfersListContainer");
  assert.equal(c.children.length, 2);
  const containerWrites = c.innerHTMLWrites;
  const node1 = c.children.find((n) => n.dataset.incrementalKey === "t1");
  const node2 = c.children.find((n) => n.dataset.incrementalKey === "t2");
  const writes1 = node1.innerHTMLWrites;
  const writes2 = node2.innerHTMLWrites;
  vm.runInContext("renderTransfers()", sandbox);
  assert.equal(c.children.find((n) => n.dataset.incrementalKey === "t1"), node1);
  assert.equal(node1.innerHTMLWrites, writes1);
  assert.equal(node2.innerHTMLWrites, writes2);
  assert.equal(c.innerHTMLWrites, containerWrites);
  // Only t1 progress changes.
  sandbox.localDownloadsMap = {
    t1: { taskId: "t1", fileName: "a.mp4", status: "downloading", percent: 44, speed: "2 MB/s", downloaded: "4 MB", total: "10 MB" },
    t2: { taskId: "t2", fileName: "b.mp4", status: "pending", seq: 2 },
  };
  vm.runInContext("renderTransfers()", sandbox);
  assert.equal(node1.innerHTMLWrites, writes1 + 1);
  assert.ok(node1.innerHTML.includes("44%"));
  assert.equal(node2.innerHTMLWrites, writes2, "untouched transfer card not rewritten");
  assert.equal(c.innerHTMLWrites, containerWrites);

  sandbox.uploadTasksMap = {
    u1: { id: "u1", taskType: "folder", name: "目录", source: "nas", status: "uploading", overallPercent: 10, finishedFiles: 1, totalFiles: 4 },
    u2: { id: "u2", taskType: "file", fileName: "x.mp4", status: "uploading", percent: 20, fileSize: 100 },
  };
  vm.runInContext("renderUploadTransfers()", sandbox);
  const up = getEl("uploadTransfersListContainer");
  assert.equal(up.children.length, 2);
  const upWrites = up.innerHTMLWrites;
  const up1 = up.children.find((n) => n.dataset.incrementalKey === "u1");
  const up1Writes = up1.innerHTMLWrites;
  vm.runInContext("renderUploadTransfers()", sandbox);
  assert.equal(up.children.find((n) => n.dataset.incrementalKey === "u1"), up1);
  assert.equal(up1.innerHTMLWrites, up1Writes);
  assert.equal(up.innerHTMLWrites, upWrites);
});

await check("category bar: D56 persistent single-row filter bar, all 7 categories always visible, no drawer trigger", () => {
  // Header no longer hosts the tabs; the persistent bar lives inside #view-files.
  const headerMatch = html.match(/<header[\s\S]*?<\/header>/);
  assert.ok(headerMatch, "missing header markup");
  assert.ok(!headerMatch[0].includes("categoryTabsNav"), "category tabs must be removed from the header");
  assert.ok(!headerMatch[0].includes("cat-tab-item"), "header must not keep category tab items");
  const viewStart = html.indexOf('<div class="content-view active" id="view-files">');
  const viewEnd = html.indexOf("<!-- VIEW", viewStart);
  const filesView = html.slice(viewStart, viewEnd);
  assert.ok(filesView.includes('id="categoryBar"'), "persistent category bar inside #view-files");
  assert.ok(filesView.includes('id="categoryTabsNav"'), "tabs live in the persistent category bar");
  assert.ok(filesView.includes("文件分类筛选"), "category bar carries an accessible label");
  assert.equal((html.match(/class="cat-tab-item/g) ?? []).length, 7, "all 7 category entries present");
  for (const cat of ["all", "recent", "video", "img", "doc", "audio", "installer"]) {
    assert.ok(filesView.includes(`data-cat="${cat}"`), `missing category ${cat}`);
  }
  assert.ok(filesView.includes("onclick=\"switchCategory('video')\""), "switchCategory wiring preserved");
  // No drawer trigger, toggle button, collapse container or drawer JS/CSS remains.
  for (const gone of [
    "categoryDrawerToggleBtn",
    "categoryDrawerToggleLabel",
    "categoryDrawerWrap",
    "categoryDrawer",
    "cat-drawer",
    "toggleCategoryDrawer",
    "setCategoryDrawerOpen",
    "syncCategoryDrawerUI",
    "getCategoryLabel",
    "文件分类：",
  ]) {
    assert.ok(!html.includes(gone), `drawer remnant must be gone: ${gone}`);
  }
  assert.ok(!html.includes("抽屉"), "drawer wording must be gone from the page");

  // Layout: bar in normal flow right after the file toolbar, before breadcrumbs.
  const toolbarStart = filesView.indexOf('<div class="file-toolbar">');
  const barStart = filesView.indexOf('<div class="cat-bar" id="categoryBar">');
  const breadcrumbsIndex = filesView.indexOf('id="breadcrumbs"');
  assert.ok(toolbarStart !== -1 && barStart !== -1 && breadcrumbsIndex !== -1);
  const toolbarMarkup = divBlockAt(filesView, toolbarStart);
  const toolbarEnd = toolbarStart + toolbarMarkup.length;
  assert.ok(barStart >= toolbarEnd, "category bar sits after the file toolbar");
  assert.ok(barStart < breadcrumbsIndex, "category bar sits before the breadcrumbs/table");
  assert.ok(!toolbarMarkup.includes("cat-bar"), "category bar must not be nested inside the toolbar");
  assert.ok(!toolbarMarkup.includes("categoryBar"), "category bar must not be nested inside the toolbar");

  // CSS: always visible normal flow (never collapsed/hidden), single desktop row.
  const barCss = html.match(/\.cat-bar\s*\{[^}]*\}/);
  assert.ok(barCss, "missing .cat-bar CSS");
  assert.ok(barCss[0].includes("display: block;"), "bar is a block in normal flow");
  assert.ok(barCss[0].includes("position: static;"), "bar must not be positioned");
  assert.ok(!/position:\s*(absolute|fixed|relative)/.test(barCss[0]), "bar must not be absolutely positioned");
  assert.ok(!barCss[0].includes("max-height: 0"), "bar must never be collapsed");
  assert.ok(!barCss[0].includes("opacity: 0"), "bar must never be hidden");
  assert.ok(!barCss[0].includes("pointer-events: none"), "bar must always be interactive");
  const tabsCss = html.match(/\.cat-bar\s+\.cat-tabs\s*\{[^}]*\}/);
  assert.ok(tabsCss, "missing .cat-bar .cat-tabs CSS");
  assert.ok(tabsCss[0].includes("flex-wrap: nowrap;"), "desktop bar keeps all chips on one row");
  assert.ok(tabsCss[0].includes("overflow-x: auto;"), "narrow desktop scrolls sideways instead of clipping");
  // Mobile media query keeps the bar padded and wraps chips so all 7 stay readable.
  assert.ok(/\.cat-bar\s*\{\s*padding:\s*8px 12px;\s*\}/.test(html), "missing mobile padding for category bar");
  assert.ok(
    /\.cat-bar\s+\.cat-tabs\s*\{\s*flex-wrap:\s*wrap;\s*overflow-x:\s*visible;\s*\}/.test(html),
    "mobile category bar wraps chips instead of clipping"
  );

  // Behaviour in a VM: chips are always active and filter without any drawer state.
  const { sandbox, tabs } = createRuntime();
  vm.runInContext("syncCategoryBarUI()", sandbox);
  assert.equal(tabs.find((t) => t.dataset.cat === "all").classList.contains("active"), true, "all active by default");
  assert.equal(tabs.filter((t) => t.classList.contains("active")).length, 1);
  sandbox.currentRawFiles = [
    { fileId: "v1", fileName: "电影.mp4", resType: 1, fileSize: 10 },
    { fileId: "d1", fileName: "说明.pdf", resType: 1, fileSize: 20 },
  ];
  vm.runInContext("switchCategory('video')", sandbox);
  assert.equal(sandbox.activeCategory, "video");
  assert.equal(tabs.find((t) => t.dataset.cat === "video").classList.contains("active"), true);
  assert.equal(tabs.find((t) => t.dataset.cat === "all").classList.contains("active"), false);
  assert.equal(tabs.filter((t) => t.classList.contains("active")).length, 1, "exactly one chip active");
  assert.equal(sandbox.currentFilteredFiles.length, 1);
  assert.equal(sandbox.currentFilteredFiles[0].fileId, "v1");
  vm.runInContext("switchCategory('doc')", sandbox);
  assert.equal(sandbox.currentFilteredFiles.length, 1, "doc category filters currentRawFiles");
  assert.equal(sandbox.currentFilteredFiles[0].fileId, "d1");
  assert.equal(tabs.find((t) => t.dataset.cat === "doc").classList.contains("active"), true);
  // Empty-state restore button keeps using switchCategory('all').
  assert.ok(html.includes("onclick=\"switchCategory('all')\""), "empty-state restore button kept");
  vm.runInContext("switchCategory('all')", sandbox);
  assert.equal(sandbox.currentFilteredFiles.length, 2, "all category restores full list");
  assert.equal(tabs.find((t) => t.dataset.cat === "all").classList.contains("active"), true);
  assert.equal(tabs.find((t) => t.dataset.cat === "doc").classList.contains("active"), false);
});

await check("settings: download_buffer_kb (512, 64-8192) + download_connections (0 auto, 0-16) fields, validation, POST and backfill", async () => {
  const tag = tagFor("settingDownloadBufferInput");
  assert.ok(tag.includes('type="number"'), tag);
  assert.ok(tag.includes('min="64"'), tag);
  assert.ok(tag.includes('max="8192"'), tag);
  assert.ok(tag.includes('value="512"'), tag);
  const connTag = tagFor("settingDownloadConnectionsInput");
  assert.ok(connTag.includes('type="number"'), connTag);
  assert.ok(connTag.includes('min="0"'), connTag);
  assert.ok(connTag.includes('max="16"'), connTag);
  assert.ok(connTag.includes('step="1"'), connTag);
  assert.ok(connTag.includes('value="0"'), connTag);
  const cardStart = html.indexOf("🚦 传输限速");
  const cardEnd = html.indexOf("<!-- Setting 2", cardStart);
  const card = html.slice(cardStart, cardEnd);
  assert.ok(card.includes("settingDownloadBufferInput"), "buffer input lives in the transfer-limit card");
  assert.ok(card.includes("下载缓冲上限"));
  assert.ok(card.includes("64-8192"));
  assert.ok(card.includes("默认 512"));
  assert.ok(card.includes("settingDownloadConnectionsInput"), "connections input lives in the transfer-limit card");
  assert.ok(card.includes("下载连接数"), "connections row has a visible title");
  assert.ok(card.includes("多连接 Range 分片"), "connections hint explains Range sharding");
  assert.ok(card.includes("仅支持 Range 的大文件生效"), "connections hint explains Range-only scope");
  assert.ok(card.includes("仍受总下载限速"), "connections hint explains total limit still applies");
  assert.ok(card.includes("连接越多占用更多连接/内存"), "connections hint warns about resource usage");
  assert.ok(card.includes("0 自动"), "connections hint explains 0 = auto");
  assert.ok(card.includes("0-16"), "connections hint shows the 0-16 range");
  assert.ok(card.includes("saveTransferLimitSetting()"), "existing save button path kept");
  const loadSettingsSrc = html.slice(html.indexOf("async function loadSettings("), html.indexOf("async function loadSettings(") + 4000);
  assert.ok(loadSettingsSrc.includes("d.download_buffer_kb"), "loadSettings reads download_buffer_kb");
  assert.ok(loadSettingsSrc.includes("d.download_connections"), "loadSettings reads download_connections");
  assert.ok(loadSettingsSrc.includes("settingDownloadConnectionsInput"), "loadSettings backfills the connections input");
  const applySrc = functionSource("applyTransferLimits");
  assert.ok(applySrc.includes("payload.download_buffer_kb = bufferKb"));
  assert.ok(applySrc.includes("payload.download_connections = normalizeDownloadConnections(connections)"), "applyTransferLimits posts download_connections");
  const saveSrc = functionSource("saveTransferLimitSetting");
  assert.ok(saveSrc.includes("parseDownloadBufferKbInput"));
  assert.ok(saveSrc.includes("parseDownloadConnectionsInput"), "save validates download_connections");

  const { sandbox, getEl, calls } = createRuntime();
  assert.equal(sandbox.DOWNLOAD_BUFFER_KB_DEFAULT, 512);
  assert.equal(sandbox.DOWNLOAD_CONNECTIONS_DEFAULT, 0);
  assert.equal(sandbox.DOWNLOAD_CONNECTIONS_MIN, 0);
  assert.equal(sandbox.DOWNLOAD_CONNECTIONS_MAX, 16);
  vm.runInContext("syncDownloadBufferDefault = normalizeDownloadBufferKb(undefined)", sandbox);
  assert.equal(vm.runInContext("normalizeDownloadBufferKb(undefined)", sandbox), 512);
  assert.equal(vm.runInContext("normalizeDownloadBufferKb(10)", sandbox), 64);
  assert.equal(vm.runInContext("normalizeDownloadBufferKb(99999)", sandbox), 8192);
  assert.equal(vm.runInContext("parseDownloadBufferKbInput('1024').ok", sandbox), true);
  assert.equal(vm.runInContext("parseDownloadBufferKbInput('63').ok", sandbox), false);
  assert.equal(vm.runInContext("parseDownloadBufferKbInput('8193').ok", sandbox), false);
  assert.equal(vm.runInContext("parseDownloadBufferKbInput('abc').ok", sandbox), false);
  // download_connections normalization: missing/invalid -> 0, out-of-range clamps.
  assert.equal(vm.runInContext("normalizeDownloadConnections(undefined)", sandbox), 0);
  assert.equal(vm.runInContext("normalizeDownloadConnections(null)", sandbox), 0);
  assert.equal(vm.runInContext("normalizeDownloadConnections('')", sandbox), 0);
  assert.equal(vm.runInContext("normalizeDownloadConnections('abc')", sandbox), 0);
  assert.equal(vm.runInContext("normalizeDownloadConnections(-3)", sandbox), 0);
  assert.equal(vm.runInContext("normalizeDownloadConnections(99)", sandbox), 16);
  assert.equal(vm.runInContext("normalizeDownloadConnections(4)", sandbox), 4);
  assert.equal(vm.runInContext("parseDownloadConnectionsInput('0').ok", sandbox), true);
  assert.equal(vm.runInContext("parseDownloadConnectionsInput('1').ok", sandbox), true);
  assert.equal(vm.runInContext("parseDownloadConnectionsInput('16').ok", sandbox), true);
  assert.equal(vm.runInContext("parseDownloadConnectionsInput('').value", sandbox), 0, "blank input falls back to 0 auto");
  assert.equal(vm.runInContext("parseDownloadConnectionsInput('17').ok", sandbox), false);
  assert.equal(vm.runInContext("parseDownloadConnectionsInput('-1').ok", sandbox), false);
  assert.equal(vm.runInContext("parseDownloadConnectionsInput('abc').ok", sandbox), false);
  assert.equal(vm.runInContext("formatDownloadConnections(0)", sandbox), "自动");
  assert.equal(vm.runInContext("formatDownloadConnections(8)", sandbox), "8");
  // Valid save posts download_buffer_kb + download_connections together with the limits.
  getEl("settingDownloadLimitInput").value = "100";
  getEl("settingUploadLimitInput").value = "50";
  getEl("settingDownloadBufferInput").value = "1024";
  getEl("settingDownloadConnectionsInput").value = "8";
  sandbox.__fetchHandler = async () => okJson({ download_limit_kbps: 100, upload_limit_kbps: 50, download_buffer_kb: 1024, download_connections: 8 });
  await vm.runInContext("saveTransferLimitSetting()", sandbox);
  const post = calls.fetch.find((f) => f.url === "/api/settings");
  assert.ok(post, "expected POST /api/settings");
  const body = JSON.parse(post.opts.body);
  assert.equal(body.download_limit_kbps, 100);
  assert.equal(body.upload_limit_kbps, 50);
  assert.equal(body.download_buffer_kb, 1024);
  assert.equal(body.download_connections, 8, "POST body includes download_connections");
  assert.equal(getEl("settingDownloadBufferInput").value, 1024);
  assert.equal(getEl("settingDownloadConnectionsInput").value, 8);
  assert.ok(calls.toasts.some((t) => t.includes("缓冲 1024 KB")));
  assert.ok(calls.toasts.some((t) => t.includes("连接 8")));
  // Invalid buffer input: blocked before request with an error message.
  const fetchCount = calls.fetch.length;
  getEl("settingDownloadBufferInput").value = "10";
  await vm.runInContext("saveTransferLimitSetting()", sandbox);
  assert.equal(calls.fetch.length, fetchCount, "invalid buffer must not POST settings");
  assert.ok(calls.alerts.some((a) => a.includes("64-8192")));
  getEl("settingDownloadBufferInput").value = "9000";
  await vm.runInContext("saveTransferLimitSetting()", sandbox);
  assert.equal(calls.fetch.length, fetchCount);
  // Invalid download_connections input: blocked with the same ❌ status style.
  getEl("settingDownloadBufferInput").value = "1024";
  getEl("settingDownloadConnectionsInput").value = "17";
  await vm.runInContext("saveTransferLimitSetting()", sandbox);
  assert.equal(calls.fetch.length, fetchCount, "out-of-range connections must not POST settings");
  assert.ok(calls.alerts.some((a) => a.includes("下载连接数范围 0-16")));
  assert.ok(getEl("settingTransferLimitStatus").innerText.startsWith("❌ "));
  getEl("settingDownloadConnectionsInput").value = "abc";
  await vm.runInContext("saveTransferLimitSetting()", sandbox);
  assert.equal(calls.fetch.length, fetchCount, "non-numeric connections must not POST settings");
  assert.ok(calls.alerts.some((a) => a.includes("下载连接数必须为 0-16")));
  // Server-provided values sync back into the inputs via applyTransferLimits.
  sandbox.__fetchHandler = async () => okJson({ download_limit_kbps: 0, upload_limit_kbps: 0, download_buffer_kb: 2048, download_connections: 4 });
  await vm.runInContext("applyTransferLimits(0, 0, 512, 2)", sandbox);
  assert.equal(getEl("settingDownloadBufferInput").value, 2048);
  assert.equal(sandbox.downloadBufferKb, 2048);
  assert.equal(getEl("settingDownloadConnectionsInput").value, 4, "server download_connections backfills input");
  assert.equal(sandbox.downloadConnections, 4);
  assert.ok(getEl("settingTransferLimitStatus").innerText.includes("缓冲 2048 KB"));
  assert.ok(getEl("settingTransferLimitStatus").innerText.includes("连接 4"));
  // Old 3-arg API call keeps working and omits download_connections from the payload.
  const beforeLegacy = calls.fetch.length;
  sandbox.__fetchHandler = async () => okJson({ download_limit_kbps: 0, upload_limit_kbps: 0, download_buffer_kb: 2048 });
  await vm.runInContext("applyTransferLimits(0, 0, 512)", sandbox);
  const legacyPost = calls.fetch[calls.fetch.length - 1];
  assert.equal(calls.fetch.length, beforeLegacy + 1);
  const legacyBody = JSON.parse(legacyPost.opts.body);
  assert.equal(legacyBody.download_buffer_kb, 512);
  assert.equal("download_connections" in legacyBody, false, "legacy 3-arg call must not send download_connections");
});

console.log("");
console.log(`${results.filter((r) => r.ok).length}/${results.length} checks passed`);
if (results.some((r) => !r.ok)) process.exit(1);
