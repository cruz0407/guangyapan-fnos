// D74 regression: settings "联动授权" card gains an enable/disable switch
// wired to GET/POST /api/integration-config so users no longer edit
// config.json or restart to open the pairing API.
//
// Isolated: reads the real embedded HTML/JS from assets/web/index.html and
// runs the real functions in a vm with minimal DOM/fetch stubs and synthetic
// payloads. No server, network, cloud, NAS or real account is touched.
//
// Run: node tests/ui_parity/test_d74_integration_toggle.mjs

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
  const el = {
    tagName: tag.toUpperCase(),
    id: "",
    className: "",
    _innerHTML: "",
    _innerText: "",
    value: "",
    checked: false,
    disabled: false,
    style: {},
    dataset: {},
    children: [],
  };
  Object.defineProperty(el, "innerHTML", {
    get() { return this._innerHTML; },
    set(v) { this._innerHTML = String(v); },
  });
  Object.defineProperty(el, "innerText", {
    get() { return this._innerText; },
    set(v) { this._innerText = String(v); },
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
  el.setAttribute = () => {};
  el.getAttribute = () => null;
  el.appendChild = (child) => { el.children.push(child); return child; };
  el.removeChild = (child) => {
    const idx = el.children.indexOf(child);
    if (idx !== -1) el.children.splice(idx, 1);
    return child;
  };
  el.querySelector = () => null;
  el.querySelectorAll = () => [];
  return el;
}

function createRuntime() {
  const elements = new Map();
  const getEl = (id) => {
    if (!elements.has(id)) {
      const el = makeElement(id === "integrationEnabledToggle" ? "input" : "div");
      el.id = id;
      elements.set(id, el);
    }
    return elements.get(id);
  };
  const calls = { fetch: [], alerts: [], toasts: [], confirms: [] };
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
    confirm: (msg) => {
      calls.confirms.push(String(msg));
      return sandbox.__confirmResult !== false;
    },
    fetch: async (url, opts) => {
      calls.fetch.push({ url: String(url), opts: opts || {} });
      const handler = sandbox.__fetchHandler;
      if (!handler) return { ok: true, status: 200, json: async () => ({}) };
      return handler(String(url), opts || {});
    },
  };
  const funcs = [
    "escapeHtml",
    "escapeJsAttr",
    "integrationRemainingText",
    "integrationTimeText",
    "loadIntegrationAuth",
    "toggleIntegrationEnabled",
  ]
    .map(functionSource)
    .join("\n");
  const globals = `
    let integrationAuthTimer = null;
    let integrationSwitchBusy = false;
    let __confirmResult = true;
  `;
  vm.createContext(sandbox);
  vm.runInContext(globals + "\n" + funcs, sandbox);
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

await check("markup: switch, badge, disabled notice and no config.json/restart guidance", () => {
  for (const needle of [
    'id="integrationEnabledToggle"',
    'onchange="toggleIntegrationEnabled(this.checked)"',
    "启用联动接口",
    'id="integrationAuthBadge"',
    'id="integrationDisabledNotice"',
    'id="integrationPendingSection"',
    'id="integrationClientSection"',
    "联动接口已关闭，打开开关后外部客户端即可发起配对",
    "联动接口默认关闭",
    "function toggleIntegrationEnabled(",
    "/api/integration-config",
  ]) {
    assert.ok(html.includes(needle), `missing ${needle}`);
  }
  for (const forbidden of [
    "请在 config.json 的 integration 中开启 enabled 并重启服务后再发起配对",
    "联动接口当前未启用。请在 config.json",
  ]) {
    assert.ok(!html.includes(forbidden), `stale guidance present: ${forbidden}`);
  }
  const toggle = functionSource("toggleIntegrationEnabled");
  assert.ok(toggle.includes('method: "POST"'), "toggle must POST");
  assert.ok(toggle.includes("/api/integration-config"), "toggle must call config route");
  assert.ok(toggle.includes("toggleEl.disabled = true"), "toggle must disable while busy");
  assert.ok(toggle.includes("integrationSwitchBusy"), "toggle must guard re-entry");
  assert.ok(toggle.includes("confirm("), "disable must ask for confirmation");
  assert.ok(toggle.includes("不可用") && toggle.includes("保留"), "confirm must explain impact");
  assert.ok(toggle.includes("toggleEl.checked = previous"), "failure must roll back checkbox");
});

await check("load disabled: switch off, notice shown, lists hidden and not fetched", async () => {
  const { sandbox, getEl, calls } = createRuntime();
  sandbox.__fetchHandler = (url) => {
    if (url === "/api/integration-config") return okJson({ enabled: false });
    throw new Error(`unexpected fetch ${url}`);
  };
  await vm.runInContext("loadIntegrationAuth()", sandbox);
  const toggle = getEl("integrationEnabledToggle");
  assert.equal(toggle.checked, false);
  assert.equal(getEl("integrationAuthBadge").innerText, "未启用");
  assert.equal(getEl("integrationDisabledNotice").style.display, "block");
  assert.equal(getEl("integrationPendingSection").style.display, "none");
  assert.equal(getEl("integrationClientSection").style.display, "none");
  assert.equal(getEl("integrationPendingList").innerHTML, "");
  assert.equal(getEl("integrationClientList").innerHTML, "");
  assert.deepEqual(calls.fetch.map((c) => c.url), ["/api/integration-config"]);
  const surface = [
    getEl("integrationDisabledNotice").innerText,
    getEl("integrationPendingList").innerHTML,
    getEl("integrationClientList").innerHTML,
  ].join("\n");
  assert.ok(!surface.includes("config.json"), "disabled UI must not mention config.json");
  assert.ok(!surface.includes("重启"), "disabled UI must not ask for restart");
});

await check("load enabled: switch on and pending/client lists rendered", async () => {
  const { sandbox, getEl, calls } = createRuntime();
  sandbox.__fetchHandler = (url) => {
    if (url === "/api/integration-config") return okJson({ enabled: true });
    if (url === "/api/integration/pair/requests") {
      return okJson({
        requests: [{
          request_id: "pair-one",
          client_name: "JavSP",
          client_version: "2.1.0",
          source_ip: "192.168.1.9",
          proposed_dir: "/vol1/1000/media",
          created_at: 100,
          remaining_seconds: 120,
        }],
      });
    }
    if (url === "/api/integration/clients") {
      return okJson({
        clients: [{
          client_id: "client-one",
          client_name: "JavSP",
          client_version: "2.0.0",
          source_ip: "192.168.1.8",
          approved_dir: "/vol1/1000/media",
          connected_at: 50,
          last_seen_at: 90,
        }],
      });
    }
    throw new Error(`unexpected fetch ${url}`);
  };
  await vm.runInContext("loadIntegrationAuth()", sandbox);
  assert.equal(getEl("integrationEnabledToggle").checked, true);
  assert.equal(getEl("integrationDisabledNotice").style.display, "none");
  assert.equal(getEl("integrationPendingSection").style.display, "block");
  assert.equal(getEl("integrationClientSection").style.display, "block");
  assert.equal(getEl("integrationAuthBadge").innerText, "待确认 1");
  assert.ok(getEl("integrationPendingList").innerHTML.includes("approveIntegrationRequest('pair-one')"));
  assert.ok(getEl("integrationClientList").innerHTML.includes("revokeIntegrationClient('client-one')"));
  assert.deepEqual(calls.fetch.map((c) => c.url), [
    "/api/integration-config",
    "/api/integration/pair/requests",
    "/api/integration/clients",
  ]);
});

await check("toggle on: POSTs boolean, disables while in flight, toasts and reloads", async () => {
  const { sandbox, getEl, calls } = createRuntime();
  let enabled = false;
  const toggle = getEl("integrationEnabledToggle");
  toggle.checked = false;
  let sawDisabledInFlight = false;
  sandbox.__fetchHandler = async (url, opts) => {
    if (url === "/api/integration-config" && opts.method === "POST") {
      sawDisabledInFlight = toggle.disabled === true;
      const body = JSON.parse(opts.body);
      assert.equal(body.enabled, true);
      enabled = true;
      return okJson({ success: true, enabled: true });
    }
    if (url === "/api/integration-config") return okJson({ enabled });
    if (url === "/api/integration/pair/requests") return okJson({ requests: [] });
    if (url === "/api/integration/clients") return okJson({ clients: [] });
    throw new Error(`unexpected fetch ${url}`);
  };
  await vm.runInContext("toggleIntegrationEnabled(true)", sandbox);
  assert.equal(sawDisabledInFlight, true, "switch must be disabled during request");
  assert.equal(toggle.checked, true);
  assert.equal(toggle.disabled, false);
  assert.ok(calls.toasts.some((t) => t.includes("已开启联动接口")));
  const posts = calls.fetch.filter((c) => c.opts.method === "POST");
  assert.equal(posts.length, 1);
  assert.equal(JSON.parse(posts[0].opts.body).enabled, true);
  assert.ok(calls.fetch.some((c) => c.url === "/api/integration/pair/requests"));
  assert.equal(getEl("integrationAuthBadge").innerText, "未连接");
});

await check("toggle off: confirm explains impact, cancel keeps state, confirm clears UI", async () => {
  const { sandbox, getEl, calls } = createRuntime();
  let enabled = true;
  const toggle = getEl("integrationEnabledToggle");
  sandbox.__fetchHandler = (url, opts) => {
    if (url === "/api/integration-config" && opts.method === "POST") {
      enabled = JSON.parse(opts.body).enabled;
      return okJson({ success: true, enabled });
    }
    if (url === "/api/integration-config") return okJson({ enabled });
    if (url === "/api/integration/pair/requests") return okJson({ requests: [] });
    if (url === "/api/integration/clients") return okJson({ clients: [] });
    throw new Error(`unexpected fetch ${url}`);
  };
  await vm.runInContext("loadIntegrationAuth()", sandbox);
  assert.equal(toggle.checked, true);
  sandbox.__confirmResult = false;
  await vm.runInContext("toggleIntegrationEnabled(false)", sandbox);
  assert.equal(toggle.checked, true, "cancel must restore checked state");
  assert.equal(calls.fetch.filter((c) => c.opts.method === "POST").length, 0);
  assert.ok(calls.confirms[0].includes("不可用"));
  assert.ok(calls.confirms[0].includes("保留"));
  assert.ok(calls.confirms[0].includes("已连接的客户端绑定与作业数据会保留"));

  // Populate lists then confirm disable.
  sandbox.__fetchHandler = (url, opts) => {
    if (url === "/api/integration-config" && opts.method === "POST") {
      enabled = JSON.parse(opts.body).enabled;
      return okJson({ success: true, enabled });
    }
    if (url === "/api/integration-config") return okJson({ enabled });
    if (url === "/api/integration/pair/requests") {
      return okJson({ requests: [{ request_id: "pair-x", client_name: "JavSP", remaining_seconds: 30 }] });
    }
    if (url === "/api/integration/clients") {
      return okJson({ clients: [{ client_id: "client-x", client_name: "JavSP" }] });
    }
    throw new Error(`unexpected fetch ${url}`);
  };
  await vm.runInContext("loadIntegrationAuth()", sandbox);
  assert.ok(getEl("integrationPendingList").innerHTML.includes("pair-x"));
  assert.ok(getEl("integrationClientList").innerHTML.includes("client-x"));
  sandbox.__confirmResult = true;
  await vm.runInContext("toggleIntegrationEnabled(false)", sandbox);
  assert.equal(toggle.checked, false);
  assert.equal(enabled, false);
  assert.equal(getEl("integrationDisabledNotice").style.display, "block");
  assert.equal(getEl("integrationPendingSection").style.display, "none");
  assert.equal(getEl("integrationClientSection").style.display, "none");
  assert.equal(getEl("integrationPendingList").innerHTML, "");
  assert.equal(getEl("integrationClientList").innerHTML, "");
  assert.equal(getEl("integrationAuthBadge").innerText, "未启用");
  assert.ok(calls.toasts.some((t) => t.includes("已关闭联动接口")));
});

await check("failure: toggle rolls back to previous state and shows error", async () => {
  const { sandbox, getEl, calls } = createRuntime();
  const toggle = getEl("integrationEnabledToggle");
  toggle.checked = false;
  sandbox.__fetchHandler = (url, opts) => {
    if (url === "/api/integration-config" && opts.method === "POST") {
      return errJson(500, { error: "启用联动接口失败：联动授权或作业存储不可用" });
    }
    throw new Error(`unexpected fetch ${url}`);
  };
  await vm.runInContext("toggleIntegrationEnabled(true)", sandbox);
  assert.equal(toggle.checked, false, "failed enable must roll back to unchecked");
  assert.equal(toggle.disabled, false);
  assert.equal(vm.runInContext("integrationSwitchBusy", sandbox), false);
  assert.equal(calls.alerts.length, 1);
  assert.ok(calls.alerts[0].includes("启用联动接口失败"));
});

await check("in-flight guard: repeated toggle does not send a second POST", async () => {
  const { sandbox, getEl, calls } = createRuntime();
  const toggle = getEl("integrationEnabledToggle");
  let resolvePost;
  const postPromise = new Promise((resolve) => { resolvePost = resolve; });
  let enabled = false;
  sandbox.__fetchHandler = async (url, opts) => {
    if (url === "/api/integration-config" && opts.method === "POST") {
      await postPromise;
      enabled = JSON.parse(opts.body).enabled;
      return okJson({ success: true, enabled });
    }
    if (url === "/api/integration-config") return okJson({ enabled });
    if (url === "/api/integration/pair/requests") return okJson({ requests: [] });
    if (url === "/api/integration/clients") return okJson({ clients: [] });
    throw new Error(`unexpected fetch ${url}`);
  };
  const first = vm.runInContext("toggleIntegrationEnabled(true)", sandbox);
  await Promise.resolve();
  await vm.runInContext("toggleIntegrationEnabled(true)", sandbox);
  assert.equal(toggle.disabled, true);
  assert.equal(calls.fetch.filter((c) => c.opts.method === "POST").length, 1);
  resolvePost();
  await first;
  assert.equal(toggle.disabled, false);
  assert.equal(toggle.checked, true);
  assert.equal(calls.fetch.filter((c) => c.opts.method === "POST").length, 1);
});

const failed = results.filter((r) => !r.ok);
if (failed.length > 0) {
  console.error(`\n${failed.length} D74 UI check(s) failed`);
  process.exit(1);
}
console.log(`\nAll ${results.length} D74 UI checks passed`);
