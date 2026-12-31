import { test, expect, type Route } from "@playwright/test";
import {
  blockExternalOrigins,
  startLoopback,
  type Loopback,
} from "./support/loopback";
import { createShellState, installShellRoutes } from "./support/shell-api";

// Second-round rework regressions for Astra rereview P1/P2:
// - cross-tab Web token revocation while the status endpoint is unreachable
// - legacy `/legacy/` page cloud logout/switch notification to the new shell
// - AbortSignal.any fallback listener cleanup under polling
// - narrow viewport duplicate size cell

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

async function setupTwoTabs(
  page: import("@playwright/test").Page,
  state: ReturnType<typeof createShellState>,
) {
  const other = await page.context().newPage();
  await blockExternalOrigins(other, () => loopback.origin, []);
  await installShellRoutes(other, state);
  await other.goto(loopback.origin + "/next/#/files");
  await expect(other.getByTitle("a.mp4")).toBeVisible();
  await other.evaluate(() =>
    localStorage.setItem("gyp_web_session", "fixture"),
  );
  await installShellRoutes(page, state);
  await page.goto(loopback.origin + "/next/#/files");
  await expect(page.getByTitle("a.mp4")).toBeVisible();
  return other;
}

test("P1: cross-tab Web token removal with status offline hides private DOM and locks", async ({
  page,
}) => {
  const state = createShellState({ webPasswordEnabled: true });
  const other = await setupTwoTabs(page, state);
  try {
    let attempts = 0;
    await page.route("**/api/web-auth/status", (route) => {
      attempts += 1;
      return route.abort();
    });
    state.webAuthenticated = false;
    await other.evaluate(() => localStorage.removeItem("gyp_web_session"));
    await expect(page.getByLabel("访问密码", { exact: true })).toBeVisible({
      timeout: 3000,
    });
    await expect(page.getByTitle("a.mp4")).toHaveCount(0);
    expect(attempts).toBeGreaterThanOrEqual(1);
    // Retry keeps the locked state while the server still rejects the session.
    const retry = page.getByRole("button", { name: "重新验证访问权限" });
    await expect(retry).toBeVisible();
    await retry.click();
    // Still offline: data stays hidden behind a retry screen or the lock.
    await expect(page.getByTitle("a.mp4")).toHaveCount(0);
    await expect(
      page.getByRole("button", { name: /^(重试|重新验证访问权限)$/ }).first(),
    ).toBeVisible();
    // Once the server answers again with an unauthenticated session, the
    // retry lands on the Web lock (never on the old private tree).
    await page.unroute("**/api/web-auth/status");
    await page
      .getByRole("button", { name: /^(重试|重新验证访问权限)$/ })
      .first()
      .click();
    await expect(page.getByLabel("访问密码", { exact: true })).toBeVisible({
      timeout: 5000,
    });
    await expect(page.getByTitle("a.mp4")).toHaveCount(0);
  } finally {
    await other.close();
  }
});

test("P1: cross-tab revocation during a pending download precheck sends zero writes", async ({
  page,
}) => {
  const state = createShellState({ webPasswordEnabled: true });
  const other = await setupTwoTabs(page, state);
  let resolveCheck: (() => void) | undefined;
  const pending = new Promise<void>((resolve) => {
    resolveCheck = resolve;
  });
  let markCheckStarted: (() => void) | undefined;
  const checkStarted = new Promise<void>((resolve) => {
    markCheckStarted = resolve;
  });
  let downloadPosts = 0;
  try {
    await page.route("**/api/fs/check-file?*", async (route) => {
      markCheckStarted?.();
      await pending;
      await route
        .fulfill({
          json: { exists: false, path: "/d/a.mp4", suggestedName: "a.mp4" },
        })
        .catch(() => {});
    });
    await page.route("**/api/download-task", (route) => {
      downloadPosts += 1;
      return route.fulfill({ json: { taskId: "should-not-happen" } });
    });
    await page.getByRole("button", { name: "下载到NAS：a.mp4" }).click();
    await page.getByRole("button", { name: "立即下载到 NAS" }).click();
    await checkStarted;
    state.webAuthenticated = false;
    await other.evaluate(() => localStorage.removeItem("gyp_web_session"));
    await expect(page.getByLabel("访问密码", { exact: true })).toBeVisible({
      timeout: 3000,
    });
    resolveCheck?.();
    await page.waitForTimeout(400);
    expect(downloadPosts).toBe(0);
    expect(
      state.calls.filter((call) => call.startsWith("POST /api/download-task")),
    ).toHaveLength(0);
  } finally {
    await other.close();
  }
});

