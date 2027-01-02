import { test, expect, type Locator, type Page } from "@playwright/test";
import { mkdirSync } from "node:fs";
import { resolve } from "node:path";
import { startLoopback, type Loopback } from "./support/loopback";
import { createShellState, installShellRoutes } from "./support/shell-api";
import { canonical, settle } from "./support/parity";

// Deep dialog layout acceptance: opens each legacy dialog and its React
// counterpart with the same synthetic backend data, then asserts the modal
// box, every visible control's relative geometry, inner overflow and button
// hit targets. Old/new screenshots are saved as review pairs.

const EVIDENCE_DIR =
  process.env.WEB_V2_EVIDENCE_DIR ||
  resolve(process.cwd(), "test-results", "web-v2-evidence");
const SHOTS = `${EVIDENCE_DIR}/screenshots`;

let loopback: Loopback;
test.beforeAll(async () => {
  mkdirSync(SHOTS, { recursive: true });
  loopback = await startLoopback();
});
test.afterAll(async () => await loopback.cleanup());

const RESOLVED = {
  success: true,
  type: "bt",
  title: "Fixture Pack",
  url: "magnet:?xt=urn:btih:fixture",
  totalSize: 33215897600,
  formattedTotalSize: "30.94 GB",
  hasSubfiles: true,
  files: [
    {
      fileIndex: 0,
      fileName: "Movie.2024.1080p.mkv",
      fileSize: 30000000000,
      formattedSize: "27.94 GB",
      selected: true,
    },
    {
      fileIndex: 1,
      fileName: "Movie.2024.1080p.nfo",
      fileSize: 200000,
      formattedSize: "195.31 KB",
      selected: true,
    },
    {
      fileIndex: 2,
      fileName: "Cover.jpg",
      fileSize: 2000000,
      formattedSize: "1.91 MB",
      selected: false,
    },
  ],
};

async function setup(page: Page) {
  page.setDefaultTimeout(12000);
  await installShellRoutes(
    page,
    createShellState({
      strmEnabled: true,
      files: {
        list: [
          { fileId: "f-1", fileName: "a.mp4", resType: 1, fileSize: 1024 },
          { fileId: "f-2", fileName: "clip.mkv", resType: 1, fileSize: 2048 },
          { fileId: "f-3", fileName: "notes.txt", resType: 1, fileSize: 12 },
          { fileId: "d-movies", fileName: "Movies", resType: 2, fileSize: 0 },
          {
            fileId: "d-cloud",
            fileName: "来自：云添加",
            resType: 2,
            fileSize: 0,
          },
        ],
        total: 5,
      },
    }),
  );
  await page.route("**/api/cloud-add/resolve", (route) =>
    route.fulfill({ json: RESOLVED }),
  );
  await page.route("**/api/cloud-add/tasks*", (route) =>
    route.fulfill({
      json: {
        list: [
          {
            taskId: "t-fail",
            status: 3,
            errCode: 353,
            errMsg: "文件违规",
            fileName: "Bad.mp4",
            totalSize: 0,
          },
        ],
        statusCounts: [],
      },
    }),
  );
  await page.route("**/api/share/roots", (route) =>
    route.fulfill({
      json: {
        items: [
          { id: "i0", name: "Docs", type: "directory" },
          { id: "i1", name: "movie.mp4", type: "file", size: 10 },
        ],
        page: 0,
        has_more: false,
      },
    }),
  );
}

async function setTheme(page: Page, theme: "dark" | "light", legacy: boolean) {
  await page.evaluate(
    ({ theme, legacy }) => {
      document.body.setAttribute("data-theme", theme);
      if (!legacy) {
        document.documentElement.dataset.theme = theme;
        localStorage.setItem("gyp_theme", theme);
      }
    },
    { theme, legacy },
  );
  await page.waitForTimeout(60);
}

async function oldView(page: Page, view: string) {
  await page.goto(`${loopback.origin}/legacy/`);
  await page.waitForSelector("#fileTableBody");
  if (view !== "files") {
    await page.click(`#nav${view[0]!.toUpperCase()}${view.slice(1)}`);
    await page.waitForTimeout(200);
  }
  await page.waitForTimeout(250);
}

async function newView(page: Page, view: string) {
  await page.goto(`${loopback.origin}/next/#/${view}`);
  await page.waitForTimeout(650);
}

