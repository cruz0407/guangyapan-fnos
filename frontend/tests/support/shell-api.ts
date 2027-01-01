import type { Page, Route } from "@playwright/test";
import { jsonBody } from "./loopback";

export interface ShellApiState {
  loggedIn: boolean;
  accountName: string;
  identitySub: string;
  identityRevision: number;
  identityGenerationRequests: number;
  webPasswordEnabled: boolean;
  webAuthenticated: boolean;
  strmEnabled: boolean;
  strmRunning: boolean;
  strmConfigRequests: number;
  settings: Record<string, unknown>;
  calls: string[];
  bodies: Array<{ method: string; path: string; body: unknown }>;
  /** Artificial latency for the grouped poll endpoints (ms). */
  pollDelayMs: number;
  logsRequests: number;
  badgeRequests: number;
  downloadsRequests: number;
  inFlight: number;
  maxInFlight: number;
  /** Return a 401 on the next logs poll to simulate Web session expiry. */
  expireOnNextLogsPoll: boolean;
  files: {
    list: Array<Record<string, unknown>>;
    total: number;
  };
  strmSyncBodies: Array<Record<string, unknown>>;
}

const defaultSettings = {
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
  web_password_enabled: false,
  config_path: "/vol1/@appdata/guangyapan/config.json",
  version: "1.4.3",
  github_url: "https://github.com/cruz0407/guangyapan-fnos",
};

export function createShellState(
  overrides: Partial<ShellApiState> = {},
): ShellApiState {
  return {
    loggedIn: true,
    accountName: "合成用户",
    identitySub: "",
    identityRevision: 0,
    identityGenerationRequests: 0,
    webPasswordEnabled: false,
    webAuthenticated: true,
    strmEnabled: false,
    strmRunning: false,
    strmConfigRequests: 0,
    settings: { ...defaultSettings },
    calls: [],
    bodies: [],
    pollDelayMs: 0,
    logsRequests: 0,
    badgeRequests: 0,
    downloadsRequests: 0,
    inFlight: 0,
    maxInFlight: 0,
    expireOnNextLogsPoll: false,
    files: {
      list: [
        { fileId: "d-movies", fileName: "Movies", resType: 2, fileSize: 0 },
        { fileId: "f-1", fileName: "a.mp4", resType: 1, fileSize: 1024 },
        { fileId: "f-2", fileName: "clip.mkv", resType: 1, fileSize: 2048 },
        { fileId: "f-3", fileName: "notes.txt", resType: 1, fileSize: 12 },
      ],
      total: 4,
    },
    strmSyncBodies: [],
    ...overrides,
  };
}

function mockIdentityGeneration(state: ShellApiState): string {
  const source = JSON.stringify([
    state.loggedIn,
    state.accountName,
    state.identitySub,
    state.identityRevision,
  ]);
  let out = "";
  let hash = 2166136261;
  for (let round = 0; round < 8; round += 1) {
    for (let index = 0; index < source.length; index += 1) {
      hash ^= source.charCodeAt(index) + round * 31;
      hash = Math.imul(hash, 16777619);
    }
    out += (hash >>> 0).toString(16).padStart(8, "0");
  }
  return out;
}

function strmPayload(state: ShellApiState) {
  return {
    config: {
      enabled: state.strmEnabled,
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
    },
    detected_ip: "127.0.0.1",
    cache_count: 0,
    total_hits: 0,
    status: {
      running: state.strmRunning,
      status: state.strmRunning ? "running" : "idle",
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
    },
  };
}

/**
 * Same-origin synthetic API backend for shell / bridge / layout browser specs.
 * Every response is synthetic; no cloud account, NAS mount or external origin
 * is contacted.
 */
