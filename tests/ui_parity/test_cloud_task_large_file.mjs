// Cloud-add large-file task regression (v1.3.35):
//   - Live 1.3.34 evidence: GET /api/cloud-add/tasks answered only
//     `{"statusCounts":[...]}` (no `list`), so loadCloudTasks early-returned
//     and kept the optimistic "下载中 0%" card forever.
//   - Official Skill 1.0.3 status codes: 0 pending, 1 running, 2 completed,
//     3 failed, 5 partial; a placeholder fileId while running is NOT done.
//   - Huge files (24 GB+, string sizes, 64-bit task ids) render truthfully.
//
// Isolated: reads the shipped HTML and executes the real JS in a vm with DOM
// stubs and synthetic API payloads. No server, network, cloud, NAS or real
// account is touched.
//
// Run: node tests/ui_parity/test_cloud_task_large_file.mjs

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
  el.removeAttribute = (k) => {
    delete attrs[k];
  };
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

const FUNCS = [
  "escapeHtml",
  "escapeJsAttr",
  "setTextIfChanged",
  "incrementalSignature",
  "incrementalNodeKey",
  "incrementalRemoveNode",
  "incrementalKeyedPatch",
  "formatBytes",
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
  "confirmSubmitCloudAdd",
  "switchView",
];