interface MeasureItem {
  kind: string;
  name: string;
  r: [number, number, number, number];
  inViewport: boolean;
  hit: boolean;
}
interface Measure {
  box: { r: [number, number, number, number]; radius: string; padding: string };
  controls: MeasureItem[];
  overflow: string[];
}

async function measure(dialog: Locator): Promise<Measure> {
  const page = dialog.page();
  await expect(dialog).toBeVisible();
  await settle(page);
  const result = await dialog.evaluate((root) => {
    const boxRect = root.getBoundingClientRect();
    const visible = (el: Element) => {
      const r = el.getBoundingClientRect();
      return (
        el.checkVisibility({ checkOpacity: true, checkVisibilityCSS: true }) &&
        r.width > 0 &&
        r.height > 0
      );
    };
    const clipped: string[] = [];
    const containers =
      ".modal,.modal-body,.modal-footer,#cloudAddStep1,#cloudAddStep2,#cloudAddFileListContainer,.cloud-add-footer,#shareInputs,#shareReceive,#shareItems,.cloud-tree-container,.fs-browser-list,#uploadSectionNas,#uploadSectionBrowser,#uploadNasFileList,#uploadBrowserFileList";
    for (const el of [root, ...root.querySelectorAll(containers)]) {
      if (!visible(el)) continue;
      const r = el.getBoundingClientRect();
      if (
        el.scrollWidth > el.clientWidth + 1 ||
        r.left < -0.5 ||
        r.right > innerWidth + 0.5
      )
        clipped.push(
          `${el.id || el.className || el.tagName}: ${el.scrollWidth}/${el.clientWidth} [${Math.round(r.left)},${Math.round(r.right)}]`,
        );
    }
    const controls: MeasureItem[] = [];
    for (const el of root.querySelectorAll<HTMLElement>(
      "button,[role=button],a,[role=tab],input,select,textarea,[role=treeitem],.cloud-tree-node,#uploadNasEmptyCard,#folderUploadNasEmptyCard,#nasFilePickerList .fs-folder-left,#folderPickerList .fs-folder-left",
    )) {
      if (!visible(el)) continue;
      const r = el.getBoundingClientRect();
      let kind = "button";
      let name =
        el.innerText.trim() || el.getAttribute("aria-label") || el.title || "";
      if (el instanceof HTMLInputElement || el instanceof HTMLTextAreaElement) {
        kind = el.type;
        name = el.placeholder || el.getAttribute("aria-label") || "";
        if (el instanceof HTMLInputElement && el.type === "checkbox")
          kind += `=${el.checked}`;
      }
      if (el instanceof HTMLSelectElement) {
        kind = "select";
        name = el.value;
      }
      if (el.matches(".cloud-tree-node,[role=treeitem]")) {
        kind = "tree";
        name =
          el.getAttribute("aria-label") || name.replace(/[▼▶✓]/g, "").trim();
      }
      if (el.matches(".fs-folder-left")) {
        name =
          el.querySelector<HTMLElement>("[title]")?.title ||
          el.getAttribute("aria-label") ||
          name;
      }
      if (el.matches("a")) kind = "link";
      const cx = r.x + r.width / 2;
      const cy = r.y + r.height / 2;
      controls.push({
        kind,
        name,
        r: [
          Math.round(r.x - boxRect.x),
          Math.round(r.y - boxRect.y),
          Math.round(r.width),
          Math.round(r.height),
        ],
        inViewport:
          r.left >= -0.5 &&
          r.right <= innerWidth + 0.5 &&
          r.top >= -0.5 &&
          r.bottom <= innerHeight + 0.5,
        hit:
          cx >= 0 &&
          cy >= 0 &&
          cx <= innerWidth &&
          cy <= innerHeight &&
          !!document
            .elementFromPoint(cx, cy)
            ?.closest(
              "button,[role=button],a,input,select,textarea,[role=treeitem]",
            ),
      });
    }
    const style = getComputedStyle(root);
    return {
      box: {
        r: [
          Math.round(boxRect.x),
          Math.round(boxRect.y),
          Math.round(boxRect.width),
          Math.round(boxRect.height),
        ],
        radius: style.borderRadius,
        padding: style.padding,
      },
      controls,
      overflow: clipped,
    };
  });
  return {
    ...result,
    box: {
      ...result.box,
      r: result.box.r as [number, number, number, number],
    },
    controls: result.controls.map((c) => ({
      ...c,
      name: canonical(c.name),
    })),
  };
}

