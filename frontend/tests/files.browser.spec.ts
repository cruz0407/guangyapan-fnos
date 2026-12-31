import { test, expect } from "@playwright/test";
import { spawn } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { once } from "node:events";

// Browser fixture for business line A. It runs against the embedded binary only
// after the integrator wires Files/Trash into Shell and rebuilds the snapshot:
//   RUN_FILES_BROWSER_FIXTURE=1 npm --prefix frontend run e2e
// Synthetic API mocks only; no cloud account, NAS or external origin is used.
test.describe("web v2 files/trash browser fixture", () => {
  test.skip(
    process.env.RUN_FILES_BROWSER_FIXTURE !== "1",
    "Enable after Shell routes and embedded snapshot are rebuilt by the integrator",
  );

  let origin = "";
  let cleanup: () => Promise<void> = async () => {};
  const external: string[] = [];
  const apiCalls: { method: string; path: string; body: unknown }[] = [];

  test.beforeAll(async () => {
    const cwd = mkdtempSync(join(tmpdir(), "gy-files-fixture-"));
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
    external.length = 0;
    let deleteAttempts = 0;
    await page.route("**/*", (route) => {
      const request = route.request();
      const url = new URL(request.url());
      if (url.origin !== origin) {
        external.push(url.origin);
        return route.abort();
      }
      if (!url.pathname.startsWith("/api/")) return route.continue();
      const path = url.pathname + url.search;
      const body =
        request.postData() && request.postDataJSON
          ? request.postDataJSON()
          : request.postData();
      apiCalls.push({ method: request.method(), path, body });
      if (url.pathname === "/api/web-auth/status")
        return route.fulfill({ json: { enabled: false, authenticated: true } });
      if (url.pathname === "/api/user")
        return route.fulfill({
          json: {
            is_logged_in: true,
            name: "synthetic",
            assets: { usedSpaceSize: 100, totalSpaceSize: 400, vipStatus: 1 },
          },
        });
      if (url.pathname === "/api/transfers/summary")
        return route.fulfill({
          json: {
            downloadSpeed: "0 KB/s",
            uploadSpeed: "0 KB/s",
            etaText: "空闲",
          },
        });
      if (url.pathname === "/api/settings") {
        if (request.method() === "POST")
          return route.fulfill({ json: { success: true, file_page_size: 20 } });
        return route.fulfill({ json: { file_page_size: 20 } });
      }
      if (url.pathname === "/api/files") {
        const parent = url.searchParams.get("parentId") ?? "";
        if (parent === "dir-1")
          return route.fulfill({
            json: {
              list: [
                {
                  fileId: "child-1",
                  fileName: "inside.mkv",
                  resType: 1,
                  fileSize: 10,
                },
              ],
              total: 1,
            },
          });
        return route.fulfill({
          json: {
            list: [
              { fileId: "dir-1", fileName: "Movies", resType: 2, fileSize: 0 },
              { fileId: "f-1", fileName: "a.mp4", resType: 1, fileSize: 1024 },
              {
                fileId: "f-2",
                fileName: "notes.txt",
                resType: 1,
                fileSize: 12,
              },
            ],
            total: 3,
          },
        });
      }
      if (url.pathname === "/api/files/search") {
        const keyword = url.searchParams.get("keyword") ?? "";
        return route.fulfill({
          json: {
            keyword,
            items: [
              {
                id: "s-1",
                name: `result-${keyword}.mp4`,
                type: "file",
                size: 5,
                parent_id: "",
              },
            ],
            page: 0,
            page_size: 50,
            total: 1,
            has_more: false,
          },
        });
      }
      if (url.pathname === "/api/delete-file") {
        deleteAttempts += 1;
        if (deleteAttempts === 1)
          return route.fulfill({
            status: 400,
            json: { error: "synthetic reject" },
          });
        return route.fulfill({ json: { status: "success", msg: "删除成功" } });
      }
      if (url.pathname === "/api/trash")
        return route.fulfill({
          json: {
            list: [
              {
                fileId: "t-1",
                fileName: "old.txt",
                resType: 1,
                fileSize: 12,
                utime: 100,
                leftTime: 172800,
              },
            ],
            total: 1,
          },
        });
      if (url.pathname === "/api/trash/restore")
        return route.fulfill({ json: { status: "success", result: {} } });
      return route.fulfill({ status: 404, json: { error: "not mocked" } });
    });
  });

  test.afterEach(() => {
    expect(external).toEqual([]);
  });

  test("files listing, search, delete rollback and trash restore", async ({
    page,
  }) => {
    const errors: string[] = [];
    page.on("pageerror", (error) => errors.push(error.message));
    await page.goto(origin + "/next/#/files");
    await expect(page.getByRole("heading", { name: "文件" })).toBeVisible();
    await expect(page.getByTitle("a.mp4")).toBeVisible();
    await expect(
      page.getByText(/网盘容量：100\.00 B \/ 400\.00 B/),
    ).toBeVisible();

    const search = page.getByLabel("搜索我的网盘全部文件");
    await search.fill("movie");
    await expect(page.getByTitle("result-movie.mp4")).toBeVisible();
    await search.fill("");
    await expect(page.getByTitle("a.mp4")).toBeVisible();

    const deleteButton = page.getByRole("button", { name: "删除：a.mp4" });
    await deleteButton.click();
    await page.getByRole("button", { name: "删除", exact: true }).click();
    await expect(page.getByText(/删除失败：synthetic reject/)).toBeVisible();
    await expect(page.getByTitle("a.mp4")).toBeVisible();
    await deleteButton.click();
    await page.getByRole("button", { name: "删除", exact: true }).click();
    await expect(page.getByTitle("a.mp4")).toHaveCount(0);

    await page.getByRole("link", { name: "回收站" }).click();
    await expect(page.getByRole("heading", { name: "回收站" })).toBeVisible();
    await expect(page.getByTitle("old.txt")).toBeVisible();
    await page.getByRole("button", { name: "还原 old.txt" }).click();
    await expect(page.getByTitle("old.txt")).toHaveCount(0);
    await expect(page.getByText("回收站空空如也")).toBeVisible();
    expect(apiCalls.some((call) => call.path === "/api/trash/restore")).toBe(
      true,
    );
    expect(errors).toEqual([]);
  });
});
