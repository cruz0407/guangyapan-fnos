import { expect, test, type Locator } from "@playwright/test";
import {
  startLoopback,
  blockExternalOrigins,
  type Loopback,
} from "./support/loopback";
import { createShellState, installShellRoutes } from "./support/shell-api";
import { syntheticCloudTasks } from "./fixtures/workline-c";
let server: Loopback;
const dir = `${process.env.WEB_V2_EVIDENCE_DIR || "test-results"}/gap/`;
test.beforeAll(async () => {
  server = await startLoopback();
});
test.afterAll(async () => server.cleanup());
test.beforeEach(async ({ page }) => {
  await blockExternalOrigins(page, () => server.origin, []);
  await installShellRoutes(page, createShellState());
  await page.route("**/api/fs/check-file*", (route) =>
    route.fulfill({
      json: {
        exists: true,
        suggestedName: "a (1).mp4",
        path: "/downloads/a.mp4",
      },
    }),
  );
  await page.route("**/api/cloud-add/tasks*", (route) =>
    route.fulfill({ json: { list: syntheticCloudTasks, statusCounts: [] } }),
  );
  await page.route("**/api/trash*", (route) =>
    route.fulfill({
      json: {
        list: [
          {
            fileId: "t1",
            fileName: "old.txt",
            resType: 1,
            fileSize: 12,
            utime: 100,
            leftTime: 172800,
          },
        ],
        total: 1,
      },
    }),
  );
});
test("Ctrl/Cmd+A only selects visible page outside fields and dialogs", async ({
  page,
}) => {
  await page.goto(server.origin);
  const row = page.getByRole("checkbox", { name: "选择 a.mp4" });
  await expect(row).not.toBeChecked();
  await page.getByLabel("搜索我的网盘全部文件").focus();
  await page.keyboard.press("Control+a");
  await expect(row).not.toBeChecked();
  await page.getByRole("button", { name: "删除：a.mp4" }).click();
  await page.keyboard.press("Control+a");
  await expect(row).not.toBeChecked();
  await page.keyboard.press("Escape");
  await page.keyboard.press("Control+a");
  await expect(row).toBeChecked();
  await expect(
    page.getByRole("checkbox", { name: "选择 Movies" }),
  ).toBeChecked();
  await page.getByRole("link", { name: "取消选择" }).click();
  await page.keyboard.press("Meta+a");
  await expect(row).toBeChecked();
});
test("NAS directory rows support double-click to enter and immediate selection", async ({
  page,
}) => {
  await page.goto(`${server.origin}/#/settings`);
  const browse = page.getByRole("button", { name: "浏览..." });
  await browse.click();
  const dialog = page.getByRole("dialog", { name: "选择 NAS 目录 / 文件夹" });
  await dialog.getByRole("button", { name: "STRM", exact: true }).dblclick();
  await expect(
    dialog.getByText("当前文件夹下没有更深层的子文件夹。"),
  ).toBeVisible();
  await page.keyboard.press("Escape");
  await browse.click();
  await dialog.getByRole("button", { name: "选择 STRM", exact: true }).click();
  await expect(dialog).toHaveCount(0);
  await expect(page.getByLabel("NAS 本地下载目录")).toHaveValue(
    "/vol1/1000/STRM",
  );
});
async function check(
  dialog: Locator,
  slug: string,
  labels: string[],
  danger = true,
) {
  await expect(dialog).toBeVisible();
  const page = dialog.page();
  await page.waitForTimeout(350);
  await page.screenshot({ path: `${dir}${slug}.png` });
  const footer = dialog.locator(".modal-footer:visible");
  await expect(footer).toHaveCount(1);
  const buttons = footer.locator("button:visible");
  await expect(buttons).toHaveText(labels);
  if (danger) {
    await expect(buttons.last()).toHaveClass(/btn-danger/);
    await expect(buttons.last()).toHaveCSS(
      "background-color",
      "rgb(239, 68, 68)",
    );
  } else await expect(buttons.last()).toHaveClass(/btn-primary/);
  const bounds = await dialog.evaluate((el) => {
    const buttons = Array.from(el.querySelectorAll(".modal-footer button"));
    return buttons.map((b) => {
      const r = b.getBoundingClientRect();
      return {
        hit: b.contains(
          document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2),
        ),
        inside:
          r.left >= 0 &&
          r.right <= innerWidth &&
          r.top >= 0 &&
          r.bottom <= innerHeight,
        top: r.top,
        left: r.left,
        right: r.right,
        height: r.height,
      };
    });
  });
  for (const b of bounds) {
    expect(b.hit && b.inside && b.height <= 52).toBe(true);
  }
  expect(bounds[0]!.right).toBeLessThan(bounds[1]!.left);
  expect(Math.abs(bounds[0]!.top - bounds[1]!.top)).toBeLessThan(4);
  await buttons.first().click();
  await expect(dialog).not.toBeVisible();
}
for (const side of ["old", "new"]) {
  test(`${side} cloud confirmation`, async ({ page }) => {
    await page.goto(server.origin + (side === "old" ? "/legacy/" : "/"));
    await expect(page.locator("#fileTableContainer")).toContainText("a.mp4");
    await page.locator('[aria-label^="云添加 / 离线任务"]').first().click();
    await page
      .locator(".task-card")
      .filter({ hasText: "Bad.mp4" })
      .getByRole("button", { name: /删除/ })
      .click();
    const dialog = page.getByRole("dialog", { name: "删除离线任务" });
    await expect(dialog.getByRole("checkbox")).not.toBeChecked();
    await check(dialog, `${side}-cloud`, ["取消", "确定删除"]);
  });
  test(`${side} duplicate decision`, async ({ page }) => {
    await page.goto(server.origin + (side === "old" ? "/legacy/" : "/"));
    await expect(page.locator("#fileTableContainer")).toContainText("a.mp4");
    await page
      .locator("button.file-name-cell")
      .filter({ hasText: "a.mp4" })
      .click();
    await page.getByRole("button", { name: "立即下载到 NAS" }).click();
    const dialog = page.getByRole("dialog", { name: "目标文件已存在" });
    await expect(dialog).toContainText("a (1).mp4");
    await page.waitForTimeout(350);
    await page.screenshot({ path: `${dir}${side}-duplicate.png` });
    const actions = dialog.locator("button:not(.close-btn)");
    await expect(actions).toHaveCount(3);
    await expect(actions).toHaveText([/保留两份/, /覆盖原文件/, "取消下载"]);
    const boxes = await actions.evaluateAll((nodes) =>
      nodes.map((n) => n.getBoundingClientRect().toJSON()),
    );
    expect(boxes[0]!.bottom).toBeLessThan(boxes[1]!.top);
    expect(boxes[1]!.bottom).toBeLessThan(boxes[2]!.top);
    await actions.last().click();
    await expect(dialog).not.toBeVisible();
  });
}
test("trash and logs use consistent reversible and destructive actions", async ({
  page,
}) => {
  await page.setViewportSize({ width: 375, height: 700 });
  await page.goto(`${server.origin}/#/trash`);
  const dialog = page.getByRole("dialog");
  await page.getByRole("button", { name: "彻底删除 old.txt" }).click();
  await check(dialog, "trash-delete", ["取消", "彻底删除"]);
  await page.getByLabel("选择 old.txt").check();
  await page.getByTitle("将勾选的文件或文件夹还原恢复至原网盘目录").click();
  await check(dialog, "trash-restore", ["取消", "确认还原"], false);
  await page.getByTitle("彻底删除勾选的项目，无法撤销").click();
  await check(dialog, "trash-batch", ["取消", "彻底删除"]);
  await page.getByTitle("一键清空回收站内的所有文件与文件夹").click();
  await check(dialog, "trash-clear", ["取消", "确认清空"]);
  await page.getByRole("link", { name: "系统运行日志" }).click();
  await page.getByTitle("清空全部日志").click();
  await check(dialog, "logs-clear", ["取消", "确认清空"]);
});