interface CompareOptions {
  sameHeight?: boolean;
  allow?: string[];
  tolerance?: number;
  /** Controls that must not exist in React (e.g. legacy-only). */
  ignoreMissing?: string[];
  /** Per-control vertical shift from an intentional extra React row. */
  verticalShift?: number;
  /** Absolute vertical tolerance for a dialog with an intentional extra row. */
  verticalTolerance?: number;
  /** Legacy->React accessible-name equivalences for matching. */
  equiv?: Record<string, string>;
}

function compareGeometry(
  label: string,
  old: Measure,
  next: Measure,
  opts: CompareOptions = {},
): string[] {
  const failures = next.overflow.map((c) => `${label}: clipped ${c}`);
  const tol = opts.tolerance ?? 8;
  const allow = new Set(opts.allow ?? []);
  if (Math.abs(old.box.r[2] - next.box.r[2]) > tol)
    failures.push(`${label}: modal width ${old.box.r[2]} -> ${next.box.r[2]}`);
  if (opts.sameHeight && Math.abs(old.box.r[3] - next.box.r[3]) > tol)
    failures.push(`${label}: modal height ${old.box.r[3]} -> ${next.box.r[3]}`);
  if (old.box.radius !== next.box.radius)
    failures.push(`${label}: radius ${old.box.radius} -> ${next.box.radius}`);
  const key = (i: MeasureItem) => `${i.kind}:${i.name}`;
  const used = new Set<number>();
  for (const o of old.controls) {
    if (opts.ignoreMissing?.some((m) => key(o).includes(m))) continue;
    const expectedKey = opts.equiv?.[key(o)] ?? key(o);
    let idx = next.controls.findIndex(
      (n, j) => !used.has(j) && key(n) === expectedKey,
    );
    if (idx < 0 && o.name === "")
      idx = next.controls.findIndex(
        (n, j) => !used.has(j) && n.kind === o.kind,
      );
    if (idx < 0) {
      failures.push(`${label}: missing ${key(o)}`);
      continue;
    }
    used.add(idx);
    const n = next.controls[idx]!;
    const dx = Math.abs(n.r[0] - o.r[0]);
    const dy = n.r[1] - o.r[1];
    const dw = Math.abs(n.r[2] - o.r[2]);
    const dh = Math.abs(n.r[3] - o.r[3]);
    const yOk =
      Math.abs(dy) <= (opts.verticalTolerance ?? tol) ||
      (opts.verticalShift !== undefined &&
        Math.abs(dy - opts.verticalShift) <= tol);
    if (dx > tol || dw > tol || dh > tol || !yOk)
      failures.push(
        `${label}: ${key(o)} geometry ${o.r.join(",")} -> ${n.r.join(",")}`,
      );
    if (!n.inViewport)
      failures.push(`${label}: ${key(o)} outside viewport ${n.r.join(",")}`);
    if (!n.hit) failures.push(`${label}: ${key(o)} center not clickable`);
  }
  for (let j = 0; j < next.controls.length; j++) {
    if (used.has(j)) continue;
    const k = key(next.controls[j]!);
    if (allow.has(k) || opts.ignoreMissing?.some((m) => k.includes(m)))
      continue;
    failures.push(`${label}: extra ${k}`);
  }
  return failures;
}

async function openOldCloud(page: Page, step2: boolean) {
  await oldView(page, "files");
  await page.locator('#view-files button:has-text("云添加")').first().click();
  await page.waitForSelector('#cloudAddModal[style*="flex"] #magnetInput');
  if (step2) {
    await page.fill("#magnetInput", "magnet:?xt=urn:btih:fixture");
    await page.click("#cloudAddNextBtn");
    await page.waitForSelector(".cloud-file-row");
  }
}

async function openNewCloud(page: Page, step2: boolean) {
  await newView(page, "files");
  await page.getByRole("button", { name: /^云添加/ }).click();
  const dialog = page.getByRole("dialog", { name: "云添加任务解析" });
  await dialog.waitFor();
  if (step2) {
    await dialog
      .getByLabel("磁力链接或下载网址")
      .fill("magnet:?xt=urn:btih:fixture");
    await dialog.getByRole("button", { name: /下一步：解析任务/ }).click();
    await dialog.locator(".cloud-file-row").first().waitFor();
  }
  return dialog;
}

