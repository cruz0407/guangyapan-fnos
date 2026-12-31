import { test, expect, type Locator, type Page } from "@playwright/test";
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

/** Strips emoji/pictographs so legacy emoji-prefixed labels compare fairly. */
function normalize(value: string): string {
  return value
    .replace(/\p{Extended_Pictographic}|\u{FE0F}/gu, "")
    .replace(/\s+/g, " ")
    .trim()
    .toLowerCase();
}

// The legacy JS kept its own internal root label ("网盘文件") while the initial
// breadcrumb markup shows "全部文件". The React shell uses "全部文件"
// consistently; both names refer to the same root folder.
function canonical(value: string): string {
  return value.replaceAll("网盘文件", "全部文件");
}

// Live telemetry strings (speed meter / ETA) depend on polling timing.
const DYNAMIC_COPY = /当前无进行中的任务|kb\/s|mb\/s|剩余 \d/;

interface Control {
  tag: string;
  names: string[];
}

async function collectControls(page: Page): Promise<Control[]> {
  return page.evaluate(() => {
    const norm = (value: string) =>
      value
        .replace(/\p{Extended_Pictographic}|\u{FE0F}/gu, "")
        .replace(/\s+/g, " ")
        .trim()
        .toLowerCase();
    const visible = (el: Element) => {
      const rect = el.getBoundingClientRect();
      const style = getComputedStyle(el);
      return (
        rect.width > 0 &&
        rect.height > 0 &&
        style.visibility !== "hidden" &&
        style.display !== "none" &&
        el.getClientRects().length > 0
      );
    };
    const out: Array<{ tag: string; names: string[] }> = [];
    const selector =
      'button, [role="button"], a, [role="tab"], input:not([type="hidden"]), select, textarea';
    for (const el of Array.from(document.querySelectorAll(selector))) {
      if (!visible(el)) continue;
      if (el.closest('[aria-hidden="true"]')) continue;
      const tag = el.tagName.toLowerCase();
      const names = new Set<string>();
      const add = (value: string | null | undefined) => {
        const cleaned = norm(value ?? "");
        if (cleaned) names.add(cleaned);
      };
      add(el.getAttribute("aria-label"));
      add(el.getAttribute("title"));
      add(el.getAttribute("placeholder"));
      if (tag === "select") {
        const select = el as HTMLSelectElement;
        add(select.options[select.selectedIndex]?.text);
        // All option labels identify the same filter list on both sides.
        for (const option of Array.from(select.options)) add(option.text);
      } else if (tag === "input" || tag === "textarea") {
        const input = el as HTMLInputElement;
        if (
          input.type === "number" ||
          input.type === "text" ||
          input.type === "search"
        )
          add(input.value);
        const label = el.closest("label");
        if (label) {
          const clone = label.cloneNode(true) as HTMLElement;
          clone
            .querySelectorAll("input, select, textarea")
            .forEach((n) => n.remove());
          add(clone.innerText);
        }
        if (input.type === "checkbox" || input.type === "radio")
          add("checkbox");
      } else {
        const text = (el as HTMLElement).innerText ?? "";
        add(text);
      }
      if (names.size === 0) continue;
      out.push({ tag, names: Array.from(names) });
    }
    return out;
  });
}

/** Visible leaf copy snippets (legacy page) for word-level parity checks. */
async function collectCopy(
  page: Page,
): Promise<{ snippets: string[]; all: string }> {
  return page.evaluate(() => {
    const norm = (value: string) =>
      value
        .replace(/\p{Extended_Pictographic}|\u{FE0F}/gu, "")
        .replace(/\s+/g, " ")
        .trim()
        .toLowerCase();
    const snippets: string[] = [];
    for (const el of Array.from(
      document.querySelectorAll(
        "p, span, div, label, strong, em, small, code, h1, h2, h3, h4, li, td, th, button, a",
      ),
    )) {
      if (el.closest('script, style, [aria-hidden="true"], .sr-only')) continue;
      if (el.children.length > 0) continue;
      const rect = el.getBoundingClientRect();
      const style = getComputedStyle(el);
      if (
        rect.width <= 0 ||
        rect.height <= 0 ||
        style.display === "none" ||
        style.visibility === "hidden"
      )
        continue;
      const text = norm(el.textContent ?? "");
      if (text.length >= 4) snippets.push(text);
    }
    return {
      snippets: Array.from(new Set(snippets)),
      all: norm(document.body.innerText),
    };
  });
}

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

