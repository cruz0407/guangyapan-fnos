// D41 regression: the SMS login phone field (<input type="tel" id="inputSmsPhone">)
// must share the same base control styling as the SMS code field (type="text"),
// both themes must define --bg-tertiary, and the quick-STRM entry points must
// hide while STRM is disabled. Also verifies the settings/STRM access URLs follow
// window.location (Rust FPK default port 8999) with no hardcoded 8998 in the UI.
//
// Isolated: reads the real embedded HTML and executes the relevant real JS in a
// vm with synthetic window.location/DOM stubs. No server, network, cloud, NAS or
// real account is touched.
//
// Run: node tests/ui_parity/test_d41_inputs_strm_port.mjs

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

function tagFor(id) {
  const match = html.match(new RegExp(`<[^>]*\\bid="${id}"[^>]*>`));
  return match ? match[0] : "";
}

const results = [];
async function check(name, fn) {
  try {
    await fn();
    results.push({ name, ok: true });
    console.log(`ok - ${name}`);
  } catch (error) {
    results.push({ name, ok: false });
    console.error(`FAIL - ${name}: ${error.message}`);
  }
}

await check("CSS: tel shares the exact base control rule and focus ring with text", () => {
  const base = cssRuleStartingAt('input[type="text"],\n    input[type="password"],');
  for (const selector of [
    'input[type="text"],',
    'input[type="password"],',
    'input[type="search"],',
    'input[type="tel"],',
    'input[type="email"],',
    'input[type="url"],',
    "textarea,",
    "select {",
  ]) {
    assert.ok(base.includes(selector), `base rule missing ${selector}`);
  }
  for (const decl of [
    "background: var(--bg-input);",
    "border: 1px solid var(--border);",
    "border-radius: var(--radius-sm);",
    "color: var(--text-main);",
    "padding: 8px 12px;",
    "font-size: 13px;",
  ]) {
    assert.ok(base.includes(decl), `base rule missing ${decl}`);
  }
  const focus = cssRuleStartingAt("input:focus, textarea:focus, select:focus {");
  for (const decl of [
    "border-color: var(--brand);",
    "background: var(--bg-card);",
    "box-shadow: 0 0 0 3px var(--brand-alpha-15);",
  ]) {
    assert.ok(focus.includes(decl), `focus rule missing ${decl}`);
  }
  assert.equal(tagFor("inputSmsPhone").includes('type="tel"'), true);
  assert.equal(tagFor("inputSmsCode").includes('type="text"'), true);
  assert.ok(tagFor("inputSmsPhone").includes("clearSmsLoginMsg()"));
});

await check("CSS: light/dark themes define --bg-tertiary and color-scheme", () => {
  const rootBlock = cssRuleStartingAt(":root {");
  const darkBlock = cssRuleStartingAt('body[data-theme="dark"] {');
  assert.ok(rootBlock.includes("--bg-tertiary:"), "light theme missing --bg-tertiary");
  assert.ok(darkBlock.includes("--bg-tertiary:"), "dark theme missing --bg-tertiary");
  assert.ok(darkBlock.includes("color-scheme: dark;"), "dark theme missing color-scheme: dark");
  assert.ok(
    cssRuleStartingAt("    body {\n      background: var(--bg-body);").includes("color-scheme: light;"),
    "light body missing color-scheme: light",
  );
  assert.ok(html.includes("background: var(--bg-tertiary);"));
  assert.equal(html.includes("var(--bg-tertiary,"), false);
});

