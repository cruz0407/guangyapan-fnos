import { test, expect } from "@playwright/test";
import {
  blockExternalOrigins,
  startLoopback,
  type Loopback,
} from "./support/loopback";
import { createShellState, installShellRoutes } from "./support/shell-api";

// Rework regression suite for the independent Astra acceptance findings:
// precheck/session safety, shell-level STRM owner, settings drafts/pagination,
// uploads direction hand-off, account switch/badge, cross-tab identity,
// narrow preview, UI baseline details and compatibility/fallback behaviour.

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

function postPaths(state: { calls: string[] }): string[] {
  return state.calls.filter((call) => call.startsWith("POST "));
}

test("download precheck 401 locks the page and sends zero download writes", async ({
  page,
}) => {
  const state = await installShellRoutes(page, createShellState());
  let downloadPosts = 0;
  await page.route("**/api/fs/check-file?*", (route) =>
    route.fulfill({ status: 401, json: { web_auth_required: true } }),
  );
  await page.route("**/api/download-task", (route) => {
    downloadPosts += 1;
    return route.fulfill({ status: 401, json: { web_auth_required: true } });
  });
  await page.goto(loopback.origin + "/next/#/files");
  await page.getByRole("button", { name: "下载到NAS：a.mp4" }).click();
  await page.getByRole("button", { name: "立即下载到 NAS" }).click();
  await expect(page.getByLabel("访问密码")).toBeVisible();
  await page.waitForTimeout(350);
  expect(downloadPosts).toBe(0);
  expect(
    state.calls.filter((call) => call.startsWith("POST /api/download-task")),
  ).toHaveLength(0);
  expect(
    state.calls.filter((call) => call.startsWith("POST /api/settings")),
  ).toHaveLength(0);
});

test("download precheck 403 stops before POST and retry succeeds after permission returns", async ({
  page,
}) => {
  const state = await installShellRoutes(page, createShellState());
  let denied = true;
  await page.route("**/api/fs/check-file?*", (route) =>
    denied
      ? route.fulfill({ status: 403, json: { error: "无权限" } })
      : route.fulfill({
          json: { exists: false, path: "/x", suggestedName: "a.mp4" },
        }),
  );
  let downloadPosts = 0;
  await page.route("**/api/download-task", (route) => {
    downloadPosts += 1;
    return route.fulfill({ json: { taskId: "synthetic-task" } });
  });
  await page.goto(loopback.origin + "/next/#/files");
  await page.getByRole("button", { name: "下载到NAS：a.mp4" }).click();
  await page.getByRole("button", { name: "立即下载到 NAS" }).click();
  await expect(page.getByRole("alert").first()).toContainText(
    "检查目标文件失败",
  );
  expect(downloadPosts).toBe(0);
  expect(await page.locator("body").innerText()).not.toContain(
    "已成功添加到本地 NAS 下载队列",
  );
  denied = false;
  await page.getByRole("button", { name: "立即下载到 NAS" }).click();
  await expect(page.getByText("已成功添加到本地 NAS 下载队列")).toBeVisible();
  expect(downloadPosts).toBe(1);
  expect(
    state.calls.filter((call) => call.startsWith("POST /api/settings")),
  ).toHaveLength(0);
});

