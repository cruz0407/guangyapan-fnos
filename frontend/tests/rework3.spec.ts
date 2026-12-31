import { test, expect } from "@playwright/test";
import {
  blockExternalOrigins,
  startLoopback,
  type Loopback,
} from "./support/loopback";
import { createShellState, installShellRoutes } from "./support/shell-api";

// Third-round rework regressions: `sub` identity detection and lightweight
// local identity-generation monitoring (no /api/user cloud profile heartbeat).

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

function userCalls(state: { calls: string[] }): number {
  return state.calls.filter((call) => call === "GET /api/user").length;
}

test("P1: same display name with a different sub replaces the private tree", async ({
  page,
}) => {
  const state = await installShellRoutes(page, createShellState());
  let switched = false;
  let switchedUserCalls = 0;
  await page.route("**/api/user", (route) => {
    if (switched) switchedUserCalls += 1;
    return route.fulfill({
      json: {
        is_logged_in: true,
        name: "合成用户",
        nickname: "合成用户",
        sub: switched ? "identityB" : "identityA",
      },
    });
  });
  await page.goto(loopback.origin + "/next/#/files");
  await expect(page.getByTitle("a.mp4")).toBeVisible();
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
  switched = true;
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await expect(page.getByTitle("new-account.mkv")).toBeVisible({
    timeout: 4000,
  });
  await expect(page.getByTitle("a.mp4")).toHaveCount(0);
  await page.waitForTimeout(1800);
  // Focus verification used one /api/user; the verified payload seeds the new
  // tree directly (no second full profile request on the rebuild).
  expect(switchedUserCalls).toBe(1);
});

test("P1: sub-only identity change detected by visible generation tick clears old rows", async ({
  page,
}) => {
  const state = await installShellRoutes(page, createShellState());
  await page.goto(loopback.origin + "/next/#/files");
  await expect(page.getByTitle("a.mp4")).toBeVisible();
  expect(userCalls(state)).toBe(1);
  const beforeGeneration = state.identityGenerationRequests;
  state.identitySub = "identityB";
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
  await expect(page.getByTitle("new-account.mkv")).toBeVisible({
    timeout: 5000,
  });
  await expect(page.getByTitle("a.mp4")).toHaveCount(0);
  expect(userCalls(state)).toBe(2);
  expect(state.identityGenerationRequests).toBeGreaterThanOrEqual(
    beforeGeneration + 1,
  );
});

test("perf: idle visible 5s uses only the local generation endpoint and keeps drafts", async ({
  page,
}) => {
  const state = await installShellRoutes(page, createShellState());
  await page.goto(loopback.origin + "/next/#/files");
  await expect(page.getByTitle("a.mp4")).toBeVisible();
  await page.getByLabel("自定义每页显示条数").fill("77");
  await page.evaluate(() => {
    (window as unknown as { __perfMarker?: string }).__perfMarker = "alive";
  });
  // Initial admission: one /api/user (seeded into the per-session account
  // cache, so AccountMenu/FilesPage do not issue another profile request).
  expect(userCalls(state)).toBe(1);
  expect(
    state.calls.filter((call) => call.startsWith("GET /api/account/rights")),
  ).toHaveLength(0);
  const generationBefore = state.identityGenerationRequests;
  await page.waitForTimeout(5200);
  expect(userCalls(state)).toBe(1);
  expect(
    state.calls.filter((call) => call === "GET /api/account/rights"),
  ).toHaveLength(0);
  expect(state.identityGenerationRequests).toBeGreaterThanOrEqual(
    generationBefore + 3,
  );
  await expect(page.getByTitle("a.mp4")).toBeVisible();
  await expect(page.getByLabel("自定义每页显示条数")).toHaveValue("77");
  expect(
    await page.evaluate(
      () => (window as unknown as { __perfMarker?: string }).__perfMarker,
    ),
  ).toBe("alive");
});

test("focus with unchanged identity preserves drafts and checks /api/user once", async ({
  page,
}) => {
  const state = await installShellRoutes(page, createShellState());
  await page.goto(loopback.origin + "/next/#/files");
  await expect(page.getByTitle("a.mp4")).toBeVisible();
  await page.getByLabel("自定义每页显示条数").fill("77");
  await page.evaluate(() => {
    (window as unknown as { __sameMarker?: string }).__sameMarker = "alive";
  });
  expect(userCalls(state)).toBe(1);
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await expect.poll(() => userCalls(state), { timeout: 4000 }).toBe(2);
  await page.waitForTimeout(1800);
  expect(userCalls(state)).toBe(2);
  await expect(page.getByTitle("a.mp4")).toBeVisible();
  await expect(page.getByLabel("自定义每页显示条数")).toHaveValue("77");
  expect(
    await page.evaluate(
      () => (window as unknown as { __sameMarker?: string }).__sameMarker,
    ),
  ).toBe("alive");
});

test("malformed generation check hides the old identity and retry recovers", async ({
  page,
}) => {
  const state = await installShellRoutes(page, createShellState());
  await page.goto(loopback.origin + "/next/#/files");
  await expect(page.getByTitle("a.mp4")).toBeVisible();
  let malformed = true;
  await page.route("**/api/account/identity-generation", (route) =>
    malformed
      ? route.fulfill({ json: { unexpected: true } })
      : route.fulfill({ json: { generation: "recovered-gen" } }),
  );
  // Wait for the visible 1500ms generation tick to fail safely.
  await expect(page.getByRole("alert")).toContainText("账号身份复核失败", {
    timeout: 5000,
  });
  await expect(page.getByTitle("a.mp4")).toHaveCount(0);
  const retry = page.getByRole("button", { name: "重试身份验证" });
  await expect(retry).toBeVisible();
  malformed = false;
  await page.unroute("**/api/account/identity-generation");
  await page.route("**/api/account/identity-generation", (route) =>
    route.fulfill({ json: { generation: "recovered-gen" } }),
  );
  await retry.click();
  await expect(page.getByTitle("a.mp4")).toBeVisible({ timeout: 5000 });
  // Retry performed exactly one boot verification (/api/user total 2).
  expect(userCalls(state)).toBe(2);
});