test("P1: stale rotation response cannot override a newer revocation (out of order)", async ({
  page,
}) => {
  const state = createShellState({ webPasswordEnabled: true });
  const other = await setupTwoTabs(page, state);
  let held: Route | undefined;
  try {
    await page.route("**/api/web-auth/status", async (route) => {
      if (!held) {
        held = route;
        return;
      }
      return route.abort();
    });
    // Non-empty rotation triggers a status revalidation that we hold.
    await other.evaluate(() =>
      localStorage.setItem("gyp_web_session", "rot-2"),
    );
    await expect.poll(() => held !== undefined).toBe(true);
    // Newer revocation happens before the rotation response arrives.
    state.webAuthenticated = false;
    await other.evaluate(() => localStorage.removeItem("gyp_web_session"));
    await expect(page.getByLabel("访问密码", { exact: true })).toBeVisible({
      timeout: 3000,
    });
    // Deliver the stale authenticated rotation response; it must be ignored.
    state.webAuthenticated = true;
    await held?.fulfill({
      json: { enabled: true, authenticated: true },
    });
    await page.waitForTimeout(500);
    await expect(page.getByLabel("访问密码", { exact: true })).toBeVisible();
    await expect(page.getByTitle("a.mp4")).toHaveCount(0);
  } finally {
    await other.close();
  }
});

test("P1: malformed revocation revalidation stays locked and retry recovers fresh tree", async ({
  page,
}) => {
  const state = createShellState({ webPasswordEnabled: true });
  const other = await setupTwoTabs(page, state);
  let mode: "malformed" | "valid" = "malformed";
  try {
    await page.route("**/api/web-auth/status", (route) =>
      mode === "malformed"
        ? route.fulfill({ json: { unexpected: true } })
        : route.fulfill({ json: { enabled: true, authenticated: true } }),
    );
    await other.evaluate(() => localStorage.removeItem("gyp_web_session"));
    await expect(page.getByLabel("访问密码", { exact: true })).toBeVisible({
      timeout: 3000,
    });
    await expect(page.getByText(/访问权限/).first()).toBeVisible();
    await expect(page.getByTitle("a.mp4")).toHaveCount(0);
    mode = "valid";
    await page.getByRole("button", { name: "重新验证访问权限" }).click();
    await expect(page.getByTitle("a.mp4")).toBeVisible({ timeout: 5000 });
    await expect(page.getByLabel("访问密码", { exact: true })).toHaveCount(0);
  } finally {
    await other.close();
  }
});

test("P1: non-empty Web token rotation preserves drafts and in-flight tree", async ({
  page,
}) => {
  const state = createShellState({ webPasswordEnabled: true });
  const other = await setupTwoTabs(page, state);
  try {
    await page.getByLabel("自定义每页显示条数").fill("77");
    await page.evaluate(() => {
      (window as unknown as { __rotationMarker?: string }).__rotationMarker =
        "alive";
    });
    const before = state.calls.filter(
      (call) => call === "GET /api/web-auth/status",
    ).length;
    await other.evaluate(() =>
      localStorage.setItem("gyp_web_session", "rot-3"),
    );
    await expect
      .poll(
        () =>
          state.calls.filter((call) => call === "GET /api/web-auth/status")
            .length,
      )
      .toBeGreaterThan(before);
    await expect(page.getByTitle("a.mp4")).toBeVisible();
    await expect(page.getByLabel("自定义每页显示条数")).toHaveValue("77");
    expect(
      await page.evaluate(
        () =>
          (window as unknown as { __rotationMarker?: string }).__rotationMarker,
      ),
    ).toBe("alive");
  } finally {
    await other.close();
  }
});

test("P1: non-empty Web token rotation keeps an in-flight browser upload alive", async ({
  page,
}) => {
  const state = createShellState({ webPasswordEnabled: true });
  const other = await setupTwoTabs(page, state);
  let markUploadStarted: (() => void) | undefined;
  const uploadStarted = new Promise<void>((resolve) => {
    markUploadStarted = resolve;
  });
  let releaseUpload: (() => void) | undefined;
  const holdUpload = new Promise<void>((resolve) => {
    releaseUpload = resolve;
  });
  try {
    await page.route("**/api/upload", async (route) => {
      markUploadStarted?.();
      await holdUpload;
      await route
        .fulfill({ json: { uploadId: "rotation-upload" } })
        .catch(() => {});
    });
    await page.route("**/api/upload/status**", (route) =>
      route.fulfill({ json: { status: "completed", percent: 100 } }),
    );
    await page.getByRole("button", { name: "上传", exact: true }).click();
    await page.getByRole("menuitem", { name: /上传文件$/ }).click();
    await page.getByRole("button", { name: /本机电脑文件/ }).click();
    await page.getByLabel("选择本机文件").setInputFiles({
      name: "rot.txt",
      mimeType: "text/plain",
      buffer: Buffer.from("rotation"),
    });
    await page.getByRole("button", { name: "开始上传", exact: true }).click();
    await uploadStarted;
    await other.evaluate(() =>
      localStorage.setItem("gyp_web_session", "rot-upload-token"),
    );
    await page.waitForTimeout(300);
    // The rotation is non-destructive: the upload job stays active.
    await expect(page.getByRole("button", { name: /后台运行/ })).toBeVisible();
    releaseUpload?.();
    await expect(
      page.getByText(/实体文件上传成功|上传成功/).first(),
    ).toBeVisible({ timeout: 5000 });
  } finally {
    await other.close();
  }
});