test("STRM running keeps its single owner polling off-page and stops on terminal", async ({
  page,
}) => {
  const state = await installShellRoutes(
    page,
    createShellState({ strmEnabled: true, strmRunning: true }),
  );
  await page.goto(loopback.origin + "/next/#/strm");
  await expect(page.getByText("正在同步中...").first()).toBeVisible();
  await expect
    .poll(() => state.strmConfigRequests, { timeout: 5000 })
    .toBeGreaterThanOrEqual(2);
  const beforeLeave = state.strmConfigRequests;
  await page.getByRole("link", { name: "系统运行日志", exact: true }).click();
  await expect(page.getByText("synthetic log row")).toBeVisible();
  await expect
    .poll(() => state.strmConfigRequests, { timeout: 5000 })
    .toBeGreaterThan(beforeLeave);
  // Terminal payload on the next poll stops the off-page owner.
  state.strmRunning = false;
  await expect
    .poll(() => state.strmConfigRequests, { timeout: 5000 })
    .toBeGreaterThan(beforeLeave + 1);
  const afterTerminal = state.strmConfigRequests;
  await page.waitForTimeout(2200);
  expect(state.strmConfigRequests).toBe(afterTerminal);

  // Manual refresh after returning uses the group-triggered owner.
  await page
    .getByRole("link", { name: "STRM 影视库与 302 播放网关", exact: true })
    .click();
  await expect(page.getByText("就绪").first()).toBeVisible();
  const beforeManual = state.strmConfigRequests;
  await page.getByRole("button", { name: /清空直链缓存/ }).click();
  await expect
    .poll(() => state.strmConfigRequests, { timeout: 5000 })
    .toBeGreaterThan(beforeManual);
});

test("STRM already terminal off-page does not keep the owner alive", async ({
  page,
}) => {
  const state = await installShellRoutes(
    page,
    createShellState({ strmEnabled: true, strmRunning: false }),
  );
  await page.goto(loopback.origin + "/next/#/strm");
  await expect(
    page.getByRole("heading", { name: /STRM 影视库/ }),
  ).toBeVisible();
  await expect.poll(() => state.strmConfigRequests).toBeGreaterThanOrEqual(1);
  await page.getByRole("link", { name: "系统运行日志", exact: true }).click();
  await expect(page.getByText("synthetic log row")).toBeVisible();
  const afterLeave = state.strmConfigRequests;
  await page.waitForTimeout(2200);
  expect(state.strmConfigRequests).toBe(afterLeave);
});

test("settings preserves other-section draft and syncs page size back to files", async ({
  page,
}) => {
  const state = await installShellRoutes(page, createShellState());
  await page.goto(loopback.origin + "/next/#/files");
  await expect(page.getByLabel("自定义每页显示条数")).toHaveValue("20");
  await page.getByRole("link", { name: "设置", exact: true }).click();
  await expect(
    page.getByRole("heading", { name: "设置", exact: true }),
  ).toBeVisible();
  await page.getByLabel("下载限速 KB/s").fill("357");
  await page.getByLabel("文件列表每页显示数量").fill("33");
  const saveRequest = page.waitForRequest(
    (req) => req.url().endsWith("/api/settings") && req.method() === "POST",
  );
  await page.getByRole("button", { name: "保存配置" }).click();
  expect((await saveRequest).postDataJSON()).toEqual({ file_page_size: 33 });
  await expect(page.getByLabel("下载限速 KB/s")).toHaveValue("357");
  await page.getByRole("link", { name: "全部文件", exact: true }).click();
  await expect(page.getByTitle("a.mp4")).toBeVisible();
  await expect(page.getByLabel("自定义每页显示条数")).toHaveValue("33");
  expect(state.settings.file_page_size).toBe(33);
});

