import { test, expect } from "@playwright/test";
import {
  blockExternalOrigins,
  startLoopback,
  type Loopback,
} from "./support/loopback";
import { createShellState, installShellRoutes } from "./support/shell-api";
let server: Loopback;
const shots = `${process.env.WEB_V2_EVIDENCE_DIR || "test-results"}/session`;
test.beforeAll(async () => {
  server = await startLoopback();
});
test.afterAll(async () => server.cleanup());
test.beforeEach(async ({ page }) => {
  await blockExternalOrigins(page, () => server.origin, []);
  await installShellRoutes(page, createShellState());
});
test.use({ viewport: { width: 1512, height: 1058 } });
test("session panels center across desktop and mobile and recover after a local timeout", async ({
  page,
}) => {
  await page.clock.install();
  await page.route("**/api/account/identity-generation", () => {});
  await page.goto(server.origin);
  await expect(page.getByText("正在验证账号身份…")).toBeVisible();
  async function center(state: string) {
    for (const width of [1512, 1024, 768, 390, 320]) {
      const height = width === 1512 ? 1058 : 760;
      await page.setViewportSize({ width, height });
      for (const theme of ["dark", "light"]) {
        await page.evaluate((t) => (document.body.dataset.theme = t), theme);
        const panel = page.locator(".session-panel");
        const box = await panel.boundingBox();
        if (width === 1512)
          await page.screenshot({ path: `${shots}/${state}-${theme}.png` });
        expect(Math.abs(box!.x + box!.width / 2 - width / 2)).toBeLessThan(1);
        expect(Math.abs(box!.y + box!.height / 2 - height / 2)).toBeLessThan(1);
        expect(
          await page
            .locator(".session-screen")
            .evaluate((el) => el.scrollWidth - el.clientWidth),
        ).toBe(0);
      }
    }
  }
  await center("loading");
  await page.clock.fastForward(5100);
  await expect(page.getByRole("alert")).toContainText("超时");
  await expect(page.locator("#nav-rail")).toHaveCount(0);
  await center("error");
  await page.unroute("**/api/account/identity-generation");
  await page.getByText("重试身份验证").click();
  await expect(page.locator("#nav-rail")).toBeVisible();
  await page.route("**/api/web-auth/status", (route) =>
    route.fulfill({ json: { enabled: true, authenticated: false } }),
  );
  await page.reload();
  await expect(page.getByText("解锁光鸭网盘")).toBeVisible();
  await center("lock");
});
test.describe("embedded wide phone", () => {
  test.use({
    hasTouch: true,
    viewport: { width: 980, height: 1600 },
    userAgent: "Mozilla/5.0 fnOS Chrome/96.0 Mobile",
  });
  test("keeps the card centered before local admission and the shell fills the viewport after it", async ({
    page,
  }) => {
    await page.addInitScript(() => {
      Object.defineProperty(screen, "width", { value: 375 });
      Object.defineProperty(screen, "height", { value: 812 });
    });
    let release: () => void = () => {};
    const pending = new Promise<void>((resolve) => (release = resolve));
    await page.route("**/api/account/identity-generation", async (route) => {
      await pending;
      await route.fallback();
    });
    await page.goto(server.origin);
    await expect(page.locator("html")).toHaveClass(/wide-phone/);
    await expect(page.getByText("正在验证账号身份…")).toBeVisible();
    const box = await page.locator(".session-panel").boundingBox();
    expect(Math.abs(box!.x + box!.width / 2 - 490)).toBeLessThan(2);
    expect(Math.abs(box!.y + box!.height / 2 - 800)).toBeLessThan(2);
    await expect(page.locator("#app-container")).toHaveCount(0);
    release();
    await expect(page.getByTitle("a.mp4")).toBeVisible();
    expect(
      (await page.locator("#app-container").boundingBox())!.width,
    ).toBeCloseTo(980, 0);
  });
});
test("an unstable pair never seeds another tree and stops after two attempts", async ({
  page,
}) => {
  let reads = 0;
  await page.route("**/api/account/identity-generation", (r) =>
    r.fulfill({
      json: { generation: (++reads).toString(16).padStart(64, "0") },
    }),
  );
  await page.goto(server.origin);
  await expect(page.getByRole("alert")).toContainText("状态变化");
  await expect(page.locator("#app-container")).toHaveCount(0);
  await expect(page.getByText("合成用户")).toHaveCount(0);
  expect(reads).toBe(4);
});
test("401 on a delayed profile revokes a locally admitted tree", async ({
  page,
}) => {
  let release: () => void = () => {};
  const pending = new Promise<void>((resolve) => (release = resolve));
  await page.route("**/api/user", async (r) => {
    await pending;
    await r.fulfill({ status: 401, json: { web_auth_required: true } });
  });
  await page.goto(server.origin);
  await expect(page.getByTitle("a.mp4")).toBeVisible();
  release();
  await expect(page.getByText("解锁光鸭网盘")).toBeVisible();
  await expect(page.getByTitle("a.mp4")).toHaveCount(0);
});
test("authenticated session keeps one paired profile read when opening cloud add", async ({
  page,
}) => {
  await page.route("**/api/web-auth/status", (r) =>
    r.fulfill({ json: { enabled: true, authenticated: true } }),
  );
  let users = 0;
  let release: () => void = () => {};
  const ready = new Promise<void>((resolve) => (release = resolve));
  await page.route("**/api/user", async (r) => {
    users++;
    await ready;
    await r.fallback();
  });
  await page.goto(`${server.origin}/#/offline`);
  await page.getByRole("button", { name: /新建云添加/ }).click();
  await expect(page.getByRole("dialog")).toBeVisible();
  await expect(page.getByText("连接中...")).toBeVisible();
  release();
  await expect(page.locator("#userNameText")).toHaveText("合成用户");
  expect(users).toBe(1);
});
test("a generation tick removes files even while the first cloud request is hung", async ({
  page,
}) => {
  let switched = false;
  await page.route("**/api/account/identity-generation", (r) =>
    r.fulfill({ json: { generation: (switched ? "b" : "a").repeat(64) } }),
  );
  await page.route("**/api/user", () => {});
  await page.goto(server.origin);
  await expect(page.getByTitle("a.mp4")).toBeVisible();
  await page.route("**/api/files?*", (r) =>
    r.fulfill({ json: { list: [{ id: "new", name: "new.mp4" }] } }),
  );
  switched = true;
  await expect(page.getByTitle("new.mp4")).toBeVisible();
  await expect(page.getByTitle("a.mp4")).toHaveCount(0);
});
test("files remain usable through a 30s profile stall; retry updates the account", async ({
  page,
}) => {
  await page.clock.install();
  await page.route("**/api/user", () => {});
  await page.goto(server.origin);
  await expect(page.getByTitle("a.mp4")).toBeVisible({ timeout: 3000 });
  await expect(page.getByText("连接中...")).toBeVisible();
  await page.screenshot({ path: `${shots}/slow-user.png` });
  await page.clock.fastForward(31000);
  await expect(page.getByTitle("a.mp4")).toBeVisible();
  await page.unroute("**/api/user");
  await page.getByRole("button", { name: "重试账号查询" }).click();
  await expect(page.locator(".user-profile-capsule")).toContainText("合成用户");
});
