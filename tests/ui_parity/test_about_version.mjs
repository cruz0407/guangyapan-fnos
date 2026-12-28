// v1.3.29 regression: the about card keeps "当前运行版本" and its version slot
// but no longer renders the author credit sentence. loadSettings must keep
// filling #aboutCurrentVersion from /api/settings for desktop and mobile.
//
// Isolated: only reads the real embedded HTML from assets/web/index.html and
// runs loadSettings against a minimal DOM stub plus a synthetic /api/settings
// payload. No server, network, cloud, NAS or real account is touched.
//
// Run: node tests/ui_parity/test_about_version.mjs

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

async function flush() {
  for (let i = 0; i < 8; i += 1) await Promise.resolve();
  await new Promise((resolve) => setImmediate(resolve));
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

await check("markup: about version line has no author credit or dangling separator", () => {
  const line = html
    .split(/\r?\n/)
    .find((item) => item.includes('id="aboutCurrentVersion"'));
  assert.ok(line, "missing aboutCurrentVersion line");
  assert.equal(
    line.trim(),
    '当前运行版本: <strong id="aboutCurrentVersion" style="color: var(--brand);">v1.2.8</strong>',
  );
  assert.equal((html.match(/\bid="aboutCurrentVersion"/g) ?? []).length, 1);
  assert.ok(!line.includes("chaos"));
  assert.ok(!line.includes("深度适配打造"));
  assert.ok(!line.includes("</strong> ·"));
});

await check("active UI has no residual author credit sentence", () => {
  assert.ok(!html.includes("专为飞牛 fnOS 深度适配打造"));
  assert.ok(!html.includes("深度适配打造"));
  assert.ok(!html.includes("<strong>chaos</strong>"));
  assert.ok(!html.includes("</strong> · 由"));
});

await check("loadSettings still renders the running version into the about row", async () => {
  const els = {
    aboutCurrentVersion: { id: "aboutCurrentVersion", innerText: "v1.2.8" },
    viewSettings: { id: "view-settings", classList: { contains: () => false } },
  };
  const settingsPayload = { version: "1.3.31", web_password_enabled: true };
  const sandbox = {
    document: { getElementById: (id) => els[id] ?? null },
    fetch: async (url) => {
      assert.equal(url, "/api/settings");
      return { ok: true, json: async () => settingsPayload };
    },
    getCurrentWebAccessInfo: () => ({ origin: "http://nas:8999", port: "8999" }),
    syncWebPasswordSettingUI: () => {},
    checkForUpdates: () => {},
    pollUpdateStatusOnce: () => {},
    loadIntegrationAuth: () => {},
    setInterval: () => 0,
    clearInterval: () => {},
    console,
  };
  vm.createContext(sandbox);
  const source = [
    "let defaultDownloadDir = '';",
    "let currentRawFiles = [];",
    "let downloadBufferKb = 512;",
    "let downloadConnections = 0;",
    "let integrationAuthTimer = null;",
    "const DOWNLOAD_CONNECTIONS_DEFAULT = 0;",
    functionSource("loadSettings"),
  ].join("\n");
  vm.runInContext(source, sandbox);
  await vm.runInContext("loadSettings()", sandbox);
  await flush();
  assert.equal(els.aboutCurrentVersion.innerText, "v1.3.31");
  assert.ok(!els.aboutCurrentVersion.innerText.includes("chaos"));
});

const failed = results.filter((item) => !item.ok);
if (failed.length > 0) {
  console.error(`${failed.length}/${results.length} checks failed`);
  process.exitCode = 1;
} else {
  console.log(`${results.length}/${results.length} checks passed`);
}
