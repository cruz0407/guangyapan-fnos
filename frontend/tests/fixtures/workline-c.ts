/**
 * Playwright fixtures for workline C (cloud tasks, STRM gateway, logs).
 *
 * These helpers are intentionally not a `.spec.ts`: the React features are not
 * wired into `app/Shell.tsx` yet, so the integrator adds the real browser specs
 * after replacing the Legacy routes and rebuilding the embedded assets.
 * Every response is synthetic and same-origin; no real cloud/account/update
 * request is made.
 */
import type { Page, Route } from "@playwright/test";

export interface WorklineCFixtures {
  logs?: unknown[];
  tasks?: unknown[];
  strmConfig?: Record<string, unknown>;
}

const now = "2026-01-01 10:00:00";

export const syntheticLogs = [
  {
    id: 1,
    time: now,
    ts: 1,
    category: "download",
    level: "INFO",
    message: "下载任务已开始",
    details: "task=fixture-1",
  },
  {
    id: 2,
    time: now,
    ts: 2,
    category: "cloud",
    level: "WARN",
    message: "云端解析 <script>fixture</script>",
    details: "<img src=x onerror=fixture>",
  },
  {
    id: 3,
    time: now,
    ts: 3,
    category: "strm",
    level: "SUCCESS",
    message: "STRM 同步完成",
    details: "",
  },
];

export const syntheticCloudTasks = [
  {
    taskId: "1985040382926712915",
    status: 1,
    progress: "0%",
    totalSize: "26242646022",
    fileId: "1985040393043357778",
    errCode: "0",
    fileName: "SNOS-334.mp4",
    files: [{ name: "SNOS-334.mp4", size: "26242646022" }],
  },
  {
    taskId: "t-done",
    status: 2,
    progress: 100,
    fileId: "f-done",
    fileName: "Done-24GB.mp4",
    totalSize: "26242646022",
  },
  {
    taskId: "t-fail",
    status: 3,
    errCode: 353,
    errMsg: "文件违规",
    fileName: "Bad.mp4",
    totalSize: 0,
  },
];

export const syntheticStrmConfig = {
  enabled: true,
  base_url: "",
  output_dir: "/vol1/1000/STRM",
  cloud_parent_id: "",
  cloud_folder_path: "全部文件",
  schedule_interval_min: 0,
  download_subtitles: true,
  download_metadata: false,
  overwrite: true,
  clean_orphans: false,
  auto_sync_offline: true,
  use_proxy: false,
};

async function json(route: Route, body: unknown, status = 200) {
  await route.fulfill({
    status,
    contentType: "application/json; charset=utf-8",
    body: JSON.stringify(body),
  });
}

/**
 * Install same-origin route handlers for `/api/logs*`, `/api/cloud-add/*`,
 * `/api/strm/*`, `/api/files`, and `/api/user`.
 */
