import { test, expect, type Page } from "@playwright/test";
import { mkdirSync } from "node:fs";
import { resolve } from "node:path";
import { startLoopback, type Loopback } from "./support/loopback";
import { createShellState, installShellRoutes } from "./support/shell-api";

// Real old-vs-new parity acceptance: opens the sealed legacy UI (`/legacy/`)
// and the React UI (`/next/`) against the same synthetic same-origin backend
// and asserts that every visible legacy control label, layout geometry and
// dialog has an equivalent, interactive counterpart in the React product.
// Screenshots are saved as old-*/new-* pairs for review.

const EVIDENCE_DIR =
  process.env.WEB_V2_EVIDENCE_DIR ||
  resolve(process.cwd(), "test-results", "web-v2-evidence");
const SHOTS = `${EVIDENCE_DIR}/screenshots`;

let loopback: Loopback;
test.beforeAll(async () => {
  mkdirSync(SHOTS, { recursive: true });
  loopback = await startLoopback();
});
test.afterAll(async () => {
  await loopback.cleanup();
});

type View =
  "files" | "transfers" | "offline" | "strm" | "logs" | "trash" | "settings";
const VIEWS: View[] = [
  "files",
  "transfers",
  "offline",
  "strm",
  "logs",
  "trash",
  "settings",
];
const OLD_NAV: Record<View, string> = {
  files: "#navFiles",
  transfers: "#navTransfers",
  offline: "#navOffline",
  strm: "#navStrm",
  logs: "#navLogs",
  trash: "#navTrash",
  settings: "#navSettings",
};

import {
  canonical,
  compare,
  dialogSnapshot,
  settle,
  snapshot,
} from "./support/parity";
interface Metrics {
  rail: { w: number; h: number; x: number; y: number } | null;
  header: { w: number; h: number; x: number; y: number } | null;
  card: { w: number; h: number; x: number; y: number } | null;
  bodyOverflow: number;
}

async function collectMetrics(page: Page): Promise<Metrics> {
  return page.evaluate(() => {
    const rect = (selector: string) => {
      const el = document.querySelector(selector);
      if (!el) return null;
      const r = el.getBoundingClientRect();
      return {
        w: Math.round(r.width),
        h: Math.round(r.height),
        x: Math.round(r.x),
        y: Math.round(r.y),
      };
    };
    return {
      rail: rect("#nav-rail"),
      header: rect("#top-header"),
      card: rect(".content-view.active .official-card"),
      bodyOverflow: document.documentElement.scrollWidth - window.innerWidth,
    };
  });
}

async function openOldView(page: Page, view: View) {
  await page.goto(`${loopback.origin}/legacy/`);
  await page.waitForSelector("#fileTableBody");
  if (view !== "files") {
    await page.click(OLD_NAV[view]);
    await page.waitForTimeout(250);
  }
  await page.waitForTimeout(350);
}

async function openNewView(page: Page, view: View) {
  await page.goto(`${loopback.origin}/next/#/${view}`);
  await page.waitForTimeout(600);
}

async function setTheme(page: Page, theme: "dark" | "light", old: boolean) {
  await page.evaluate(
    ({ theme, old }) => {
      document.body.setAttribute("data-theme", theme);
      if (!old) {
        document.documentElement.dataset.theme = theme;
        localStorage.setItem("gyp_theme", theme);
      }
    },
    { theme, old },
  );
  await page.waitForTimeout(80);
}

async function captureView(page: Page, path: string) {
  await settle(page);
  const data = await snapshot(page.locator("body"));
  const metrics = await collectMetrics(page);
  const copy = await page.evaluate(() => {
    const walker = document.createTreeWalker(
      document.body,
      NodeFilter.SHOW_TEXT,
    );
    const snippets: string[] = [];
    while (walker.nextNode()) {
      const node = walker.currentNode;
      const parent = node.parentElement!;
      if (
        !node.textContent?.trim() ||
        parent.closest("script,style,.sr-only,#globalSpeedMeter,option") ||
        !parent.checkVisibility({
          checkOpacity: true,
          checkVisibilityCSS: true,
        })
      )
        continue;
      const range = document.createRange();
      range.selectNodeContents(node);
      if (range.getBoundingClientRect().width) snippets.push(node.textContent);
    }
    return { snippets, all: document.body.innerText };
  });
  await page.screenshot({ path, animations: "disabled" });
  return { ...data, metrics, copy };
}