test("P1: legacy /legacy/ cloud logout clears the new tab without matching Web lock", async ({
  page,
}) => {
  const state = createShellState({ webPasswordEnabled: false });
  const other = await setupTwoTabs(page, state);
  try {
    await other.goto(loopback.origin + "/legacy/");
    other.on("dialog", (dialog) => void dialog.accept());
    await other.evaluate(() => {
      const logout = (window as unknown as { confirmLogout?: () => void })
        .confirmLogout;
      if (typeof logout !== "function")
        throw new Error("legacy logout missing");
      logout();
    });
    await expect.poll(() => state.loggedIn, { timeout: 4000 }).toBe(false);
    await page.bringToFront();
    await expect(page.getByTitle("a.mp4")).toHaveCount(0, { timeout: 3500 });
    await expect(
      page.getByRole("banner").getByRole("button", { name: "退出云账号" }),
    ).toHaveCount(0);
    await page.locator("#userCardBox").hover();
    await expect(
      page.getByRole("banner").getByRole("button", { name: "登录云账号" }),
    ).toBeVisible();
    // Cloud logout must never switch the Web access session to locked.
    await expect(page.getByLabel("访问密码", { exact: true })).toHaveCount(0);
    expect(state.webAuthenticated).toBe(true);
  } finally {
    await other.close();
  }
});

test("P1: legacy account switch is detected and new identity replaces old rows", async ({
  page,
}) => {
  const state = createShellState();
  const other = await setupTwoTabs(page, state);
  try {
    await other.goto(loopback.origin + "/legacy/");
    // Simulate the old page switching the cloud account on the shared server.
    state.accountName = "切换后的账号";
    state.files = {
      list: [
        {
          fileId: "f-new",
          fileName: "new-account.mkv",
          resType: 1,
          fileSize: 2048,
        },
      ],
      total: 1,
    };
    await page.bringToFront();
    await expect(page.getByTitle("new-account.mkv")).toBeVisible({
      timeout: 4000,
    });
    await expect(page.getByTitle("a.mp4")).toHaveCount(0);
    await expect(
      page.getByRole("banner").getByText("切换后的账号").first(),
    ).toBeVisible();
  } finally {
    await other.close();
  }
});

test("P1: identity revalidation failure hides previous identity and retry recovers", async ({
  page,
}) => {
  const state = createShellState();
  await installShellRoutes(page, state);
  await page.goto(loopback.origin + "/next/#/files");
  await expect(page.getByTitle("a.mp4")).toBeVisible();
  await page.getByLabel("自定义每页显示条数").fill("77");
  await page.evaluate(() => {
    (window as unknown as { __draftMarker?: string }).__draftMarker = "alive";
  });
  await page.route("**/api/user", (route) => route.abort());
  // Trigger a visible focus revalidation.
  await page.evaluate(() => {
    window.dispatchEvent(new Event("focus"));
  });
  await expect(page.getByRole("alert")).toContainText("账号身份复核失败", {
    timeout: 4000,
  });
  await expect(page.getByTitle("a.mp4")).toHaveCount(0);
  await expect(
    page.getByRole("button", { name: "重试身份验证" }),
  ).toBeVisible();
  // Normal browser focus is not a reload; the marker still proves SPA.
  expect(
    await page.evaluate(
      () => (window as unknown as { __draftMarker?: string }).__draftMarker,
    ),
  ).toBe("alive");
  await page.unroute("**/api/user");
  await page.getByRole("button", { name: "重试身份验证" }).click();
  await expect(page.getByTitle("a.mp4")).toBeVisible({ timeout: 5000 });
});

test("P1: periodic visible revalidation keeps drafts when identity is unchanged", async ({
  page,
}) => {
  const state = createShellState();
  await installShellRoutes(page, state);
  await page.goto(loopback.origin + "/next/#/files");
  await expect(page.getByTitle("a.mp4")).toBeVisible();
  await page.getByLabel("自定义每页显示条数").fill("77");
  await page.evaluate(() => {
    (window as unknown as { __sameMarker?: string }).__sameMarker = "alive";
  });
  const before = state.calls.filter((call) => call === "GET /api/user").length;
  await page.evaluate(() => {
    window.dispatchEvent(new Event("focus"));
  });
  await expect
    .poll(() => state.calls.filter((call) => call === "GET /api/user").length, {
      timeout: 4000,
    })
    .toBeGreaterThan(before);
  await expect(page.getByTitle("a.mp4")).toBeVisible();
  await expect(page.getByLabel("自定义每页显示条数")).toHaveValue("77");
  expect(
    await page.evaluate(
      () => (window as unknown as { __sameMarker?: string }).__sameMarker,
    ),
  ).toBe("alive");
});