/** A legacy control is covered when any of its labels matches a new label. */
function missingLabels(old: Control[], neu: Control[]): string[] {
  const newNames = new Set<string>();
  for (const control of neu)
    for (const name of control.names) newNames.add(name);
  const newJoined = Array.from(newNames).join(" | ");
  const missing: string[] = [];
  for (const control of old) {
    const covered = control.names.some(
      (name) =>
        newNames.has(name) || (name.length >= 3 && newJoined.includes(name)),
    );
    if (!covered)
      missing.push(`${control.tag}:${control.names.join("/").slice(0, 60)}`);
  }
  return missing;
}

test.describe("legacy vs React parity", () => {
  test("every legacy view keeps its visible controls, layout geometry and screenshots across the viewport/theme matrix", async ({
    page,
  }) => {
    test.setTimeout(600000);
    const state = createShellState({
      strmEnabled: true,
      files: {
        list: [
          { fileId: "d-movies", fileName: "Movies", resType: 2, fileSize: 0 },
          { fileId: "f-1", fileName: "a.mp4", resType: 1, fileSize: 1024 },
          { fileId: "f-2", fileName: "clip.mkv", resType: 1, fileSize: 2048 },
          { fileId: "f-3", fileName: "notes.txt", resType: 1, fileSize: 12 },
        ],
        total: 4,
      },
    });
    await installShellRoutes(page, state);
    const failures: string[] = [];
    for (const width of [320, 375, 430, 768, 1024, 1440]) {
      await page.setViewportSize({ width, height: 900 });
      for (const theme of ["dark", "light"] as const) {
        for (const view of VIEWS) {
          await openOldView(page, view);
          await setTheme(page, theme, true);
          await page.screenshot({
            path: `${SHOTS}/old-${view}-${width}-${theme}.png`,
          });
          const oldControls = await collectControls(page);
          const oldCopy = await collectCopy(page);
          const oldMetrics = await collectMetrics(page);

          await openNewView(page, view);
          await setTheme(page, theme, false);
          await page.screenshot({
            path: `${SHOTS}/new-${view}-${width}-${theme}.png`,
          });
          const newControls = await collectControls(page);
          const newCopy = await collectCopy(page);
          const newMetrics = await collectMetrics(page);

          const missing = missingLabels(oldControls, newControls);
          if (missing.length > 0)
            failures.push(
              `controls ${view}@${width}-${theme}: ${missing.join(", ")}`,
            );
          const missingCopy = oldCopy.snippets
            .filter((snippet) => !DYNAMIC_COPY.test(snippet))
            .filter(
              (snippet) => !canonical(newCopy.all).includes(canonical(snippet)),
            );
          if (missingCopy.length > 0)
            failures.push(
              `copy ${view}@${width}-${theme}: ${missingCopy
                .map((snippet) => snippet.slice(0, 48))
                .join(" || ")}`,
            );
          if (oldMetrics.rail && newMetrics.rail) {
            for (const key of ["w", "h"] as const) {
              if (Math.abs(oldMetrics.rail[key] - newMetrics.rail[key]) > 8)
                failures.push(
                  `rail.${key} ${view}@${width}-${theme}: old=${oldMetrics.rail[key]} new=${newMetrics.rail[key]}`,
                );
            }
          }
          if (oldMetrics.header && newMetrics.header) {
            if (Math.abs(oldMetrics.header.h - newMetrics.header.h) > 8)
              failures.push(
                `header.h ${view}@${width}-${theme}: old=${oldMetrics.header.h} new=${newMetrics.header.h}`,
              );
          }
          if (newMetrics.bodyOverflow > 1)
            failures.push(
              `overflow ${view}@${width}-${theme}: ${newMetrics.bodyOverflow}`,
            );
        }
      }
    }
    if (failures.length > 0) {
      console.log(`PARITY_DIFFS\n${failures.join("\n")}`);
    }
    expect(failures).toEqual([]);
  });

  test("legacy dialogs exist in React with the same titles, buttons and screenshots", async ({
    page,
  }) => {
    test.setTimeout(300000);
    await installShellRoutes(page, createShellState({ strmEnabled: true }));
    await page.setViewportSize({ width: 1440, height: 900 });

    const dialogTitle = async (dialog: Locator) => {
      const title = dialog.locator(".modal-title, h2, header strong").first();
      if ((await title.count()) === 0) return "";
      return normalize(await title.innerText());
    };
    const buttonLabels = async (dialog: Locator) =>
      (
        await dialog.evaluate((el) =>
          Array.from(el.querySelectorAll("button"))
            .filter((node) => {
              const rect = node.getBoundingClientRect();
              const style = getComputedStyle(node);
              return (
                rect.width > 0 &&
                rect.height > 0 &&
                style.display !== "none" &&
                style.visibility !== "hidden"
              );
            })
            .map((node) => (node as HTMLElement).innerText),
        )
      ).map((text) => normalize(text));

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
          await page.evaluate(() =>
            (
              globalThis as unknown as { openLoginModal?: () => void }
            ).openLoginModal?.(),
          );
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
      // Legacy dialog.
      await entry.oldOpen(page);
      const oldDialog = page
        .locator('.modal-backdrop[style*="flex"] [role="dialog"], dialog[open]')
        .first();
      await expect(oldDialog, `old ${entry.name}`).toBeVisible();
      const oldTitle = await dialogTitle(oldDialog);
      const oldButtons = await buttonLabels(oldDialog);
      await page.screenshot({ path: `${SHOTS}/old-dialog-${entry.name}.png` });
      await page.keyboard.press("Escape");
      await page.evaluate(() => {
        for (const el of document.querySelectorAll<HTMLElement>(
          '.modal-backdrop[style*="flex"]',
        ))
          el.style.display = "none";
        document
          .querySelectorAll<HTMLDialogElement>("dialog[open]")
          .forEach((dialog) => dialog.close());
      });

      // React dialog.
      await entry.newOpen(page);
      const newDialog = page.locator('[role="dialog"]').last();
      await expect(newDialog, `new ${entry.name}`).toBeVisible();
      await page.screenshot({ path: `${SHOTS}/new-dialog-${entry.name}.png` });
      const newTitle = await dialogTitle(newDialog);
      const newButtons = await buttonLabels(newDialog);
      for (let attempt = 0; attempt < 4; attempt += 1) {
        if ((await page.locator('[role="dialog"]').count()) === 0) break;
        await page.keyboard.press("Escape");
        await page.waitForTimeout(50);
      }
      await expect(
        page.locator('[role="dialog"]'),
        `new ${entry.name} closes`,
      ).toHaveCount(0);

      console.log(
        `DIALOG ${entry.name} old="${oldTitle}" new="${newTitle}" oldBtns=${oldButtons.length} newBtns=${newButtons.length}`,
      );
      if (entry.title && newTitle !== normalize(entry.title))
        failures.push(`title ${entry.name}: new="${newTitle}"`);
      if (oldTitle && normalize(oldTitle) !== normalize(newTitle))
        failures.push(
          `title ${entry.name}: old="${oldTitle}" new="${newTitle}"`,
        );
      for (const label of oldButtons) {
        if (label.length < 2 || label === "×") continue;
        if (
          !newButtons.some((candidate) =>
            canonical(candidate).includes(canonical(label)),
          )
        )
          failures.push(`button ${entry.name}: missing "${label}"`);
      }
      if (newButtons.length === 0)
        failures.push(`buttons ${entry.name}: none rendered`);
    }
    if (failures.length > 0) {
      console.log(`PARITY_DIALOG_DIFFS\n${failures.join("\n")}`);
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
    await page.screenshot({ path: `${SHOTS}/new-dialog-preview.png` });
    const newPreviewText = await newPreview.innerText();
    expect(normalize(newPreviewText)).toContain("synthetic text");
    expect(normalize(oldPreviewText)).toContain("synthetic text");
    await page.keyboard.press("Escape");
    await expect(newPreview).toHaveCount(0);

    // Delete confirmation on the same row.
    await page.getByRole("button", { name: "删除：a.mp4" }).click();
    await expect(page.getByRole("dialog", { name: "确认删除" })).toBeVisible();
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
            current_version: "1.4.0",
            latest_version: hasUpdate ? "1.5.0" : "1.4.0",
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
