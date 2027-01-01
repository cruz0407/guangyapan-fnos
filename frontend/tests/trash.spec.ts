import { expect, test, type Page } from "@playwright/test";
import {
  blockExternalOrigins,
  startLoopback,
  type Loopback,
} from "./support/loopback";
import { createShellState, installShellRoutes } from "./support/shell-api";

let server: Loopback;
const shots = `${process.env.WEB_V2_EVIDENCE_DIR || "test-results"}/trash/`;

test.beforeAll(async () => {
  server = await startLoopback();
});
test.afterAll(async () => server.cleanup());
test.beforeEach(async ({ page }) => {
  await blockExternalOrigins(page, () => server.origin, []);
  await installShellRoutes(page, createShellState());
});

async function refreshTrash(page: Page) {
  await Promise.all([
    page.waitForResponse(
      (response) => new URL(response.url()).pathname === "/api/trash",
    ),
    page.getByTitle("刷新回收站列表").click(),
  ]);
}

test("missing or null trash lists render the legacy empty state on mobile", async ({
  page,
}) => {
  let payload: unknown = {};
  await page.route(
    (url) => url.pathname === "/api/trash",
    (route) => route.fulfill({ json: payload }),
  );
  await page.setViewportSize({ width: 375, height: 700 });
  await page.goto(`${server.origin}/#/trash`);
  await expect(page.getByRole("heading", { name: "回收站" })).toBeVisible();
  await expect(page.getByText("回收站空空如也")).toBeVisible();
  await expect(page.getByText("共 0 项 (总共 0 项)")).toBeVisible();
  await expect(page.getByText("回收站数据格式异常")).toHaveCount(0);
  await expect(page.getByText("加载回收站失败")).toHaveCount(0);
  await page.screenshot({
    path: `${shots}empty-375.png`,
    animations: "disabled",
  });

  await page.setViewportSize({ width: 390, height: 844 });
  payload = { list: null };
  await refreshTrash(page);
  await expect(page.getByText("回收站空空如也")).toBeVisible();
  await expect(page.getByText("回收站数据格式异常")).toHaveCount(0);
  await page.screenshot({
    path: `${shots}empty-390.png`,
    animations: "disabled",
  });

  payload = { data: { list: [] } };
  await refreshTrash(page);
  await expect(page.getByText("回收站空空如也")).toBeVisible();
  await expect(page.getByText("回收站数据格式异常")).toHaveCount(0);
});

test("valid alias rows still restore, delete forever and clear after tolerance parsing", async ({
  page,
}) => {
  const list = [
    {
      id: "big-1985040382926712915",
      name: "old.mp4",
      type: 1,
      size: 2048,
      utime: 100,
      leftTime: 172800,
    },
    { fileName: "missing-id" },
    null,
  ];
  await page.route(
    (url) => url.pathname === "/api/trash",
    (route) => route.fulfill({ json: { data: { list, total: 2 } } }),
  );
  await page.route(
    (url) =>
      url.pathname === "/api/trash/restore" ||
      url.pathname === "/api/trash/delete" ||
      url.pathname === "/api/trash/clear",
    (route) => route.fulfill({ json: { status: "success", result: {} } }),
  );
  await page.setViewportSize({ width: 375, height: 700 });
  await page.goto(`${server.origin}/#/trash`);
  await expect(page.getByTitle("old.mp4")).toBeVisible();
  await expect(page.getByText("2 天")).toBeVisible();
  await expect(page.getByText("missing-id")).toHaveCount(0);
  await expect(page.getByText("回收站数据格式异常")).toHaveCount(0);
  await page.screenshot({
    path: `${shots}valid-375.png`,
    animations: "disabled",
  });
  await page.setViewportSize({ width: 390, height: 844 });
  await page.screenshot({
    path: `${shots}valid-390.png`,
    animations: "disabled",
  });

  await page.getByRole("button", { name: "还原 old.mp4" }).click();
  await expect(page.getByTitle("old.mp4")).toHaveCount(0);
  await expect(page.getByText("回收站空空如也")).toBeVisible();

  await refreshTrash(page);
  await expect(page.getByTitle("old.mp4")).toBeVisible();
  await page.getByRole("checkbox", { name: "全选当前回收站列表" }).check();
  await page.getByRole("button", { name: "彻底删除 1" }).click();
  const deleteDialog = page.getByRole("dialog", { name: "彻底删除选中项" });
  await expect(deleteDialog).toBeVisible();
  await deleteDialog
    .getByRole("button", { name: "彻底删除", exact: true })
    .click();
  await expect(page.getByTitle("old.mp4")).toHaveCount(0);

  await refreshTrash(page);
  await expect(page.getByTitle("old.mp4")).toBeVisible();
  await page.getByRole("button", { name: "清空回收站" }).click();
  const clearDialog = page.getByRole("dialog", { name: "清空回收站" });
  await expect(clearDialog).toBeVisible();
  await clearDialog.getByRole("button", { name: "确认清空" }).click();
  await expect(page.getByText("回收站空空如也")).toBeVisible();
});

test("real HTTP 500 still shows a retryable load failure", async ({ page }) => {
  let status = 500;
  await page.route(
    (url) => url.pathname === "/api/trash",
    (route) => {
      if (status === 500)
        return route.fulfill({
          status: 500,
          json: { error: "合成云端故障", list: [], total: 0 },
        });
      return route.fulfill({ json: {} });
    },
  );
  await page.goto(`${server.origin}/#/trash`);
  await expect(page.getByText("加载回收站失败").first()).toBeVisible();
  await expect(page.getByText("合成云端故障")).toBeVisible();
  await expect(page.getByText("回收站数据格式异常")).toHaveCount(0);
  await expect(page.getByText("回收站空空如也")).toHaveCount(0);
  status = 200;
  await page.getByRole("button", { name: "重试" }).click();
  await expect(page.getByText("回收站空空如也")).toBeVisible();
});