test.describe("legacy vs React parity", () => {
  test("every legacy view keeps its visible controls, geometry and copy", async ({
    page,
  }) => {
    test.setTimeout(600000);
    await installShellRoutes(page, createShellState({ strmEnabled: true }));
    const failures: string[] = [];
    for (const width of [320, 375, 390, 430, 768, 1024, 1440, 1512]) {
      await page.setViewportSize({
        width,
        height: width === 1512 ? 1058 : 900,
      });
      for (const theme of ["dark", "light"] as const)
        for (const view of VIEWS) {
          const id = `${view}-${width}-${theme}`;
          await openOldView(page, view);
          await setTheme(page, theme, true);
          const old = await captureView(page, `${SHOTS}/old-${id}.png`);
          await openNewView(page, view);
          await setTheme(page, theme, false);
          const next = await captureView(page, `${SHOTS}/new-${id}.png`);
          const diffs = compare(view, old, next);
          const text = canonical(next.copy.all).replaceAll(" ", "");
          for (const snippet of old.copy.snippets.map(canonical))
            if (snippet && !text.includes(snippet.replaceAll(" ", "")))
              diffs.push(`copy ${snippet}`);
          for (const area of ["rail", "header", "card"] as const) {
            const a = old.metrics[area],
              b = next.metrics[area];
            if (!a || !b) {
              if (a !== b || area !== "card") diffs.push(`missing ${area}`);
              continue;
            }
            for (const k of ["x", "y", "w", "h"] as const)
              if (Math.abs(a[k] - b[k]) > 8)
                diffs.push(`${area}.${k} ${a[k]}→${b[k]}`);
          }
          if (next.metrics.bodyOverflow > 0)
            diffs.push(`overflow ${next.metrics.bodyOverflow}`);
          if (diffs.length) {
            console.log(id, JSON.stringify(diffs));
            failures.push(`${id} ${diffs.join("; ")}`);
          }
        }
    }
    expect(failures).toEqual([]);
  });
  test("legacy dialogs match React titles and visible controls in both directions", async ({
    page,
  }) => {
    test.setTimeout(300000);
    await installShellRoutes(page, createShellState({ strmEnabled: true }));
    await page.setViewportSize({ width: 1440, height: 900 });
    const cases: Array<{
      name: string;
      oldOpen: (page: Page) => Promise<void>;
      newOpen: (page: Page) => Promise<void>;
      title?: string;
    }> = [
      {
        name: "upload",
        title: "上传文件到光鸭网盘",
        oldOpen: async (page) => {
          await openOldView(page, "files");
          await page.click("#uploadDropdownBtn");
          await page.click("#uploadDropdownMenu .dropdown-item >> nth=0");
        },
        newOpen: async (page) => {
          await openNewView(page, "files");
          await page.getByRole("button", { name: "上传", exact: true }).click();
          await page.getByRole("menuitem", { name: /上传文件$/ }).click();
        },
      },
      {
        name: "folder-upload",
        title: "上传文件夹到光鸭网盘",
        oldOpen: async (page) => {
          await openOldView(page, "files");
          await page.click("#uploadDropdownBtn");
          await page.click("#uploadDropdownMenu .dropdown-item >> nth=1");
        },
        newOpen: async (page) => {
          await openNewView(page, "files");
          await page.getByRole("button", { name: "上传", exact: true }).click();
          await page.getByRole("menuitem", { name: /上传文件夹$/ }).click();
        },
      },
      {
        name: "cloudadd",
        title: "云添加任务解析",
        oldOpen: async (page) => {
          await openOldView(page, "files");
          await page.click('#view-files button:has-text("云添加")');
        },
        newOpen: async (page) => {
          await openNewView(page, "files");
          await page.getByRole("button", { name: /云添加/ }).click();
        },
      },
      {
        name: "organize",
        oldOpen: async (page) => {
          await openOldView(page, "files");
          await page
            .locator('#fileTableBody button:has-text("整理与详情")')
            .first()
            .click();
        },
        newOpen: async (page) => {
          await openNewView(page, "files");
          await page.getByRole("button", { name: "整理与详情：a.mp4" }).click();
        },
      },
      {
        name: "download-confirm",
        title: "下载文件到 NAS",
        oldOpen: async (page) => {
          await openOldView(page, "files");
          await page
            .locator('#fileTableBody button:has-text("下载到NAS")')
            .nth(1)
            .click();
        },
        newOpen: async (page) => {
          await openNewView(page, "files");
          await page.getByRole("button", { name: "下载到NAS：a.mp4" }).click();
        },
      },
      {
        name: "share",
        oldOpen: async (page) => {
          await openOldView(page, "files");
          await page.click('#view-files button:has-text("转存分享")');
        },
        newOpen: async (page) => {
          await openNewView(page, "files");
          await page.getByRole("button", { name: /转存分享/ }).click();
        },
      },
      {
        name: "quick-strm",
        title: "一键生成 STRM 流媒体映射",
        oldOpen: async (page) => {
          await openOldView(page, "files");
          await page
            .locator('#fileTableBody button:has-text("STRM")')
            .first()
            .click();
        },
        newOpen: async (page) => {
          await openNewView(page, "files");
          await page.getByRole("button", { name: "生成 STRM：Movies" }).click();
        },
      },
      {
        name: "folder-picker",
        oldOpen: async (page) => {
          await openOldView(page, "settings");
          await page
            .locator('#view-settings button:has-text("浏览")')
            .first()
            .click();
        },
        newOpen: async (page) => {
          await openNewView(page, "settings");
          await page.getByRole("button", { name: "浏览..." }).click();
        },
      },
      {
        name: "transfer-limit",
        title: "传输限速",
        oldOpen: async (page) => {
          await openOldView(page, "transfers");
          await page.evaluate(() =>
            (
              globalThis as unknown as { openTransferLimitModal?: () => void }
            ).openTransferLimitModal?.(),
          );
        },
        newOpen: async (page) => {
          await openNewView(page, "transfers");
          await page.locator("#transferLimitChip").click();
        },
      },
      {
        name: "nas-file-picker",
        oldOpen: async (page) => {
          await openOldView(page, "files");
          await page.click("#uploadDropdownBtn");
          await page.click("#uploadDropdownMenu .dropdown-item >> nth=0");
          await page.evaluate(() =>
            (
              globalThis as unknown as {
                openNasFilePickerModal?: (cb: unknown) => void;
              }
            ).openNasFilePickerModal?.(() => {}),
          );
        },
        newOpen: async (page) => {
          await openNewView(page, "files");
          await page.getByRole("button", { name: "上传", exact: true }).click();
          await page.getByRole("menuitem", { name: /上传文件$/ }).click();
          await page.getByRole("button", { name: "浏览 NAS" }).click();
        },
      },
      {
        name: "upload-target-tree",
        oldOpen: async (page) => {
          await openOldView(page, "files");
          await page.click("#uploadDropdownBtn");
          await page.click("#uploadDropdownMenu .dropdown-item >> nth=0");
          await page.evaluate(() =>
            (
              globalThis as unknown as {
                chooseUploadCloudFolder?: () => void;
              }
            ).chooseUploadCloudFolder?.(),
          );
        },
        newOpen: async (page) => {
          await openNewView(page, "files");
          await page.getByRole("button", { name: "上传", exact: true }).click();
          await page.getByRole("menuitem", { name: /上传文件$/ }).click();
          await page.getByRole("button", { name: /更改目录/ }).click();
        },
      },
      {
        name: "login",
        title: "光鸭网盘 · 账号登录",
        oldOpen: async (page) => {
          await openOldView(page, "files");
          await page.locator("#userCardBox").hover();
          await page.getByRole("button", { name: /切换\/重新登录/ }).click();
        },
        newOpen: async (page) => {
          await openNewView(page, "files");
          await page.locator("#userCardBox").hover();
          await page.getByRole("button", { name: "切换/重新登录" }).click();
        },
      },
    ];

    const failures: string[] = [];
    for (const entry of cases) {
      const capture = async (legacy: boolean) => {
        await (legacy ? entry.oldOpen : entry.newOpen)(page);
        const dialog = legacy
          ? page
              .locator(
                '.modal-backdrop[style*="flex"] [role="dialog"], dialog[open]',
              )
              .first()
          : page.locator("[role=dialog]").last();
        const states = [];
        const tabs = entry.name === "login" ? ["Qr", "Sms", "Token"] : [""];
        for (const [i, tab] of tabs.entries()) {
          if (tab)
            await (
              legacy
                ? dialog.locator(`#tabLogin${tab}`)
                : dialog.getByRole("tab").nth(i)
            ).click();
          const path = `${SHOTS}/${legacy ? "old" : "new"}-dialog-${entry.name}${i ? `-${tab}` : ""}.png`;
          states.push(await dialogSnapshot(dialog, path));
        }
        for (
          let attempt = 0;
          attempt < 4 && (await dialog.isVisible());
          attempt++
        ) {
          await page.keyboard.press("Escape");
          await page.waitForTimeout(60);
        }
        if (!legacy) await expect(page.locator("[role=dialog]")).toHaveCount(0);
        return states;
      };
      const old = await capture(true);
      const next = await capture(false);
      for (const [i, before] of old.entries()) {
        const after = next[i]!;
        const name = entry.name;
        console.log(
          "DIALOG",
          name,
          before.title,
          after.title,
          before.controls.length,
          after.controls.length,
        );
        if (entry.title) expect(after.title).toBe(canonical(entry.title));
        if (name === "upload-target-tree") {
          expect(before.title).toBe("保存到网盘目录");
          expect(after.title).toBe("选择上传目标目录");
        } else if (before.title !== after.title)
          failures.push(`title ${name}: ${before.title} → ${after.title}`);
        if (name === "login") {
          const count = [6, 6, 5][i];
          for (const state of [before, after])
            expect(
              state.controls.filter((c) => c.kind === "button"),
            ).toHaveLength(count!);
        }
        const diff = compare(name, before, after);
        console.log(name, JSON.stringify(diff));
        failures.push(...diff);
      }
    }
    expect(failures).toEqual([]);
  });
  test("legacy and React both drive the mobile row actions (••• toggle, preview, delete confirm)", async ({
    page,
  }) => {
    test.setTimeout(180000);
    await installShellRoutes(page, createShellState());
    await page.setViewportSize({ width: 375, height: 812 });

    // Legacy mobile row: expand the actions, open the text preview.
    await openOldView(page, "files");
    await page
      .locator("#fileTableBody tr", { has: page.locator(".preview-text") })
      .first()
      .locator(".file-more")
      .click();
    await page.locator("#fileTableBody .preview-text").first().click();
    await expect(page.locator("#textPreviewDialog[open]")).toBeVisible();
    await settle(page);
    await page.screenshot({ path: `${SHOTS}/old-dialog-preview.png` });
    const oldPreviewText = await page.locator("#textPreviewBody").innerText();
    await page.keyboard.press("Escape");
    await expect(page.locator("#textPreviewDialog[open]")).toHaveCount(0);

    // React mobile row: same toggle, same preview body, same dialog.
    await openNewView(page, "files");
    await expect(
      page.getByRole("button", { name: "预览文本：a.mp4" }),
    ).toHaveCount(0);
    await page.getByRole("button", { name: "更多操作：a.mp4" }).click();
    await page.getByRole("button", { name: "预览文本：a.mp4" }).click();
    const newPreview = page.locator('[role="dialog"]');
    await expect(newPreview.locator("pre")).toBeVisible();
    await settle(page);
    await page.screenshot({ path: `${SHOTS}/new-dialog-preview.png` });
    const newPreviewText = await newPreview.innerText();
    expect(canonical(newPreviewText)).toContain("synthetic text");
    expect(canonical(oldPreviewText)).toContain("synthetic text");
    await page.keyboard.press("Escape");
    await expect(newPreview).toHaveCount(0);

    // Delete confirmation on the same row.
    await page.getByRole("button", { name: "删除：a.mp4" }).click();
    await expect(page.getByRole("dialog", { name: "确认删除" })).toBeVisible();
    await settle(page);
    await page.screenshot({ path: `${SHOTS}/new-dialog-delete.png` });
    await page.keyboard.press("Escape");
  });

  test("settings dock update badge follows the legacy update check result", async ({
    page,
  }) => {
    test.setTimeout(60000);
    let hasUpdate = true;
    await installShellRoutes(page, createShellState());
    await page.route(
      (url) => url.pathname === "/api/version/check",
      (route) =>
        route.fulfill({
          json: {
            current_version: "1.4.4",
            latest_version: hasUpdate ? "1.5.0" : "1.4.4",
            has_update: hasUpdate,
            release_url: "https://github.com/cruz0407/guangyapan-fnos/releases",
            release_title: "",
            release_notes: "",
            published_at: "",
            error: null,
          },
        }),
    );
    await page.setViewportSize({ width: 1440, height: 900 });
    await openNewView(page, "settings");
    await expect(page.locator("#settingsUpdateBadge")).toBeVisible();
    await expect(
      page.getByRole("button", { name: /🔍 检查更新/ }),
    ).toBeVisible();

    // Legacy: a second manual check with no update hides the dock dot.
    hasUpdate = false;
    await page.getByRole("button", { name: /🔍 检查更新/ }).click();
    await expect(page.locator("#settingsUpdateBadge")).toBeHidden();
  });
});
