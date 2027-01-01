import { expect, test } from "@playwright/test";
import {
  startLoopback,
  type Loopback,
  blockExternalOrigins,
} from "./support/loopback";
import { createShellState, installShellRoutes } from "./support/shell-api";
let server: Loopback;
const shots = `${process.env.WEB_V2_EVIDENCE_DIR || "test-results"}/gap/`;
test.beforeAll(async () => {
  server = await startLoopback();
});
test.afterAll(async () => server.cleanup());
test.beforeEach(async ({ page }) => {
  await blockExternalOrigins(page, () => server.origin, []);
  await installShellRoutes(page, createShellState());
});
test.use({
  userAgent: "Mozilla/5.0 fnOS Chrome/96.0.4664.45 Mobile",
  hasTouch: true,
  viewport: { width: 375, height: 640 },
});
test("fresh install: host-sized frame, no Web password or cloud account", async ({
  page,
}) => {
  await page.route("**/api/user", (route) =>
    route.fulfill({ json: { is_logged_in: false, name: "未登录" } }),
  );
  await page.goto(server.origin);
  await expect(
    page.getByRole("button", { name: /立即扫码登录/ }),
  ).toBeVisible();
  await expect(page.locator("#nav-rail .rail-btn")).toHaveCount(7);
  await expect(page.locator("#top-header .brand-txt-svg")).toBeVisible();
  await expect(page.locator('a[href="/legacy/"]')).toHaveCount(0);
  await page.screenshot({ path: `${shots}fresh.png`, animations: "disabled" });
  await page.getByRole("button", { name: /立即扫码登录/ }).tap();
  await expect(page.getByRole("dialog")).toBeVisible();
  await expect(page.locator("[role=tabpanel]:visible")).toHaveCount(1);
});
test("WebView compensates all repeated media rules and restores after resize", async ({
  page,
}) => {
  await page.addInitScript(() => {
    Object.defineProperty(screen, "width", { value: 375 });
    Object.defineProperty(screen, "height", { value: 812 });
  });
  await page.setViewportSize({ width: 980, height: 900 });
  await page.goto(server.origin);
  await expect(page.locator("#nav-rail")).toBeVisible();
  // The files page ships a second (lazy) stylesheet that repeats the same
  // breakpoints. Wait for it so both copies must be rebased and restored.
  await expect
    .poll(() =>
      page.evaluate(() =>
        Array.from(document.styleSheets).some(
          (sheet) =>
            Boolean(sheet.href?.includes("/Page-")) &&
            sheet.cssRules.length > 0,
        ),
      ),
    )
    .toBe(true);
  await expect(page.locator("html")).toHaveClass(/wide-phone/);
  const queries = () =>
    page.evaluate(() =>
      Array.from(document.styleSheets).flatMap((sheet) =>
        Array.from(sheet.cssRules)
          .filter((rule) => rule instanceof CSSMediaRule)
          .map((rule) => (rule as CSSMediaRule).media.mediaText),
      ),
    );
  const scaled = await queries();
  await page.setViewportSize({ width: 375, height: 812 });
  await expect(page.locator("html")).not.toHaveClass(/wide-phone/);
  const restored = await queries();
  expect(scaled).toHaveLength(restored.length);
  // Repeated breakpoints are distinct rules, so every copy is compared.
  expect(new Set(restored).size).toBeLessThan(restored.length);
  expect(
    restored.filter((q) => q.includes("max-width")).length,
  ).toBeGreaterThan(2);
  for (const [i, q] of restored.entries())
    if (/max-width: \d+px/.test(q)) expect(scaled[i]).not.toBe(q);
});
for (const mode of ["hang", "abort", "malformed", "401"])
  test(`WebView identity ${mode}`, async ({ page }) => {
    await page.addInitScript((mode) => {
      for (const name of ["any", "timeout"])
        Object.defineProperty(AbortSignal, name, { value: undefined });
      Object.defineProperty(AbortSignal.prototype, "throwIfAborted", {
        value: undefined,
      });
      const orig = window.fetch;
      let first = true;
      window.fetch = async (input, init) => {
        if (
          first &&
          String(input).endsWith("/api/account/identity-generation")
        ) {
          first = false;
          if (mode === "hang") return new Promise(() => {});
          if (mode === "abort")
            throw new DOMException("interrupted", "AbortError");
          if (mode === "401")
            return new Response('{"web_auth_required":true}', { status: 401 });
          return new Response("{}");
        }
        return orig(input, init);
      };
    }, mode);
    await page.clock.install();
    await page.goto(server.origin);
    if (mode === "hang") {
      await expect(page.getByRole("status")).toContainText("正在验证账号身份");
      await page.screenshot({ path: `${shots}checking.png` });
      await expect(page.locator(".session-panel svg").first()).toBeVisible();
      await page.clock.fastForward(5100);
      await expect(page.getByRole("alert")).toContainText("超时");
    }
    await expect(page.locator("#nav-rail")).toHaveCount(0);
    const retry = page.getByRole("button", {
      name: mode === "401" ? "重新验证访问权限" : "重试身份验证",
    });
    await expect(retry).toBeVisible();
    await page.screenshot({ path: `${shots}${mode}.png` });
    await retry.click();
    await expect(page.locator("#nav-rail")).toBeVisible();
    await expect(page.locator("#top-header")).toBeVisible();
  });