function createRuntime() {
  const elements = new Map();
  const tabs = ["all", "running", "done", "failed"].map((filter) => {
    const el = makeElement("div");
    el.dataset.filter = filter;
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
  const calls = { fetch: [], alerts: [], toasts: [], confirms: [] };
  const sandbox = {
    console,
    document: {
      hidden: false,
      getElementById: (id) => getEl(id),
      createElement: (tag) => makeElement(tag),
      querySelectorAll: (sel) => (sel === "#view-offline .subtab-btn" ? tabs : []),
      querySelector: () => null,
      addEventListener: () => {},
    },
    window: { addEventListener: () => {}, location: { protocol: "http:", hostname: "192.168.1.10", port: "8999" } },
    formatDate: (ts) => `date:${ts || 0}`,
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
    promptStartDownload: () => {},
    promptDeleteOfflineTask: () => {},
    updateFilterStateAndSummary: () => {},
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
    fetch: async (url, opts) => {
      calls.fetch.push({ url: String(url), opts: opts || {} });
      const handler = sandbox.__fetchHandler;
      if (!handler) return { ok: true, status: 200, json: async () => ({}) };
      return handler(String(url), opts || {});
    },
  };
  Object.assign(sandbox, {
    currentView: "offline",
    currentParentId: "",
    breadcrumbStack: [{ id: "", name: "网盘文件" }],
    isLoggedIn: true,
    allOfflineTasks: [],
    offlineFilter: "all",
    resolvedCloudData: null,
    cloudAddTargetParentId: "",
    cloudAddTargetFolderPath: "全部文件",
    cloudAddWrapFolder: false,
    pendingDeleteCloudTaskId: null,
  });
  vm.createContext(sandbox);
  vm.runInContext(FUNCS.map(functionSource).join("\n"), sandbox);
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

function okJson(payload) {
  return { ok: true, status: 200, json: async () => payload };
}

// Real live payload read from the 1.3.34 NAS instance.
const LIVE_EMPTY = {
  statusCounts: [{}, { status: 1 }, { status: 2 }, { status: 3 }, { status: 1 }, { status: 5 }],
};

// SNOS-334: 24.47 GB torrent, 0%, placeholder file already created by cloud.
const SNOS_334 = {
  taskId: "1985040382926712915",
  status: 1,
  progress: "0%",
  totalSize: "26242646022",
  fileId: "1985040393043357778",
  errCode: "0",
  fileName: "489155.com@SNOS-334.mp4",
  files: [
    {
      name: "489155.com@SNOS-334.mp4",
      size: "26242646022",
      progress: "0%",
      status: "1",
      btIndex: 0,
      selected: true,
    },
  ],
};

await check("markup: offline view has error banner + retry and no silent list early-return", () => {
  assert.ok(html.includes('id="offlineLoadError"'), "missing offlineLoadError banner");
  assert.ok(html.includes('id="offlineLoadErrorText"'), "missing offlineLoadErrorText");
  assert.ok(html.includes('id="offlineLoadRetryBtn"'), "missing offlineLoadRetryBtn");
  assert.ok(
    html.includes('onclick="loadCloudTasks({showToastOnError:true})"'),
    "retry button must call loadCloudTasks",
  );
  const load = functionSource("loadCloudTasks");
  assert.ok(
    !load.includes("!Array.isArray(json.list)) return"),
    "loadCloudTasks must not silently keep optimistic cards when list is missing",
  );
  assert.ok(load.includes("offlineTaskListOf(json)"), load);
  assert.ok(load.includes("offlineLoadErrorState"), load);
  assert.ok(load.includes("_optimisticAt"), load);
});

await check("live empty payload (statusCounts only, no list) is accepted as an empty task list", async () => {
  const { sandbox, getEl } = createRuntime();
  // A stale non-optimistic card and an optimistic card within grace.
  sandbox.allOfflineTasks = [
    { taskId: "stale-1", fileName: "stale.mp4", status: 1, progress: 10, totalSize: 10 },
    {
      taskId: "1985040382926712915",
      fileName: "SNOS-334.mp4",
      status: 0,
      progress: 0,
      totalSize: 26242646022,
      _optimistic: true,
      _optimisticAt: Date.now(),
    },
  ];
  sandbox.__fetchHandler = async () => okJson(LIVE_EMPTY);
  await vm.runInContext("loadCloudTasks()", sandbox);
  // The stale server task is gone; the fresh optimistic card is briefly kept.
  assert.equal(sandbox.allOfflineTasks.map((t) => t.taskId).join(","), "1985040382926712915");
  assert.equal(getEl("countOfflineAll").innerText, "1");
  assert.equal(getEl("offlineLoadError").style.display, "none", "valid empty payload is not an error");
  assert.ok(getEl("offlineListContainer").children.length === 1);

  // Once the optimistic grace window (20s) is over the fake 0% card disappears.
  sandbox.allOfflineTasks[0]._optimisticAt = Date.now() - 21000;
  await vm.runInContext("loadCloudTasks()", sandbox);
  assert.equal(sandbox.allOfflineTasks.length, 0, "fake 0% card must not stay forever");
  assert.equal(getEl("countOfflineAll").innerText, "0");
  assert.equal(getEl("offlineListContainer").children.length, 0);
});

await check("invalid/missing list response surfaces an error and still bounds optimistic cards", async () => {
  const { sandbox, getEl, calls } = createRuntime();
  sandbox.allOfflineTasks = [
    { taskId: "keep", fileName: "keep.mp4", status: 1, progress: 5, totalSize: 10 },
    {
      taskId: "opt-1",
      fileName: "opt.mp4",
      status: 0,
      progress: 0,
      totalSize: 0,
      _optimistic: true,
      _optimisticAt: Date.now() - 25000,
    },
  ];
  sandbox.__fetchHandler = async () => okJson({ unexpected: true });
  await vm.runInContext("loadCloudTasks({showToastOnError:true})", sandbox);
  assert.equal(getEl("offlineLoadError").style.display, "flex");
  assert.ok(getEl("offlineLoadErrorText").innerText.includes("格式无效"));
  assert.ok(calls.toasts.some((t) => t.includes("加载离线任务失败")));
  assert.equal(sandbox.allOfflineTasks.map((t) => t.taskId).join(","), "keep", "only expired optimistic card is dropped");

  // HTTP failure keeps the previous list but shows the error state.
  sandbox.__fetchHandler = async () => ({ ok: false, status: 503, json: async () => ({}) });
  await vm.runInContext("loadCloudTasks({showToastOnError:true})", sandbox);
  assert.equal(getEl("offlineLoadError").style.display, "flex");
  assert.ok(getEl("offlineLoadErrorText").innerText.includes("HTTP 503"));
  assert.equal(sandbox.allOfflineTasks.map((t) => t.taskId).join(","), "keep");
});

await check("legacy tasks/items containers are accepted and normalized", async () => {
  const { sandbox } = createRuntime();
  sandbox.__fetchHandler = async () => okJson({ tasks: [{ taskId: "t-alias", status: 2, progress: 100 }] });
  await vm.runInContext("loadCloudTasks()", sandbox);
  assert.equal(sandbox.allOfflineTasks[0].taskId, "t-alias");
  assert.equal(sandbox.allOfflineTasks[0].status, 2);
  assert.equal(sandbox.allOfflineTasks[0].progress, 100);

  sandbox.__fetchHandler = async () => okJson({ items: [{ taskId: "t-items", status: 1, progress: "42.5%" }] });
  await vm.runInContext("loadCloudTasks()", sandbox);
  assert.equal(sandbox.allOfflineTasks[0].taskId, "t-items");
  assert.equal(sandbox.allOfflineTasks[0].progress, 42.5);
});

await check("huge 24.47 GB task: string size, placeholder fileId stays 下载中 0%, never 已完成", async () => {
  const { sandbox, getEl } = createRuntime();
  sandbox.__fetchHandler = async () => okJson({ list: [SNOS_334], statusCounts: LIVE_EMPTY.statusCounts });
  await vm.runInContext("loadCloudTasks()", sandbox);
  const card = getEl("offlineListContainer").children[0];
  assert.ok(card, "card rendered");
  assert.ok(card.innerHTML.includes("489155.com@SNOS-334.mp4"), card.innerHTML);
  assert.ok(card.innerHTML.includes("下载中 0%"), card.innerHTML);
  assert.ok(card.innerHTML.includes("24.44 GB"), `expected 24.44 GB, got ${card.innerHTML}`);
  assert.ok(card.innerHTML.includes("任务ID: 1985040382926712915"), card.innerHTML);
  assert.ok(card.innerHTML.includes("⏸️ 暂停"), "running task keeps pause button");
  assert.ok(!card.innerHTML.includes("已完成"), "placeholder fileId must not render as completed");
  assert.ok(!card.innerHTML.includes("下载到NAS"), "running task must not offer completed download");
  assert.equal(sandbox.allOfflineTasks[0].taskId, "1985040382926712915");
  assert.equal(sandbox.allOfflineTasks[0].totalSize, 26242646022);
  assert.equal(sandbox.allOfflineTasks[0].status, 1);
  assert.equal(sandbox.allOfflineTasks[0].errCode, 0);
  assert.equal(getEl("countOfflineRunning").innerText, "1");
  assert.equal(getEl("countOfflineDone").innerText, "0");
});

await check("completed, failed, partial and unknown-size tasks render truthfully", async () => {
  const { sandbox, getEl } = createRuntime();
  const done = {
    taskId: "1985040393043357799",
    status: 2,
    progress: 100,
    fileId: "1985040393043357778",
    fileName: "Done-24GB.mp4",
    totalSize: "26242646022",
  };
  const failed = {
    taskId: "t-fail",
    status: 3,
    errCode: 353,
    errMsg: "文件违规",
    fileName: "Bad.mp4",
    totalSize: 0,
  };
  const partial = {
    taskId: "t-part",
    status: 5,
    progress: 60,
    fileId: "f-part",
    fileName: "Part.mp4",
    files: [{ name: "a.mp4", size: "1048576" }, { name: "b.mp4", size: "1048576" }],
  };
  const running = {
    taskId: "t-run",
    status: 1,
    progress: 12.5,
    speed: "1.5 MB/s",
    fileName: "Fast.mkv",
    totalSize: 524288000,
  };
  sandbox.__fetchHandler = async () => okJson({ list: [done, failed, partial, running] });
  await vm.runInContext("loadCloudTasks()", sandbox);
  const container = getEl("offlineListContainer");
  const byKey = (key) => container.children.find((c) => c.dataset.incrementalKey === key);
  const doneCard = byKey("1985040393043357799");
  assert.ok(doneCard.innerHTML.includes("已完成"), doneCard.innerHTML);
  assert.ok(doneCard.innerHTML.includes("24.44 GB"));
  assert.ok(doneCard.innerHTML.includes("下载到NAS"));
  assert.ok(!doneCard.innerHTML.includes("⏸️ 暂停"));
  const failedCard = byKey("t-fail");
  assert.ok(failedCard.innerHTML.includes("任务失败"));
  assert.ok(failedCard.innerHTML.includes("错误: 文件违规"));
  assert.ok(failedCard.innerHTML.includes("未知大小"), failedCard.innerHTML);
  assert.ok(failedCard.innerHTML.includes("▶️ 继续"));
  const partialCard = byKey("t-part");
  assert.ok(partialCard.innerHTML.includes("部分完成 60%"), partialCard.innerHTML);
  assert.ok(partialCard.innerHTML.includes("2.00 MB"), partialCard.innerHTML);
  assert.ok(partialCard.innerHTML.includes("子文件: 2 个"));
  const runningCard = byKey("t-run");
  assert.ok(runningCard.innerHTML.includes("下载中 12.5%"), runningCard.innerHTML);
  assert.ok(runningCard.innerHTML.includes("速度: 1.5 MB/s"), runningCard.innerHTML);
  assert.equal(getEl("countOfflineAll").innerText, "4");
  assert.equal(getEl("countOfflineRunning").innerText, "1");
  assert.equal(getEl("countOfflineDone").innerText, "2");
  assert.equal(getEl("countOfflineFailed").innerText, "1");
});

await check("submit optimistic card merges into the next poll and refreshes to real state", async () => {
  const { sandbox, getEl, calls } = createRuntime();
  sandbox.resolvedCloudData = { url: "magnet:?xt=test", title: "SNOS-334", totalSize: 26242646022, hasSubfiles: false };
  sandbox.__fetchHandler = async (url) => {
    if (url === "/api/cloud-add/magnet") return okJson({ data: { taskId: "1985040382926712915" } });
    return okJson({});
  };
  await vm.runInContext("confirmSubmitCloudAdd()", sandbox);
  assert.deepEqual(JSON.parse(JSON.stringify(calls.alerts)), [], "submit must not fail: " + JSON.stringify(calls.alerts));
  assert.equal(sandbox.allOfflineTasks.length, 1, "one optimistic card");
  assert.equal(sandbox.allOfflineTasks[0]._optimistic, true);
  assert.equal(sandbox.allOfflineTasks[0].taskId, "1985040382926712915");
  // First poll right after submit: the list already carries the real task.
  sandbox.__fetchHandler = async () => okJson({ list: [JSON.parse(JSON.stringify(SNOS_334))] });
  await vm.runInContext("loadCloudTasks()", sandbox);
  assert.equal(sandbox.allOfflineTasks.length, 1, "optimistic card replaced, not duplicated");
  assert.ok(!sandbox.allOfflineTasks[0]._optimistic, "real task replaces the optimistic marker");
  assert.ok(getEl("offlineListContainer").children[0].innerHTML.includes("24.44 GB"));
  // Later poll: progress and completion come from the server.
  const updated = Object.assign({}, SNOS_334, { status: 2, progress: 100 });
  sandbox.__fetchHandler = async () => okJson({ list: [updated] });
  await vm.runInContext("loadCloudTasks()", sandbox);
  const card = getEl("offlineListContainer").children[0];
  assert.ok(card.innerHTML.includes("已完成"), card.innerHTML);
  assert.ok(card.innerHTML.includes("下载到NAS"), card.innerHTML);
  assert.equal(getEl("countOfflineDone").innerText, "1");
  assert.ok(calls.toasts.some((t) => t.includes("离线任务添加成功")));
});

await check("filters/counts/clear follow status codes, not placeholder fileId", async () => {
  const { sandbox, getEl } = createRuntime();
  sandbox.allOfflineTasks = [
    { taskId: "run-1", status: 1, progress: 0, fileId: "placeholder", errCode: "0", fileName: "SNOS-334.mp4", totalSize: 26242646022 },
    { taskId: "done-1", status: 2, progress: 100, fileId: "f1", fileName: "done.mp4", totalSize: 10 },
    { taskId: "fail-1", status: 3, errCode: 7, fileName: "fail.mp4", totalSize: 10 },
    { taskId: "part-1", status: 5, progress: 50, fileId: "f2", fileName: "part.mp4", totalSize: 10 },
  ];
  vm.runInContext("updateOfflineSummary(); renderOfflineTasks()", sandbox);
  assert.equal(getEl("countOfflineAll").innerText, "4");
  assert.equal(getEl("countOfflineRunning").innerText, "1", "running placeholder fileId is not done");
  assert.equal(getEl("countOfflineDone").innerText, "2");
  assert.equal(getEl("countOfflineFailed").innerText, "1");

  vm.runInContext("filterOfflineTasks('done')", sandbox);
  const doneKeys = getEl("offlineListContainer").children.map((c) => c.dataset.incrementalKey);
  assert.equal(doneKeys.sort().join(","), "done-1,part-1");

  sandbox.__fetchHandler = async () => okJson({ cleared: 3, failed: 0 });
  await vm.runInContext("clearOfflineTaskRecords()", sandbox);
  assert.equal(sandbox.allOfflineTasks.map((t) => t.taskId).join(","), "run-1");
  assert.equal(sandbox.allOfflineTasks.length, 1);
});

const failed = results.filter((r) => !r.ok).length;
console.log(`\n${results.length - failed}/${results.length} checks passed`);
if (failed) process.exit(1);
