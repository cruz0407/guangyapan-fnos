// D27 regression: the header account-dropdown row `#userActionBtn` is
// relabelled to "🔑 登录" while logged out, so its click handler must dispatch
// by login state. It must never bind `confirmLogout()` unconditionally (that
// popped "确定要退出当前光鸭网盘账号吗？" when clicking login) and must never
// POST /api/auth/logout from the logged-out path. Logged-in users keep the
// existing logout confirmation through the same row.
//
// Isolated: only the real embedded HTML/JS from assets/web/index.html is
// executed against a minimal DOM stub and synthetic /api/user payloads. No
// server, network, cloud, NAS or real account is touched.
//
// Run: node tests/ui_parity/test_login_dropdown_binding.mjs

import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import vm from "node:vm";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const htmlPath = path.resolve(here, "../../assets/web/index.html");
const html = fs.readFileSync(htmlPath, "utf8");

const LOGGED_OUT = { is_logged_in: false, name: "未登录", nickname: "未登录" };
const LOGGED_IN = { is_logged_in: true, name: "合成测试用户", nickname: "合成测试用户" };

function tagFor(id) {
  const match = html.match(new RegExp(`<[^>]*\\bid="${id}"[^>]*>`));
  return match ? match[0] : "";
}

function attrFor(id, name) {
  const tag = tagFor(id);
  const match = tag.match(new RegExp(`${name}="([^"]*)"`));
  return match ? match[1] : "";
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

async function flush() {
  for (let i = 0; i < 8; i += 1) await Promise.resolve();
  await new Promise((resolve) => setImmediate(resolve));
}

function createRuntime(userResponses, { confirmResult = false } = {}) {
  const ids = [
    "userNameText",
    "userAvatarText",
    "userVipText",
    "quotaText",
    "quotaFillBar",
    "userActionBtn",
    "settingLoginBtn",
    "settingLogoutBtn",
    "settingAccountDesc",
  ];
  const els = Object.fromEntries(
    ids.map((id) => [id, { id, innerText: "", className: "", style: {} }]),
  );
  els.userActionBtn.onclick = attrFor("userActionBtn", "onclick");
  els.settingLoginBtn.onclick = attrFor("settingLoginBtn", "onclick");
  els.settingLogoutBtn.onclick = attrFor("settingLogoutBtn", "onclick");

  const fetchCalls = [];
  const confirmPrompts = [];
  const alerts = [];
  const toasts = [];
  const modalOpens = [];
  const queue = [...userResponses];

  const sandbox = {
    document: { getElementById: (id) => els[id] ?? null },
    localStorage: { getItem: () => null, setItem() {}, removeItem() {} },
    confirm: (message) => {
      confirmPrompts.push(String(message));
      return confirmResult;
    },
    alert: (message) => alerts.push(String(message)),
    showToast: (message) => toasts.push(String(message)),
    fetch: async (url, init) => {
      fetchCalls.push(`${init?.method ?? "GET"} ${url}`);
      if (url === "/api/user") {
        const payload = queue.length > 1 ? queue.shift() : queue[0];
        return { ok: true, json: async () => payload };
      }
      return { ok: true, json: async () => ({}) };
    },
    setTimeout: (fn) => {
      fn();
      return 0;
    },
    setInterval: () => 0,
    clearInterval: () => {},
    console,
    openModal: (id) => modalOpens.push(id),
    switchLoginTab: () => {},
    refreshDeviceCode: () => {},
  };
  vm.createContext(sandbox);
  const source = [
    "let isLoggedIn = false;",
    ...["initUser", "confirmLogout", "handleUserAction", "openLoginModal"].map(functionSource),
  ].join("\n");
  vm.runInContext(source, sandbox);
  return { sandbox, els, fetchCalls, confirmPrompts, alerts, toasts, modalOpens };
}

async function clickRow(runtime) {
  const handler = runtime.els.userActionBtn.onclick;
  const result = vm.runInContext(handler, runtime.sandbox);
  if (result && typeof result.then === "function") await result;
  await flush();
  return handler;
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

await check("markup: #userActionBtn does not bind confirmLogout directly", () => {
  const onclick = attrFor("userActionBtn", "onclick");
  assert.notEqual(onclick, "confirmLogout()");
  assert.equal(onclick, "handleUserAction()");
  assert.equal((html.match(/\bid="userActionBtn"/g) ?? []).length, 1);
  assert.equal(attrFor("settingLogoutBtn", "onclick"), "confirmLogout()");
});

await check("logged out: clicking the '🔑 登录' row opens login, never logout", async () => {
  const runtime = createRuntime([LOGGED_OUT], { confirmResult: true });
  await vm.runInContext("initUser()", runtime.sandbox);
  assert.equal(runtime.els.userActionBtn.innerText, "🔑 登录");
  assert.equal(runtime.els.userActionBtn.onclick, "handleUserAction()");
  assert.equal(runtime.els.settingLoginBtn.style.display, "inline-flex");
  assert.equal(runtime.els.settingLogoutBtn.style.display, "none");
  const handler = await clickRow(runtime);
  assert.equal(handler, "handleUserAction()");
  assert.deepEqual(runtime.modalOpens, ["loginModal"]);
  assert.deepEqual(runtime.confirmPrompts, []);
  assert.deepEqual(runtime.alerts, []);
  assert.deepEqual(runtime.fetchCalls, ["GET /api/user"]);
  assert.ok(!runtime.fetchCalls.some((call) => call.includes("/api/auth/logout")));
});

await check("logged in: clicking the '🚪 退出' row still confirms and posts logout", async () => {
  const runtime = createRuntime([LOGGED_IN, LOGGED_OUT], { confirmResult: true });
  await vm.runInContext("initUser()", runtime.sandbox);
  assert.equal(runtime.els.userActionBtn.innerText, "🚪 退出");
  assert.equal(runtime.els.userActionBtn.onclick, "handleUserAction()");
  assert.equal(runtime.els.settingLoginBtn.style.display, "none");
  assert.equal(runtime.els.settingLogoutBtn.style.display, "inline-flex");
  const handler = await clickRow(runtime);
  assert.equal(handler, "handleUserAction()");
  assert.equal(runtime.confirmPrompts.length, 1);
  assert.match(runtime.confirmPrompts[0], /确定要退出当前光鸭网盘账号吗/);
  assert.deepEqual(runtime.fetchCalls, [
    "GET /api/user",
    "POST /api/auth/logout",
    "GET /api/user",
  ]);
  assert.deepEqual(runtime.toasts, ["已成功退出登录"]);
  assert.deepEqual(runtime.alerts, []);
});

await check("logged in + cancel: no POST /api/auth/logout", async () => {
  const runtime = createRuntime([LOGGED_IN], { confirmResult: false });
  await vm.runInContext("initUser()", runtime.sandbox);
  await clickRow(runtime);
  assert.equal(runtime.confirmPrompts.length, 1);
  assert.deepEqual(runtime.fetchCalls, ["GET /api/user"]);
});

const failed = results.filter((result) => !result.ok);
console.log(`\n${results.length - failed.length}/${results.length} checks passed`);
if (failed.length > 0) process.exit(1);