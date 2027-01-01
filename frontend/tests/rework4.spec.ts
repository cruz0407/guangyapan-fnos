import { test, expect } from "@playwright/test";
import {
  blockExternalOrigins,
  startLoopback,
  type Loopback,
} from "./support/loopback";
import { createShellState, installShellRoutes } from "./support/shell-api";

// Fourth-round regressions: event-driven identity switches must pair the
// verified `/api/user` with the local generation and must not miss a second
// identity change arriving before the next visible tick.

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

test("P1: successive A->B->C switches before the next tick mount C and drop B", async ({
  page,
}) => {
  const state = await installShellRoutes(page, createShellState());
  await page.goto(loopback.origin + "/next/#/files");
  await expect(page.getByTitle("a.mp4")).toBeVisible();
  expect(userCalls(state)).toBe(1);

  // A -> B via event-driven focus (no generation tick yet).
  state.identitySub = "synthetic-person-B";
  state.files = {
    list: [
      {
        fileId: "f-b",
        fileName: "row1.mkv",
        resType: 1,
        fileSize: 2048,
      },
    ],
    total: 1,
  };
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await expect(page.getByTitle("row1.mkv")).toBeVisible({ timeout: 4000 });
  expect(userCalls(state)).toBe(2);

  // Immediately C before the next 1500ms generation tick.
  state.identitySub = "synthetic-person-C";
  state.files = {
    list: [
      {
        fileId: "f-c",
        fileName: "row2.mkv",
        resType: 1,
        fileSize: 4096,
      },
    ],
    total: 1,
  };
  await expect(page.getByTitle("row2.mkv")).toBeVisible({ timeout: 5000 });
  await expect(page.getByTitle("row1.mkv")).toHaveCount(0);
  expect(userCalls(state)).toBe(3);
  // After the rebuild steady state only polls the local generation endpoint.
  const beforeIdle = userCalls(state);
  await page.waitForTimeout(1800);
  expect(userCalls(state)).toBe(beforeIdle);
});

test("P1: A->B->cloud logout hides B and returns to the logged-out shell", async ({
  page,
}) => {
  const state = await installShellRoutes(page, createShellState());
  await page.goto(loopback.origin + "/next/#/files");
  await expect(page.getByTitle("a.mp4")).toBeVisible();
  state.identitySub = "synthetic-person-B";
  state.files = {
    list: [{ fileId: "f-b", fileName: "row1.mkv", resType: 1, fileSize: 2048 }],
    total: 1,
  };
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await expect(page.getByTitle("row1.mkv")).toBeVisible({ timeout: 4000 });

  state.loggedIn = false;
  state.files = { list: [], total: 0 };
  // Let the visible local generation tick observe the logout.
  await expect(page.getByTitle("row1.mkv")).toHaveCount(0, { timeout: 5000 });
  await page.locator("#userCardBox").hover();
  await expect(
    page.getByRole("banner").getByRole("button", { name: "登录云账号" }),
  ).toBeVisible();
  await expect(
    page.getByRole("banner").getByRole("button", { name: "退出云账号" }),
  ).toHaveCount(0);
  // Cloud logout must not become a Web password lock.
  await expect(page.getByLabel("访问密码", { exact: true })).toHaveCount(0);
});

