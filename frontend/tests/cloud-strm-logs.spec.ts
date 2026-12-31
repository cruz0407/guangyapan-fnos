import { test, expect } from "@playwright/test";
import { installWorklineCRoutes } from "./fixtures/workline-c";
import {
  blockExternalOrigins,
  jsonBody,
  startLoopback,
  type Loopback,
} from "./support/loopback";

// Real embedded `/next/` binary with same-origin synthetic API fixtures for
// business line C (cloud tasks, STRM gateway, log center). No cloud account,
// NAS mount or external origin is contacted.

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
  await installWorklineCRoutes(page);
  await page.route("**/api/fs/browse**", (route) => {
    const url = new URL(route.request().url());
    const path = url.searchParams.get("path") ?? "";
    if (path === "") {
      return route.fulfill(
        jsonBody({
          currentPath: "",
          folders: [{ name: "STRM", path: "/vol1/1000/STRM", is_share: true }],
          files: [],
          freeBytes: 500 * 1024 ** 3,
          totalBytes: 1000 * 1024 ** 3,
        }),
      );
    }
    if (path === "/vol1/1000/STRM") {
      return route.fulfill(
        jsonBody({
          currentPath: "/vol1/1000/STRM",
          folders: [
            {
              name: "Movies",
              path: "/vol1/1000/STRM/Movies",
              is_dir: true,
            },
          ],
          files: [],
          freeBytes: 500 * 1024 ** 3,
          totalBytes: 1000 * 1024 ** 3,
        }),
      );
    }
    return route.fulfill(
      jsonBody({
        currentPath: path,
        folders: [
          {
            name: "STRM",
            path: "/vol1/1000/STRM",
            is_volume: true,
            is_share: true,
          },
        ],
        files: [],
        freeBytes: 500 * 1024 ** 3,
        totalBytes: 1000 * 1024 ** 3,
      }),
    );
  });
});

test.afterEach(() => expect(external).toEqual([]));

test("logs center: safe text rows, filters, export blob and clear confirmation", async ({
  page,
}) => {
  const errors: string[] = [];
  page.on("pageerror", (error) => errors.push(error.message));
  await page.goto(loopback.origin + "/next/#/logs");
  await expect(
    page.getByRole("heading", { name: "系统运行日志" }),
  ).toBeVisible();
  await expect(
    page.getByText("云端解析 <script>fixture</script>"),
  ).toBeVisible();
  await expect(page.locator("script", { hasText: "fixture" })).toHaveCount(0);

  await page.getByRole("button", { name: /云端离线/ }).click();
  await expect(page.getByText("STRM 同步完成")).toHaveCount(0);
  await expect(
    page.getByText("云端解析 <script>fixture</script>"),
  ).toBeVisible();
  await page.getByRole("button", { name: /全部/ }).click();
  await page.getByLabel("日志级别").selectOption("WARN");
  await expect(page.getByText("下载任务已开始")).toHaveCount(0);
  await expect(
    page.getByText("云端解析 <script>fixture</script>"),
  ).toBeVisible();
  await page.getByLabel("日志级别").selectOption("ALL");
  await page.getByLabel("搜索日志").fill("STRM");
  await expect(page.getByText("STRM 同步完成")).toBeVisible();
  await page.getByLabel("搜索日志").fill("");

  const downloadPromise = page.waitForEvent("download");
  await page.getByRole("button", { name: /导出 TXT/ }).click();
  const download = await downloadPromise;
  expect(download.suggestedFilename()).toMatch(
    /^guangyapan_logs_\d{8}_\d{6}\.txt$/,
  );

  await page.getByRole("button", { name: /🗑️ 清空/ }).click();
  const dialog = page.getByRole("dialog");
  await expect(
    dialog.getByText("确定要清空当前的系统运行日志吗？"),
  ).toBeVisible();
  await dialog.getByRole("button", { name: "确认清空" }).click();
  await expect(page.getByText("暂无匹配的运行日志")).toBeVisible();
  expect(errors).toEqual([]);
});

