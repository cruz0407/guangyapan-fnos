import { test, expect, type Page, type Locator } from "@playwright/test";
import { mkdirSync, writeFileSync } from "node:fs";
import { resolve } from "node:path";
import {
  blockExternalOrigins,
  startLoopback,
  type Loopback,
} from "./support/loopback";
import { createShellState, installShellRoutes } from "./support/shell-api";
import { settle } from "./support/parity";

const dir =
  process.env.WEB_V2_EVIDENCE_DIR || resolve("test-results/web-v2-evidence");
const shots = `${dir}/screenshots`;
let server: Loopback;
test.beforeAll(async () => {
  mkdirSync(shots, { recursive: true });
  server = await startLoopback();
});
test.afterAll(async () => server.cleanup());
const video = { fileId: "v", fileName: "a.mp4", resType: 1, fileSize: 123 };
const folder = { fileId: "d", fileName: "Movies", resType: 2, fileSize: 0 };
const long = {
  ...video,
  fileId: "l",
  fileName: "panorama_".repeat(12) + "影片.mkv",
};
async function open(
  page: Page,
  list = [video],
  strmEnabled = true,
  theme = "dark",
) {
  const external: string[] = [];
  await blockExternalOrigins(page, () => server.origin, external);
  await installShellRoutes(
    page,
    createShellState({ strmEnabled, files: { list, total: list.length } }),
  );
  await page.addInitScript((t) => localStorage.setItem("gyp_theme", t), theme);
  await page.goto(server.origin + "/");
  await expect(page.locator("tbody .table-file-cb").first()).toBeVisible();
  await expect(page.locator("body")).toHaveAttribute("data-theme", theme);
  expect(external).toEqual([]);
}
async function measure(row: Locator) {
  return row.evaluate((r) => {
    const table = r.closest("#fileTableContainer")!;
    const box = table.getBoundingClientRect();
    return {
      scrollWidth: table.scrollWidth,
      clientWidth: table.clientWidth,
      scrollLeft: table.scrollLeft,
      buttons: Array.from(
        r.querySelectorAll<HTMLButtonElement>(".actions-cell button"),
      )
        .filter((b) => b.getClientRects().length)
        .map((b) => {
          const { left, right, top, bottom, width, height } =
            b.getBoundingClientRect();
          const x = left + width / 2,
            y = top + height / 2;
          return {
            label: b.getAttribute("aria-label")!.split("：")[0],
            x,
            y,
            left,
            right,
            top,
            bottom,
            inside:
              left >= box.left &&
              right <= box.right &&
              top >= box.top &&
              bottom <= box.bottom &&
              left >= 0 &&
              right <= innerWidth &&
              bottom <= innerHeight &&
              top >= 0,
            hit: b.contains(document.elementFromPoint(x, y)),
            width,
            height,
          };
        }),
    };
  });
}
const commands = [
  "生成 STRM",
  "预览文本",
  "整理与详情",
  "移动到网盘其它目录",
  "下载到NAS",
  "获取直链",
  "删除",
];
async function expanded(row: Locator, id: string, labels = commands) {
  await expect(row.locator(".actions-cell")).toBeVisible();
  const report = await measure(row);
  writeFileSync(`${dir}/${id}.json`, JSON.stringify(report, null, 2));
  expect(report.scrollWidth).toBeLessThanOrEqual(report.clientWidth);
  expect(report.scrollLeft).toBe(0);
  expect(report.buttons.map((b) => b.label)).toEqual(labels);
  for (const b of report.buttons) {
    expect(b, `${id} ${b.label}`).toMatchObject({ inside: true, hit: true });
    expect(Math.min(b.width, b.height)).toBeGreaterThanOrEqual(44);
  }
  await row
    .page()
    .screenshot({ path: `${shots}/${id}.png`, animations: "disabled" });
}
test.describe("touch row commands", () => {
  test.use({ hasTouch: true, isMobile: true });
  for (const width of [320, 375, 390, 430])
    for (const theme of ["dark", "light"])
      test(`${width} ${theme} unselected video`, async ({ page }) => {
        await page.setViewportSize({ width, height: 850 });
        await open(page, [video], true, theme);
        const row = page.locator("tbody tr");
        const more = row.locator(".file-more");
        await expect(row.locator(".actions-cell")).toBeHidden();
        await more.tap();
        await expanded(row, `row-actions-${width}-${theme}`);
        for (const [label, title] of [
          ["预览文本", /预览/],
          ["删除", "确认删除"],
          ["移动到网盘其它目录", "选择目标目录"],
        ] as const) {
          const b = (await measure(row)).buttons.find(
            (b) => b.label === label,
          )!;
          expect(b).toMatchObject({ inside: true, hit: true });
          await page.touchscreen.tap(b.x, b.y);
          const dialog = page.getByRole("dialog", { name: title });
          await expect(dialog).toBeVisible();
          if (label === "预览文本")
            await expect(dialog.locator("pre")).toContainText("synthetic text");
          await page.keyboard.press("Escape");
          await expect(dialog).toHaveCount(0);
        }
        await more.tap();
        await expect(row.locator(".actions-cell")).toBeHidden();
        expect((await measure(row)).buttons).toEqual([]);
      });
  for (const enabled of [true, false])
    test(`directory and selected long video, STRM ${enabled}`, async ({
      page,
    }) => {
      await page.setViewportSize({ width: 375, height: 900 });
      await open(
        page,
        [
          folder,
          long,
          ...Array.from({ length: 24 }, (_, i) => ({
            ...video,
            fileId: `n${i}`,
            fileName: `note${i}.txt`,
          })),
        ],
        enabled,
      );
      const labels = commands.slice(enabled ? 0 : 1);
      for (const [i, item] of [
        folder,
        long,
        { fileName: "note0.txt" },
      ].entries()) {
        const row = page
          .locator("tbody tr")
          .filter({ has: page.getByTitle(item.fileName, { exact: true }) });
        const cb = row.locator(".table-file-cb");
        if (i) {
          await cb.tap();
          await expect(cb).toBeChecked();
        }
        // Position the third row vertically above the fixed dock before expanding it.
        // Never scroll horizontally or scroll any expanded action into view.
        if (i === 2)
          await row.evaluate((el) =>
            el.scrollIntoView({ block: "center", inline: "nearest" }),
          );
        if (i === 2)
          await expect
            .poll(async () => (await row.boundingBox())!.y)
            .toBeLessThan(630);
        const toggle = row.locator(".file-more");
        await toggle.tap();
        await expanded(
          row,
          `row-actions-26-${enabled}-${i}`,
          [
            labels.filter((l) => !["预览文本", "获取直链"].includes(l)),
            labels,
            commands.slice(1),
          ][i]!,
        );
        await toggle.tap();
        await expect(row.locator(".actions-cell")).toBeHidden();
        if (i) await cb.tap();
      }
    });
});
for (const width of [375, 1440])
  test.describe(`${width}px`, () => {
    test.use({
      viewport: { width, height: 900 },
      hasTouch: width < 500,
      isMobile: width < 500,
    });
    test("login tabs isolate focus and inputs", async ({ page }) => {
      await open(page);
      if (width < 500) await page.locator("#mobileAccountToggle").tap();
      else await page.locator("#userCardBox").hover();
      await page.getByRole("button", { name: "切换/重新登录" }).click();
      const dialog = page.getByRole("dialog", { name: "光鸭网盘 · 账号登录" });
      const panels = dialog.locator("[role=tabpanel]");
      await expect(panels).toHaveCount(3);
      for (const [name, key, inputs] of [
        ["扫码登录", "qr", 0],
        ["短信验证", "sms", 2],
        ["Token 导入", "token", 2],
      ] as const) {
        const tab = dialog.getByRole("tab", { name });
        if (width < 500) await tab.tap();
        else await tab.click();
        await expect(tab).toHaveAttribute("aria-selected", "true");
        await expect(dialog.getByRole("tab", { selected: true })).toHaveCount(
          1,
        );
        await expect(panels.filter({ visible: true })).toHaveCount(1);
        const active = dialog.getByRole("tabpanel");
        await expect(active).toHaveCount(1);
        await expect(active).toHaveAttribute(
          "id",
          (await tab.getAttribute("aria-controls"))!,
        );
        await expect(active).toHaveAttribute(
          "aria-labelledby",
          (await tab.getAttribute("id"))!,
        );
        await expect(
          dialog.locator("input:visible,textarea:visible"),
        ).toHaveCount(inputs);
        const hidden = dialog.locator("[role=tabpanel][hidden]");
        await expect(hidden).toHaveCount(2);
        for (const panel of await hidden.all())
          expect(
            await panel.evaluate((p) => {
              const fields = p.querySelectorAll<HTMLElement>(
                "input,textarea,button",
              );
              for (const el of fields) el.focus();
              return [
                getComputedStyle(p).display,
                p.getBoundingClientRect().height,
                p.contains(document.activeElement),
                Array.from(fields).some((el) => el.getClientRects().length > 0),
              ];
            }),
          ).toEqual(["none", 0, false, false]);
        await settle(page);
        // A visually present submit button must not sit under the mobile dock.
        const submit = active.locator("button.btn-primary");
        await expect(submit).toHaveCount(1);
        expect(
          await submit.evaluate((el) => {
            const r = el.getBoundingClientRect();
            return el.contains(
              document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2),
            );
          }),
          `${name} primary action hit`,
        ).toBe(true);
        await page.screenshot({
          path: `${shots}/login-${width}-${key}.png`,
          animations: "disabled",
        });
        await tab.focus();
        let reached = false;
        for (let i = 0; i < 10; i++) {
          await page.keyboard.press("Tab");
          await expect(dialog.locator(":focus")).toHaveCount(1);
          await expect(hidden.locator(":focus")).toHaveCount(0);
          if (await active.locator(":focus").count()) reached = true;
        }
        expect(reached).toBe(true);
      }
    });
    test("long name keeps suffix and legacy typography", async ({ page }) => {
      await open(page, [long]);
      const name = page.getByTitle(long.fileName);
      await expect(name).toHaveCSS("font-weight", "500");
      await expect(name).toHaveCSS("font-size", width < 500 ? "15px" : "14px");
      const stem = name.locator(".file-stem");
      await expect(stem).toHaveCSS("text-overflow", "ellipsis");
      await expect(stem).toHaveCSS("white-space", "nowrap");
      const ext = name.locator(".file-extension");
      await expect(ext).toHaveText(".mkv");
      await expect(ext).toHaveCSS("white-space", "nowrap");
      expect(
        await ext.evaluate((el) => {
          const r = el.getBoundingClientRect();
          const p = el.parentElement!.getBoundingClientRect();
          return (
            el.getClientRects().length === 1 &&
            r.right <= p.right &&
            r.left >= p.left &&
            r.top >= p.top &&
            r.bottom <= p.bottom
          );
        }),
      ).toBe(true);
      await page.screenshot({ path: `${shots}/long-name-${width}.png` });
    });
    test("grid actions span card contents and align at bottom", async ({
      page,
    }) => {
      await open(page, [folder, long, video]);
      await page.getByRole("button", { name: "缩略图视图" }).click();
      const grid = page.locator("#fileGridContainer");
      await expect(grid.locator(":scope > *")).toHaveCount(3);
      const cards = await grid.evaluate((g) =>
        Array.from(g.children, (c) => {
          const r = c.getBoundingClientRect();
          const buttons = Array.from(c.querySelectorAll("button"), (b) =>
            b.getBoundingClientRect(),
          );
          return {
            top: r.top,
            bottom: buttons.at(-1)!.bottom,
            inset: r.bottom - buttons.at(-1)!.bottom,
            widths: buttons.map((b) => Math.round(r.width - b.width)),
          };
        }),
      );
      for (const [i, c] of cards.entries()) {
        expect(c.widths).toEqual(Array(i ? 3 : 2).fill(26));
        expect(c.inset).toBe(13);
        for (const other of cards.filter((o) => o.top === c.top))
          expect(c.bottom).toBe(other.bottom);
      }
      expect(await grid.evaluate((g) => g.scrollWidth <= g.clientWidth)).toBe(
        true,
      );
      await page.screenshot({ path: `${shots}/grid-regression-${width}.png` });
    });
  });
test("search 401 opens React login without leaving root", async ({ page }) => {
  await open(page);
  await page.route("**/api/files/search?*", (route) =>
    route.fulfill({ status: 401, json: { code: 401, error: "未登录" } }),
  );
  await page.getByLabel("搜索我的网盘全部文件").fill("movie");
  const alert = page.locator("#fileTableBody [role=alert]");
  await expect(alert).toContainText("登录状态已失效");
  expect(await alert.locator("a").count()).toBe(0);
  await alert.getByRole("button", { name: /立即登录/ }).click();
  await expect(
    page.getByRole("dialog", { name: "光鸭网盘 · 账号登录" }),
  ).toBeVisible();
  expect(new URL(page.url()).pathname).toBe("/");
});