test("upload row and confirmation use real legacy classes, not literal module names", async ({
  page,
}) => {
  await page.route("**/api/transfers/uploads", (route) =>
    route.fulfill({
      json: {
        up: {
          id: "up",
          fileName: "upload.mp4",
          taskType: "file",
          status: "running",
          percent: 40,
          uploadedBytes: 40,
          fileSize: 100,
          speed: "1 MB/s",
          startTime: 1,
        },
      },
    }),
  );
  await page.goto(`${server.origin}/#/transfers`);
  await page.getByRole("button", { name: /网盘上传/ }).tap();
  const row = page.locator(".transfer-row").filter({ hasText: "upload.mp4" });
  await expect(row).toHaveCSS("display", "grid");
  await expect(row.locator(".transfer-row__bar")).toBeVisible();
  await expect(
    page.locator('[class*="Styles."],[class*="styles."]'),
  ).toHaveCount(0);
  await row.getByRole("button", { name: /取消上传/ }).tap();
  const dialog = page.getByRole("dialog");
  await expect(dialog.locator(".modal-footer button")).toHaveText([
    "取消",
    "确定取消",
  ]);
  await expect(dialog.locator(".btn-danger")).toHaveCSS(
    "background-color",
    "rgb(239, 68, 68)",
  );
  await page.screenshot({
    path: `${shots}upload-cancel.png`,
    animations: "disabled",
  });
  await page.keyboard.press("Escape");
  await expect(dialog).toHaveCount(0);
});
test("private errors are reported without account data and duplicates are suppressed", async ({
  page,
}) => {
  const reports: string[] = [];
  await page.route("**/api/logs/report", (route) => {
    reports.push(route.request().postData() || "");
    return route.fulfill({ json: { ok: true } });
  });
  await page.goto(server.origin);
  await expect(page.locator("#nav-rail")).toBeVisible();
  await page.evaluate(() => {
    for (let i = 0; i < 2; i++)
      window.dispatchEvent(
        new ErrorEvent("error", {
          message: "private-token",
          error: new TypeError("private-token"),
          lineno: 55,
          colno: 9,
        }),
      );
  });
  const banner = page.locator("#globalErrorBanner");
  await expect(banner).toBeVisible();
  await expect.poll(() => reports.length).toBe(1);
  expect(reports[0]).not.toContain("private-token");
  await expect(banner).not.toContainText("private-token");
  await banner.getByRole("button", { name: "关闭" }).tap();
  await expect(banner).not.toBeVisible();
});
for (const width of [320, 960])
  test(`paired history confirmation ${width}`, async ({ page }) => {
    await page.setViewportSize({ width, height: 640 });
    await page.addInitScript(
      (light) => localStorage.setItem("gyp_theme", light ? "light" : "dark"),
      width === 320,
    );
    await page.route("**/api/transfers/summary*", (route) =>
      route.fulfill({
        json: {
          downloadSpeed: "0 KB/s",
          uploadSpeed: "0 KB/s",
          etaText: "--",
          activeCount: 0,
          downloads: Object.fromEntries(
            Array.from({ length: 8 }, (_, i) => [
              `id${i}`,
              {
                taskId: `id${i}`,
                fileName: `test${i}`,
                status: "completed",
                percent: 100,
                seq: i,
              },
            ]),
          ),
        },
      }),
    );
    for (const side of ["old", "new"]) {
      await page.goto(server.origin + (side === "old" ? "/legacy/" : "/"));
      await expect(page.locator("#fileTableContainer")).toContainText("a.mp4");
      await page.locator('[aria-label^="传输与下载任务"]').first().click();
      await page
        .locator("button:visible")
        .filter({ hasText: /历史记录\s*8/ })
        .first()
        .click();
      await page.locator('[title="清空已完成、取消及失败的下载记录"]').click();
      const dialog = page.getByRole("dialog", { name: "清空已完成与历史记录" });
      await expect(dialog).toContainText("共 8 条下载任务记录");
      await page.waitForTimeout(350);
      await page.screenshot({
        path: `${shots}${side}-history-${width}.png`,
      });
      await expect(dialog.locator(".modal-footer:visible")).toHaveCount(1);
      const buttons = dialog.locator(".modal-footer button:visible");
      await expect(buttons).toHaveText(["取消", "确定删除"]);
      await expect(buttons.last()).toHaveCSS(
        "background-color",
        "rgb(239, 68, 68)",
      );
      await expect(dialog.getByRole("checkbox")).not.toBeChecked();
      const boxes = await buttons.evaluateAll((list) =>
        list.map((el) => {
          const { left, right, height, top, bottom } =
            el.getBoundingClientRect();
          return {
            left,
            right,
            height,
            top,
            bottom,
            hit: el.contains(
              document.elementFromPoint((left + right) / 2, (top + bottom) / 2),
            ),
          };
        }),
      );
      expect(boxes[0]!.right).toBeLessThan(boxes[1]!.left);
      expect(boxes[0]!.top).toBeCloseTo(boxes[1]!.top, 0);
      for (const b of boxes) {
        expect(
          b.left >= 0 &&
            b.right <= width &&
            b.bottom <= 640 &&
            b.height <= 52 &&
            b.hit,
        ).toBe(true);
      }
      await buttons.first().click();
      await expect(dialog).not.toBeVisible();
    }
  });