async function openOldShare(page: Page, list: boolean) {
  await oldView(page, "files");
  await page.locator('#view-files button:has-text("转存分享")').first().click();
  await page.waitForSelector('#shareModal[style*="flex"]');
  if (list) {
    await page.fill("#shareUrlInput", "https://www.guangyapan.com/s/mock");
    await page.click("#shareReceive .share-row button");
    await page.waitForSelector("#shareItems label");
  }
}

async function openNewShare(page: Page, list: boolean) {
  await newView(page, "files");
  await page
    .getByRole("button", { name: /转存分享/ })
    .first()
    .click();
  const dialog = page.getByRole("dialog", { name: "转存分享" });
  await dialog.waitFor();
  if (list) {
    await dialog
      .getByLabel("光鸭分享链接")
      .fill("https://www.guangyapan.com/s/mock");
    await dialog.getByRole("button", { name: "查看 / 搜索" }).click();
    await dialog.locator("#shareItems label").first().waitFor();
  }
  return dialog;
}

function dialogOf(page: Page, legacy: boolean) {
  return legacy
    ? page
        .locator('.modal-backdrop[style*="flex"] [role="dialog"], dialog[open]')
        .first()
    : page.locator("[role=dialog]").last();
}

test("cloud add Step1/Step2 and share preserve legacy internal geometry across widths and themes", async ({
  page,
}) => {
  test.setTimeout(900000);
  await setup(page);
  const failures: string[] = [];
  for (const width of [320, 390, 768, 1440]) {
    for (const theme of ["dark", "light"] as const) {
      await page.setViewportSize({ width, height: width === 320 ? 760 : 900 });
      // Cloud Add step 1 + step 2
      await openOldCloud(page, false);
      await setTheme(page, theme, true);
      const old1 = await measure(dialogOf(page, true));
      await page.screenshot({
        path: `${SHOTS}/old-cloud-step1-${width}-${theme}.png`,
        animations: "disabled",
      });
      await page.fill("#magnetInput", "magnet:?xt=urn:btih:fixture");
      await page.click("#cloudAddNextBtn");
      await page.waitForSelector(".cloud-file-row");
      const old2 = await measure(dialogOf(page, true));
      await page.screenshot({
        path: `${SHOTS}/old-cloud-step2-${width}-${theme}.png`,
        animations: "disabled",
      });
      await page.keyboard.press("Escape");
      await page.waitForTimeout(120);

      const newCloud = await openNewCloud(page, false);
      await setTheme(page, theme, false);
      const new1 = await measure(newCloud);
      await page.screenshot({
        path: `${SHOTS}/new-cloud-step1-${width}-${theme}.png`,
        animations: "disabled",
      });
      await newCloud
        .getByLabel("磁力链接或下载网址")
        .fill("magnet:?xt=urn:btih:fixture");
      await newCloud.getByRole("button", { name: /下一步：解析任务/ }).click();
      await newCloud.locator(".cloud-file-row").first().waitFor();
      const new2 = await measure(newCloud);
      await page.screenshot({
        path: `${SHOTS}/new-cloud-step2-${width}-${theme}.png`,
        animations: "disabled",
      });
      failures.push(
        ...compareGeometry(`cloud1-${width}-${theme}`, old1, new1, {
          sameHeight: true,
          tolerance: 6,
        }),
        ...compareGeometry(`cloud2-${width}-${theme}`, old2, new2, {
          sameHeight: true,
          tolerance: 6,
        }),
      );
      // Legacy Step2 grid + scroll limits.
      const gridOf = (dialog: Locator) =>
        dialog
          .locator(".cloud-file-row")
          .first()
          .evaluate((el) => ({
            cols: getComputedStyle(el).gridTemplateColumns,
            rowGap: getComputedStyle(el).rowGap,
            maxH: getComputedStyle(
              document.querySelector("#cloudAddFileListContainer")!,
            ).maxHeight,
          }));
      const oldGrid = await gridOf(dialogOf(page, true));
      const newGrid = await gridOf(newCloud);
      if (oldGrid.cols !== newGrid.cols)
        failures.push(
          `cloud2-${width}: row grid ${oldGrid.cols} -> ${newGrid.cols}`,
        );
      if (oldGrid.rowGap !== newGrid.rowGap)
        failures.push(
          `cloud2-${width}: row gap ${oldGrid.rowGap} -> ${newGrid.rowGap}`,
        );
      if (newGrid.maxH !== "250px")
        failures.push(`cloud2-${width}: list max-height ${newGrid.maxH}`);
      await page.keyboard.press("Escape");

      // Share receive (empty + loaded list)
      await openOldShare(page, false);
      await setTheme(page, theme, true);
      const oldS1 = await measure(dialogOf(page, true));
      await page.screenshot({
        path: `${SHOTS}/old-share-${width}-${theme}.png`,
        animations: "disabled",
      });
      await page.fill("#shareUrlInput", "https://www.guangyapan.com/s/mock");
      await page.click("#shareReceive .share-row button");
      await page.waitForSelector("#shareItems label");
      const oldS2 = await measure(dialogOf(page, true));
      await page.screenshot({
        path: `${SHOTS}/old-share-list-${width}-${theme}.png`,
        animations: "disabled",
      });
      await page.keyboard.press("Escape");
      await page.waitForTimeout(120);

      const newShare = await openNewShare(page, false);
      await setTheme(page, theme, false);
      const newS1 = await measure(newShare);
      await page.screenshot({
        path: `${SHOTS}/new-share-${width}-${theme}.png`,
        animations: "disabled",
      });
      await newShare
        .getByLabel("光鸭分享链接")
        .fill("https://www.guangyapan.com/s/mock");
      await newShare.getByRole("button", { name: "查看 / 搜索" }).click();
      await newShare.locator("#shareItems label").first().waitFor();
      const newS2 = await measure(newShare);
      await page.screenshot({
        path: `${SHOTS}/new-share-list-${width}-${theme}.png`,
        animations: "disabled",
      });
      failures.push(
        ...compareGeometry(`share-${width}-${theme}`, oldS1, newS1, {
          sameHeight: true,
          tolerance: 6,
        }),
        ...compareGeometry(`share-list-${width}-${theme}`, oldS2, newS2, {
          sameHeight: true,
          tolerance: 6,
        }),
      );
      await page.keyboard.press("Escape");
    }
  }
  console.log("CLOUD_SHARE_LAYOUT", JSON.stringify(failures));
  expect(failures).toEqual([]);
});

