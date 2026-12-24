// D75 regression: the settings "联动授权" UI must not instruct users to
// configure an isolation proxy or HTTPS_PROXY/SSL_CERT_FILE for paired jobs.
// Paired jobs use the signed-in Guangyapan account cloud channel instead.
//
// Isolated: reads the real embedded HTML/JS from assets/web/index.html only.
// No server, network, cloud, NAS or real account is touched.
//
// Run: node tests/ui_parity/test_d75_integration_account_cloud.mjs

import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const htmlPath = path.resolve(here, "../../assets/web/index.html");
const html = fs.readFileSync(htmlPath, "utf8");

for (const needle of [
  "🔗 联动授权",
  'id="integrationEnabledToggle"',
  'id="integrationAuthBadge"',
  'id="integrationPendingList"',
  'id="integrationClientList"',
  "/api/integration-config",
  "/api/integration/pair/requests",
  "/api/integration/clients",
]) {
  assert.ok(html.includes(needle), `missing integration UI marker ${needle}`);
}

for (const forbidden of [
  "未配置隔离代理",
  "隔离代理",
  "HTTPS_PROXY",
  "SSL_CERT_FILE",
  "回环代理",
  "需要回环代理",
]) {
  assert.ok(!html.includes(forbidden), `misleading isolation-proxy wording in UI: ${forbidden}`);
}

assert.ok(!html.includes("请先配置隔离代理"), "UI must not ask users to configure an isolation proxy");
console.log("ok - D75 integration settings UI has no misleading isolation-proxy guidance");
