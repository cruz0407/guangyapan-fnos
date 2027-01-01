import { test, expect } from "@playwright/test";
import { spawn } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { once } from "node:events";

let origin: string;
const external: string[] = [];
test.beforeEach(async ({ page }) => {
  external.length = 0;
  await page.route("**/*", (route) => {
    const url = new URL(route.request().url());
    if (url.origin !== origin) {
      external.push(url.origin);
      return route.abort();
    }
    return route.continue();
  });
});
test.afterEach(() => expect(external).toEqual([]));
test.describe("single binary", () => {
  let cleanup: () => Promise<void>;
  test.beforeAll(async () => {
    const cwd = mkdtempSync(join(tmpdir(), "gy-web-test-"));
    const binary = resolve(
      "../target/debug/guangyapan-rs" +
        (process.platform === "win32" ? ".exe" : ""),
    );
    const child = spawn(binary, [], {
      cwd,
      env: {
        ...process.env,
        CONFIG_PATH: join(cwd, "config.json"),
        BIND_ADDR: "127.0.0.1",
        PORT: "0",
        TRIM_PKGVAR: cwd,
      },
      stdio: ["ignore", "ignore", "pipe"],
    });
    cleanup = async () => {
      if (child.exitCode === null && child.pid) {
        const closed = once(child, "close");
        child.kill();
        await closed;
      }
      rmSync(cwd, { recursive: true, force: true, maxRetries: 3 });
    };
    origin = await new Promise<string>((ready, fail) => {
      let output = "";
      child.on("error", fail);
      child.on("exit", () => fail(new Error("Rust server exited")));
      child.stderr.on("data", (chunk) => {
        output += chunk;
        const match = output.match(/Web listening on (127\.0\.0\.1:\d+)/);
        if (match) ready("http://" + match[1]);
      });
    });
  });
  test.afterAll(async () => {
    await cleanup();
  });
  test("real incremental logs are text, with same-origin assets and CSP", async ({
    page,
    request,
  }) => {
    const errors: string[] = [];
    page.on("pageerror", (e) => errors.push(e.message));
    page.on("console", (m) => {
      if (m.type() === "error") errors.push(m.text());
    });
    await page.route("**/api/user", (route) =>
      route.fulfill({ json: { is_logged_in: false } }),
    );
    const html = await page.goto(origin + "/next/#/logs");
    expect(html?.headers()["content-security-policy"]).toContain(
      "script-src 'self'",
    );
    await expect(
      page.getByRole("heading", { name: "系统运行日志" }),
    ).toBeVisible();
    const post = await request.post(origin + "/api/logs/report", {
      data: { message: "<script>synthetic</script>" },
    });
    expect(post.ok()).toBe(true);
    await expect(page.getByText("<script>synthetic</script>")).toHaveCount(1);
    const next = page.waitForRequest((req) => /since_id=[1-9]/.test(req.url()));
    await next;
    await page.getByRole("link", { name: "文件" }).click();
    await expect(page.getByRole("heading", { name: "文件" })).toBeVisible();
    await page.goBack();
    await expect(page.getByText("<script>synthetic</script>")).toHaveCount(1);
    expect(errors).toEqual([]);
  });
  test("expired session closes the private tree without another poll", async ({
    page,
  }) => {
    let requests = 0;
    await page.route("**/api/user", (route) =>
      route.fulfill({ json: { is_logged_in: false } }),
    );
    await page.route("**/api/logs?*", (route) => {
      requests++;
      if (requests === 1)
        return route.fulfill({
          json: { logs: [{ id: 1, message: "sensitive" }], max_id: 1 },
        });
      return route.fulfill({ status: 401, json: { web_auth_required: true } });
    });
    await page.goto(origin + "/next/#/logs");
    await expect(page.getByText("sensitive")).toBeVisible();
    await expect(page.getByLabel("访问密码")).toBeVisible();
    await expect(page.getByText("sensitive")).toHaveCount(0);
    expect(requests).toBe(2);
  });
  test("mobile lock gates requests; cloud logout and web lock are independent", async ({
    page,
  }) => {
    await page.setViewportSize({ width: 320, height: 650 });
    let unlocked = false,
      cloud = true,
      logs = 0,
      logout = 0;
    await page.route("**/api/**", async (route) => {
      const r = route.request();
      const path = new URL(r.url()).pathname;
      if (path === "/api/web-auth/status")
        return route.fulfill({
          json: { enabled: true, authenticated: unlocked },
        });
      if (path === "/api/web-auth/login") {
        unlocked = true;
        return route.fulfill({
          json: { success: true, session_token: "fixture" },
        });
      }
      expect(r.headers()["x-web-session"]).toBe("fixture");
      if (path === "/api/user")
        return route.fulfill({
          json: cloud
            ? { is_logged_in: true, name: "合成用户", nickname: "合成用户" }
            : { is_logged_in: false },
        });
      if (path === "/api/strm/config")
        return route.fulfill({ status: 404, json: { error: "strm disabled" } });
      if (path === "/api/account/identity-generation")
        return route.fulfill({ json: { generation: "e".repeat(64) } });
      if (path === "/api/transfers/summary") {
        expect(new URL(r.url()).search).toBe("?badge=1");
        return route.fulfill({
          json: {
            downloadSpeed: "12 KB/s",
            uploadSpeed: "0 KB/s",
            etaText: "剩余 3 秒",
          },
        });
      }
      if (path === "/api/logs") {
        logs++;
        return route.fulfill({
          json: { logs: [{ id: 1, message: "private row" }], max_id: 1 },
        });
      }
      if (path === "/api/auth/logout") {
        cloud = false;
        logout++;
        return route.fulfill({ json: { success: true } });
      }
      if (path === "/api/web-auth/logout") {
        unlocked = false;
        return route.fulfill({ json: { success: true } });
      }
      if (path === "/api/settings") {
        expect(r.method()).toBe("GET");
        return route.fulfill({
          json: {
            download_dir: "/vol1/1000/downloads",
            max_concurrent_downloads: 3,
            max_concurrent_uploads: 2,
            file_page_size: 20,
            download_limit_kbps: 0,
            upload_limit_kbps: 0,
            download_buffer_kb: 512,
            download_connections: 0,
            download_diagnostics_enabled: false,
            use_aria2: false,
            web_password_enabled: true,
            config_path: "/vol1/@appdata/guangyapan/config.json",
            version: "1.4.2",
            github_url: "https://github.com/cruz0407/guangyapan-fnos",
          },
        });
      }
      if (path === "/api/integration-config")
        return route.fulfill({ json: { enabled: false } });
      if (path === "/api/account/rights")
        return route.fulfill({ json: { status: "ok", reported: false } });
      if (path === "/api/version/check")
        return route.fulfill({
          json: {
            current_version: "1.4.2",
            latest_version: "1.4.2",
            has_update: false,
            release_url: "https://github.com/cruz0407/guangyapan-fnos/releases",
            release_title: "",
            release_notes: "",
            published_at: "",
            error: null,
          },
        });
      if (path === "/api/update/status")
        return route.fulfill({
          json: {
            ok: true,
            supported: true,
            support_reason: "",
            fallback_manual: false,
            release_url: "https://github.com/cruz0407/guangyapan-fnos/releases",
            stage: "idle",
            progress: 0,
            message: "尚未开始更新",
            needs_confirmation: false,
            fingerprint: "",
            target_version: "",
            current_version: "1.4.2",
            package_sha256: "",
            error: "",
            active: false,
            stale: false,
            can_retry: true,
          },
        });
      if (path === "/api/auth/device-code") {
        return route.fulfill({
          json: {
            device_code: "synthetic-device",
            verification_uri_complete: "https://example.invalid/verify",
            interval: 2,
          },
        });
      }
      throw new Error(`unexpected API ${r.method()} ${path}`);
    });
    await page.goto(origin + "/next/#/logs");
    await page.getByLabel("访问密码").fill("synthetic");
    expect(logs).toBe(0);
    await page.getByRole("button", { name: "解锁" }).click();
    await expect(page.getByText("private row")).toBeVisible();
    await expect(page.locator("#globalDownSpeed")).toHaveText("12 KB/s");
    await page.getByRole("button", { name: "切换为日间模式" }).click();
    await expect(page.locator("html")).toHaveAttribute("data-theme", "light");
    expect(
      await page.evaluate(
        () => document.documentElement.scrollWidth <= innerWidth,
      ),
    ).toBe(true);
    await page.getByRole("button", { name: "账号操作" }).click();
    const account = page.getByRole("button", { name: "退出云账号" });
    await account.click();
    await page.keyboard.press("Escape");
    await expect(account).toBeFocused();
    expect(logout).toBe(0);
    await account.click();
    await page.getByRole("button", { name: "确认退出" }).click();
    // Legacy confirmLogout re-opens the login dialog after a successful logout.
    await expect(
      page.getByRole("dialog", { name: "光鸭网盘 · 账号登录" }),
    ).toBeVisible();
    expect(logout).toBe(1);
    await page.keyboard.press("Escape");
    await expect(page.getByRole("dialog")).toHaveCount(0);
    await page.getByRole("link", { name: "设置", exact: true }).click();
    await page.getByRole("button", { name: /锁定当前会话/ }).click();
    await expect(page.getByLabel("访问密码", { exact: true })).toBeVisible();
    await expect(page.getByText("private row")).toHaveCount(0);
    expect(
      await page.evaluate(() => localStorage.getItem("gyp_web_session")),
    ).toBeNull();
  });
});
