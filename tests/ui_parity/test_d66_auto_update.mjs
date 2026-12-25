// D66 regression: in-app auto update UI (start/confirm/progress/fallback/error).
//
// Isolated: reads the real embedded HTML/JS from assets/web/index.html and
// executes the real updater JS in a vm with minimal DOM stubs and synthetic
// API payloads. No server, network, cloud, NAS or real App Center is touched.
//
// Run: node tests/ui_parity/test_d66_auto_update.mjs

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
    href: "",
    style: {},
    dataset: {},
    children: [],
    parentNode: null,
  };
  Object.defineProperty(el, "innerHTML", {
    get() { return this._innerHTML; },
    set(v) { this._innerHTML = String(v); this.innerHTMLWrites += 1; },
  });
  Object.defineProperty(el, "innerText", {
    get() { return this._innerText; },
    set(v) { this._innerText = String(v); this.innerTextWrites += 1; },
  });
  el.classList = {
    add(c) { classes.add(c); },
    remove(c) { classes.delete(c); },
    toggle(c, force) {
      const next = force === undefined ? !classes.has(c) : !!force;
      if (next) classes.add(c); else classes.delete(c);
      return next;
    },
    contains(c) { return classes.has(c); },
  };
  el.setAttribute = (k, v) => { attrs[k] = String(v); };
  el.getAttribute = (k) => attrs[k];
  el.appendChild = (child) => { el.children.push(child); child.parentNode = el; return child; };
  el.querySelector = () => null;
  el.querySelectorAll = () => [];
  el.contains = (node) => node === el || el.children.includes(node);
  return el;
}

const FUNCS = [
  "escapeHtml",
  "getOpenModalBackdrops",
  "modalFocusableElements",
  "focusFirstInModal",
  "openModal",
  "closeModal",
  "updateStageLabel",
  "stopUpdatePolling",
  "startUpdatePolling",
  "openUpdateConfirmModal",
  "closeUpdateConfirmModal",
  "reopenUpdateConfirmModal",
  "renderUpdateStatus",
  "pollUpdateStatusOnce",
  "startInAppUpdate",
  "confirmInAppUpdate",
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
  const calls = { fetch: [], toasts: [], alerts: [], intervals: [] };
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
    Date, String, Number, Array, Object, Map, Set, Math, JSON, parseInt, isNaN,
    encodeURIComponent,
    escapeHtml: (s) => String(s).replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c])),
    setInterval: (fn) => { calls.intervals.push(fn); return calls.intervals.length; },
    clearInterval: () => {},
    fetch: async (url, opts) => {
      calls.fetch.push({ url: String(url), opts: opts || {} });
      const handler = sandbox.__fetchHandler;
      if (!handler) return { ok: true, status: 200, json: async () => ({}) };
      return handler(String(url), opts || {});
    },
  };
  const source = FUNCS.map(functionSource).join("\n");
  // Globals normally declared at top-level of the page script.
  const globals = `
    let latestUpdateVersion = "";
    let updateInProgress = false;
    let updateStarting = false;
    let updateConfirmBusy = false;
    let updatePollTimer = null;
    let updateConfirmShownFor = "";
    let updateStatusCache = { supported: true, release_url: "https://github.com/cruz0407/guangyapan-fnos/releases" };
    const UPDATE_ACTIVE_STAGES = ["checking", "downloading", "verifying", "staging", "installing", "restarting"];
  `;
  vm.createContext(sandbox);
  vm.runInContext(globals + "\n" + source, sandbox);
  return { sandbox, getEl, calls };
}