await check("origin helpers follow window.location (8999) and omit default ports", () => {
  const sandbox = { window: { location: {
    origin: "http://192.168.5.250:8999",
    protocol: "http:",
    hostname: "192.168.5.250",
    port: "8999",
    host: "192.168.5.250:8999",
  } } };
  vm.createContext(sandbox);
  vm.runInContext(
    [functionSource("getCurrentWebAccessInfo"), functionSource("buildAccessUrlForHost")].join("\n"),
    sandbox,
  );
  const info = vm.runInContext("getCurrentWebAccessInfo()", sandbox);
  assert.equal(info.origin, "http://192.168.5.250:8999");
  assert.equal(info.port, "8999");
  assert.equal(
    vm.runInContext('buildAccessUrlForHost("192.168.3.7")', sandbox),
    "http://192.168.3.7:8999",
  );
  assert.equal(
    vm.runInContext('buildAccessUrlForHost("192.168.x.x")', sandbox),
    "http://192.168.x.x:8999",
  );

  sandbox.window.location = { origin: "http://nas.local", protocol: "http:", hostname: "nas.local", port: "" };
  const defaultPortInfo = vm.runInContext("getCurrentWebAccessInfo()", sandbox);
  assert.equal(defaultPortInfo.origin, "http://nas.local");
  assert.equal(defaultPortInfo.port, "80");
  assert.equal(
    vm.runInContext('buildAccessUrlForHost("192.168.3.7")', sandbox),
    "http://192.168.3.7",
  );
});

await check("STRM quick-STRM toolbar and row buttons hide/show immediately on toggle", () => {
  const toolbar = { style: {} };
  const rowFolder = { style: {} };
  const rowVideo = { style: {} };
  const switchEl = { checked: false };
  const enabledText = { innerText: "" };
  const banner = { style: {} };
  const startBtn = { disabled: false, innerText: "" };
  const badge = { className: "", innerText: "" };
  const elements = {
    toolbarQuickStrmBtn: toolbar,
    strmEnabledSwitch: switchEl,
    strmEnabledText: enabledText,
    strmDisabledBanner: banner,
    strmStartSyncBtn: startBtn,
    strmTopStatusBadge: badge,
  };
  const sandbox = {
    document: {
      getElementById: (id) => elements[id] ?? null,
      querySelectorAll: (sel) => (sel === ".row-strm-btn" ? [rowFolder, rowVideo] : []),
    },
  };
  vm.createContext(sandbox);
  vm.runInContext(
    [
      "let strmState = { enabled: true, running: false };",
      functionSource("refreshStrmQuickActionVisibility"),
      functionSource("applyStrmEnabledState"),
    ].join("\n"),
    sandbox,
  );
  vm.runInContext("applyStrmEnabledState(false)", sandbox);
  assert.equal(toolbar.style.display, "none");
  assert.equal(rowFolder.style.display, "none");
  assert.equal(rowVideo.style.display, "none");
  assert.equal(switchEl.checked, false);
  assert.equal(enabledText.innerText, "已关闭");
  assert.equal(banner.style.display, "flex");
  assert.equal(startBtn.disabled, true);
  assert.equal(startBtn.innerText, "⏸ STRM 已关闭");
  assert.equal(vm.runInContext("strmState.enabled", sandbox), false);

  vm.runInContext("applyStrmEnabledState(true)", sandbox);
  assert.equal(toolbar.style.display, "");
  assert.equal(rowFolder.style.display, "");
  assert.equal(rowVideo.style.display, "");
  assert.equal(switchEl.checked, true);
  assert.equal(enabledText.innerText, "已启用");
  assert.equal(banner.style.display, "none");
  assert.equal(startBtn.disabled, false);
  assert.equal(vm.runInContext("strmState.enabled", sandbox), true);
});

