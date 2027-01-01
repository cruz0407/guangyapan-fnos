import { test, expect } from "@playwright/test";
import {
  SYNTHETIC_IDENTITY,
  createIdentityState,
  installIdentityFixtures,
} from "./identity-fixtures";
import {
  blockExternalOrigins,
  jsonBody,
  startLoopback,
  type Loopback,
} from "./support/loopback";

// Real embedded `/next/` binary with D's synthetic identity fixtures
// (account, settings, integrations, updates). No real cloud login, SMS,
// integration client or update package is contacted.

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
  await page.route("**/api/fs/browse**", (route) => {
    const url = new URL(route.request().url());
    const path = url.searchParams.get("path") ?? "";
    if (path === "") {
      return route.fulfill(
        jsonBody({
          currentPath: "",
          folders: [
            {
              name: "downloads",
              path: "/vol1/1000/downloads",
              is_share: true,
            },
          ],
          files: [],
          freeBytes: 400 * 1024 ** 3,
          totalBytes: 1000 * 1024 ** 3,
        }),
      );
    }
    if (path === "/vol1/1000/downloads") {
      return route.fulfill(
        jsonBody({
          currentPath: path,
          folders: [
            { name: "media", path: "/vol1/1000/downloads/media", is_dir: true },
          ],
          files: [],
          freeBytes: 400 * 1024 ** 3,
          totalBytes: 1000 * 1024 ** 3,
        }),
      );
    }
    return route.fulfill(
      jsonBody({
        currentPath: path,
        folders: [],
        files: [],
        freeBytes: 400 * 1024 ** 3,
        totalBytes: 1000 * 1024 ** 3,
      }),
    );
  });
});

test.afterEach(() => expect(external).toEqual([]));

test("settings page: folder picker, dirty-field save, diagnostics and web password sync", async ({
  page,
}) => {
  const state = await installIdentityFixtures(page, createIdentityState());
  await page.goto(loopback.origin + "/next/#/settings");
  await expect(
    page.getByRole("heading", { name: "设置", exact: true }),
  ).toBeVisible();
  await expect(
    page.getByRole("heading", { name: "NAS 落地下载目录与并发控制" }),
  ).toBeVisible();
  await expect(page.getByLabel("NAS 本地下载目录")).toHaveValue(
    "/vol1/1000/downloads",
  );
  // Header Web lock button follows the saved password-enabled state.
  await expect(
    page.getByRole("button", { name: /锁定当前会话/ }),
  ).toBeVisible();

  await page.getByRole("button", { name: "浏览..." }).click();
  const picker = page.getByRole("dialog", { name: "选择 NAS 目录 / 文件夹" });
  await expect(picker).toBeVisible();
  // Legacy folder picker always opens on the NAS share root first.
  await picker.getByRole("button", { name: "进入 downloads" }).click();
  await expect(
    picker.getByRole("button", { name: "media", exact: true }),
  ).toBeVisible();
  await picker.getByRole("button", { name: "media", exact: true }).click();
  await picker.getByRole("button", { name: "确定选择该目录" }).click();
  await expect(page.getByLabel("NAS 本地下载目录")).toHaveValue(
    "/vol1/1000/downloads/media",
  );

  await page.getByLabel("最大同时下载个数").fill("5");
  const saveRequest = page.waitForRequest(
    (req) => req.url().endsWith("/api/settings") && req.method() === "POST",
  );
  await page.getByRole("button", { name: "保存配置" }).click();
  const body = (await saveRequest).postDataJSON() as Record<string, unknown>;
  expect(body).toEqual({
    download_dir: "/vol1/1000/downloads/media",
    max_concurrent_downloads: 5,
  });
  expect(state.settings.max_concurrent_downloads).toBe(5);
  expect(state.settings.download_dir).toBe("/vol1/1000/downloads/media");
  await expect(
    page
      .getByRole("status")
      .filter({ hasText: "NAS 下载目录、并发与分页设置已保存" }),
  ).toBeVisible();

  const diagRequest = page.waitForRequest(
    (req) => req.url().endsWith("/api/settings") && req.method() === "POST",
  );
  await page.getByLabel("下载详情诊断日志").click();
  await expect(page.getByLabel("下载详情诊断日志")).toBeChecked();
  const diagBody = (await diagRequest).postDataJSON() as Record<
    string,
    unknown
  >;
  expect(diagBody).toEqual({ download_diagnostics_enabled: true });
  expect(state.settings.download_diagnostics_enabled).toBe(true);

  // Enabling/disabling Web protection updates the independent header lock
  // button without reloading.
  await page
    .getByRole("textbox", { name: "当前访问密码", exact: true })
    .fill("old-pass");
  await page
    .getByRole("textbox", { name: "新访问密码", exact: true })
    .fill("new-pass");
  await page.getByLabel("确认新访问密码").fill("new-pass");
  await page.getByRole("button", { name: /保存\/更新密码/ }).click();
  await expect(
    page.getByRole("status").filter({ hasText: /Web 访问密码已生效/ }),
  ).toBeVisible();
  await page
    .getByRole("textbox", { name: "当前访问密码", exact: true })
    .fill("old-pass");
  await page.getByRole("button", { name: /关闭密码保护/ }).click();
  const disableDialog = page.getByRole("dialog", {
    name: "关闭 Web 访问密码保护？",
  });
  await disableDialog.getByRole("button", { name: "确认关闭密码保护" }).click();
  await expect(page.getByText("未启用").first()).toBeVisible();
  await expect(page.getByRole("button", { name: /锁定当前会话/ })).toHaveCount(
    0,
  );
  expect(state.webPasswordEnabled).toBe(false);
  expect(state.calls).not.toContain("POST /api/web-auth/logout");
});