function okJson(payload) {
  return { ok: true, status: 200, json: async () => payload };
}
function errJson(status, payload) {
  return { ok: false, status, json: async () => payload };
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

await check("markup: immediate update button, progress panel, confirm modal and API wiring exist", () => {
  for (const needle of [
    'id="installUpdateBtn"',
    'onclick="startInAppUpdate()"',
    'id="updateProgressPanel"',
    'id="updateProgressStage"',
    'id="updateProgressPercent"',
    'id="updateProgressBar"',
    'id="updateReopenConfirmBtn"',
    'id="updateReloadBtn"',
    'id="updateConfirmModal"',
    'id="updateConfirmFingerprint"',
    'id="updateConfirmSubmitBtn"',
    'onclick="confirmInAppUpdate()"',
    "/api/update/start",
    "/api/update/confirm",
    "/api/update/status",
    "signatureConfirmation",
    "立即更新",
    "立即获取最新包",
  ]) {
    assert.ok(html.includes(needle), `missing ${needle}`);
  }
  const start = functionSource("startInAppUpdate");
  assert.ok(start.includes("updateInProgress || updateStarting"), "duplicate submit guard required");
  assert.ok(start.includes('method: "POST"'), "start must POST");
  const confirm = functionSource("confirmInAppUpdate");
  assert.ok(confirm.includes("JSON.stringify({ fingerprint"), "confirm must send bound fingerprint only");
  assert.ok(confirm.includes("updateConfirmBusy"), "confirm must prevent duplicate clicks");
});

await check("status render: has update shows install + manual button and idle hides progress panel", () => {
  const { sandbox, getEl } = createRuntime();
  vm.runInContext(`latestUpdateVersion = "1.3.2"`, sandbox);
  sandbox.renderUpdateStatus({
    stage: "idle",
    supported: true,
    progress: 0,
    target_version: "1.3.2",
    release_url: "https://github.com/cruz0407/guangyapan-fnos/releases",
  });
  assert.equal(getEl("installUpdateBtn").style.display, "inline-flex");
  assert.equal(getEl("installUpdateBtn").innerText, "🚀 立即更新");
  assert.equal(getEl("downloadUpdateBtn").style.display, "inline-flex");
  assert.equal(getEl("updateProgressPanel").style.display, "none");
});

await check("unsupported environment shows reason and keeps manual fallback", () => {
  const { sandbox, getEl } = createRuntime();
  vm.runInContext(`latestUpdateVersion = "1.3.2"`, sandbox);
  sandbox.renderUpdateStatus({
    stage: "unsupported",
    supported: false,
    support_reason: "未检测到 fnOS 应用中心服务，请手动下载安装包更新",
    progress: 0,
    target_version: "1.3.2",
  });
  assert.equal(getEl("installUpdateBtn").style.display, "none");
  assert.equal(getEl("downloadUpdateBtn").style.display, "inline-flex");
  assert.equal(getEl("updateProgressPanel").style.display, "block");
  assert.ok(getEl("updateProgressMessage").innerText.includes("fnOS 应用中心"));
});

await check("start success posts /api/update/start, polls status, shows progress and blocks duplicates", async () => {
  const { sandbox, getEl, calls } = createRuntime();
  vm.runInContext(`latestUpdateVersion = "1.3.2"`, sandbox);
  sandbox.__fetchHandler = async (url) => {
    if (url === "/api/update/start") return okJson({ ok: true, stage: "checking" });
    if (url === "/api/update/status") {
      return okJson({
        stage: "downloading",
        supported: true,
        progress: 35,
        message: "正在下载更新包...",
        target_version: "1.3.2",
      });
    }
    return okJson({});
  };
  await vm.runInContext("startInAppUpdate()", sandbox);
  const startCall = calls.fetch.find((f) => f.url === "/api/update/start");
  assert.ok(startCall, "must POST /api/update/start");
  assert.equal(startCall.opts.method, "POST");
  assert.equal(getEl("updateProgressPanel").style.display, "block");
  assert.ok(getEl("updateProgressStage").innerText.includes("正在下载"));
  assert.equal(getEl("updateProgressPercent").innerText, "35%");
  assert.equal(getEl("updateProgressBar").style.width, "35%");
  assert.equal(getEl("installUpdateBtn").disabled, true);
  assert.ok(getEl("updateProgressMessage").innerText.includes("正在下载更新包"));
  const before = calls.fetch.length;
  await vm.runInContext("startInAppUpdate()", sandbox);
  assert.equal(calls.fetch.length, before, "duplicate submit must be refused client-side");
  assert.ok(calls.toasts.some((t) => t.includes("请勿重复提交")));
  assert.ok(calls.intervals.length >= 1, "active update must start polling");
});

await check("needs_confirmation renders unsafe warning, fingerprint modal; confirm posts fingerprint", async () => {
  const { sandbox, getEl, calls } = createRuntime();
  vm.runInContext(`latestUpdateVersion = "1.3.2"`, sandbox);
  const fingerprint = "sha256:0123456789abcdef0123456789abcdef";
  let stage = "awaiting_confirmation";
  sandbox.__fetchHandler = async (url, opts) => {
    if (url === "/api/update/confirm") {
      const body = JSON.parse(opts.body);
      assert.deepEqual(body, { fingerprint });
      stage = "installing";
      return okJson({ ok: true, stage: "installing", target_version: "1.3.2" });
    }
    if (url === "/api/update/status") {
      if (stage === "installing") {
        return okJson({
          stage: "installing", supported: true, progress: 80,
          message: "正在安装更新...", target_version: "1.3.2", needs_confirmation: false, fingerprint: "",
        });
      }
      return okJson({
        stage: "awaiting_confirmation", supported: true, progress: 70,
        message: "检测到未签名安装包，需要您确认后才能继续安装",
        needs_confirmation: true, fingerprint, target_version: "1.3.2",
      });
    }
    return okJson({});
  };
  await vm.runInContext("pollUpdateStatusOnce()", sandbox);
  assert.equal(getEl("updateConfirmModal").style.display, "flex");
  assert.equal(getEl("updateConfirmFingerprint").innerText, fingerprint);
  assert.equal(getEl("updateConfirmVersion").innerText, "v1.3.2");
  assert.equal(getEl("installUpdateBtn").disabled, true);
  assert.equal(getEl("installUpdateBtn").innerText, "⏳ 等待确认");

  // Cancel/reopen keeps state and does not submit.
  vm.runInContext("closeUpdateConfirmModal()", sandbox);
  assert.equal(getEl("updateConfirmModal").style.display, "none");
  assert.equal(getEl("updateReopenConfirmBtn").style.display, "inline-flex");
  vm.runInContext("reopenUpdateConfirmModal()", sandbox);
  assert.equal(getEl("updateConfirmModal").style.display, "flex");
  assert.ok(!calls.fetch.some((f) => f.url === "/api/update/confirm"));

  await vm.runInContext("confirmInAppUpdate()", sandbox);
  const confirmCall = calls.fetch.find((f) => f.url === "/api/update/confirm");
  assert.ok(confirmCall, "confirm must POST /api/update/confirm");
  assert.equal(getEl("updateConfirmModal").style.display, "none");
  assert.ok(getEl("updateProgressStage").innerText.includes("正在安装"));
  assert.equal(getEl("updateProgressPercent").innerText, "80%");
});

await check("start fallback on unsupported/error and network failure keeps manual download", async () => {
  const { sandbox, getEl, calls } = createRuntime();
  vm.runInContext(`latestUpdateVersion = "1.3.2"`, sandbox);
  sandbox.__fetchHandler = async (url) => {
    if (url === "/api/update/start") {
      return errJson(400, {
        error: "当前环境缺少 systemd-run，无法后台执行更新，请手动下载安装包更新",
        fallback_manual: true,
        unsupported: true,
      });
    }
    return okJson({});
  };
  await vm.runInContext("startInAppUpdate()", sandbox);
  assert.ok(calls.toasts.some((t) => t.includes("systemd-run")));
  assert.equal(getEl("downloadUpdateBtn").style.display, "inline-flex");
  assert.equal(getEl("installUpdateBtn").disabled, false);
  assert.ok(getEl("updateStatusDesc").innerHTML.includes("应用内自动更新不可用"));

  sandbox.__fetchHandler = async () => { throw new Error("network down"); };
  await vm.runInContext("startInAppUpdate()", sandbox);
  assert.ok(calls.toasts.some((t) => t.includes("启动应用内更新失败")));
  assert.ok(getEl("updateStatusDesc").innerHTML.includes("GitHub Releases"));
  assert.equal(getEl("installUpdateBtn").disabled, false);
});

await check("terminal states: success shows reload, failed allows retry, unknown forbids resubmit", () => {
  const { sandbox, getEl } = createRuntime();
  vm.runInContext(`latestUpdateVersion = "1.3.2"`, sandbox);
  sandbox.renderUpdateStatus({ stage: "success", supported: true, progress: 100, target_version: "1.3.2" });
  assert.equal(getEl("updateReloadBtn").style.display, "inline-flex");
  assert.ok(getEl("updateProgressMessage").innerText.includes("更新完成"));
  assert.equal(getEl("installUpdateBtn").disabled, false);

  sandbox.renderUpdateStatus({ stage: "failed", supported: true, progress: 20, error: "校验失败" });
  assert.equal(getEl("updateProgressPanel").style.display, "block");
  assert.ok(getEl("updateProgressMessage").innerText.includes("校验失败"));
  assert.equal(getEl("installUpdateBtn").disabled, false);

  sandbox.renderUpdateStatus({
    stage: "unknown", supported: true, progress: 90,
    message: "需前往应用中心确认更新结果，请勿重复提交",
  });
  assert.equal(getEl("installUpdateBtn").disabled, true);
  assert.equal(getEl("installUpdateBtn").innerText, "⚠️ 需应用中心确认");
  assert.equal(getEl("updateReloadBtn").style.display, "none");
});

const failed = results.filter((r) => !r.ok);
console.log(`${results.length - failed.length}/${results.length} checks passed`);
if (failed.length) process.exitCode = 1;
