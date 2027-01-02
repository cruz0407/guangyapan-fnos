import { test, expect } from "@playwright/test";
import { mkdirSync, writeFileSync } from "node:fs";
import { resolve } from "node:path";
import {
  blockExternalOrigins,
  startLoopback,
  type Loopback,
} from "./support/loopback";
import { createShellState, installShellRoutes } from "./support/shell-api";

// Collects visual/accessibility evidence for the 25 UI baseline items on the
// real embedded `/next/` shell. Synthetic same-origin APIs only.

// Never write into a fixed shared evidence directory by default: CI/reviews
// must pass WEB_V2_EVIDENCE_DIR explicitly to isolate their own evidence.
const EVIDENCE_DIR =
  process.env.WEB_V2_EVIDENCE_DIR ||
  resolve(process.cwd(), "test-results", "web-v2-evidence");

let loopback: Loopback;
const external: string[] = [];

test.beforeAll(async () => {
  mkdirSync(`${EVIDENCE_DIR}/screenshots`, { recursive: true });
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

test("captures dialog and theme evidence with computed UI baseline metrics", async ({
  page,
}) => {
  test.setTimeout(120000);
  const state = await installShellRoutes(
    page,
    createShellState({ strmEnabled: true, loggedIn: true }),
  );
  await page.setViewportSize({ width: 375, height: 812 });
  await page.goto(loopback.origin + "/next/#/files");
  await expect(
    page.getByRole("heading", { name: "文件", exact: true }),
  ).toBeVisible();
  await expect(page.getByTitle("a.mp4")).toBeVisible();

  const shot = async (name: string) =>
    page.screenshot({
      path: `${EVIDENCE_DIR}/screenshots/${name}.png`,
      fullPage: true,
    });
  // Legacy mobile rows reveal their action bar through the ••• toggle.
  const openRow = async (name: string) => {
    const more = page.getByRole("button", { name: `更多操作：${name}` });
    if ((await more.getAttribute("aria-expanded")) !== "true")
      await more.click();
  };

  await page.getByRole("button", { name: "上传", exact: true }).click();
  await shot("files-upload-menu-375-dark");
  await page.keyboard.press("Escape");

  await page.getByRole("button", { name: "上传", exact: true }).click();
  await page.getByRole("menuitem", { name: /上传文件$/ }).click();
  const uploadDialog = page.getByRole("dialog", {
    name: "上传文件到光鸭网盘",
  });
  await expect(uploadDialog).toBeVisible();
  await uploadDialog.getByRole("button", { name: /更改目录/ }).click();
  await expect(
    page.getByRole("dialog", { name: "选择上传目标目录" }),
  ).toBeVisible();
  await shot("upload-target-tree-375-dark");
  await page
    .getByRole("dialog", { name: "选择上传目标目录" })
    .getByRole("button", { name: "取消" })
    .click();
  await shot("upload-dialog-375-dark");
  await uploadDialog
    .locator(".modal-footer")
    .getByRole("button", { name: "关闭" })
    .click();

  await openRow("a.mp4");
  await page.getByRole("button", { name: "下载到NAS：a.mp4" }).click();
  const downloadDialog = page.getByRole("dialog", {
    name: "下载文件到 NAS",
  });
  await expect(downloadDialog).toBeVisible();
  await shot("download-confirm-375-dark");
  await downloadDialog.getByRole("button", { name: "取消" }).click();

  await page.getByRole("button", { name: /云添加/ }).click();
  const cloudDialog = page.getByRole("dialog", { name: "云添加任务解析" });
  await cloudDialog
    .getByLabel("磁力链接或下载网址")
    .fill("magnet:?xt=urn:btih:synthetic");
  await cloudDialog.getByRole("button", { name: "下一步：解析任务" }).click();
  await expect(
    cloudDialog.getByRole("button", { name: /添加到: 全部文件/ }),
  ).toBeVisible();
  await shot("cloud-add-parsed-375-dark");
  await cloudDialog.getByRole("button", { name: "关闭" }).click();

  await openRow("Movies");
  await page.getByRole("button", { name: "生成 STRM：Movies" }).click();
  const strmDialog = page.getByRole("dialog", {
    name: "一键生成 STRM 流媒体映射",
  });
  await expect(strmDialog).toBeVisible();
  await shot("quick-strm-375-dark");
  await strmDialog.getByRole("button", { name: "取消" }).click();

  await page.getByRole("link", { name: /^传输与下载任务/ }).click();
  await expect(page.getByRole("heading", { name: "传输任务" })).toBeVisible();
  await page.getByRole("button", { name: /网盘上传/ }).click();
  await expect(
    page.getByRole("button", { name: "上传文件", exact: true }),
  ).toBeVisible();
  await shot("transfers-upload-tab-375-dark");

  // Computed style metrics backing the 25-item checklist.
  await page.goto(loopback.origin + "/next/#/files");
  await expect(page.getByTitle("a.mp4")).toBeVisible();
  const metrics = await page.evaluate(() => {
    const root = getComputedStyle(document.documentElement);
    const bodyStyle = getComputedStyle(document.body);
    const primary = document.querySelector<HTMLButtonElement>(".btn-primary");
    const heading = document.querySelector<HTMLElement>(
      ".file-breadcrumbs .crumb-item.current",
    );
    const input = document.querySelector<HTMLInputElement>("#fileSearchInput");
    const navLink = document.querySelector<HTMLAnchorElement>(
      "#nav-rail .rail-btn",
    );
    const primaryStyle = primary ? getComputedStyle(primary) : null;
    const modalProbe = document.createElement("div");
    modalProbe.className = "modal";
    document.body.appendChild(modalProbe);
    const dialogRadius = getComputedStyle(modalProbe).borderRadius;
    modalProbe.remove();
    const gradientEls = Array.from(document.querySelectorAll("*")).filter(
      (el) => getComputedStyle(el).backgroundImage.includes("gradient"),
    );
    const strayGradients = gradientEls.filter(
      (el) => !el.matches(".vip-tag, .storage-bar-fill"),
    ).length;
    return {
      fontVariantNumeric: bodyStyle.fontVariantNumeric,
      primaryColor: root.getPropertyValue("--primary").trim(),
      brandColor: root.getPropertyValue("--brand").trim(),
      brandAction: root.getPropertyValue("--action").trim(),
      buttonRadius: primaryStyle?.borderRadius ?? "",
      buttonMinHeight: primaryStyle?.minHeight ?? "",
      buttonBackgroundImage: primaryStyle?.backgroundImage ?? "",
      buttonBoxShadow: primaryStyle?.boxShadow ?? "",
      inputRadius: input ? getComputedStyle(input).borderRadius : "",
      navRadius: navLink ? getComputedStyle(navLink).borderRadius : "",
      navMinHeight: navLink?.getBoundingClientRect().height ?? 0,
      dialogRadius,
      headingWeight: heading ? getComputedStyle(heading).fontWeight : "",
      monoNumbers: bodyStyle.fontVariantNumeric === "tabular-nums",
      gradientCount: strayGradients,
    };
  });
  expect(metrics.monoNumbers).toBe(true);
  expect(metrics.primaryColor.toLowerCase()).toBe("#ff6800");
  expect(metrics.brandColor.toLowerCase()).toBe("#ff6800");
  expect(metrics.brandAction.toLowerCase()).toBe("#bb4800");
  expect(metrics.buttonRadius).toBe("8px");
  expect(metrics.navRadius).toBe("16px");
  expect(metrics.navMinHeight).toBeGreaterThanOrEqual(44);
  expect(metrics.inputRadius).toBe("8px");
  expect(metrics.dialogRadius).toBe("22px");
  expect(metrics.headingWeight).toBe("600");
  expect(metrics.buttonBackgroundImage).toBe("none");
  expect(metrics.buttonBoxShadow).toBe("none");
  expect(metrics.buttonMinHeight).toBe("44px");
  expect(metrics.gradientCount).toBe(0);
  writeFileSync(
    `${EVIDENCE_DIR}/metrics.json`,
    JSON.stringify({ capturedAt: new Date().toISOString(), metrics }, null, 2),
  );

  // Light theme + wide desktop evidence.
  await page.getByRole("button", { name: "切换为日间模式" }).click();
  await page.setViewportSize({ width: 390, height: 844 });
  await shot("files-390-light");
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto(loopback.origin + "/next/#/settings");
  await expect(
    page.getByRole("heading", { name: "设置", exact: true }),
  ).toBeVisible();
  await shot("settings-1440-light");
  // Login dialog evidence uses the logged-out account state.
  state.loggedIn = false;
  await page.setViewportSize({ width: 375, height: 812 });
  await page.reload();
  await expect(
    page.getByRole("button", { name: /扫码登录账号/ }),
  ).toBeVisible();
  await page.getByRole("button", { name: /扫码登录账号/ }).click();
  const login = page.getByRole("dialog", { name: "光鸭网盘 · 账号登录" });
  await expect(login).toBeVisible();
  await shot("login-dialog-375-light");
  await page.keyboard.press("Escape");
  await expect(login).toHaveCount(0);
  expect(external.length).toBe(0);
});

test("captures full theme/viewport/state matrix for the 25 UI baseline", async ({
  page,
}) => {
  test.setTimeout(180000);
  const state = await installShellRoutes(page, createShellState());
  const shot = async (name: string) =>
    page.screenshot({
      path: `${EVIDENCE_DIR}/screenshots/${name}.png`,
      fullPage: true,
    });
  // Legacy mobile rows reveal their action bar through the ••• toggle.
  const openRow = async (name: string) => {
    const more = page.getByRole("button", { name: `更多操作：${name}` });
    if ((await more.getAttribute("aria-expanded")) !== "true")
      await more.click();
  };
  const ensureTheme = async (theme: "dark" | "light") => {
    const current = await page.locator("html").getAttribute("data-theme");
    if (current !== theme) {
      await page
        .getByRole("button", {
          name: theme === "dark" ? "切换为夜间模式" : "切换为日间模式",
        })
        .click();
    }
    await expect(page.locator("html")).toHaveAttribute("data-theme", theme);
  };

  await page.goto(loopback.origin + "/next/#/files");
  await expect(page.getByTitle("a.mp4")).toBeVisible();
  for (const width of [320, 375, 430, 768, 1024, 1440]) {
    await page.setViewportSize({ width, height: 900 });
    for (const theme of ["dark", "light"] as const) {
      await page.goto(loopback.origin + "/next/#/files");
      await expect(page.getByTitle("a.mp4")).toBeVisible();
      await ensureTheme(theme);
      const overflow = await page.evaluate(
        () => document.documentElement.scrollWidth - window.innerWidth,
      );
      expect(overflow, `files@${width}-${theme}`).toBeLessThanOrEqual(0);
      await shot(`matrix-files-${width}-${theme}`);
    }
  }

  // 375px interaction/dialog states in dark and light themes.
  await page.setViewportSize({ width: 375, height: 812 });
  await page.goto(loopback.origin + "/next/#/files");
  await expect(page.getByTitle("a.mp4")).toBeVisible();
  await ensureTheme("dark");
  await page.getByRole("checkbox", { name: "选择 a.mp4" }).check();
  await shot("state-files-selected-375-dark");
  await page.getByRole("checkbox", { name: "选择 a.mp4" }).uncheck();
  await page.getByRole("button", { name: "上传", exact: true }).click();
  await shot("state-upload-menu-375-dark");
  await page.keyboard.press("Escape");
  await page.getByRole("button", { name: "上传", exact: true }).click();
  await page.getByRole("menuitem", { name: /上传文件$/ }).click();
  const uploadDialog = page.getByRole("dialog", {
    name: "上传文件到光鸭网盘",
  });
  await expect(uploadDialog).toBeVisible();
  await shot("state-upload-dialog-375-dark");
  await uploadDialog
    .locator(".modal-footer")
    .getByRole("button", { name: "关闭" })
    .click();
  await openRow("a.mp4");
  await page.getByRole("button", { name: "下载到NAS：a.mp4" }).click();
  const downloadDialog = page.getByRole("dialog", { name: "下载文件到 NAS" });
  await expect(downloadDialog).toBeVisible();
  await shot("state-download-confirm-375-dark");
  await downloadDialog.getByRole("button", { name: "取消" }).click();
  await page.getByRole("button", { name: "删除：a.mp4" }).click();
  const deleteDialog = page.getByRole("dialog", { name: "确认删除" });
  await expect(deleteDialog).toBeVisible();
  await shot("state-delete-confirm-375-dark");
  await deleteDialog.getByRole("button", { name: "取消" }).click();

  await page.route("**/api/files/text", (route) =>
    route.fulfill({
      json: {
        name: "notes.txt",
        bytes: 600,
        content_trust: "untrusted",
        content: `<script>synthetic</script>${"x".repeat(600)}`,
      },
    }),
  );
  await openRow("notes.txt");
  await page.getByRole("button", { name: "预览文本：notes.txt" }).click();
  const preview = page.locator('[role="dialog"]').first();
  await expect(preview.locator("pre")).toBeVisible();
  await shot("state-preview-long-375-dark");
  await page.keyboard.press("Escape");

  await page.getByRole("link", { name: "系统运行日志", exact: true }).click();
  await expect(page.getByText("synthetic log row")).toBeVisible();
  await shot("state-logs-375-dark");
  await ensureTheme("light");
  await shot("state-logs-375-light");
  await ensureTheme("dark");

  state.strmRunning = true;
  await page
    .getByRole("link", { name: "STRM 影视库与 302 播放网关", exact: true })
    .click();
  await expect(page.getByText("正在同步中...").first()).toBeVisible();
  await shot("state-strm-running-375-dark");
  state.strmRunning = false;

  await page.getByRole("link", { name: /^传输与下载任务/ }).click();
  await expect(page.getByRole("heading", { name: "传输任务" })).toBeVisible();
  await ensureTheme("light");
  await page.getByRole("button", { name: /网盘上传/ }).click();
  await expect(
    page.getByRole("button", { name: "上传文件", exact: true }),
  ).toBeVisible();
  await shot("state-transfers-upload-375-light");

  await page.getByRole("link", { name: "设置", exact: true }).click();
  await expect(
    page.getByRole("heading", { name: "设置", exact: true }),
  ).toBeVisible();
  await shot("state-settings-375-light");
  await ensureTheme("dark");
  await shot("state-settings-375-dark");
  expect(external).toEqual([]);
});