test("settings integration toggle: direct enable, confirm disable and lists", async ({
  page,
}) => {
  const state = await installIdentityFixtures(page, createIdentityState());
  await page.goto(loopback.origin + "/next/#/settings");
  await expect(
    page.getByRole("heading", { name: "设置", exact: true }),
  ).toBeVisible();

  const integrationSwitch = page.getByRole("switch", {
    name: "启用联动接口",
  });
  await expect(integrationSwitch).not.toBeChecked();
  await integrationSwitch.click();
  await expect(integrationSwitch).toBeChecked();
  await expect(page.getByText("待确认配对请求").first()).toBeVisible();
  await expect(page.getByText("已连接客户端").first()).toBeVisible();
  expect(state.integrationEnabled).toBe(true);
  await integrationSwitch.click();
  const disableDialog = page.getByRole("dialog", {
    name: "关闭联动接口？",
  });
  await expect(disableDialog).toBeVisible();
  await disableDialog.getByRole("button", { name: "取消" }).click();
  await expect(integrationSwitch).toBeChecked();
  await integrationSwitch.click();
  await page
    .getByRole("dialog", { name: "关闭联动接口？" })
    .getByRole("button", { name: "确认关闭联动接口" })
    .click();
  await expect(integrationSwitch).not.toBeChecked();
  expect(state.integrationEnabled).toBe(false);
});