export async function installShellRoutes(
  page: Page,
  state: ShellApiState,
): Promise<ShellApiState> {
  const record = (route: Route) => {
    const request = route.request();
    const url = new URL(request.url());
    const method = request.method();
    const body =
      request.postData() && request.postDataJSON
        ? (() => {
            try {
              return request.postDataJSON();
            } catch {
              return request.postData();
            }
          })()
        : undefined;
    state.calls.push(`${method} ${url.pathname}${url.search}`);
    state.bodies.push({ method, path: url.pathname + url.search, body });
  };

  await page.route(
    (url) => url.pathname.startsWith("/api/"),
    async (route) => {
      const request = route.request();
      const url = new URL(request.url());
      const path = url.pathname;
      const method = request.method();
      record(route);
      const json = (body: unknown, status = 200) =>
        route.fulfill(jsonBody(body, status));

      if (path === "/api/web-auth/status")
        return json({
          enabled: state.webPasswordEnabled,
          authenticated: state.webAuthenticated,
        });
      if (path === "/api/web-auth/logout") return json({ success: true });
      if (path === "/api/account/identity-generation") {
        state.identityGenerationRequests += 1;
        if (state.webPasswordEnabled && !state.webAuthenticated)
          return json(
            { error: "需要验证 Web 访问密码", web_auth_required: true },
            401,
          );
        return json({ generation: mockIdentityGeneration(state) });
      }
      if (path === "/api/user")
        return json(
          state.loggedIn
            ? {
                is_logged_in: true,
                name: state.accountName,
                nickname: state.accountName,
                sub: state.identitySub,
                assets: {
                  usedSpaceSize: 100,
                  totalSpaceSize: 400,
                  vipStatus: 1,
                },
              }
            : { is_logged_in: false },
        );
      if (path === "/api/account/rights")
        return json({
          status: "ok",
          reported: true,
          space: {
            reported: true,
            total: "1073741824",
            used: "1048576",
            remaining: "1072693248",
          },
          membership: { reported: true, active: true, expire_time: 1767225600 },
        });
      if (path === "/api/settings") {
        if (method === "POST") {
          const patch = (request.postDataJSON() ?? {}) as Record<
            string,
            unknown
          >;
          state.settings = { ...state.settings, ...patch };
          return json({ success: true, ...state.settings });
        }
        return json(state.settings);
      }
      if (path === "/api/strm/config") {
        if (method === "GET") state.strmConfigRequests += 1;
        if (method === "POST") {
          const patch = (request.postDataJSON() ?? {}) as Record<
            string,
            unknown
          >;
          if (patch.enabled !== undefined)
            state.strmEnabled = patch.enabled === true;
          return json({ success: true, config: strmPayload(state).config });
        }
        return json(strmPayload(state));
      }
      if (path === "/api/strm/sync" && method === "POST") {
        state.strmSyncBodies.push(
          (request.postDataJSON() ?? {}) as Record<string, unknown>,
        );
        return json({
          started: true,
          taskId: "sync-1",
          status: strmPayload(state).status,
        });
      }
      if (path === "/api/files") {
        const parent = url.searchParams.get("parentId") ?? "";
        if (parent === "d-movies")
          return json({
            list: [
              {
                fileId: "f-4",
                fileName: "inside.mkv",
                resType: 1,
                fileSize: 10,
              },
            ],
            total: 1,
          });
        if (parent === "")
          return json({ list: state.files.list, total: state.files.total });
        return json({ list: [], total: 0 });
      }
      if (path === "/api/files/search")
        return json({
          keyword: url.searchParams.get("keyword") ?? "",
          items: [],
          page: 0,
          page_size: 50,
          total: 0,
          has_more: false,
        });
      if (path === "/api/delete-file")
        return json({ status: "success", msg: "删除成功" });
      if (path === "/api/create-folder")
        return json({ code: 0, msg: "success", data: { fileId: "d-new" } });
      if (path === "/api/files/move") return json({ success: true });
      if (path === "/api/files/rename")
        return json({ success: true, results: [] });
      if (path === "/api/files/copy")
        return json({ success: true, results: [] });
      if (path === "/api/files/detail")
        return json({ success: true, data: { fileId: "f-1" } });
      if (path === "/api/files/text") {
        const body = (request.postDataJSON() ?? {}) as {
          remote_id?: string;
          remote_ids?: string[];
        };
        const result = {
          name: "notes.txt",
          bytes: 14,
          content: "synthetic text",
          content_trust: "untrusted",
        };
        if (Array.isArray(body.remote_ids))
          return json({
            items: body.remote_ids.map((id) => ({
              state: "SUCCEEDED",
              result: { ...result, remoteId: id },
            })),
          });
        return json({ ...result, remoteId: body.remote_id ?? "f-3" });
      }
      if (path === "/api/download-url")
        return json({
          signedURL: "https://example.invalid/signed?fixture=1",
          urlDuration: 60,
        });
      if (path === "/api/trash") return json({ list: [], total: 0 });
      if (path === "/api/logs") {
        state.logsRequests += 1;
        if (state.pollDelayMs > 0) state.inFlight += 1;
        state.maxInFlight = Math.max(state.maxInFlight, state.inFlight);
        if (state.pollDelayMs > 0)
          await new Promise((resolve) =>
            setTimeout(resolve, state.pollDelayMs),
          );
        if (state.pollDelayMs > 0) state.inFlight -= 1;
        if (state.expireOnNextLogsPoll) {
          state.expireOnNextLogsPoll = false;
          return json({ web_auth_required: true }, 401);
        }
        return json({
          logs: [
            {
              id: 1,
              time: "2026-01-01 10:00:00",
              ts: 1,
              category: "system",
              level: "INFO",
              message: "synthetic log row",
              details: "",
            },
          ],
          total: 1,
          max_id: 1,
          categories: { all: 1, download: 0, cloud: 0, strm: 0, system: 1 },
        });
      }
      if (path === "/api/transfers/summary") {
        const badge = url.searchParams.get("badge") === "1";
        if (badge) state.badgeRequests += 1;
        else if (url.searchParams.get("downloads") === "1")
          state.downloadsRequests += 1;
        if (state.pollDelayMs > 0) state.inFlight += 1;
        state.maxInFlight = Math.max(state.maxInFlight, state.inFlight);
        if (state.pollDelayMs > 0)
          await new Promise((resolve) =>
            setTimeout(resolve, state.pollDelayMs),
          );
        if (state.pollDelayMs > 0) state.inFlight -= 1;
        const base = {
          downloadSpeed: "2.5 MB/s",
          uploadSpeed: "0 KB/s",
          etaText: "剩余 10 秒",
          activeCount: 1,
        };
        if (url.searchParams.get("downloads") === "1")
          return json({
            ...base,
            downloads: {
              t1: {
                taskId: "t1",
                fileName: "示例影片.mkv",
                status: "downloading",
                percent: 42,
                speed: "2.5 MB/s",
                downloaded: "1.0 GB",
                total: "2.0 GB",
                eta: "10 秒",
                path: "/vol1/1000/downloads/示例影片.mkv",
                seq: 1,
              },
            },
          });
        return json(base);
      }
      if (path === "/api/transfers/uploads") return json({});
      if (path === "/api/transfers/pause" || path === "/api/transfers/resume")
        return json({ success: true });
      if (path === "/api/fs/browse") {
        const requested = url.searchParams.get("path") ?? "";
        if (requested === "")
          return json({
            currentPath: "",
            folders: [
              {
                name: "downloads",
                path: "/vol1/1000/downloads",
                is_volume: true,
                is_share: true,
              },
              { name: "STRM", path: "/vol1/1000/STRM", is_dir: true },
            ],
            files: [],
            freeBytes: 400 * 1024 ** 3,
            totalBytes: 1000 * 1024 ** 3,
          });
        return json({
          currentPath: requested,
          folders: [],
          files: [],
          freeBytes: 400 * 1024 ** 3,
          totalBytes: 1000 * 1024 ** 3,
        });
      }
      if (path === "/api/fs/check-file")
        return json({
          exists: false,
          path: "",
          suggestedName: "",
        });
      if (path === "/api/cloud-add/tasks")
        return json({ list: [], statusCounts: [] });
      if (path === "/api/cloud-add/resolve")
        return json({
          success: true,
          type: "bt",
          title: "Synthetic",
          totalSize: "1024",
          formattedTotalSize: "1.00 KB",
          url: "magnet:?xt=urn:btih:synthetic",
          hasSubfiles: false,
          files: [],
        });
      if (path === "/api/cloud-add/magnet" && method === "POST")
        return json({ data: { taskId: "9000000000000000001" } });
      if (path === "/api/auth/logout" && method === "POST") {
        state.loggedIn = false;
        return json({ success: true, code: 0, msg: "已退出登录" });
      }
      if (path === "/api/auth/token-login" && method === "POST") {
        state.loggedIn = true;
        state.accountName = "切换账号";
        return json({ status: "success", user: { name: state.accountName } });
      }
      if (path === "/api/integration-config") return json({ enabled: false });
      if (path === "/api/version/check")
        return json({
          current_version: "1.4.3",
          latest_version: "1.4.3",
          has_update: false,
          release_url: "https://github.com/cruz0407/guangyapan-fnos/releases",
          release_title: "",
          release_notes: "",
          published_at: "",
          error: null,
        });
      if (path === "/api/update/status")
        return json({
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
          current_version: "1.4.3",
          package_sha256: "",
          error: "",
          active: false,
          stale: false,
          can_retry: true,
        });
      if (path === "/api/logs/clear") return json({ success: true });
      if (path === "/api/logs/export")
        return route.fulfill({
          status: 200,
          contentType: "text/plain; charset=utf-8",
          body: "# synthetic export\n",
        });
      return json({ success: true });
    },
  );
  return state;
}
