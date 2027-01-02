import { test, expect } from "@playwright/test";
import { mkdirSync } from "node:fs";
import { resolve } from "node:path";
import {
  blockExternalOrigins,
  startLoopback,
  type Loopback,
} from "./support/loopback";
import { createShellState, installShellRoutes } from "./support/shell-api";

// Integration acceptance for the coordinator layer: shell routes, file action
// boundaries (download / upload / cloud add / quick STRM), settings ↔
// transfers sync, grouped poll backpressure and responsive shell layout.
// The real embedded `/next/` binary is used with synthetic same-origin APIs.

// Never write into a fixed shared evidence directory by default: CI/reviews
// must pass WEB_V2_EVIDENCE_DIR explicitly to isolate their own evidence.
const EVIDENCE_DIR =
  process.env.WEB_V2_EVIDENCE_DIR ||
  resolve(process.cwd(), "test-results", "web-v2-evidence");

let loopback: Loopback;
const external: string[] = [];

test.beforeAll(async () => {
  mkdirSync(`${EVIDENCE_DIR}/screenshots`, { recursive: true });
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

test("shell: files default route, all seven live routes and root fallback link", async ({
  page,
}) => {
  const state = await installShellRoutes(page, createShellState());
  const pageErrors: string[] = [];
  page.on("pageerror", (error) => pageErrors.push(error.message));
  await page.goto(`${loopback.origin}/next/`);
  await expect(page).toHaveURL(/#\/files$/);
  await expect(
    page.getByRole("heading", { name: "文件", exact: true }),
  ).toBeVisible();
  await expect(
    page.getByRole("link", { name: "光鸭网盘首页" }).first(),
  ).toBeVisible();
  await expect(page.getByRole("link", { name: "返回旧版入口" })).toHaveCount(0);
  for (const label of [
    "全部文件",
    "云添加 / 离线任务",
    "传输与下载任务",
    "STRM 影视库与 302 播放网关",
    "系统运行日志",
    "回收站",
    "设置",
  ]) {
    await expect(
      page.getByRole("link", {
        name: label === "传输与下载任务" ? /^传输与下载任务/ : label,
        exact: label !== "传输与下载任务",
      }),
    ).toBeVisible();
  }
  await expect(page.getByText("此功能请使用完整版。")).toHaveCount(0);

  await page.getByRole("link", { name: /^传输与下载任务/ }).click();
  await expect(page.getByRole("heading", { name: "传输任务" })).toBeVisible();
  await page
    .getByRole("link", { name: "云添加 / 离线任务", exact: true })
    .click();
  await expect(page.getByRole("heading", { name: "云添加任务" })).toBeVisible();
  await page
    .getByRole("link", { name: "STRM 影视库与 302 播放网关", exact: true })
    .click();
  await expect(
    page.getByRole("heading", { name: /STRM 影视库/ }),
  ).toBeVisible();
  await page.getByRole("link", { name: "系统运行日志", exact: true }).click();
  await expect(
    page.getByRole("heading", { name: "系统运行日志" }),
  ).toBeVisible();
  await expect(page.getByText("synthetic log row")).toBeVisible();
  await page.getByRole("link", { name: "回收站", exact: true }).click();
  await expect(page.getByRole("heading", { name: "回收站" })).toBeVisible();
  await page.getByRole("link", { name: "设置", exact: true }).click();
  await expect(
    page.getByRole("heading", { name: "设置", exact: true }),
  ).toBeVisible();
  await page.getByRole("link", { name: "全部文件", exact: true }).click();
  await expect(
    page.getByRole("heading", { name: "文件", exact: true }),
  ).toBeVisible();
  expect(state.calls.some((c) => c.startsWith("GET /api/files"))).toBe(true);
  expect(pageErrors).toEqual([]);
});

test("files action boundaries: upload picker, download confirmation, cloud add and quick STRM", async ({
  page,
}) => {
  const state = await installShellRoutes(
    page,
    createShellState({ strmEnabled: true }),
  );
  await page.goto(`${loopback.origin}/next/#/files`);
  await expect(
    page.getByRole("heading", { name: "文件", exact: true }),
  ).toBeVisible();
  await expect(
    page.getByRole("button", { name: "生成 STRM", exact: true }),
  ).toBeVisible();
  await expect(page.getByTitle("a.mp4")).toBeVisible();

  // Upload action → upload dialog with cloud folder tree target picker.
  await page.getByRole("button", { name: "上传", exact: true }).click();
  await page.getByRole("menuitem", { name: /上传文件$/ }).click();
  const uploadDialog = page.getByRole("dialog", { name: "上传文件到光鸭网盘" });
  await expect(uploadDialog).toBeVisible();
  await expect(uploadDialog.getByText(/全部文件/)).toBeVisible();
  await uploadDialog.getByRole("button", { name: "更改目录" }).click();
  const tree = page.getByRole("dialog", { name: "选择上传目标目录" });
  await expect(tree).toBeVisible();
  await tree.getByRole("treeitem", { name: "Movies" }).click();
  await tree.getByRole("button", { name: "确定" }).click();
  await expect(uploadDialog.getByText("全部文件/Movies")).toBeVisible();
  await uploadDialog
    .locator(".modal-footer")
    .getByRole("button", { name: "关闭" })
    .click();
  await expect(uploadDialog).toHaveCount(0);
  expect(state.calls.some((c) => c.startsWith("POST /api/upload"))).toBe(false);

  // Download action opens the shared confirmation dialog; cancel sends zero writes.
  await page.getByRole("button", { name: "下载到NAS：a.mp4" }).click();
  const downloadDialog = page.getByRole("dialog", { name: "下载文件到 NAS" });
  await expect(downloadDialog).toBeVisible();
  await expect(downloadDialog.getByText("a.mp4")).toBeVisible();
  await downloadDialog.getByRole("button", { name: "取消" }).click();
  await expect(downloadDialog).toHaveCount(0);
  expect(state.calls.some((c) => c.startsWith("POST /api/download-task"))).toBe(
    false,
  );

  // Batch selection routes through the same download confirmation.
  await page.getByRole("checkbox", { name: "选择 a.mp4" }).check();
  await page.getByRole("checkbox", { name: "选择 clip.mkv" }).check();
  await page.getByRole("button", { name: /批量下载 \(2\)/ }).click();
  const batchDialog = page.getByRole("dialog", {
    name: "批量下载到 NAS (共 2 项)",
  });
  await expect(batchDialog).toBeVisible();
  await batchDialog.getByRole("button", { name: "取消" }).click();
  await page.getByRole("link", { name: "取消选择" }).click();

  // Cloud add from the files toolbar keeps the current folder as destination.
  await page.getByRole("button", { name: /云添加/ }).click();
  const cloudDialog = page.getByRole("dialog", { name: "云添加任务解析" });
  await expect(cloudDialog).toBeVisible();
  await cloudDialog
    .getByLabel("磁力链接或下载网址")
    .fill("magnet:?xt=urn:btih:synthetic");
  await cloudDialog.getByRole("button", { name: "下一步：解析任务" }).click();
  await expect(
    cloudDialog.getByRole("button", { name: /添加到: 全部文件/ }),
  ).toBeVisible();
  await cloudDialog.getByRole("button", { name: /添加到: 全部文件/ }).click();
  const destination = page.getByRole("dialog", { name: "选择网盘目录" });
  const movieFolder = destination.getByRole("treeitem", { name: "Movies" });
  await movieFolder.focus();
  await page.keyboard.press("ArrowRight");
  await expect(movieFolder).toHaveAttribute("aria-expanded", "true");
  await destination.getByRole("button", { name: "新建文件夹" }).click();
  const createFolderDialog = page.getByRole("dialog", {
    name: "新建网盘文件夹",
  });
  await expect(createFolderDialog.getByLabel("文件夹名称")).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(createFolderDialog).toHaveCount(0);
  await expect(destination).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(destination).toHaveCount(0);
  await expect(cloudDialog).toBeVisible();
  await cloudDialog.getByRole("button", { name: "关闭" }).click();
  await expect(cloudDialog).toHaveCount(0);

  // Quick STRM for a folder posts the legacy /api/strm/sync overrides.
  await page.getByRole("button", { name: "生成 STRM：Movies" }).click();
  const strmDialog = page.getByRole("dialog", {
    name: "一键生成 STRM 流媒体映射",
  });
  await expect(strmDialog).toBeVisible();
  await expect(strmDialog.getByLabel("STRM 输出目录")).toHaveValue(
    "/vol1/1000/STRM",
  );
  await expect(
    strmDialog.getByRole("checkbox", { name: /保留根文件夹/ }),
  ).toBeChecked();
  await expect(
    strmDialog.getByRole("checkbox", { name: /同时下载字幕文件/ }),
  ).toBeChecked();
  await strmDialog.getByRole("button", { name: /立即生成 STRM/ }).click();
  await expect(page).toHaveURL(/#\/strm$/);
  expect(state.strmSyncBodies).toHaveLength(1);
  expect(state.strmSyncBodies[0]).toMatchObject({
    cloudParentId: "d-movies",
    cloudFolderPath: "全部文件/Movies",
    outputDir: "/vol1/1000/STRM",
    keepRootFolder: true,
    downloadSubtitles: true,
  });
});

test("STRM quick entry and row buttons stay hidden when STRM is disabled", async ({
  page,
}) => {
  await installShellRoutes(page, createShellState({ strmEnabled: false }));
  await page.goto(`${loopback.origin}/next/#/files`);
  await expect(
    page.getByRole("heading", { name: "文件", exact: true }),
  ).toBeVisible();
  await expect(
    page.getByRole("button", { name: "生成 STRM", exact: true }),
  ).toHaveCount(0);
  await expect(
    page.getByRole("button", { name: "生成 STRM：Movies" }),
  ).toHaveCount(0);
});

test("settings and transfers share one settings snapshot both ways", async ({
  page,
}) => {
  const state = await installShellRoutes(page, createShellState());
  await page.goto(`${loopback.origin}/next/#/settings`);
  await expect(
    page.getByRole("heading", { name: "设置", exact: true }),
  ).toBeVisible();
  await expect(page.getByLabel("最大同时下载个数")).toHaveValue("3");

  const firstSave = page.waitForRequest(
    (req) => req.url().endsWith("/api/settings") && req.method() === "POST",
  );
  await page.getByLabel("最大同时下载个数").fill("7");
  await page.getByRole("button", { name: "保存配置" }).click();
  expect((await firstSave).postDataJSON()).toEqual({
    max_concurrent_downloads: 7,
  });

  await page.getByRole("link", { name: /^传输与下载任务/ }).click();
  await expect(page.getByRole("heading", { name: "传输任务" })).toBeVisible();
  const concurrency = page.getByLabel("同时下载任务上限");
  await expect(concurrency).toHaveValue("7");

  const secondSave = page.waitForRequest(
    (req) => req.url().endsWith("/api/settings") && req.method() === "POST",
  );
  await concurrency.fill("4");
  await concurrency.press("Enter");
  expect((await secondSave).postDataJSON()).toEqual({
    max_concurrent_downloads: 4,
  });
  await expect(page.getByText("已将同时下载任务上限设为 4 个")).toBeVisible();

  await page.getByRole("link", { name: "设置", exact: true }).click();
  await expect(page.getByLabel("最大同时下载个数")).toHaveValue("4");
  const settingsGets = state.calls.filter(
    (c) => c === "GET /api/settings",
  ).length;
  expect(settingsGets).toBe(1);
  expect(state.settings.max_concurrent_downloads).toBe(4);
});

test("grouped poll backpressure: one request in flight, hidden pause and resume, expiry stops", async ({
  page,
}) => {
  const state = await installShellRoutes(
    page,
    createShellState({ pollDelayMs: 350 }),
  );
  await page.goto(`${loopback.origin}/next/#/logs`);
  await expect(page.getByText("synthetic log row")).toBeVisible();
  await expect
    .poll(() => state.logsRequests, { timeout: 8000 })
    .toBeGreaterThanOrEqual(2);
  await expect
    .poll(() => state.badgeRequests, { timeout: 8000 })
    .toBeGreaterThanOrEqual(1);
  expect(state.maxInFlight).toBe(1);

  // Hidden tab: no further group requests are issued while hidden.
  await page.evaluate(() => {
    Object.defineProperty(document, "hidden", {
      configurable: true,
      get: () => true,
    });
    document.dispatchEvent(new Event("visibilitychange"));
  });
  await page.waitForTimeout(400);
  const hiddenLogs = state.logsRequests;
  const hiddenBadge = state.badgeRequests;
  await page.waitForTimeout(1400);
  expect(state.logsRequests).toBe(hiddenLogs);
  expect(state.badgeRequests).toBe(hiddenBadge);
  expect(state.maxInFlight).toBe(1);

  // Visible again: one immediate pass resumes both group jobs.
  await page.evaluate(() => {
    Object.defineProperty(document, "hidden", {
      configurable: true,
      get: () => false,
    });
    document.dispatchEvent(new Event("visibilitychange"));
  });
  await expect
    .poll(() => state.logsRequests, { timeout: 5000 })
    .toBeGreaterThan(hiddenLogs);

  // Expired Web session closes the private tree and stops all polling.
  state.expireOnNextLogsPoll = true;
  await expect(page.getByLabel("访问密码")).toBeVisible({ timeout: 8000 });
  const afterExpiry = state.logsRequests + state.badgeRequests;
  await page.waitForTimeout(1200);
  expect(state.logsRequests + state.badgeRequests).toBe(afterExpiry);
  expect(state.maxInFlight).toBe(1);
});

test("leaving a polling route aborts late writes and stops the poll", async ({
  page,
}) => {
  const state = await installShellRoutes(
    page,
    createShellState({ pollDelayMs: 1500 }),
  );
  await page.goto(`${loopback.origin}/next/#/logs`);
  await expect.poll(() => state.logsRequests).toBeGreaterThanOrEqual(1);
  await page.getByRole("link", { name: "全部文件", exact: true }).click();
  await expect(
    page.getByRole("heading", { name: "文件", exact: true }),
  ).toBeVisible();
  const logsAtLeave = state.logsRequests;
  await page.waitForTimeout(1200);
  expect(state.logsRequests).toBe(logsAtLeave);
  await expect(page.getByText("synthetic log row")).toHaveCount(0);
});

test("mobile bottom navigation, theme persistence, Escape focus return and viewport overflow", async ({
  page,
}) => {
  test.setTimeout(180000);
  await installShellRoutes(
    page,
    createShellState({ loggedIn: true, pollDelayMs: 0 }),
  );
  await page.setViewportSize({ width: 375, height: 700 });
  await page.goto(`${loopback.origin}/next/#/files`);
  await expect(
    page.getByRole("heading", { name: "文件", exact: true }),
  ).toBeVisible();

  const nav = page.getByRole("navigation", { name: "主导航" });
  const navBox = await nav.boundingBox();
  expect(navBox?.y ?? 0).toBeGreaterThan(400);
  const navLink = page.getByRole("link", { name: "全部文件", exact: true });
  const linkBox = await navLink.boundingBox();
  expect(linkBox?.height ?? 0).toBeGreaterThanOrEqual(44);

  // Theme toggle updates the root attribute and persists across reloads.
  const darkBg = await page.evaluate(
    () => getComputedStyle(document.body).backgroundColor,
  );
  await page.getByRole("button", { name: "切换为日间模式" }).click();
  await expect(page.locator("html")).toHaveAttribute("data-theme", "light");
  const lightBg = await page.evaluate(
    () => getComputedStyle(document.body).backgroundColor,
  );
  expect(lightBg).not.toBe(darkBg);
  await page.reload();
  await expect(page.locator("html")).toHaveAttribute("data-theme", "light");
  await expect(
    page.getByRole("button", { name: "切换为夜间模式" }),
  ).toBeVisible();

  // Escape closes the logout confirmation and restores focus to its trigger.
  await page.getByRole("button", { name: "账号操作" }).click();
  const logout = page.getByRole("button", { name: "退出云账号" });
  await logout.click();
  await expect(
    page.getByRole("dialog", { name: "退出云账号？" }),
  ).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await expect(logout).toBeFocused();

  // Every migrated route fits all six viewports without horizontal overflow
  // and exposes an accessible name on every visible button.
  const routes: Array<[string, RegExp]> = [
    ["files", /文件/],
    ["transfers", /传输任务/],
    ["offline", /云添加任务/],
    ["strm", /STRM 影视库/],
    ["logs", /系统运行日志/],
    ["trash", /回收站/],
    ["settings", /^设置$/],
  ];
  const widths = [320, 375, 430, 768, 1024, 1440];
  for (const width of widths) {
    await page.setViewportSize({ width, height: 900 });
    for (const [route, heading] of routes) {
      await page.goto(`${loopback.origin}/next/#/${route}`);
      await expect(
        page.getByRole("heading", { name: heading }).first(),
      ).toBeVisible();
      const overflow = await page.evaluate(
        () => document.documentElement.scrollWidth - window.innerWidth,
      );
      expect(overflow, `${route}@${width}`).toBeLessThanOrEqual(0);
      const unnamed = await page.evaluate(() => {
        const buttons = Array.from(document.querySelectorAll("button"));
        return buttons
          .filter((b) => {
            const style = getComputedStyle(b);
            return (
              style.display !== "none" &&
              style.visibility !== "hidden" &&
              b.offsetParent !== null
            );
          })
          .filter((b) => {
            const text = (b.textContent ?? "").trim();
            const label = b.getAttribute("aria-label");
            const title = b.getAttribute("title");
            return !text && !label && !title;
          }).length;
      });
      expect(unnamed, `${route}@${width}`).toBe(0);
    }
  }

  // Evidence screenshots for the visual acceptance matrix. The theme is
  // switched through the real header toggle and asserted before every shot.
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto(`${loopback.origin}/next/#/files`);
  await expect(
    page.getByRole("heading", { name: "文件", exact: true }),
  ).toBeVisible();
  if ((await page.locator("html").getAttribute("data-theme")) !== "dark") {
    await page.getByRole("button", { name: "切换为夜间模式" }).click();
  }
  await expect(page.locator("html")).toHaveAttribute("data-theme", "dark");
  for (const [route, heading] of routes) {
    await page.goto(`${loopback.origin}/next/#/${route}`);
    await expect(
      page.getByRole("heading", { name: heading }).first(),
    ).toBeVisible();
    await expect(page.locator("html")).toHaveAttribute("data-theme", "dark");
    await page.screenshot({
      path: `${EVIDENCE_DIR}/screenshots/route-${route}-390-dark.png`,
      fullPage: true,
    });
  }
  await page.goto(`${loopback.origin}/next/#/files`);
  await page.getByRole("button", { name: "切换为日间模式" }).click();
  await expect(page.locator("html")).toHaveAttribute("data-theme", "light");
  await page.setViewportSize({ width: 1440, height: 900 });
  await expect(
    page.getByRole("heading", { name: "文件", exact: true }),
  ).toBeVisible();
  await page.screenshot({
    path: `${EVIDENCE_DIR}/screenshots/route-files-1440-light.png`,
    fullPage: true,
  });
  for (const width of [320, 768, 1024]) {
    await page.setViewportSize({ width, height: 900 });
    await page.goto(`${loopback.origin}/next/#/files`);
    await expect(
      page.getByRole("heading", { name: "文件", exact: true }),
    ).toBeVisible();
    await expect(page.locator("html")).toHaveAttribute("data-theme", "light");
    await page.screenshot({
      path: `${EVIDENCE_DIR}/screenshots/route-files-${width}-light.png`,
      fullPage: true,
    });
  }
});