test("cloud tasks: pause rejection, delete confirmation and download hand-off", async ({
  page,
}) => {
  await page.goto(loopback.origin + "/next/#/offline");
  await expect(page.getByRole("heading", { name: "云添加任务" })).toBeVisible();
  await expect(page.getByText("SNOS-334.mp4").first()).toBeVisible();
  await expect(page.getByText("Done-24GB.mp4").first()).toBeVisible();
  await expect(page.getByText("Bad.mp4").first()).toBeVisible();
  await expect(page.getByText(/全部 \(3\)/)).toBeVisible();

  await page.getByRole("button", { name: "暂停 SNOS-334.mp4" }).click();
  await expect(
    page
      .getByRole("alert")
      .filter({ hasText: "该任务当前状态不支持客户端主动暂停" }),
  ).toBeVisible();

  await page.getByRole("button", { name: "删除 Bad.mp4" }).click();
  const deleteDialog = page.getByRole("dialog", { name: "删除离线任务" });
  await expect(deleteDialog).toBeVisible();
  await expect(deleteDialog.getByRole("checkbox")).not.toBeChecked();
  await deleteDialog.getByRole("button", { name: "取消" }).click();
  await expect(page.getByText("Bad.mp4").first()).toBeVisible();
  await page.getByRole("button", { name: "删除 Bad.mp4" }).click();
  await page
    .getByRole("dialog", { name: "删除离线任务" })
    .getByRole("button", { name: "确定删除" })
    .click();
  await expect(page.getByText("Bad.mp4")).toHaveCount(0);

  await page.getByRole("button", { name: "下载到 NAS Done-24GB.mp4" }).click();
  const downloadDialog = page.getByRole("dialog", {
    name: "下载文件到 NAS",
  });
  await expect(downloadDialog).toBeVisible();
  await expect(downloadDialog.getByText("Done-24GB.mp4")).toBeVisible();
  await downloadDialog.getByRole("button", { name: "取消" }).click();
  await expect(downloadDialog).toHaveCount(0);
});

test("quick cloud add from files submits and shows an optimistic task", async ({
  page,
}) => {
  await page.goto(loopback.origin + "/next/#/files");
  await expect(page.getByRole("heading", { name: "文件" })).toBeVisible();
  await page.getByRole("button", { name: "云添加 (磁链/BT)" }).click();
  const dialog = page.getByRole("dialog", { name: "云添加任务解析" });
  await expect(dialog).toBeVisible();
  await dialog
    .getByLabel("磁力链接或下载网址")
    .fill("magnet:?xt=urn:btih:synthetic");
  await dialog.getByRole("button", { name: "下一步：解析任务" }).click();
  await expect(dialog.getByText("SNOS-334.mp4")).toBeVisible();
  await dialog.getByRole("button", { name: "立即添加" }).click();
  await expect(page).toHaveURL(/#\/offline$/);
  await expect(page.getByText("SNOS-334.mp4").first()).toBeVisible();
  await expect(page.getByText(/离线任务添加成功！/).first()).toBeVisible();
});

test("strm gateway: config, NAS output picker, sync start/stop and clear cache", async ({
  page,
}) => {
  await page.goto(loopback.origin + "/next/#/strm");
  await expect(
    page.getByRole("heading", { name: /STRM 影视库/ }),
  ).toBeVisible();
  const outputDir = page.getByLabel("STRM 输出目录");
  await expect(outputDir).toHaveValue("/vol1/1000/STRM");
  await expect(page.getByLabel("云端同步目录路径")).toHaveValue("全部文件");
  await expect(page.getByLabel("启用 STRM 影视库与 302 网关")).toBeChecked();
  await expect(page.getByLabel("STRM 网关地址")).toHaveValue(
    /^http:\/\/192\.168\.5\.250:\d+$/,
  );
  await expect(page.getByLabel("STRM 网关地址")).toHaveAttribute(
    "placeholder",
    /\/192\.168\.x\.x:\d+/,
  );

  await page.getByRole("button", { name: "浏览 NAS 目录" }).click();
  const picker = page.getByRole("dialog", { name: "选择 NAS 目录 / 文件夹" });
  await expect(picker).toBeVisible();
  // Legacy folder picker always opens on the NAS share root first.
  await picker.getByRole("button", { name: "进入 STRM" }).click();
  await expect(picker.getByText("Movies").first()).toBeVisible();
  await picker.getByRole("button", { name: "Movies", exact: true }).click();
  await picker.getByRole("button", { name: "确定选择该目录" }).click();
  await expect(page.getByLabel("STRM 输出目录")).toHaveValue(
    "/vol1/1000/STRM/Movies",
  );

  await page.getByLabel("STRM 输出目录").fill("/vol1/1000/STRM2");
  const save = page.waitForResponse(
    (res) =>
      res.url().endsWith("/api/strm/config") &&
      res.request().method() === "POST",
  );
  await page.getByRole("button", { name: "保存配置" }).click();
  await save;
  await expect(
    page.getByText(/STRM 映射与播放网关配置已保存/).first(),
  ).toBeVisible();

  await page.getByRole("button", { name: "立即同步 STRM 影视库" }).click();
  await expect(page.getByText("正在同步中...")).toBeVisible();
  await expect(page.getByRole("button", { name: "停止同步" })).toBeVisible();
  await page.getByRole("button", { name: "停止同步" }).click();
  await expect(page.getByText("已停止")).toBeVisible();
  await expect(
    page.getByRole("button", { name: "立即同步 STRM 影视库" }),
  ).toBeVisible();

  await page.getByRole("button", { name: /清空直链缓存/ }).click();
  await expect(
    page.getByText(/已清空 \d+ 条 302 直链缓存/).first(),
  ).toBeVisible();
});