await check("STRM load treats missing/non-true enabled as off and explicit true as on", async () => {
  const toolbar = { style: {} };
  const row = { style: {} };
  const switchEl = { checked: false };
  const enabledText = { innerText: "" };
  const banner = { style: {} };
  const startBtn = { disabled: false, innerText: "" };
  const badge = { className: "", innerText: "" };
  const baseUrlInput = { value: "", placeholder: "" };
  const elements = {
    toolbarQuickStrmBtn: toolbar,
    strmEnabledSwitch: switchEl,
    strmEnabledText: enabledText,
    strmDisabledBanner: banner,
    strmStartSyncBtn: startBtn,
    strmTopStatusBadge: badge,
    strmBaseUrlInput: baseUrlInput,
  };
  const sandbox = {
    window: { location: {
      origin: "http://192.168.5.250:8999",
      protocol: "http:",
      hostname: "192.168.5.250",
      port: "8999",
      host: "192.168.5.250:8999",
    } },
    document: {
      getElementById: (id) => elements[id] ?? null,
      querySelectorAll: (sel) => (sel === ".row-strm-btn" ? [row] : []),
    },
    cfgResponse: { config: {}, detected_ip: "192.168.5.250" },
    fetch: async () => ({ json: async () => sandbox.cfgResponse }),
  };
  vm.createContext(sandbox);
  vm.runInContext(
    [
      'let strmState = { enabled: true, running: false, detectedIp: "127.0.0.1", outputDir: "", baseUrl: "" };',
      "function renderStrmStatus() {}",
      functionSource("getCurrentWebAccessInfo"),
      functionSource("buildAccessUrlForHost"),
      functionSource("refreshStrmQuickActionVisibility"),
      functionSource("applyStrmEnabledState"),
      functionSource("loadStrmView"),
    ].join("\n"),
    sandbox,
  );

  for (const config of [{}, { enabled: false }, { enabled: "true" }, { enabled: 1 }, { enabled: null }]) {
    vm.runInContext("strmState.enabled = true;", sandbox);
    sandbox.cfgResponse = { config, detected_ip: "192.168.5.250" };
    await vm.runInContext("loadStrmView(false)", sandbox);
    assert.equal(vm.runInContext("strmState.enabled", sandbox), false, JSON.stringify(config));
    assert.equal(switchEl.checked, false, JSON.stringify(config));
    assert.equal(enabledText.innerText, "已关闭", JSON.stringify(config));
    assert.equal(banner.style.display, "flex", JSON.stringify(config));
    assert.equal(startBtn.disabled, true, JSON.stringify(config));
    assert.equal(startBtn.innerText, "⏸ STRM 已关闭", JSON.stringify(config));
    assert.equal(toolbar.style.display, "none", JSON.stringify(config));
    assert.equal(row.style.display, "none", JSON.stringify(config));
  }

  sandbox.cfgResponse = { config: { enabled: true }, detected_ip: "192.168.5.250" };
  await vm.runInContext("loadStrmView(false)", sandbox);
  assert.equal(vm.runInContext("strmState.enabled", sandbox), true);
  assert.equal(switchEl.checked, true);
  assert.equal(enabledText.innerText, "已启用");
  assert.equal(banner.style.display, "none");
  assert.equal(startBtn.disabled, false);
  assert.equal(startBtn.innerText, "⚡ 立即同步 STRM 影视库");
  assert.equal(toolbar.style.display, "");
  assert.equal(row.style.display, "");
});

await check("STRM switch errors roll back and explicit true saves via POST", async () => {
  const toolbar = { style: {} };
  const row = { style: {} };
  const switchEl = { checked: true, disabled: false };
  const enabledText = { innerText: "" };
  const banner = { style: {} };
  const startBtn = { disabled: false, innerText: "" };
  const badge = { className: "", innerText: "" };
  const elements = {
    toolbarQuickStrmBtn: toolbar,
    strmEnabledSwitch: switchEl,
    strmEnabledText: enabledText,
    strmDisabledBanner: banner,
    strmStartSyncBtn: startBtn,
    strmTopStatusBadge: badge,
  };
  const alerts = [];
  const posts = [];
  const sandbox = {
    document: {
      getElementById: (id) => elements[id] ?? null,
      querySelectorAll: (sel) => (sel === ".row-strm-btn" ? [row] : []),
    },
    alert: (message) => alerts.push(message),
    showToast: () => {},
    loadStrmView: () => {},
    fetch: async (url, opts) => {
      posts.push({ url, opts });
      return sandbox.response;
    },
    response: { ok: false, status: 500, json: async () => ({ error: "保存失败" }) },
  };
  vm.createContext(sandbox);
  vm.runInContext(
    [
      "let strmState = { enabled: false, running: false };",
      functionSource("refreshStrmQuickActionVisibility"),
      functionSource("applyStrmEnabledState"),
      functionSource("onStrmEnabledSwitchChange"),
    ].join("\n"),
    sandbox,
  );

  await vm.runInContext("onStrmEnabledSwitchChange({ checked: true, disabled: false })", sandbox);
  assert.equal(posts.length, 1);
  assert.equal(JSON.parse(posts[0].opts.body).enabled, true);
  assert.equal(vm.runInContext("strmState.enabled", sandbox), false);
  assert.equal(switchEl.checked, false);
  assert.equal(enabledText.innerText, "已关闭");
  assert.equal(banner.style.display, "flex");
  assert.equal(alerts.length, 1);

  const el = { checked: true, disabled: false };
  sandbox.response = { ok: true, status: 200, json: async () => ({ success: true, config: { enabled: true } }) };
  await vm.runInContext("onStrmEnabledSwitchChange({ checked: true, disabled: false })", sandbox);
  assert.equal(JSON.parse(posts[1].opts.body).enabled, true);
  assert.equal(vm.runInContext("strmState.enabled", sandbox), true);
  assert.equal(switchEl.checked, true);
  assert.equal(enabledText.innerText, "已启用");
  assert.equal(banner.style.display, "none");
  assert.equal(el.disabled, false);
});