export async function installWorklineCRoutes(
  page: Page,
  fixtures: WorklineCFixtures = {},
) {
  const logs = fixtures.logs ?? syntheticLogs;
  const tasks = fixtures.tasks ?? syntheticCloudTasks;
  let strmConfig = { ...syntheticStrmConfig, ...fixtures.strmConfig };
  let strmStatus = {
    running: false,
    status: "idle",
    reason: "",
    currentDir: "",
    currentFile: "",
    scannedDirs: 0,
    scannedFiles: 0,
    createdStrm: 0,
    updatedStrm: 0,
    skippedStrm: 0,
    downloadedSubs: 0,
    error: null,
    recentFiles: [],
    logs: [],
  };
  let cleared = false;
  const categories = () => ({
    all: logs.length,
    download: logs.filter(
      (row) => (row as { category?: string }).category === "download",
    ).length,
    cloud: logs.filter(
      (row) => (row as { category?: string }).category === "cloud",
    ).length,
    strm: logs.filter(
      (row) => (row as { category?: string }).category === "strm",
    ).length,
    system: logs.filter(
      (row) => (row as { category?: string }).category === "system",
    ).length,
  });

  await page.route("**/api/**", async (route) => {
    const request = route.request();
    const url = new URL(request.url());
    const path = url.pathname;
    const method = request.method();

    if (path === "/api/user") {
      return json(route, {
        is_logged_in: true,
        name: "fixture",
        nickname: "fixture",
        assets: {
          totalSpaceSize: 100 * 1024 ** 3,
          usedSpaceSize: 10 * 1024 ** 3,
        },
      });
    }
    if (path === "/api/files") {
      return json(route, {
        list: [
          { fileId: "cloud-folder", fileName: "来自：云添加", resType: 2 },
          { fileId: "movies", fileName: "影视", resType: 2 },
        ],
        total: 2,
      });
    }
    if (path === "/api/logs") {
      const rows = cleared ? [] : logs;
      return json(route, {
        logs: rows,
        total: rows.length,
        max_id: cleared ? 0 : rows.length,
        categories: categories(),
      });
    }
    if (path === "/api/logs/export") {
      return route.fulfill({
        status: 200,
        contentType: "text/plain; charset=utf-8",
        headers: {
          "content-disposition":
            'attachment; filename="guangyapan_logs_20260101_100000.txt"',
        },
        body: "# synthetic export\n",
      });
    }
    if (path === "/api/logs/clear" && method === "POST") {
      cleared = true;
      return json(route, { success: true });
    }
    if (path === "/api/cloud-add/tasks") {
      return json(route, { list: tasks, statusCounts: [] });
    }
    if (path === "/api/cloud-add/resolve") {
      return json(route, {
        success: true,
        type: "bt",
        title: "SNOS-334",
        totalSize: "26242646022",
        formattedTotalSize: "24.44 GB",
        url: "magnet:?xt=urn:btih:fixture",
        hasSubfiles: true,
        files: [
          {
            fileIndex: 0,
            fileName: "SNOS-334.mp4",
            fileSize: "26242646022",
            formattedSize: "24.44 GB",
            selected: true,
          },
          {
            fileIndex: 1,
            fileName: "readme.txt",
            fileSize: 128,
            formattedSize: "128.00 B",
            selected: true,
          },
        ],
      });
    }
    if (path === "/api/cloud-add/magnet" && method === "POST") {
      return json(route, { data: { taskId: "1999999999999999999" } });
    }
    if (path === "/api/cloud-add/pause" && method === "POST") {
      return route.fulfill({
        status: 200,
        contentType: "application/json; charset=utf-8",
        body: JSON.stringify({ code: 128, error: "128 当前状态不支持暂停" }),
      });
    }
    if (path === "/api/cloud-add/retry" && method === "POST") {
      return json(route, { success: true });
    }
    if (path === "/api/cloud-add/delete" && method === "POST") {
      return json(route, { success: true });
    }
    if (path === "/api/cloud-add/clear-finished" && method === "POST") {
      return json(route, { cleared: 2, failed: 0 });
    }
    if (path === "/api/strm/config" && method === "GET") {
      return json(route, {
        config: strmConfig,
        detected_ip: "192.168.5.250",
        cache_count: 2,
        total_hits: 5,
        status: strmStatus,
      });
    }
    if (path === "/api/strm/config" && method === "POST") {
      strmConfig = { ...strmConfig, ...(request.postDataJSON() ?? {}) };
      return json(route, { success: true, config: strmConfig });
    }
    if (path === "/api/strm/sync" && method === "POST") {
      strmStatus = {
        ...strmStatus,
        running: true,
        status: "running",
        reason: "全量/增量同步",
        currentDir: "全部文件",
        currentFile: "SNOS-334.mp4",
      };
      return json(route, {
        started: true,
        taskId: "sync-1",
        status: strmStatus,
      });
    }
    if (path === "/api/strm/cancel" && method === "POST") {
      strmStatus = { ...strmStatus, running: false, status: "cancelled" };
      return json(route, { success: true });
    }
    if (path === "/api/strm/clear-cache" && method === "POST") {
      return json(route, { success: true, cleared: 4 });
    }
    if (path === "/api/strm/clear-files" && method === "POST") {
      return json(route, { ok: true, deleted: 3, errors: [] });
    }
    return route.continue();
  });
}