test("P1: generation changing during a slow /api/user read discards the stale profile and reverifies", async ({
  page,
}) => {
  const state = await installShellRoutes(page, createShellState());
  await page.goto(loopback.origin + "/next/#/files");
  await expect(page.getByTitle("a.mp4")).toBeVisible();
  expect(userCalls(state)).toBe(1);

  let holdNext = true;
  let release: (() => void) | undefined;
  let heldSub = "";
  let overrideUserCalls = 0;
  await page.route("**/api/user", async (route) => {
    overrideUserCalls += 1;
    if (holdNext) {
      holdNext = false;
      heldSub = state.identitySub;
      await new Promise<void>((resolve) => {
        release = resolve;
      });
      await route
        .fulfill({
          json: {
            is_logged_in: true,
            name: "合成用户",
            nickname: "合成用户",
            sub: heldSub,
          },
        })
        .catch(() => {});
      return;
    }
    return route.fulfill({
      json: {
        is_logged_in: state.loggedIn,
        name: "合成用户",
        nickname: "合成用户",
        sub: state.identitySub,
      },
    });
  });

  // Focus starts paired verification: generation before = B; /api/user held.
  state.identitySub = "synthetic-person-B";
  state.files = {
    list: [{ fileId: "f-b", fileName: "row1.mkv", resType: 1, fileSize: 2048 }],
    total: 1,
  };
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await expect.poll(() => overrideUserCalls).toBe(1);
  // While the profile read is in flight, identity moves to C.
  state.identitySub = "synthetic-person-C";
  state.files = {
    list: [{ fileId: "f-c", fileName: "row2.mkv", resType: 1, fileSize: 4096 }],
    total: 1,
  };
  release?.();
  await expect(page.getByTitle("row2.mkv")).toBeVisible({ timeout: 5000 });
  await expect(page.getByTitle("row1.mkv")).toHaveCount(0);
  await expect(page.getByTitle("a.mp4")).toHaveCount(0);
  // Bounded: held B read + one paired reverify for C, no loop.
  expect(overrideUserCalls).toBe(2);
  const beforeIdle = overrideUserCalls;
  await page.waitForTimeout(1800);
  expect(overrideUserCalls).toBe(beforeIdle);
});

test("P1: generation changing during initial mount never adopts the stale identity", async ({
  page,
}) => {
  const state = await installShellRoutes(page, createShellState());
  state.identitySub = "synthetic-person-A";
  state.files = {
    list: [{ fileId: "f-a", fileName: "row0.mkv", resType: 1, fileSize: 1024 }],
    total: 1,
  };
  let holdBoot = true;
  let releaseBoot: (() => void) | undefined;
  let bootUserCalls = 0;
  await page.route("**/api/user", async (route) => {
    bootUserCalls += 1;
    if (holdBoot) {
      holdBoot = false;
      await new Promise<void>((resolve) => {
        releaseBoot = resolve;
      });
      await route
        .fulfill({
          json: {
            is_logged_in: true,
            name: "合成用户",
            nickname: "合成用户",
            sub: "synthetic-person-A",
          },
        })
        .catch(() => {});
      return;
    }
    return route.fulfill({
      json: {
        is_logged_in: true,
        name: "合成用户",
        nickname: "合成用户",
        sub: state.identitySub,
      },
    });
  });
  await page.goto(loopback.origin + "/next/#/files");
  await expect.poll(() => bootUserCalls).toBe(1);
  // Files now mount independently. Prove the old tree existed before the
  // switch, then wait for both the new row and its paired account query.
  await expect(page.getByTitle("row0.mkv")).toBeVisible();
  await expect(page.locator("#userNameText")).toHaveText("连接中...");
  state.identitySub = "synthetic-person-B";
  state.files = {
    list: [{ fileId: "f-b", fileName: "row1.mkv", resType: 1, fileSize: 2048 }],
    total: 1,
  };
  releaseBoot?.();
  await expect(page.getByTitle("row1.mkv")).toBeVisible({ timeout: 5000 });
  await expect(page.getByTitle("row0.mkv")).toHaveCount(0);
  await expect(page.locator("#userNameText")).toHaveText("合成用户");
  expect(bootUserCalls).toBe(2);
});

test("P1: non-64-hex generation responses are rejected and hide the old tree", async ({
  page,
}) => {
  const state = await installShellRoutes(page, createShellState());
  await page.goto(loopback.origin + "/next/#/files");
  await expect(page.getByTitle("a.mp4")).toBeVisible();
  let mode: "bad" | "good" = "bad";
  await page.route("**/api/account/identity-generation", (route) =>
    mode === "bad"
      ? route.fulfill({ json: { generation: "not-64-hex" } })
      : route.fulfill({ json: { generation: "d".repeat(64) } }),
  );
  await expect(page.getByRole("alert")).toContainText("账号身份复核失败", {
    timeout: 5000,
  });
  await expect(page.getByTitle("a.mp4")).toHaveCount(0);
  await page.unroute("**/api/account/identity-generation");
  await page.route("**/api/account/identity-generation", (route) =>
    route.fulfill({ json: { generation: "d".repeat(64) } }),
  );
  mode = "good";
  await page.getByRole("button", { name: "重试身份验证" }).click();
  await expect(page.getByTitle("a.mp4")).toBeVisible({ timeout: 5000 });
  expect(userCalls(state)).toBe(2);
});
