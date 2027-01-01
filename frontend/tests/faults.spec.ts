import { test, expect } from "@playwright/test";
import {
  blockExternalOrigins,
  startLoopback,
  type Loopback,
} from "./support/loopback";
import { createShellState, installShellRoutes } from "./support/shell-api";
let server: Loopback;
const shots = `${process.env.WEB_V2_EVIDENCE_DIR || "test-results"}/faults`;
const errors: string[] = [];
test.beforeAll(async () => {
  server = await startLoopback();
});
test.afterAll(async () => server.cleanup());
test.beforeEach(async ({ page }) => {
  errors.length = 0;
  page.on("pageerror", (e) => errors.push(e.message));
  page.on("console", (e) => {
    if (
      e.type() === "error" &&
      !e.text().startsWith("Failed to load resource:")
    )
      errors.push(e.text());
  });
  await blockExternalOrigins(page, () => server.origin, errors);
  await installShellRoutes(page, createShellState({ strmEnabled: true }));
  await page.addInitScript(() =>
    Object.defineProperty(window, "localStorage", {
      get() {
        throw new DOMException("blocked", "SecurityError");
      },
    }),
  );
});
test.afterEach(() => expect(errors).toEqual([]));
const routes = {
  files: "files",
  transfers: "transfers/summary?downloads=1",
  offline: "cloud-add/tasks",
  strm: "strm/config",
  logs: "logs",
  trash: "trash",
  settings: "settings",
};
for (const [view, path] of Object.entries(routes))
  test(`${view}: page error and manual recovery with storage blocked`, async ({
    page,
  }) => {
    await page.setViewportSize({ width: 1512, height: 1058 });
    let failed = true;
    let recovered = 0;
    await page.route(
      (url) =>
        url.pathname === `/api/${path.split("?")[0]}` &&
        (!path.includes("?") || url.searchParams.has("downloads")),
      (route) => {
        if (failed)
          return route.fulfill({
            status: 500,
            json: { error: "合成读取故障" },
          });
        recovered++;
        return route.fallback();
      },
    );
    await page.goto(`${server.origin}/#/${view}`);
    const root = page.locator(`#view-${view}`);
    const retry = root.getByRole("button", { name: /重试/ }).first();
    await expect(retry).toBeVisible();
    for (const width of [1512, 375, 320]) {
      await page.setViewportSize({
        width,
        height: width === 1512 ? 1058 : 760,
      });
      await retry.scrollIntoViewIfNeeded();
      await page.screenshot({
        path: `${shots}/${view}-${width}.png`,
        animations: "disabled",
      });
      const box = await retry.boundingBox();
      expect(box!.x).toBeGreaterThanOrEqual(0);
      expect(box!.x + box!.width).toBeLessThanOrEqual(width + 1);
    }
    failed = false;
    await retry.click();
    await expect.poll(() => recovered).toBeGreaterThan(0);
    await expect(retry).not.toBeVisible();
    await expect(page.locator("#nav-rail")).toBeVisible();
  });
test("failed account read has a usable retry on small phones and does not displace the header", async ({
  page,
}) => {
  await page.setViewportSize({ width: 320, height: 680 });
  await page.route("**/api/user", (r) => r.abort());
  await page.goto(server.origin);
  const retry = page.getByRole("button", { name: "重试账号查询" });
  await expect(retry).toBeVisible();
  await page.screenshot({ path: `${shots}/account.png` });
  const box = await retry.boundingBox();
  expect(box!.height).toBeGreaterThanOrEqual(44);
  expect(box!.x + box!.width).toBeLessThanOrEqual(320);
  await page.unroute("**/api/user");
  await retry.click();
  await expect(page.locator("#userNameText")).toHaveText("合成用户");
});
