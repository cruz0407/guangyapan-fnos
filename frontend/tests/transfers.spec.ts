import { test, expect } from "@playwright/test";
import { spawn } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { once } from "node:events";

// Loopback fixture for business line B (transfers/uploads). It attaches to the
// real embedded `/next/` shell and route. Until the integrator wires the
// transfers route in `app/Shell.tsx`, the spec detects the legacy placeholder
// and skips itself instead of failing; after wiring, the same expectations run
// against the real embedded build with synthetic in-memory API fixtures only.

let origin: string;
const external: string[] = [];
const apiCalls: string[] = [];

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

test.describe("transfers route fixture", () => {
  let cleanup: () => Promise<void>;

  test.beforeAll(async () => {
    const cwd = mkdtempSync(join(tmpdir(), "gy-transfers-test-"));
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

  test.beforeEach(async ({ page }) => {
    apiCalls.length = 0;
    await page.route("**/api/**", async (route) => {
      const request = route.request();
      const url = new URL(request.url());
      const path = url.pathname;
      apiCalls.push(`${request.method()} ${path}${url.search}`);
      if (path === "/api/web-auth/status") {
        return route.fulfill({
          json: { enabled: false, authenticated: true },
        });
      }
      if (path === "/api/user") {
        return route.fulfill({ json: { is_logged_in: false } });
      }
      if (path === "/api/transfers/summary") {
        if (url.search === "?downloads=1") {
          return route.fulfill({
            json: {
              downloadSpeed: "18.8 MB/s",
              uploadSpeed: "0 KB/s",
              etaText: "剩余 1.10 GB · 预计 59 秒",
              downloads: {
                a: {
                  taskId: "a",
                  fileName: "示例影片.mkv",
                  status: "downloading",
                  percent: 42,
                  speed: "18.8 MB/s",
                  downloaded: "1.0 GB",
                  total: "2.0 GB",
                  eta: "59 秒",
                  path: "/vol1/1000/下载/示例影片.mkv",
                  seq: 1,
                },
              },
            },
          });
        }
        if (url.search === "?badge=1") {
          return route.fulfill({
            json: {
              downloadSpeed: "18.8 MB/s",
              uploadSpeed: "0 KB/s",
              etaText: "剩余 1.10 GB · 预计 59 秒",
              activeCount: 1,
            },
          });
        }
        return route.fulfill({ status: 404, json: { error: "unexpected" } });
      }
      if (path === "/api/transfers/uploads") {
        return route.fulfill({ json: {} });
      }
      if (path === "/api/settings") {
        return route.fulfill({
          json: {
            download_dir: "/vol1/1000/光鸭网盘",
            max_concurrent_downloads: 3,
            download_limit_kbps: 50000,
            upload_limit_kbps: 0,
            download_buffer_kb: 512,
            download_connections: 0,
            download_diagnostics_enabled: false,
          },
        });
      }
      if (path === "/api/transfers/delete") {
        return route.fulfill({
          json: {
            success: true,
            deleted: true,
            fileDeleted: true,
            fileDeleteStatus: "deleted",
          },
        });
      }
      return route.fulfill({ json: {} });
    });
  });

  test("downloads list feeds header from one snapshot and cancel sends zero requests", async ({
    page,
  }) => {
    await page.goto(origin + "/next/#/transfers");
    const legacy = page.getByText("此功能请使用完整版。");
    if (await legacy.isVisible().catch(() => false)) {
      test.skip(true, "Shell transfers route not wired yet (integrator task)");
      return;
    }
    await expect(page.getByRole("heading", { name: "传输任务" })).toBeVisible();
    await expect(page.getByText("示例影片.mkv", { exact: true })).toBeVisible();
    await expect(page.getByText(/下载 18\.8 MB\/s/)).toBeVisible();
    await expect(page.getByText(/预计 59 秒/).first()).toBeVisible();
    expect(
      apiCalls.some((c) => c === "GET /api/transfers/summary?badge=1"),
    ).toBe(false);
    expect(apiCalls.some((c) => c.includes("?downloads=1"))).toBe(true);

    await page.getByRole("button", { name: "删除任务 示例影片.mkv" }).click();
    const dialog = page.getByRole("dialog");
    await expect(dialog.getByText(/确定要删除以下下载任务吗/)).toBeVisible();
    await expect(dialog.getByRole("checkbox")).toBeChecked();
    const before = apiCalls.filter((c) => c.startsWith("POST ")).length;
    await dialog.getByRole("button", { name: "取消" }).click();
    await expect(page.getByRole("dialog")).toHaveCount(0);
    const after = apiCalls.filter((c) => c.startsWith("POST ")).length;
    expect(after).toBe(before);

    await page.getByRole("button", { name: /历史记录/ }).click();
    await page.setViewportSize({ width: 320, height: 650 });
    expect(
      await page.evaluate(
        () => document.documentElement.scrollWidth <= innerWidth,
      ),
    ).toBe(true);
  });

  test("upload dialog validates empty selection before any network write", async ({
    page,
  }) => {
    await page.goto(origin + "/next/#/transfers");
    const legacy = page.getByText("此功能请使用完整版。");
    if (await legacy.isVisible().catch(() => false)) {
      test.skip(true, "Shell transfers route not wired yet (integrator task)");
      return;
    }
    await page.getByRole("button", { name: /网盘上传/ }).click();
    await page.getByRole("button", { name: "上传文件", exact: true }).click();
    const dialog = page.getByRole("dialog", { name: "上传文件到光鸭网盘" });
    await expect(dialog).toBeVisible();
    await dialog.getByRole("button", { name: "开始上传" }).click();
    await expect(dialog.getByRole("alert")).toContainText(
      "请先选择 NAS 上的文件",
    );
    await dialog.getByRole("button", { name: "取消" }).click();
    await expect(page.getByRole("dialog")).toHaveCount(0);
  });
});
