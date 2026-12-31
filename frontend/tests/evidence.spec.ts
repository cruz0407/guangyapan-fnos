import { test, expect } from "@playwright/test";
import { mkdirSync, writeFileSync } from "node:fs";
import {
  blockExternalOrigins,
  startLoopback,
  type Loopback,
} from "./support/loopback";
import { createShellState, installShellRoutes } from "./support/shell-api";

// Collects visual/accessibility evidence for the 25 UI baseline items on the
// real embedded `/next/` shell. Synthetic same-origin APIs only.

const EVIDENCE_DIR =
  process.env.WEB_V2_EVIDENCE_DIR || "C:/tmp/web-v2-integrator-evidence";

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

  await page.getByRole("button", { name: "上传", exact: true }).click();
  await shot("files-upload-menu-375-dark");
  await page.keyboard.press("Escape");

  await page.getByRole("button", { name: "上传", exact: true }).click();
  await page.getByRole("menuitem", { name: "上传文件", exact: true }).click();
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
  await uploadDialog.getByRole("button", { name: "取消" }).click();

  await page.getByRole("button", { name: "下载到NAS：a.mp4" }).click();
  const downloadDialog = page.getByRole("dialog", {
    name: "下载文件到 NAS",
  });
  await expect(downloadDialog).toBeVisible();
  await shot("download-confirm-375-dark");
  await downloadDialog.getByRole("button", { name: "取消" }).click();

  await page.getByRole("button", { name: "云添加 (磁链/BT)" }).click();
  const cloudDialog = page.getByRole("dialog", { name: "云添加任务解析" });
  await cloudDialog
    .getByLabel("磁力链接或下载网址")
    .fill("magnet:?xt=urn:btih:synthetic");
  await cloudDialog.getByRole("button", { name: "下一步：解析任务" }).click();
  await expect(
    cloudDialog.getByRole("button", { name: /添加到: 全部文件/ }),
  ).toBeVisible();
  await shot("cloud-add-parsed-375-dark");
  await cloudDialog.getByRole("button", { name: "取消" }).click();

  await page.getByRole("button", { name: "生成 STRM：Movies" }).click();
  const strmDialog = page.getByRole("dialog", {
    name: "一键生成 STRM 流媒体映射",
  });
  await expect(strmDialog).toBeVisible();
  await shot("quick-strm-375-dark");
  await strmDialog.getByRole("button", { name: "取消" }).click();

  await page.getByRole("link", { name: "传输", exact: true }).click();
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
    const primary = document.querySelector<HTMLButtonElement>("button.primary");
    const heading = document.querySelector("h1");
    const input = document.querySelector<HTMLInputElement>("input");
    const navLink = document.querySelector<HTMLAnchorElement>("nav a");
    const primaryStyle = primary ? getComputedStyle(primary) : null;
    const dialogProbe = document.createElement("dialog");
    dialogProbe.setAttribute("open", "");
    document.body.appendChild(dialogProbe);
    const dialogRadius = getComputedStyle(dialogProbe).borderRadius;
    dialogProbe.remove();
    const gradients = Array.from(document.querySelectorAll("*")).filter((el) =>
      getComputedStyle(el).backgroundImage.includes("gradient"),
    ).length;
    return {
      fontVariantNumeric: root.fontVariantNumeric,
      primaryColor: root.getPropertyValue("--primary").trim(),
      accentColor: root.getPropertyValue("--accent").trim(),
      buttonRadius: primaryStyle?.borderRadius ?? "",
      buttonMinHeight: primaryStyle?.minHeight ?? "",
      buttonBackgroundImage: primaryStyle?.backgroundImage ?? "",
      buttonBoxShadow: primaryStyle?.boxShadow ?? "",
      inputRadius: input ? getComputedStyle(input).borderRadius : "",
      navRadius: navLink ? getComputedStyle(navLink).borderRadius : "",
      navMinHeight: navLink ? getComputedStyle(navLink).minHeight : "",
      dialogRadius,
      headingWeight: heading ? getComputedStyle(heading).fontWeight : "",
      monoNumbers: root.fontVariantNumeric === "tabular-nums",
      gradientCount: gradients,
    };
  });
  expect(metrics.monoNumbers).toBe(true);
  expect(metrics.primaryColor.toLowerCase()).toBe("#ff963e");
  expect(metrics.buttonRadius).toBe("8px");
  expect(metrics.navRadius).toBe("8px");
  expect(metrics.inputRadius).toBe("8px");
  expect(metrics.dialogRadius).toBe("16px");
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
  await page.getByRole("button", { name: "浅色" }).click();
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
  await expect(page.getByRole("button", { name: "登录云账号" })).toBeVisible();
  await page.getByRole("button", { name: "登录云账号" }).click();
  const login = page.getByRole("dialog", { name: "光鸭网盘 · 账号登录" });
  await expect(login).toBeVisible();
  await shot("login-dialog-375-light");
  await page.keyboard.press("Escape");
  await expect(login).toHaveCount(0);
  expect(external.length).toBe(0);
});
