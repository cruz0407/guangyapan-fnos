// D58 regression: download transfer cards expose pause/resume buttons and
// states without regressing D50 keyed incremental updates.
//
// Isolated: reads the real embedded HTML/JS from assets/web/index.html and
// runs the relevant real JS in a vm with minimal DOM stubs and synthetic API
// payloads. No server, network, cloud, NAS or real account is touched.
//
// Run: node tests/ui_parity/test_d58_pause_resume.mjs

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
  "getFileIcon",
  "getFolderIcon",
  "setTextIfChanged",
  "incrementalSignature",
  "incrementalNodeKey",
  "incrementalRemoveNode",
  "incrementalKeyedPatch",
  "updateTransferRow",
  "buildTransferCardHtml",
  "renderTransfers",
  "pauseTransfer",
  "resumeTransfer",
  "loadTransfers",
  "renderGlobalSpeed",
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
  const calls = { fetch: [], toasts: [], alerts: [] };
  const sandbox = {
    console,
    document: {
      getElementById: (id) => getEl(id),
      createElement: (tag) => makeElement(tag),
      querySelectorAll: () => [],
      querySelector: () => null,
      addEventListener: () => {},
    },
    window: { addEventListener: () => {} },
    showToast: (msg) => calls.toasts.push(String(msg)),
    alert: (msg) => calls.alerts.push(String(msg)),
    loadUploadTransfers: () => {},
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
  Object.assign(sandbox, {
    currentTransferTab: "active",
    localDownloadsMap: {},
    transferPollSeq: 0,
    uploadTasksMap: {},
    currentUploadTransferTab: "active",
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

function okJson(payload) {
  return { ok: true, status: 200, json: async () => payload };
}

const task = (id, extra = {}) => ({
  taskId: id,
  fileName: `${id}.mp4`,
  status: "downloading",
  percent: 42,
  speed: "8.0 MB/s",
  speedBytes: 8388608,
  downloaded: "4.2 MB",
  total: "10.0 MB",
  eta: "1 秒",
  path: `/downloads/${id}.mp4`,
  seq: 1,
  ...extra,
});

await check("markup: pause/resume functions and status wiring exist", () => {
  for (const needle of [
    "function pauseTransfer(",
    "function resumeTransfer(",
    '"/api/transfers/pause"',
    '"/api/transfers/resume"',
    'status === "paused"',
    "#tx-pause",
    "#tx-resume",
    "已暂停",
  ]) {
    assert.ok(html.includes(needle), `missing ${needle}`);
  }
  const card = functionSource("buildTransferCardHtml");
  assert.ok(card.includes("isPaused"), "card must branch on paused status");
  assert.ok(card.includes("canPause"), "card must show pause for pending/downloading/getting_url");
  assert.ok(card.includes("pauseTransfer("), "pause button must call pauseTransfer");
  assert.ok(card.includes("resumeTransfer("), "resume button must call resumeTransfer");
  assert.ok(card.includes('incrementalKeyedPatch') === false, "card builder stays pure HTML");
  const render = functionSource("renderTransfers");
  assert.ok(render.includes("incrementalKeyedPatch(c, rows"), "D50 keyed patch kept");
  assert.ok(render.includes('t.status === "paused"'), "paused tasks stay in the active list");
});

await check("card states: pause on downloading/pending/getting_url, resume + 已暂停 for paused", () => {
  const { sandbox } = createRuntime();
  const htmlOf = (t, pos = "") => sandbox.buildTransferCardHtml(t, pos);
  const downloading = htmlOf(task("a"));
  assert.ok(downloading.includes("#tx-pause"));
  assert.ok(downloading.includes("#tx-cancel"));
  assert.ok(downloading.includes("#tx-delete"));
  assert.ok(downloading.includes("transfer-row__speed"));
  assert.ok(!downloading.includes("#tx-resume"));
  assert.ok(!downloading.includes("已暂停"));

  const pending = htmlOf(task("p", { status: "pending", speed: "排队等待中", speedBytes: 0, eta: "--" }), "2");
  assert.ok(pending.includes("#tx-pause"));
  assert.ok(pending.includes("排队中 (#2)"));

  const getting = htmlOf(task("g", { status: "getting_url" }));
  assert.ok(getting.includes("#tx-pause"));

  const paused = htmlOf(task("q", { status: "paused", speed: "已暂停", speedBytes: 0, eta: "--" }));
  assert.ok(paused.includes("已暂停"));
  assert.ok(paused.includes("#tx-resume"));
  assert.ok(paused.includes("#tx-cancel"));
  assert.ok(paused.includes("#tx-delete"));
  assert.ok(!paused.includes("#tx-pause"), "paused card shows continue instead of pause");
  assert.ok(!paused.includes("transfer-row__speed"), "paused card must not show download speed");
  assert.ok(!paused.includes("剩余:"), "paused card must not show ETA");
  assert.ok(paused.includes("42%"), "paused card keeps progress");

  const done = htmlOf(task("d", { status: "completed", speed: "完成", speedBytes: 0, percent: 100 }));
  assert.ok(done.includes("已完成"));
  assert.ok(done.includes("#tx-delete"));
  assert.ok(!done.includes("#tx-pause") && !done.includes("#tx-resume"));
  const failed = htmlOf(task("f", { status: "failed", error: "boom" }));
  assert.ok(failed.includes("#tx-retry"));
  assert.ok(!failed.includes("#tx-pause") && !failed.includes("#tx-resume"));
  assert.ok(failed.includes("#tx-cancel") === false);
});

await check("active list/counts/filters treat paused as unfinished but never as downloading speed", () => {
  const { sandbox, getEl } = createRuntime();
  sandbox.localDownloadsMap = {
    run: task("run", { seq: 1, status: "downloading" }),
    queued: task("queued", { seq: 2, status: "pending", speed: "排队等待中" }),
    paused: task("paused", { seq: 3, status: "paused", speed: "已暂停", speedBytes: 0, eta: "--" }),
    done: task("done", { seq: 4, status: "completed", percent: 100 }),
  };
  vm.runInContext("renderTransfers()", sandbox);
  const c = getEl("transfersListContainer");
  const keys = c.children.map((n) => n.dataset.incrementalKey);
  assert.deepEqual(keys, ["run", "queued", "paused"], "paused stays in active tab after running/pending");
  assert.equal(getEl("countActiveDl").innerText, "3");
  assert.equal(getEl("countDoneDl").innerText, "1");
  sandbox.currentTransferTab = "done";
  vm.runInContext("renderTransfers()", sandbox);
  const doneKeys = c.children.map((n) => n.dataset.incrementalKey);
  assert.deepEqual(doneKeys, ["done"], "done tab never lists paused tasks");
  sandbox.currentTransferTab = "active";
  vm.runInContext("renderTransfers()", sandbox);
});

await check("incremental updates: unchanged cards untouched, paused transition patches only that card", () => {
  const { sandbox, getEl } = createRuntime();
  sandbox.localDownloadsMap = {
    a: task("a", { seq: 1, percent: 10, speed: "4.0 MB/s" }),
    b: task("b", { seq: 2, status: "pending", speed: "排队等待中", speedBytes: 0 }),
  };
  vm.runInContext("renderTransfers()", sandbox);
  const c = getEl("transfersListContainer");
  const containerWrites = c.innerHTMLWrites;
  const nodeA = c.children.find((n) => n.dataset.incrementalKey === "a");
  const nodeB = c.children.find((n) => n.dataset.incrementalKey === "b");
  const writesA = nodeA.innerHTMLWrites;
  const writesB = nodeB.innerHTMLWrites;
  vm.runInContext("renderTransfers()", sandbox);
  assert.equal(nodeA.innerHTMLWrites, writesA, "identical poll must not rewrite");
  assert.equal(nodeB.innerHTMLWrites, writesB);
  assert.equal(c.innerHTMLWrites, containerWrites);
  // Only task a changes to paused: its node is patched in place.
  sandbox.localDownloadsMap.a = task("a", { seq: 1, status: "paused", speed: "已暂停", speedBytes: 0, eta: "--", percent: 30 });
  vm.runInContext("renderTransfers()", sandbox);
  assert.equal(nodeA.innerHTMLWrites, writesA + 1);
  assert.equal(nodeB.innerHTMLWrites, writesB, "untouched card stays untouched");
  assert.equal(c.innerHTMLWrites, containerWrites, "container never rebuilt");
  assert.ok(nodeA.innerHTML.includes("已暂停"));
  assert.ok(nodeA.innerHTML.includes("#tx-resume"));
  assert.ok(!nodeA.innerHTML.includes("transfer-row__speed"));
});

await check("pauseTransfer/resumeTransfer POST taskId, patch in place and roll back on failure", async () => {
  const { sandbox, getEl, calls } = createRuntime();
  sandbox.localDownloadsMap = { a: task("a", { status: "downloading" }) };
  vm.runInContext("renderTransfers()", sandbox);
  const c = getEl("transfersListContainer");
  const node = c.children[0];
  sandbox.__fetchHandler = async (url) => {
    if (url === "/api/transfers/pause") return okJson({ success: true });
    if (url === "/api/transfers/resume") return okJson({ success: true });
    if (url === "/api/transfers/summary?downloads=1") return okJson({ downloads: sandbox.localDownloadsMap });
    return okJson({});
  };
  await vm.runInContext("pauseTransfer('a')", sandbox);
  const pauseCall = calls.fetch.find((f) => f.url === "/api/transfers/pause");
  assert.ok(pauseCall, "pause must POST /api/transfers/pause");
  assert.deepEqual(JSON.parse(pauseCall.opts.body), { taskId: "a" });
  assert.equal(sandbox.localDownloadsMap.a.status, "paused");
  assert.equal(sandbox.localDownloadsMap.a.speedBytes, 0);
  assert.equal(c.innerHTMLWrites, 0, "must not rebuild the list");
  assert.ok(node.innerHTML.includes("已暂停"));
  assert.ok(node.innerHTML.includes("#tx-resume"));

  await vm.runInContext("resumeTransfer('a')", sandbox);
  const resumeCall = calls.fetch.find((f) => f.url === "/api/transfers/resume");
  assert.ok(resumeCall, "resume must POST /api/transfers/resume");
  assert.deepEqual(JSON.parse(resumeCall.opts.body), { taskId: "a" });
  assert.equal(sandbox.localDownloadsMap.a.status, "pending");
  assert.equal(c.innerHTMLWrites, 0);

  // Server says success:false: no optimistic flip, no alert.
  sandbox.localDownloadsMap.a = task("a", { status: "downloading" });
  vm.runInContext("renderTransfers()", sandbox);
  sandbox.__fetchHandler = async (url) => {
    if (url === "/api/transfers/pause") return okJson({ success: false });
    if (url === "/api/transfers/summary?downloads=1") return okJson({ downloads: sandbox.localDownloadsMap });
    return okJson({});
  };
  await vm.runInContext("pauseTransfer('a')", sandbox);
  await new Promise((resolve) => setTimeout(resolve, 5));
  assert.equal(sandbox.localDownloadsMap.a.status, "downloading", "failed pause must not flip status");
  assert.ok(calls.toasts.some((t) => t.includes("无法暂停该任务")));
  // Network error is reported without corrupting the card state.
  sandbox.__fetchHandler = async (url) => {
    if (url === "/api/transfers/resume") throw new Error("network down");
    if (url === "/api/transfers/summary?downloads=1") return okJson({ downloads: sandbox.localDownloadsMap });
    return okJson({});
  };
  sandbox.localDownloadsMap.a.status = "paused";
  await vm.runInContext("resumeTransfer('a')", sandbox);
  await new Promise((resolve) => setTimeout(resolve, 5));
  assert.equal(sandbox.localDownloadsMap.a.status, "paused");
  assert.ok(calls.alerts.some((a) => a.includes("继续失败")));
});

const failed = results.filter((r) => !r.ok);
console.log(`${results.length - failed.length}/${results.length} checks passed`);
if (failed.length) process.exitCode = 1;