test("every legacy dialog keeps its internal geometry in React at desktop and phone widths", async ({
  page,
}) => {
  test.setTimeout(900000);
  await setup(page);
  await page.route("**/api/fs/check-file*", (route) =>
    route.fulfill({
      json: {
        exists: true,
        suggestedName: "a (1).mp4",
        path: "/downloads/a.mp4",
      },
    }),
  );
  const cases: Array<{
    name: string;
    oldOpen: (p: Page) => Promise<void>;
    newOpen: (p: Page) => Promise<void>;
    allow?: string[];
    sameHeight?: boolean;
    tolerance?: number;
    verticalShift?: number;
    verticalTolerance?: number;
  }> = [
    {
      name: "upload",
      oldOpen: async (p) => {
        await oldView(p, "files");
        await p.click("#uploadDropdownBtn");
        await p.click("#uploadDropdownMenu .dropdown-item >> nth=0");
      },
      newOpen: async (p) => {
        await newView(p, "files");
        await p.getByRole("button", { name: "上传", exact: true }).click();
        await p.getByRole("menuitem", { name: /上传文件$/ }).click();
      },
      allow: ["button:点击从 NAS 存储中浏览选择文件"],
      sameHeight: true,
    },
    {
      name: "folder-upload",
      oldOpen: async (p) => {
        await oldView(p, "files");
        await p.click("#uploadDropdownBtn");
        await p.click("#uploadDropdownMenu .dropdown-item >> nth=1");
      },
      newOpen: async (p) => {
        await newView(p, "files");
        await p.getByRole("button", { name: "上传", exact: true }).click();
        await p.getByRole("menuitem", { name: /上传文件夹$/ }).click();
      },
      allow: ["button:点击从 NAS 存储中选择要上传的文件夹"],
      sameHeight: true,
    },
    {
      name: "organize",
      oldOpen: async (p) => {
        await oldView(p, "files");
        await p
          .locator('#fileTableBody button:has-text("整理与详情")')
          .first()
          .click();
      },
      newOpen: async (p) => {
        await newView(p, "files");
        await p.getByRole("button", { name: "整理与详情：a.mp4" }).click();
      },
      sameHeight: true,
    },
    {
      name: "download-confirm",
      oldOpen: async (p) => {
        await oldView(p, "files");
        await p
          .locator('#fileTableBody button:has-text("下载到NAS")')
          .nth(1)
          .click();
      },
      newOpen: async (p) => {
        await newView(p, "files");
        await p.getByRole("button", { name: "下载到NAS：clip.mkv" }).click();
      },
      sameHeight: true,
    },
    {
      name: "quick-strm",
      oldOpen: async (p) => {
        await oldView(p, "files");
        await p
          .locator("#fileTableBody tr")
          .filter({ hasText: "Movies" })
          .locator('button:has-text("STRM")')
          .first()
          .click();
      },
      newOpen: async (p) => {
        await newView(p, "files");
        await p.getByRole("button", { name: "生成 STRM：Movies" }).click();
      },
      sameHeight: true,
    },
    {
      name: "folder-picker",
      oldOpen: async (p) => {
        await oldView(p, "settings");
        await p
          .locator('#view-settings button:has-text("浏览")')
          .first()
          .click();
      },
      newOpen: async (p) => {
        await newView(p, "settings");
        await p.getByRole("button", { name: "浏览..." }).click();
      },
      sameHeight: true,
      allow: ["button:downloads", "button:STRM"],
    },
    {
      name: "transfer-limit",
      oldOpen: async (p) => {
        await oldView(p, "transfers");
        await p.evaluate(() =>
          (
            globalThis as unknown as { openTransferLimitModal?: () => void }
          ).openTransferLimitModal?.(),
        );
      },
      newOpen: async (p) => {
        await newView(p, "transfers");
        await p.locator("#transferLimitChip").click();
      },
      allow: ["checkbox=false:开启下载详情诊断日志"],
      // The React dialog intentionally appends a diagnostics toggle row; its
      // text/line height differs slightly between Windows and Linux fonts.
      verticalTolerance: 90,
    },
    {
      name: "nas-file-picker",
      oldOpen: async (p) => {
        await oldView(p, "files");
        await p.click("#uploadDropdownBtn");
        await p.click("#uploadDropdownMenu .dropdown-item >> nth=0");
        await p.evaluate(() =>
          (
            globalThis as unknown as {
              openNasFilePickerModal?: (cb: unknown) => void;
            }
          ).openNasFilePickerModal?.(() => {}),
        );
      },
      newOpen: async (p) => {
        await newView(p, "files");
        await p.getByRole("button", { name: "上传", exact: true }).click();
        await p.getByRole("menuitem", { name: /上传文件$/ }).click();
        await p.getByRole("button", { name: "浏览 NAS" }).click();
      },
      sameHeight: true,
      allow: ["button:downloads", "button:STRM"],
    },
    {
      name: "upload-target-tree",
      oldOpen: async (p) => {
        await oldView(p, "files");
        await p.click("#uploadDropdownBtn");
        await p.click("#uploadDropdownMenu .dropdown-item >> nth=0");
        await p.evaluate(() =>
          (
            globalThis as unknown as {
              chooseUploadCloudFolder?: () => void;
            }
          ).chooseUploadCloudFolder?.(),
        );
      },
      newOpen: async (p) => {
        await newView(p, "files");
        await p.getByRole("button", { name: "上传", exact: true }).click();
        await p.getByRole("menuitem", { name: /上传文件$/ }).click();
        await p.getByRole("button", { name: /更改目录/ }).click();
      },
      sameHeight: true,
    },
    {
      name: "delete-transfer",
      oldOpen: async (p) => {
        await oldView(p, "transfers");
        await p
          .locator('#transfersListContainer button[title="删除任务"]')
          .first()
          .click();
      },
      newOpen: async (p) => {
        await newView(p, "transfers");
        await p.getByRole("button", { name: "删除任务 示例影片.mkv" }).click();
      },
      sameHeight: true,
    },
    {
      name: "login-tabs",
      oldOpen: async (p) => {
        await oldView(p, "files");
        await p.locator("#userCardBox").hover();
        await p.getByRole("button", { name: /切换\/重新登录/ }).click();
      },
      newOpen: async (p) => {
        await newView(p, "files");
        await p.locator("#userCardBox").hover();
        await p.getByRole("button", { name: "切换/重新登录" }).click();
      },
      sameHeight: true,
    },
    {
      name: "delete-cloud-task",
      oldOpen: async (p) => {
        await oldView(p, "offline");
        await p
          .locator(".task-card")
          .filter({ hasText: "Bad.mp4" })
          .getByRole("button", { name: /删除/ })
          .click();
      },
      newOpen: async (p) => {
        await newView(p, "offline");
        await p.getByRole("button", { name: "删除 Bad.mp4" }).click();
      },
      sameHeight: true,
    },
  ];

  const failures: string[] = [];
  const mobileCases = new Set([
    "upload",
    "folder-upload",
    "upload-target-tree",
    "transfer-limit",
    "folder-picker",
    "delete-cloud-task",
  ]);
  for (const width of [390, 1024, 1440]) {
    await page.setViewportSize({ width, height: width === 390 ? 820 : 900 });
    for (const entry of cases) {
      if (width === 390 && !mobileCases.has(entry.name)) continue;
      await entry.oldOpen(page);
      const oldM = await measure(dialogOf(page, true));
      await page.screenshot({
        path: `${SHOTS}/old-dialog-${entry.name}-${width}.png`,
        animations: "disabled",
      });
      for (let i = 0; i < 4; i++) {
        await page.keyboard.press("Escape");
        await page.waitForTimeout(60);
      }
      await entry.newOpen(page);
      const newM = await measure(dialogOf(page, false));
      await page.screenshot({
        path: `${SHOTS}/new-dialog-${entry.name}-${width}.png`,
        animations: "disabled",
      });
      failures.push(
        ...compareGeometry(`${entry.name}-${width}`, oldM, newM, {
          sameHeight: entry.sameHeight,
          allow: entry.allow,
          tolerance: entry.tolerance ?? 8,
          verticalShift: entry.verticalShift,
          verticalTolerance: entry.verticalTolerance,
          equiv:
            entry.name === "quick-strm"
              ? { "text:quickStrmOutputDirInput": "text:STRM 输出目录" }
              : undefined,
        }),
      );
      for (let i = 0; i < 4; i++) {
        await page.keyboard.press("Escape");
        await page.waitForTimeout(60);
      }
    }
  }
  console.log("DIALOG_LAYOUT", JSON.stringify(failures));
  expect(failures).toEqual([]);
});