test("update card: version check, fingerprint dialog cancel/reopen and confirm body", async ({
  page,
}) => {
  const state = await installIdentityFixtures(
    page,
    createIdentityState({
      versionCheck: {
        current_version: SYNTHETIC_IDENTITY.currentVersion,
        latest_version: SYNTHETIC_IDENTITY.nextVersion,
        has_update: true,
        release_url: SYNTHETIC_IDENTITY.releaseUrl,
        release_title: "v1.10.0",
        release_notes: "synthetic release notes",
        published_at: "2026-01-01T00:00:00Z",
        error: null,
      },
      updateStatus: {
        ok: true,
        supported: true,
        support_reason: "",
        fallback_manual: false,
        release_url: SYNTHETIC_IDENTITY.releaseUrl,
        stage: "downloading",
        progress: 10,
        message: "等待确认未签名更新包",
        needs_confirmation: true,
        fingerprint: SYNTHETIC_IDENTITY.fingerprint,
        target_version: SYNTHETIC_IDENTITY.nextVersion,
        current_version: SYNTHETIC_IDENTITY.currentVersion,
        package_sha256: SYNTHETIC_IDENTITY.fingerprint,
        error: "",
        active: true,
        stale: false,
        can_retry: true,
      },
    }),
  );
  await page.goto(loopback.origin + "/next/#/settings");
  const confirmDialog = page.getByRole("dialog", {
    name: "确认安装未签名更新包",
  });
  await expect(confirmDialog).toBeVisible();
  await expect(
    confirmDialog.getByText(SYNTHETIC_IDENTITY.fingerprint),
  ).toBeVisible();
  const footer = confirmDialog.locator(".modal-footer");
  await expect(
    footer.getByRole("link", { name: /手动下载安装包/ }),
  ).toHaveAttribute("href", SYNTHETIC_IDENTITY.releaseUrl);
  await expect(footer.locator("button")).toHaveText([
    "取消",
    /我已核对指纹，确认安装/,
  ]);
  await expect(footer.locator(".btn-primary")).toBeEnabled();
  await page.screenshot({
    path: `${process.env.WEB_V2_EVIDENCE_DIR || "test-results"}/gap/fingerprint.png`,
    animations: "disabled",
  });
  await page.keyboard.press("Escape");
  await expect(confirmDialog).toHaveCount(0);

  await expect(page.getByText(/v1\.10\.0/).first()).toBeVisible();
  const checkRequest = page.waitForRequest((req) =>
    req.url().includes("/api/version/check?force=1"),
  );
  await page.getByRole("button", { name: /检查更新/ }).click();
  await checkRequest;

  await page.getByRole("button", { name: "确认继续更新" }).click();
  await expect(confirmDialog).toBeVisible();
  const confirmRequest = page.waitForRequest(
    (req) =>
      req.url().endsWith("/api/update/confirm") && req.method() === "POST",
  );
  await confirmDialog
    .getByRole("button", { name: /我已核对指纹，确认安装/ })
    .click();
  const confirmBody = (await confirmRequest).postDataJSON() as Record<
    string,
    unknown
  >;
  expect(confirmBody).toEqual({ fingerprint: SYNTHETIC_IDENTITY.fingerprint });
  expect(state.calls).toContain("POST /api/update/confirm");
  await expect(
    page.getByRole("progressbar", { name: "更新进度" }),
  ).toHaveAttribute("aria-valuenow", "80");
});

test("account menu: token login, cloud logout confirmation and web lock independence", async ({
  page,
}) => {
  const state = await installIdentityFixtures(page, createIdentityState());
  await page.goto(loopback.origin + "/next/#/settings");
  await expect(
    page.getByRole("button", { name: /扫码登录账号/ }),
  ).toBeVisible();
  await page.getByRole("button", { name: /扫码登录账号/ }).click();
  const login = page.getByRole("dialog", { name: "光鸭网盘 · 账号登录" });
  await expect(login).toBeVisible();
  await login.getByRole("tab", { name: "短信验证" }).click();
  await expect(login.getByLabel("手机号码")).toBeVisible();
  await login.getByRole("tab", { name: "Token 导入" }).click();
  await login.getByLabel("Access Token").fill("synthetic-access-token");
  await login.getByRole("button", { name: "确认登录" }).click();
  await expect(login).toHaveCount(0);
  await expect(
    page.getByRole("button", { name: /退出当前账号/ }),
  ).toBeVisible();
  await expect(page.getByText("合成用户").first()).toBeVisible();
  expect(state.loggedIn).toBe(true);

  const logoutButton = page.getByRole("button", { name: /退出当前账号/ });
  await logoutButton.click();
  const confirm = page.getByRole("dialog", { name: "退出云账号？" });
  await expect(confirm).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(confirm).toHaveCount(0);
  await logoutButton.click();
  await page
    .getByRole("dialog", { name: "退出云账号？" })
    .getByRole("button", { name: "确认退出" })
    .click();
  // Legacy confirmLogout re-opens the login dialog after a successful logout.
  await expect(
    page.getByRole("dialog", { name: "光鸭网盘 · 账号登录" }),
  ).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await expect(
    page.getByRole("button", { name: /扫码登录账号/ }),
  ).toBeVisible();
  expect(state.loggedIn).toBe(false);
  expect(state.calls).not.toContain("POST /api/web-auth/logout");

  // The independent Web lock control still locks the browser session.
  await page.getByRole("button", { name: /锁定当前会话/ }).click();
  await expect
    .poll(() => state.calls.filter((c) => c.includes("web-auth/logout")).length)
    .toBe(1);
  await expect(page.getByLabel("访问密码", { exact: true })).toBeVisible();
});