test("P2: AbortSignal.any fallback listeners stay bounded across log polling", async ({
  page,
}) => {
  await page.addInitScript(() => {
    Object.defineProperty(AbortSignal, "any", {
      configurable: true,
      value: undefined,
    });
    const map = new Map<AbortSignal, number>();
    for (const key of ["addEventListener", "removeEventListener"] as const) {
      const previous = AbortSignal.prototype[key] as unknown as (
        this: AbortSignal,
        type: string,
        listener: EventListenerOrEventListenerObject,
        options?: boolean | AddEventListenerOptions,
      ) => void;
      AbortSignal.prototype[key] = function (
        this: AbortSignal,
        type: string,
        listener: EventListenerOrEventListenerObject,
        options?: boolean | AddEventListenerOptions,
      ) {
        if (type === "abort") {
          const delta = key === "addEventListener" ? 1 : -1;
          map.set(this, (map.get(this) ?? 0) + delta);
        }
        return previous.call(this, type, listener, options);
      } as (typeof AbortSignal.prototype)[typeof key];
    }
    (
      window as unknown as { __abortListenerStats?: () => number }
    ).__abortListenerStats = () =>
      Math.max(
        0,
        ...Array.from(map.entries())
          .filter(([signal]) => !signal.aborted)
          .map(([, count]) => count),
      );
  });
  await installShellRoutes(page, createShellState());
  await page.goto(loopback.origin + "/next/#/logs");
  await expect(page.getByText("synthetic log row")).toBeVisible();
  const counts: number[] = [];
  for (let i = 0; i < 4; i += 1) {
    await page.waitForTimeout(1900);
    counts.push(
      await page.evaluate(
        () =>
          (
            window as unknown as { __abortListenerStats?: () => number }
          ).__abortListenerStats?.() ?? 0,
      ),
    );
  }
  // Old fallback accumulated 7 -> 9 -> 12 -> 15; after cleanup the live count
  // must stay bounded (at most an in-flight request listener).
  expect(Math.max(...counts)).toBeLessThanOrEqual(2);
  expect(counts[counts.length - 1] ?? 0).toBeLessThanOrEqual(
    (counts[0] ?? 0) + 1,
  );
});

test("P2: narrow viewports show the file size once with usable width", async ({
  page,
}) => {
  await installShellRoutes(page, createShellState());
  for (const width of [320, 375, 768]) {
    await page.setViewportSize({ width, height: 850 });
    await page.goto(loopback.origin + "/next/#/files");
    await expect(page.getByTitle("a.mp4")).toBeVisible();
    const result = await page.evaluate(() => {
      const visible = Array.from(document.querySelectorAll("*")).filter(
        (el) =>
          el.children.length === 0 &&
          el.textContent?.trim() === "1.00 KB" &&
          (el as HTMLElement).offsetParent !== null,
      );
      const box = visible[0]?.getBoundingClientRect();
      return {
        count: visible.length,
        width: box?.width ?? 0,
        height: box?.height ?? 0,
        scrollWidth: (visible[0] as HTMLElement | undefined)?.scrollWidth ?? 0,
      };
    });
    expect(result.count, `size count @${width}`).toBe(1);
    expect(result.width, `size width @${width}`).toBeGreaterThanOrEqual(40);
    expect(result.height, `size height @${width}`).toBeLessThanOrEqual(28);
    expect(result.scrollWidth).toBeLessThanOrEqual(result.width + 1);
  }
  // Desktop columns still show the size exactly once with a real date column.
  await page.setViewportSize({ width: 1024, height: 900 });
  await page.goto(loopback.origin + "/next/#/files");
  await expect(page.getByTitle("a.mp4")).toBeVisible();
  const desktop = await page.evaluate(() => {
    const visibleSize = Array.from(document.querySelectorAll("*")).filter(
      (el) =>
        el.children.length === 0 &&
        el.textContent?.trim() === "1.00 KB" &&
        (el as HTMLElement).offsetParent !== null,
    );
    const dateCells = Array.from(document.querySelectorAll("tbody td")).filter(
      (el) =>
        getComputedStyle(el).display === "table-cell" &&
        el.textContent === "--",
    );
    return {
      sizeCount: visibleSize.length,
      dateWidth: dateCells[0]?.getBoundingClientRect().width ?? 0,
    };
  });
  expect(desktop.sizeCount).toBe(1);
  expect(desktop.dateWidth).toBeGreaterThanOrEqual(80);
});