test("upload page keeps 上传文件/上传文件夹 in the 进行中/历史记录 row across widths", async ({
  page,
}) => {
  test.setTimeout(240000);
  const uploads = {
    up1: {
      id: "up1",
      taskType: "file",
      fileName: "running.mp4",
      status: "running",
      percent: 35,
      uploadedBytes: 1024,
      fileSize: 4096,
      stageText: "上传中",
      startTime: 1,
    },
    done1: {
      id: "done1",
      taskType: "file",
      fileName: "done.mp4",
      status: "completed",
      percent: 100,
      uploadedBytes: 10,
      fileSize: 10,
      startTime: 3,
      finishTime: 30,
    },
  };
  await installShellRoutes(page, createShellState());
  await page.route("**/api/transfers/uploads", (route) =>
    route.fulfill({ json: uploads }),
  );
  const failures: string[] = [];
  for (const width of [320, 375, 390, 430, 768, 1024, 1440]) {
    await page.setViewportSize({ width, height: 900 });
    await page.goto(`${loopback.origin}/next/#/transfers`);
    await page.waitForSelector("#transferTypeUpBtn");
    await page.click("#transferTypeUpBtn");
    await page.getByRole("button", { name: "上传文件", exact: true }).waitFor();
    await page.waitForTimeout(300);
    const layout = await page.evaluate(() => {
      const buttons = Array.from(
        document.querySelectorAll<HTMLElement>(
          ".transfer-upload-actions button",
        ),
      );
      const filters = document.querySelector(".transfer-filters")!;
      const controls = filters.querySelector(".transfer-controls")!;
      const tabs = filters.querySelector(".transfer-tabs")!;
      const rect = (el: Element) => el.getBoundingClientRect();
      return {
        count: buttons.length,
        insideControls: buttons.every((b) => controls.contains(b)),
        noLegacyRow: !Array.from(
          document.querySelectorAll(".transfer-filters + .legacy-row"),
        ).length,
        labels: buttons.map((b) => b.innerText.trim()),
        heights: buttons.map((b) => Math.round(rect(b).height)),
        rightEdge: Math.max(...buttons.map((b) => Math.round(rect(b).right))),
        filtersRight: Math.round(rect(filters).right),
        rowDelta: Math.round(
          Math.abs(
            rect(tabs).top +
              rect(tabs).height / 2 -
              (rect(buttons[0]!).top + rect(buttons[0]!).height / 2),
          ),
        ),
        overflow: document.documentElement.scrollWidth - window.innerWidth,
        clipped: buttons
          .filter(
            (b) =>
              b.scrollWidth > b.clientWidth + 1 ||
              rect(b).left < -0.5 ||
              rect(b).right > innerWidth + 0.5,
          )
          .map((b) => b.innerText.trim()),
        primaryBg: getComputedStyle(buttons[0]!).backgroundColor,
        primaryColor: getComputedStyle(buttons[0]!).color,
        secondaryBg: getComputedStyle(buttons[1]!).backgroundColor,
        icons: buttons.map((b) => !!b.querySelector("svg")),
      };
    });
    if (layout.count !== 2) failures.push(`${width}: buttons ${layout.count}`);
    if (!layout.insideControls)
      failures.push(`${width}: buttons outside .transfer-controls`);
    if (!layout.noLegacyRow)
      failures.push(`${width}: standalone upload row still present`);
    if (layout.heights.some((h) => h < 44))
      failures.push(`${width}: touch height ${layout.heights}`);
    if (layout.overflow > 0)
      failures.push(`${width}: horizontal overflow ${layout.overflow}`);
    if (layout.clipped.length)
      failures.push(`${width}: clipped ${layout.clipped}`);
    if (layout.rightEdge > layout.filtersRight + 1)
      failures.push(`${width}: not inside filter row`);
    if (layout.filtersRight - layout.rightEdge > 40)
      failures.push(
        `${width}: not right aligned (${layout.rightEdge}/${layout.filtersRight})`,
      );
    if (width >= 768) {
      if (layout.rowDelta > 8)
        failures.push(`${width}: upload row offset ${layout.rowDelta}`);
    } else if (layout.rowDelta > 8) {
      // On phones the filter controls may wrap onto the next line, but they
      // must remain inside .transfer-filters (never a separate toolbar row).
      const wrappedOk = await page.evaluate(() => {
        const controls = document.querySelector(".transfer-controls")!;
        const group = controls.querySelector(".transfer-upload-actions")!;
        const cr = controls.getBoundingClientRect();
        const gr = group.getBoundingClientRect();
        return gr.right <= cr.right + 1 && gr.left >= cr.left - 1;
      });
      if (!wrappedOk)
        failures.push(`${width}: wrapped row not inside controls`);
    }
    if (layout.primaryBg === layout.secondaryBg)
      failures.push(`${width}: primary/secondary look identical`);
    if (layout.icons.some((has) => !has))
      failures.push(`${width}: missing icon`);
    if (layout.labels.join("|") !== "上传文件|上传文件夹")
      failures.push(`${width}: labels ${layout.labels.join("|")}`);
    await page.screenshot({
      path: `${SHOTS}/uploads-row-${width}.png`,
      animations: "disabled",
    });
    // History tab: 清空上传历史 joins the same controls group while the two
    // upload buttons remain visible and grouped at the right.
    await page.getByRole("button", { name: /历史记录/ }).click();
    await page.waitForTimeout(120);
    const history = await page.evaluate(() => {
      const controls = document.querySelector(
        ".transfer-controls",
      ) as HTMLElement;
      const kids = Array.from(controls.children).map(
        (el) => el.className || el.tagName.toLowerCase(),
      );
      return {
        kids,
        clear: !!Array.from(controls.querySelectorAll("button")).find((b) =>
          b.innerText.includes("清空上传历史"),
        ),
        uploads: controls.querySelectorAll(".transfer-upload-actions button")
          .length,
      };
    });
    if (!history.clear)
      failures.push(`${width}: missing 清空上传历史 in controls`);
    if (history.uploads !== 2)
      failures.push(`${width}: upload buttons missing on history tab`);
    if (
      history.kids.findIndex((k) => k.includes("transfer-upload-actions")) !==
      history.kids.length - 1
    )
      failures.push(
        `${width}: upload group not last ${history.kids.join(",")}`,
      );
  }
  console.log("UPLOAD_ROW_LAYOUT", JSON.stringify(failures));
  expect(failures).toEqual([]);
});
