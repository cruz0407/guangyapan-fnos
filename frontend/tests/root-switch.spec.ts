import { test, expect } from "@playwright/test";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import {
  blockExternalOrigins,
  startLoopback,
  type Loopback,
} from "./support/loopback";

// Root-switch candidate verification against the real embedded binary:
// `/`, `/index.html`, `/next/`, `/next/index.html` all serve the new shell;
// `/legacy/` preserves the exact sealed old HTML bytes/headers.

let loopback: Loopback;
const external: string[] = [];

test.beforeAll(async () => {
  loopback = await startLoopback();
});
test.afterAll(async () => {
  await loopback.cleanup();
});
test.beforeEach(async ({ page }) => {
  external.length = 0;
  await blockExternalOrigins(page, () => loopback.origin, external);
});
test.afterEach(() => expect(external).toEqual([]));

test("root and aliases serve the new shell; legacy keeps sealed old bytes", async ({
  request,
}) => {
  const oldHtml = readFileSync(resolve("../assets/web/index.html"));
  expect(oldHtml.length).toBe(674249);
  const newRoot = await request.get(loopback.origin + "/");
  expect(newRoot.status()).toBe(200);
  const newBody = await newRoot.body();
  expect(newBody.toString("utf8")).toContain("/ui-v2/assets/");
  expect(newBody.toString("utf8")).toContain('href="/legacy/"');
  const csp = newRoot.headers()["content-security-policy"] ?? "";
  expect(csp).toContain("script-src 'self'");
  expect(csp).toContain("object-src 'none'");
  expect(newRoot.headers()["referrer-policy"]).toBe("no-referrer");
  expect(newRoot.headers()["cache-control"]).toContain("no-store");
  expect(newRoot.headers()["content-length"]).toBe(String(newBody.length));

  for (const alias of ["/index.html", "/next/", "/next/index.html"]) {
    const response = await request.get(loopback.origin + alias);
    expect(response.status(), alias).toBe(200);
    const body = await response.body();
    expect(body.equals(newBody), alias).toBe(true);
    expect(response.headers()["content-length"], alias).toBe(
      String(newBody.length),
    );
    expect(response.headers()["content-security-policy"], alias).toBe(csp);
    expect(response.headers()["cache-control"], alias).toContain("no-store");
  }
  const rootHead = await request.head(loopback.origin + "/");
  expect(rootHead.status()).toBe(200);
  expect(rootHead.headers()["content-length"]).toBe(String(newBody.length));
  expect(rootHead.headers()["content-type"]).toContain("text/html");
  expect(rootHead.headers()["content-security-policy"]).toBe(csp);
  expect(rootHead.headers()["referrer-policy"]).toBe("no-referrer");
  for (const alias of ["/next/", "/next/index.html"]) {
    const head = await request.head(loopback.origin + alias);
    expect(head.status(), alias).toBe(200);
    expect(head.headers()["content-length"], alias).toBe("0");
  }

  for (const legacyPath of ["/legacy/", "/legacy/index.html"]) {
    const legacy = await request.get(loopback.origin + legacyPath);
    expect(legacy.status(), legacyPath).toBe(200);
    expect((await legacy.body()).equals(oldHtml), legacyPath).toBe(true);
    expect(legacy.headers()["content-length"], legacyPath).toBe(
      String(oldHtml.length),
    );
    expect(legacy.headers()["cache-control"], legacyPath).toContain("no-store");
    expect(legacy.headers()["content-security-policy"], legacyPath).toBeFalsy();
    const legacyHead = await request.head(loopback.origin + legacyPath);
    expect(legacyHead.status(), legacyPath).toBe(200);
    expect(legacyHead.headers()["content-length"], legacyPath).toBe(
      String(oldHtml.length),
    );
  }
  for (const missing of [
    "/next/files",
    "/ui-v2/assets/not-real.js",
    "/legacy/missing.js",
  ]) {
    const response = await request.get(loopback.origin + missing);
    expect(response.status(), missing).toBe(404);
  }
});

test("new shell boots at root / and legacy entry remains usable", async ({
  page,
}) => {
  const errors: string[] = [];
  page.on("pageerror", (error) => errors.push(error.message));
  await page.goto(loopback.origin + "/");
  await expect(
    page.getByRole("heading", { name: "文件", exact: true }),
  ).toBeVisible();
  await expect(page.getByText("当前未登录光鸭网盘账号")).toBeVisible();
  await expect(
    page.getByRole("link", { name: "光鸭网盘首页" }).first(),
  ).toBeVisible();
  // The legacy entry is no longer shown in the new header (user opted to keep
  // the new UI as root); the sealed /legacy/ fallback still answers 200.
  await expect(page.getByRole("link", { name: "返回旧版入口" })).toHaveCount(0);
  const legacy = await page.request.get(loopback.origin + "/legacy/");
  expect(legacy.status()).toBe(200);
  expect(errors).toEqual([]);
});

test("missing main script at root keeps the inline /legacy/ fallback without auto reload", async ({
  page,
}) => {
  await page.route("**/ui-v2/assets/index-*.min.js", (route) =>
    route.fulfill({ status: 404, body: "missing" }),
  );
  await page.goto(loopback.origin + "/");
  const fallback = page.locator("#root").getByRole("link", {
    name: "返回旧版入口",
  });
  await expect(fallback).toBeVisible();
  await expect(fallback).toHaveAttribute("href", "/legacy/");
  // No React shell is mounted, and the app never auto-reloads or submits.
  await page.waitForTimeout(500);
  await expect(
    page.getByRole("heading", { name: "文件", exact: true }),
  ).toHaveCount(0);
});

test("legacy /legacy/ entry loads the old UI from the same binary", async ({
  page,
}) => {
  await page.goto(loopback.origin + "/legacy/");
  await expect(page.locator("#view-files")).toHaveCount(1);
  await expect(page.locator("#fileTableContainer")).toBeVisible();
  expect(await page.locator("body").innerText()).toContain("全部文件");
  await expect(page.locator("html")).not.toHaveAttribute("data-theme", "light");
});