test("upload background run opens the uploads tab and never polls downloads", async ({
  page,
}) => {
  const state = await installShellRoutes(page, createShellState());
  await page.route("**/api/upload", async (route) => {
    await new Promise((resolve) => setTimeout(resolve, 1500));
    await route
      .fulfill({ json: { uploadId: "synthetic-upload" } })
      .catch(() => {});
  });
  await page.goto(loopback.origin + "/next/#/files");
  await page.getByRole("button", { name: "上传", exact: true }).click();
  await page.getByRole("menuitem", { name: /上传文件$/ }).click();
  await page.getByRole("button", { name: /本机电脑文件/ }).click();
  await page.getByLabel("选择本机文件").setInputFiles({
    name: "fixture.txt",
    mimeType: "text/plain",
    buffer: Buffer.from("safe"),
  });
  await page.getByRole("button", { name: "开始上传", exact: true }).click();
  await page.getByRole("button", { name: /后台运行/ }).click();
  await expect(page).toHaveURL(/#\/transfers$/);
  await expect(page.getByRole("button", { name: /网盘上传/ })).toHaveAttribute(
    "aria-pressed",
    "true",
  );
  await page.waitForTimeout(350);
  expect(state.downloadsRequests).toBe(0);
});

test("folder upload background run also opens the uploads tab without downloads", async ({
  page,
}) => {
  const state = await installShellRoutes(page, createShellState());
  await page.route("**/api/upload/folder", async (route) => {
    await new Promise((resolve) => setTimeout(resolve, 1500));
    await route
      .fulfill({ json: { uploadId: "synthetic-folder-upload" } })
      .catch(() => {});
  });
  await page.goto(loopback.origin + "/next/#/files");
  await page.getByRole("button", { name: "上传", exact: true }).click();
  await page.getByRole("menuitem", { name: /上传文件夹$/ }).click();
  const dialog = page.getByRole("dialog", { name: "上传文件夹到光鸭网盘" });
  await dialog.getByLabel("NAS 文件夹路径").fill("/vol1/1000/folder");
  await dialog.getByRole("button", { name: "开始上传文件夹" }).click();
  await dialog.getByRole("button", { name: /后台运行/ }).click();
  await expect(page).toHaveURL(/#\/transfers$/);
  await expect(page.getByRole("button", { name: /网盘上传/ })).toHaveAttribute(
    "aria-pressed",
    "true",
  );
  await page.waitForTimeout(350);
  expect(state.downloadsRequests).toBe(0);
});

test("account menu offers switch/re-login without forcing logout, settings too", async ({
  page,
}) => {
  const state = await installShellRoutes(page, createShellState());
  await page.goto(loopback.origin + "/next/#/files");
  await expect(page.getByTitle("a.mp4")).toBeVisible();
  await page.locator("#userCardBox").hover();
  const switcher = page.getByRole("button", { name: "切换/重新登录" }).first();
  await expect(switcher).toBeVisible();
  await switcher.click();
  const login = page.getByRole("dialog", { name: "光鸭网盘 · 账号登录" });
  await expect(login).toBeVisible();
  expect(
    state.calls.filter((call) => call.startsWith("POST /api/auth/logout")),
  ).toHaveLength(0);
  await page.keyboard.press("Escape");
  await expect(login).toHaveCount(0);
  await page.getByRole("link", { name: "设置", exact: true }).click();
  await expect(
    page.getByRole("heading", { name: "NAS 落地下载目录与并发控制" }),
  ).toBeVisible();
  // Settings keeps its own visible switch/re-login control; hovering the
  // header capsule reveals the legacy account menu control as well.
  await expect
    .poll(() => page.getByRole("button", { name: "切换/重新登录" }).count())
    .toBeGreaterThanOrEqual(1);
  await page.locator("#userCardBox").hover();
  await expect
    .poll(() => page.getByRole("button", { name: "切换/重新登录" }).count())
    .toBeGreaterThanOrEqual(2);
});

test("navigation shows an accessible active-task badge from existing summary data", async ({
  page,
}) => {
  const state = await installShellRoutes(page, createShellState());
  for (const width of [375, 1440]) {
    await page.setViewportSize({ width, height: 900 });
    await page.goto(loopback.origin + "/next/#/files");
    const link = page.getByRole("link", {
      name: /^传输与下载任务，1 个进行中任务$/,
    });
    await expect(link).toBeVisible();
    await expect(link.locator("span[aria-hidden='true']")).toHaveText("1");
  }
  await expect.poll(() => state.badgeRequests).toBeGreaterThanOrEqual(1);
  // No second badge clock: summary is polled only by the existing badge owner.
  const before = state.badgeRequests;
  await page.waitForTimeout(300);
  expect(state.badgeRequests).toBeLessThanOrEqual(before + 1);
});

test("cross-tab cloud logout clears the other tab private DOM and rechecks identity", async ({
  page,
}) => {
  const context = page.context();
  const other = await context.newPage();
  const secondExternal: string[] = [];
  try {
    await blockExternalOrigins(other, () => loopback.origin, secondExternal);
    const state = await installShellRoutes(page, createShellState());
    await installShellRoutes(other, state);
    await page.goto(loopback.origin + "/next/#/files");
    await other.goto(loopback.origin + "/next/#/files");
    await expect(page.getByTitle("a.mp4")).toBeVisible();
    await expect(other.getByTitle("a.mp4")).toBeVisible();
    await other.evaluate(() => {
      (window as unknown as { __noReload?: string }).__noReload = "alive";
    });
    const userChecksBefore = state.calls.filter(
      (call) => call === "GET /api/user",
    ).length;
    await page.locator("#userCardBox").hover();
    await page.getByRole("button", { name: "退出云账号" }).click();
    await page
      .getByRole("dialog", { name: "退出云账号？" })
      .getByRole("button", { name: "确认退出" })
      .click();
    // Legacy confirmLogout re-opens the login dialog after a successful logout.
    await expect(
      page.getByRole("dialog", { name: "光鸭网盘 · 账号登录" }),
    ).toBeVisible();
    await page.keyboard.press("Escape");
    await expect(page.getByRole("dialog")).toHaveCount(0);
    await page.locator("#userCardBox").hover();
    await expect(
      page.getByRole("banner").getByRole("button", { name: "登录云账号" }),
    ).toBeVisible();
    await expect(other.getByTitle("a.mp4")).toHaveCount(0);
    await expect(other.getByRole("button", { name: "退出云账号" })).toHaveCount(
      0,
    );
    await other.locator("#userCardBox").hover();
    await expect(
      other.getByRole("banner").getByRole("button", { name: "登录云账号" }),
    ).toBeVisible();
    expect(
      await other.evaluate(
        () => (window as unknown as { __noReload?: string }).__noReload,
      ),
    ).toBe("alive");
    expect(
      state.calls.filter((call) => call === "GET /api/user").length,
    ).toBeGreaterThan(userChecksBefore);
    expect(secondExternal).toEqual([]);
  } finally {
    await other.close();
  }
});

test("cross-tab Web session storage changes revalidate without reloading or losing drafts", async ({
  page,
}) => {
  const context = page.context();
  const other = await context.newPage();
  try {
    await blockExternalOrigins(other, () => loopback.origin, []);
    const state = await installShellRoutes(
      page,
      createShellState({ webPasswordEnabled: true }),
    );
    await installShellRoutes(other, state);
    await page.goto(loopback.origin + "/next/#/files");
    await expect(page.getByTitle("a.mp4")).toBeVisible();
    await other.goto(loopback.origin + "/next/#/files");
    await expect(other.getByTitle("a.mp4")).toBeVisible();
    await page.bringToFront();
    await page.getByLabel("自定义每页显示条数").fill("77");
    await page.evaluate(() => {
      (window as unknown as { __marker?: string }).__marker = "no-reload";
    });
    const statusBefore = state.calls.filter(
      (call) => call === "GET /api/web-auth/status",
    ).length;
    await other.evaluate(() => localStorage.setItem("gyp_web_session", "next"));
    await expect
      .poll(
        () =>
          state.calls.filter((call) => call === "GET /api/web-auth/status")
            .length,
      )
      .toBeGreaterThan(statusBefore);
    await expect(page.getByTitle("a.mp4")).toBeVisible();
    await expect(page.getByLabel("自定义每页显示条数")).toHaveValue("77");
    expect(
      await page.evaluate(
        () => (window as unknown as { __marker?: string }).__marker,
      ),
    ).toBe("no-reload");
    // Removing the session in the other tab locks this tab after revalidation.
    state.webAuthenticated = false;
    await other.evaluate(() => localStorage.removeItem("gyp_web_session"));
    await expect(page.getByLabel("访问密码", { exact: true })).toBeVisible();
    expect(
      await page.evaluate(
        () => (window as unknown as { __marker?: string }).__marker,
      ),
    ).toBe("no-reload");
  } finally {
    await other.close();
  }
});

test("text preview escapes long unbroken content without narrow-screen overflow", async ({
  page,
}) => {
  await installShellRoutes(page, createShellState());
  await page.route("**/api/files/text", (route) =>
    route.fulfill({
      json: {
        name: "notes.txt",
        bytes: 600,
        content_trust: "untrusted",
        content: `<script>synthetic</script>${"x".repeat(600)}`,
      },
    }),
  );
  await page.setViewportSize({ width: 375, height: 800 });
  await page.goto(loopback.origin + "/next/#/files");
  await page.getByRole("button", { name: "更多操作：notes.txt" }).click();
  const trigger = page.getByRole("button", { name: "预览文本：notes.txt" });
  await trigger.click();
  const dialog = page.locator('[role="dialog"]').first();
  await expect(dialog.locator("pre")).toBeVisible();
  const dims = await dialog.evaluate((el) => {
    const pre = el.querySelector("pre");
    const style = pre ? getComputedStyle(pre) : null;
    return {
      clientWidth: el.clientWidth,
      scrollWidth: el.scrollWidth,
      whiteSpace: style?.whiteSpace,
      modalRadius: getComputedStyle(el).borderRadius,
      bodyPadding: getComputedStyle(el.querySelector("#textPreviewBody")!)
        .paddingInline,
      previewRadius: style?.borderRadius,
      previewPadding: style?.paddingInline,
      scriptCount: el.querySelectorAll("script").length,
    };
  });
  expect(dims.scrollWidth).toBeLessThanOrEqual(dims.clientWidth + 1);
  expect(dims.whiteSpace).toBe("pre-wrap");
  expect(dims.modalRadius).toBe("22px");
  expect(dims.bodyPadding).toBe("16px");
  expect(dims.previewRadius).toBe("8px");
  expect(dims.previewPadding).toBe("12px");
  expect(dims.scriptCount).toBe(0);
  await expect(dialog).toContainText("<script>synthetic</script>");
  await page.keyboard.press("Escape");
  await expect(dialog).toHaveCount(0);
  await expect(trigger).toBeFocused();
});

test("files UI baseline: 320 toolbar/rows, touch 44px, icons, colors and desktop layout", async ({
  page,
}) => {
  await installShellRoutes(page, createShellState());
  await page.setViewportSize({ width: 375, height: 812 });
  await page.goto(loopback.origin + "/next/#/files");
  await expect(page.getByTitle("a.mp4")).toBeVisible();
  const heights = await page.evaluate(() => {
    const pick = (selector: string) =>
      Array.from(document.querySelectorAll<HTMLElement>(selector))
        .filter((el) => el.offsetParent !== null)
        .map((el) => el.getBoundingClientRect().height);
    return {
      categories: pick("[role=tab]"),
      stats: pick("button"),
      pagination: pick(
        "[aria-label='分页'] button, [aria-label='分页'] select, [aria-label='分页'] input",
      ),
    };
  });
  expect(Math.min(...heights.categories)).toBeGreaterThanOrEqual(44);
  expect(Math.min(...heights.pagination)).toBeGreaterThanOrEqual(44);
  expect(heights.stats.filter((height) => height > 0).length).toBeGreaterThan(
    0,
  );
  // Legacy category active state: raised card chip with brand ink and weight.
  const activeTab = page.getByRole("tab", { name: "全部", exact: true });
  const activeStyle = await activeTab.evaluate((el) => {
    const style = getComputedStyle(el);
    return {
      weight: style.fontWeight,
      background: style.backgroundColor,
      underline: style.boxShadow,
    };
  });
  const idleStyle = await page
    .getByRole("tab", { name: "最近", exact: true })
    .evaluate((el) => getComputedStyle(el).backgroundColor);
  expect(activeStyle.weight).toBe("600");
  expect(activeStyle.underline).toContain(
    "rgb(255, 104, 0) 0px -2px 0px 0px inset",
  );
  expect(activeStyle.background).not.toBe(idleStyle);
  // Row action glyphs are the legacy 16px same-stroke SVGs and the row
  // download command keeps the legacy primary accent treatment. Mobile rows
  // reveal their actions through the legacy ••• toggle first.
  await page.getByRole("button", { name: "更多操作：a.mp4" }).click();
  const action = page.getByRole("button", { name: "下载到NAS：a.mp4" });
  const actionSvg = action.locator("svg");
  await expect(actionSvg).toHaveAttribute("viewBox", "0 0 24 24");
  const svgBox = await actionSvg.evaluate((el) => el.getBoundingClientRect());
  expect(Math.round(svgBox.width)).toBe(16);
  expect(
    await action.evaluate((el) => el.className.includes("btn-primary")),
  ).toBe(true);
  const folderColor = await page
    .locator("svg.folder-icon")
    .first()
    .evaluate((el) => getComputedStyle(el).color);
  expect(folderColor).toBe("rgb(255, 200, 61)");
  await page.getByRole("button", { name: "切换为日间模式" }).click();
  await expect(page.locator("html")).toHaveAttribute("data-theme", "light");
  const lightFolderColor = await page
    .locator("svg.folder-icon")
    .first()
    .evaluate((el) => getComputedStyle(el).color);
  expect(lightFolderColor).toBe("rgb(217, 148, 0)");
  await page.getByRole("button", { name: "缩略图视图" }).click();
  const gap = await page
    .locator("#fileGridContainer")
    .evaluate((el) => getComputedStyle(el).columnGap);
  expect(gap).toBe("8px");
  await page.getByRole("button", { name: "列表视图" }).click();

  // 320 width: common toolbar actions fit two rows and names have room.
  await page.setViewportSize({ width: 320, height: 800 });
  const toolbarTops = async (names: RegExp[]) => {
    const tops: number[] = [];
    for (const name of names) {
      const button = page.getByRole("button", { name }).first();
      const box = await button.boundingBox();
      if (box) tops.push(Math.round(box.y));
    }
    return [...new Set(tops)];
  };
  const unselectedTops = await toolbarTops([
    /^上传$/,
    /^新建文件夹$/,
    /云添加/,
    /^批量下载$/,
    /转存分享/,
  ]);
  expect(unselectedTops.length).toBeLessThanOrEqual(2);
  const nameWidth = await page
    .getByTitle("a.mp4")
    .evaluate((el) => el.getBoundingClientRect().width);
  expect(nameWidth).toBeGreaterThan(100);
  // Mobile rows collapse the actions behind the legacy ••• toggle; the already
  // expanded row keeps every command within two visual rows.
  const rowTops = await page.evaluate(() => {
    const nameSpan = document.querySelector<HTMLElement>("[title='a.mp4']");
    const row = nameSpan?.closest("tr");
    const buttons = row
      ? Array.from(
          row.querySelectorAll<HTMLElement>(".actions-cell button"),
        ).filter((el) => el.offsetParent !== null)
      : [];
    return [
      ...new Set(buttons.map((el) => Math.round(el.getBoundingClientRect().y))),
    ];
  });
  expect(rowTops.length).toBeGreaterThan(0);
  expect(rowTops.length).toBeLessThanOrEqual(2);
  await page.getByRole("checkbox", { name: "选择 a.mp4" }).check();
  const selectedXs: number[] = [];
  for (const name of [
    /^上传$/,
    /^新建文件夹$/,
    /云添加/,
    /批量下载 \(1\)/,
    /转存分享/,
  ]) {
    const box = await page.getByRole("button", { name }).first().boundingBox();
    if (box) selectedXs.push(Math.round(box.x));
  }
  expect(new Set(selectedXs).size).toBe(2);

  // Desktop 1440: size shown once and default row commands stay on one line.
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto(loopback.origin + "/next/#/files");
  await expect(page.getByTitle("a.mp4")).toBeVisible();
  const visibleSizes = await page.evaluate(
    () =>
      Array.from(document.querySelectorAll("*")).filter(
        (el) =>
          el.children.length === 0 &&
          el.textContent?.trim() === "1.00 KB" &&
          (el as HTMLElement).offsetParent !== null,
      ).length,
  );
  expect(visibleSizes).toBe(1);
  const desktopRowTops = await page.evaluate(() => {
    const row = Array.from(document.querySelectorAll("tbody tr")).find((item) =>
      item.querySelector("[title='a.mp4']"),
    );
    const buttons = row
      ? Array.from(row.querySelectorAll<HTMLElement>(".actions-cell button"))
      : [];
    return [
      ...new Set(
        buttons
          .filter((el) => el.offsetParent !== null)
          .map((el) => Math.round(el.getBoundingClientRect().y)),
      ),
    ];
  });
  expect(desktopRowTops.length).toBe(1);
});

test("compat: missing AbortSignal.any still verifies and loads the shell", async ({
  page,
}) => {
  await installShellRoutes(page, createShellState());
  await page.addInitScript(() => {
    Object.defineProperty(AbortSignal, "any", { value: undefined });
    Object.defineProperty(AbortSignal.prototype, "throwIfAborted", {
      value: undefined,
    });
  });
  await page.goto(loopback.origin + "/next/");
  await expect(
    page.getByRole("heading", { name: "文件", exact: true }),
  ).toBeVisible();
  await expect(page.getByTitle("a.mp4")).toBeVisible();
  await expect(page.getByText("无法验证访问权限")).toHaveCount(0);
});

test("missing lazy chunk falls back to /legacy/ without auto reload or writes", async ({
  page,
}) => {
  const state = await installShellRoutes(page, createShellState());
  await page.goto(loopback.origin + "/next/#/files");
  await expect(page.getByTitle("a.mp4")).toBeVisible();
  await page.evaluate(() => {
    (window as unknown as { __marker?: string }).__marker = "no-reload";
  });
  await page.route("**/ui-v2/assets/Page-*.min.js", (route) =>
    route.fulfill({ status: 404, body: "missing" }),
  );
  await page.getByRole("link", { name: "系统运行日志", exact: true }).click();
  await expect(page.getByRole("alert")).toContainText("页面资源加载失败");
  const fallback = page.getByRole("link", { name: "进入旧版入口" });
  await expect(fallback).toHaveAttribute("href", "/legacy/");
  await expect(
    page.getByRole("button", { name: "重新加载页面" }),
  ).toBeVisible();
  await page.waitForTimeout(500);
  expect(
    await page.evaluate(
      () => (window as unknown as { __marker?: string }).__marker,
    ),
  ).toBe("no-reload");
  expect(postPaths(state)).toEqual([]);
});

test("manual log refresh runs through the shared poll group without overlap", async ({
  page,
}) => {
  const state = await installShellRoutes(
    page,
    createShellState({ pollDelayMs: 300 }),
  );
  await page.goto(loopback.origin + "/next/#/logs");
  await expect(page.getByText("synthetic log row")).toBeVisible();
  const before = state.logsRequests;
  await page.getByRole("button", { name: /🔄 刷新/ }).click();
  await expect
    .poll(() => state.logsRequests, { timeout: 5000 })
    .toBeGreaterThan(before);
  await page.waitForTimeout(800);
  expect(state.maxInFlight).toBe(1);
});