await check("STRM base_url fallback/placeholder/auto-fill use current origin port", async () => {
  const baseUrlInput = { value: "", placeholder: "" };
  const sandbox = {
    window: { location: {
      origin: "http://192.168.5.250:8999",
      protocol: "http:",
      hostname: "192.168.5.250",
      port: "8999",
      host: "192.168.5.250:8999",
    } },
    document: { getElementById: (id) => (id === "strmBaseUrlInput" ? baseUrlInput : null) },
    toasts: [],
    showToast: (message) => sandbox.toasts.push(message),
    cfgResponse: { config: {}, detected_ip: "192.168.5.250" },
    fetch: async () => ({ json: async () => sandbox.cfgResponse }),
  };
  vm.createContext(sandbox);
  vm.runInContext(
    [
      'let strmState = { enabled: true, running: false, detectedIp: "127.0.0.1", outputDir: "", baseUrl: "" };',
      "function renderStrmStatus() {}",
      "function applyStrmEnabledState() {}",
      functionSource("getCurrentWebAccessInfo"),
      functionSource("buildAccessUrlForHost"),
      functionSource("loadStrmView"),
      functionSource("autoFillStrmBaseUrl"),
    ].join("\n"),
    sandbox,
  );

  await vm.runInContext("loadStrmView(false)", sandbox);
  assert.equal(vm.runInContext("strmState.baseUrl", sandbox), "http://192.168.5.250:8999");
  assert.equal(baseUrlInput.placeholder, "http://192.168.x.x:8999");

  vm.runInContext('strmState.detectedIp = "192.168.3.7"; autoFillStrmBaseUrl();', sandbox);
  assert.equal(baseUrlInput.value, "http://192.168.3.7:8999");
  assert.equal(sandbox.toasts.length, 1);
  assert.match(sandbox.toasts[0], /http:\/\/192\.168\.3\.7:8999/);

  // A saved cfg.base_url is preserved as-is (never rewritten by the UI).
  sandbox.cfgResponse = { config: { base_url: "http://custom.example:1234" }, detected_ip: "192.168.5.250" };
  await vm.runInContext("loadStrmView(false)", sandbox);
  assert.equal(vm.runInContext("strmState.baseUrl", sandbox), "http://custom.example:1234");
});

await check("embedded Rust UI has no hardcoded 8998 port", () => {
  assert.equal(html.includes("8998"), false);
  assert.equal(tagFor("aboutWebAccessLink").includes("127.0.0.1"), false);
  assert.ok(html.includes("当前端口:"));
  assert.equal(html.includes("默认端口:"), false);
});

const failed = results.filter((result) => !result.ok);
console.log(`\n${results.length - failed.length}/${results.length} checks passed`);
if (failed.length > 0) process.exit(1);
