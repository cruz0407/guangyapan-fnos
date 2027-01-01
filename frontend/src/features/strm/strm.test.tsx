import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { QueryClientProvider } from "@tanstack/react-query";
import { createClient } from "../../app/query";
import { Notifications } from "../../shared/ui";
import StrmPage from "./Page";
import { StrmQuickEntry } from "./QuickEntry";
import {
  activityText,
  autoBaseUrl,
  buildAccessUrl,
  configPayloadFromForm,
  decodeClearCacheReply,
  decodeClearFilesReply,
  decodeConfigReply,
  decodeStrmPayload,
  decodeSyncReply,
  formFromConfig,
  safeStreamUrl,
  startButtonState,
  statsOf,
  statusBadge,
  syncRequestFromForm,
} from "./model";

const baseConfig = {
  enabled: true,
  base_url: "http://192.168.5.250:8999",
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

const baseStatus = {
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

function makePayload(
  config: Record<string, unknown> = {},
  status: Record<string, unknown> = {},
): Record<string, unknown> {
  return {
    config: { ...baseConfig, ...config },
    detected_ip: "192.168.5.250",
    cache_count: 2,
    total_hits: 5,
    status: { ...baseStatus, ...status },
  };
}

function jsonResponse(body: unknown, status = 200) {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "Content-Type": "application/json" },
  });
}

function requestUrl(input: unknown) {
  return input instanceof URL ? input : new URL(String(input));
}

function requestJson(options?: RequestInit) {
  return JSON.parse(String(options?.body ?? "{}")) as Record<string, unknown>;
}

interface ServerOptions {
  config?: Record<string, unknown>;
  status?: Record<string, unknown>;
  configFail?: string;
  syncError?: string;
  clearFilesError?: string;
  cleared?: number;
  files?: unknown[];
}

function startServer(serverOptions: ServerOptions = {}) {
  let payload = makePayload(serverOptions.config, serverOptions.status);
  const posts: { path: string; body: Record<string, unknown> }[] = [];
  const fetch = vi.fn(async (input: unknown, init?: RequestInit) => {
    const url = requestUrl(input);
    const method = init?.method ?? "GET";
    if (url.pathname === "/api/strm/config" && method === "GET") {
      return jsonResponse(payload);
    }
    if (url.pathname === "/api/strm/config" && method === "POST") {
      const body = requestJson(init);
      posts.push({ path: url.pathname, body });
      if (serverOptions.configFail) {
        return jsonResponse({ error: serverOptions.configFail }, 500);
      }
      payload = {
        ...payload,
        config: { ...(payload.config as object), ...body },
      };
      return jsonResponse({ success: true, config: payload.config });
    }
    if (url.pathname === "/api/strm/sync" && method === "POST") {
      const body = requestJson(init);
      posts.push({ path: url.pathname, body });
      if (serverOptions.syncError) {
        return jsonResponse({ started: false, error: serverOptions.syncError });
      }
      payload = {
        ...payload,
        status: {
          ...(payload.status as object),
          running: true,
          status: "running",
          reason: body.reason,
          currentDir: "全部文件",
          currentFile: "扫描中",
        },
      };
      return jsonResponse({
        started: true,
        taskId: "sync-1",
        status: payload.status,
      });
    }
    if (url.pathname === "/api/strm/cancel" && method === "POST") {
      posts.push({ path: url.pathname, body: requestJson(init) });
      payload = {
        ...payload,
        status: {
          ...(payload.status as object),
          running: false,
          status: "cancelled",
        },
      };
      return jsonResponse({ success: true });
    }
    if (url.pathname === "/api/strm/clear-cache" && method === "POST") {
      posts.push({ path: url.pathname, body: requestJson(init) });
      return jsonResponse({
        success: true,
        cleared: serverOptions.cleared ?? 4,
      });
    }
    if (url.pathname === "/api/strm/clear-files" && method === "POST") {
      posts.push({ path: url.pathname, body: requestJson(init) });
      if (serverOptions.clearFilesError) {
        return jsonResponse(
          { ok: false, error: serverOptions.clearFilesError },
          400,
        );
      }
      return jsonResponse({ ok: true, deleted: 3, errors: [] });
    }
    if (url.pathname === "/api/files") {
      return jsonResponse({
        list: serverOptions.files ?? [
          { fileId: "movies", fileName: "影视", resType: 2 },
          { fileId: "docs", fileName: "文档", resType: 2 },
        ],
      });
    }
    throw new Error(`unexpected ${method} ${url.pathname}`);
  });
  return {
    fetch,
    posts,
    getPayload: () => payload,
    setPayload(next: Record<string, unknown>) {
      payload = next;
    },
  };
}

function renderPage() {
  const client = createClient();
  const view = render(
    <QueryClientProvider client={client}>
      <Notifications>
        <StrmPage />
      </Notifications>
    </QueryClientProvider>,
  );
  return { client, ...view };
}

beforeEach(() => {
  if (typeof HTMLDialogElement !== "undefined") {
    HTMLDialogElement.prototype.showModal = function showModal(
      this: HTMLDialogElement,
    ) {
      this.setAttribute("open", "");
    };
    HTMLDialogElement.prototype.close = function close(
      this: HTMLDialogElement,
    ) {
      this.removeAttribute("open");
    };
  }
});

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe("strm model", () => {
  it("treats only explicit true as enabled and decodes defaults", () => {
    for (const enabled of [undefined, false, "true", 1, null]) {
      const payload = decodeStrmPayload(
        makePayload({ enabled }, { running: false, status: "idle" }),
      );
      expect(payload.config.enabled).toBe(false);
    }
    expect(
      decodeStrmPayload(makePayload({ enabled: true })).config.enabled,
    ).toBe(true);
    const decoded = decodeStrmPayload({
      config: { enabled: true },
      detected_ip: "192.168.5.250",
      cache_count: "3",
      total_hits: 9,
      status: {
        running: true,
        currentDir: "影视",
        recentFiles: [
          {
            strmName: "A.strm",
            strmPath: "/x/A.strm",
            streamUrl: "http://nas:8999/strm/a",
          },
          "bad",
        ],
        logs: ["line1", 2, "line2"],
      },
    });
    expect(decoded.config.download_subtitles).toBe(true);
    expect(decoded.config.download_metadata).toBe(false);
    expect(decoded.config.overwrite).toBe(true);
    expect(decoded.config.cloud_folder_path).toBe("全部文件");
    expect(decoded.cache_count).toBe(3);
    expect(decoded.status.running).toBe(true);
    expect(decoded.status.recentFiles).toHaveLength(1);
    expect(decoded.status.logs).toEqual(["line1", "line2"]);
    expect(() => decodeStrmPayload({ config: null })).toThrow(
      "STRM 配置响应格式异常",
    );
  });

  it("derives gateway URL and port from the current backend location", () => {
    const loc = {
      protocol: "http:",
      hostname: "192.168.5.250",
      port: "8999",
      origin: "http://192.168.5.250:8999",
    };
    expect(buildAccessUrl("192.168.5.250", loc)).toBe(
      "http://192.168.5.250:8999",
    );
    expect(buildAccessUrl("192.168.x.x", loc)).toBe("http://192.168.x.x:8999");
    expect(
      buildAccessUrl("nas.example", {
        protocol: "https:",
        hostname: "nas.example",
        port: "",
        origin: "https://nas.example",
      }),
    ).toBe("https://nas.example");
    expect(autoBaseUrl("127.0.0.1", loc)).toBe("http://192.168.5.250:8999");
    const form = formFromConfig(
      decodeStrmPayload(makePayload({ base_url: "" })).config,
      "192.168.5.250",
      loc,
    );
    expect(form.base_url).toBe("http://192.168.5.250:8999");
    expect(form.cloud_folder_path).toBe("全部文件");
    const saved = configPayloadFromForm({
      ...form,
      cloud_folder_path: "  ",
      output_dir: " /out ",
      base_url: " http://nas:8999 ",
      schedule_interval_min: -3,
    });
    expect(saved.cloud_folder_path).toBe("全部文件");
    expect(saved.output_dir).toBe("/out");
    expect(saved.base_url).toBe("http://nas:8999");
    expect(saved.schedule_interval_min).toBe(0);
    expect(syncRequestFromForm(form)).toEqual({
      cloudParentId: "",
      cloudFolderPath: "全部文件",
      outputDir: "/vol1/1000/STRM",
      reason: "全量/增量同步",
    });
  });

  it("presents status badges, start button, activity and stats", () => {
    const enabledIdle = decodeStrmPayload(makePayload());
    expect(statusBadge(enabledIdle)).toEqual({
      label: "就绪",
      tone: "success",
    });
    expect(startButtonState(enabledIdle)).toEqual({
      disabled: false,
      label: "立即同步 STRM 影视库",
    });
    const disabled = decodeStrmPayload(makePayload({ enabled: false }));
    expect(statusBadge(disabled)).toEqual({
      label: "已关闭",
      tone: "warning",
    });
    expect(startButtonState(disabled)).toEqual({
      disabled: true,
      label: "STRM 已关闭",
    });
    const running = decodeStrmPayload(
      makePayload(
        {},
        {
          running: true,
          status: "running",
          reason: "定时",
          currentDir: "影视",
          currentFile: "A.mp4",
        },
      ),
    );
    expect(statusBadge(running).label).toBe("正在同步中...");
    expect(startButtonState(running).disabled).toBe(true);
    expect(activityText(running)).toEqual({
      action: "正在扫描目录: 影视 (定时)",
      file: "当前处理: A.mp4",
    });
    const completed = decodeStrmPayload(
      makePayload(
        {},
        {
          status: "completed",
          reason: "手动",
          scannedFiles: 12,
          createdStrm: 2,
          updatedStrm: 1,
          skippedStrm: 3,
          downloadedSubs: 4,
          scannedDirs: 5,
        },
      ),
    );
    expect(activityText(completed).action).toBe(
      "上次同步完成 (手动) · 共扫描 12 个文件",
    );
    expect(activityText(completed).file).toBe(
      "新增 2 个 · 更新 1 个 · 跳过 3 个 · 字幕 4 个",
    );
    expect(statsOf(completed)).toEqual({
      created: 3,
      skipped: 3,
      subs: 4,
      scanned: 5,
    });
    const failed = decodeStrmPayload(
      makePayload({}, { status: "failed", error: "账号失效" }),
    );
    expect(statusBadge(failed)).toEqual({ label: "同步异常", tone: "failed" });
    expect(activityText(failed).file).toBe("账号失效");
  });

  it("only accepts absolute http(s) stream URLs for copying", () => {
    expect(safeStreamUrl("http://192.168.5.250:8999/strm/abc")).toBe(
      "http://192.168.5.250:8999/strm/abc",
    );
    expect(safeStreamUrl("https://nas.example/strm/abc")).toBe(
      "https://nas.example/strm/abc",
    );
    expect(safeStreamUrl("javascript:alert(1)")).toBe("");
    expect(safeStreamUrl("/strm/relative")).toBe("");
    expect(safeStreamUrl("http://nas.example/strm/a\nb")).toBe("");
    expect(safeStreamUrl("")).toBe("");
  });

  it("decodes action replies and surfaces backend errors", () => {
    expect(() => decodeConfigReply({ success: false, error: "拒绝" })).toThrow(
      "拒绝",
    );
    expect(
      decodeConfigReply({ success: true, config: { enabled: true } }).enabled,
    ).toBe(true);
    expect(() =>
      decodeSyncReply({ started: false, error: "已有同步任务" }),
    ).toThrow("已有同步任务");
    expect(decodeSyncReply({ started: true, taskId: "7" }).taskId).toBe("7");
    expect(decodeClearCacheReply({ success: true, cleared: 5 })).toBe(5);
    expect(
      decodeClearFilesReply({ ok: true, deleted: 2, errors: ["x"] }),
    ).toEqual({ deleted: 2, errors: ["x"] });
    expect(() =>
      decodeClearFilesReply({ ok: false, error: "输出目录不存在" }),
    ).toThrow("输出目录不存在");
  });
});

describe("strm page", () => {
  it("shows the disabled banner, locked start button and no quick entry", async () => {
    const server = startServer({ config: { enabled: false } });
    vi.stubGlobal("fetch", server.fetch);
    const client = createClient();
    render(
      <QueryClientProvider client={client}>
        <Notifications>
          <StrmPage />
          <StrmQuickEntry />
        </Notifications>
      </QueryClientProvider>,
    );
    await screen.findByText(/STRM 影视库与 302 网关已关闭/);
    const toggle = screen.getByLabelText(
      "启用 STRM 影视库与 302 网关",
    ) as HTMLInputElement;
    expect(toggle.checked).toBe(false);
    const start = screen.getByRole("button", {
      name: "STRM 已关闭",
    }) as HTMLButtonElement;
    expect(start.disabled).toBe(true);
    expect(screen.getAllByText("已关闭").length).toBeGreaterThanOrEqual(2);
    expect(screen.queryByRole("button", { name: "快捷 STRM" })).toBeNull();
    expect(screen.queryByRole("button", { name: /停止同步/ })).toBeNull();
  });

  it("reveals the quick entry only when config is explicitly enabled", async () => {
    const server = startServer({ config: { enabled: true } });
    vi.stubGlobal("fetch", server.fetch);
    const onOpen = vi.fn();
    const client = createClient();
    render(
      <QueryClientProvider client={client}>
        <Notifications>
          <StrmQuickEntry onOpen={onOpen} />
        </Notifications>
      </QueryClientProvider>,
    );
    const button = await screen.findByRole("button", { name: "快捷 STRM" });
    fireEvent.click(button);
    expect(onOpen).toHaveBeenCalledTimes(1);
    expect(onOpen.mock.calls[0]?.[0]?.config.enabled).toBe(true);
    cleanup();
    vi.stubGlobal(
      "fetch",
      vi.fn(async () => jsonResponse(makePayload({ enabled: false }))),
    );
    const client2 = createClient();
    render(
      <QueryClientProvider client={client2}>
        <Notifications>
          <StrmQuickEntry />
        </Notifications>
      </QueryClientProvider>,
    );
    await waitFor(() => expect(screen.queryByRole("button")).toBeNull());
  });

  it("hides the quick entry when config loading fails", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn(async () => jsonResponse({ error: "未登录" }, 500)),
    );
    const client = createClient();
    render(
      <QueryClientProvider client={client}>
        <Notifications>
          <StrmQuickEntry />
        </Notifications>
      </QueryClientProvider>,
    );
    await waitFor(() => expect(screen.queryByRole("button")).toBeNull());
  });

  it("derives base_url and placeholder port from the current backend", async () => {
    const server = startServer({ config: { base_url: "" } });
    vi.stubGlobal("fetch", server.fetch);
    renderPage();
    const baseInput = (await screen.findByLabelText(
      "STRM 网关地址",
    )) as HTMLInputElement;
    expect(baseInput.value).toBe(buildAccessUrl("192.168.5.250"));
    expect(baseInput.value).not.toMatch(/8998|8999/);
    expect(baseInput.placeholder).toBe(buildAccessUrl("192.168.x.x"));
    fireEvent.click(screen.getByRole("button", { name: /自动获取IP/ }));
    expect(baseInput.value).toBe(autoBaseUrl("192.168.5.250"));
    expect(screen.getByRole("status").textContent).toContain(
      `已填入 NAS 局域网网关地址: ${baseInput.value}`,
    );
  });

  it("saves config and keeps edits after a save failure", async () => {
    const server = startServer();
    vi.stubGlobal("fetch", server.fetch);
    renderPage();
    const output = (await screen.findByLabelText(
      "STRM 输出目录",
    )) as HTMLInputElement;
    const base = screen.getByLabelText("STRM 网关地址") as HTMLInputElement;
    fireEvent.change(output, { target: { value: " /vol1/1000/新目录 " } });
    fireEvent.change(base, { target: { value: " http://nas.example:8999 " } });
    fireEvent.click(screen.getByLabelText(/覆盖更新同名 STRM/));
    fireEvent.change(screen.getByLabelText("定时同步间隔"), {
      target: { value: "360" },
    });
    const save = screen.getByRole("button", { name: /保存配置/ });
    server.fetch.mockImplementationOnce(async () =>
      jsonResponse({ error: "写入失败" }, 500),
    );
    fireEvent.click(save);
    await waitFor(() =>
      expect(screen.getByRole("alert").textContent).toBe(
        "保存 STRM 配置失败: 写入失败",
      ),
    );
    expect(output.value).toBe(" /vol1/1000/新目录 ");
    expect(base.value).toBe(" http://nas.example:8999 ");

    fireEvent.click(save);
    await waitFor(() =>
      expect(screen.getByRole("status").textContent).toContain(
        "STRM 映射与播放网关配置已保存",
      ),
    );
    const savePost = server.posts.filter(
      (post) => post.path === "/api/strm/config",
    );
    const body = savePost[savePost.length - 1]?.body;
    expect(body).toMatchObject({
      output_dir: "/vol1/1000/新目录",
      base_url: "http://nas.example:8999",
      overwrite: false,
      schedule_interval_min: 360,
      cloud_folder_path: "全部文件",
    });
  });

  it("rolls back the enable switch when toggling fails and persists on success", async () => {
    const server = startServer({ config: { enabled: false } });
    vi.stubGlobal("fetch", server.fetch);
    renderPage();
    await screen.findByText(/STRM 影视库与 302 网关已关闭/);
    const toggle = screen.getByLabelText(
      "启用 STRM 影视库与 302 网关",
    ) as HTMLInputElement;
    server.fetch.mockImplementationOnce(async () =>
      jsonResponse({ error: "保存失败" }, 500),
    );
    fireEvent.click(toggle);
    await waitFor(() =>
      expect(screen.getByRole("alert").textContent).toBe(
        "切换 STRM 开关失败: 保存失败",
      ),
    );
    expect(toggle.checked).toBe(false);
    expect(screen.getByText(/STRM 影视库与 302 网关已关闭/)).toBeTruthy();

    fireEvent.click(toggle);
    await waitFor(() =>
      expect(screen.getByRole("status").textContent).toContain(
        "已启用 STRM 影视库与 302 网关",
      ),
    );
    expect(toggle.checked).toBe(true);
    expect(screen.queryByText(/STRM 影视库与 302 网关已关闭/)).toBeNull();
    expect(server.posts[server.posts.length - 1]?.body).toEqual({
      enabled: true,
    });
  });

  it("saves then starts a full sync, and surfaces backend sync rejections", async () => {
    const server = startServer();
    vi.stubGlobal("fetch", server.fetch);
    renderPage();
    await screen.findByRole("button", { name: "立即同步 STRM 影视库" });
    fireEvent.click(
      screen.getByRole("button", { name: "立即同步 STRM 影视库" }),
    );
    await waitFor(() =>
      expect(screen.getByRole("status").textContent).toContain(
        "已启动 STRM 影视库后台同步任务！",
      ),
    );
    expect(server.posts.map((post) => post.path)).toEqual([
      "/api/strm/config",
      "/api/strm/sync",
    ]);
    expect(server.posts[1]?.body).toEqual({
      cloudParentId: "",
      cloudFolderPath: "全部文件",
      outputDir: "/vol1/1000/STRM",
      reason: "全量/增量同步",
    });
    await screen.findByText("正在同步中...");
    expect(
      (
        screen.getByRole("button", {
          name: "同步执行中...",
        }) as HTMLButtonElement
      ).disabled,
    ).toBe(true);
    expect(screen.getByRole("button", { name: /停止同步/ })).toBeTruthy();
    cleanup();

    const rejecting = startServer({ syncError: "当前已有同步任务正在运行" });
    vi.stubGlobal("fetch", rejecting.fetch);
    renderPage();
    await screen.findByRole("button", { name: "立即同步 STRM 影视库" });
    fireEvent.click(
      screen.getByRole("button", { name: "立即同步 STRM 影视库" }),
    );
    await waitFor(() =>
      expect(screen.getByRole("alert").textContent).toContain(
        "启动 STRM 同步失败: 当前已有同步任务正在运行",
      ),
    );
    expect(screen.queryByText("正在同步中...")).toBeNull();
  });

  it("cancels a running sync and refreshes the status", async () => {
    const server = startServer({
      status: { running: true, status: "running", currentDir: "影视" },
    });
    vi.stubGlobal("fetch", server.fetch);
    renderPage();
    await screen.findByText("正在同步中...");
    fireEvent.click(screen.getByRole("button", { name: /停止同步/ }));
    await waitFor(() =>
      expect(screen.getByRole("status").textContent).toContain(
        "正在停止 STRM 同步任务...",
      ),
    );
    await screen.findByText("已停止");
    expect(screen.queryByRole("button", { name: /停止同步/ })).toBeNull();
    expect(server.posts.some((post) => post.path === "/api/strm/cancel")).toBe(
      true,
    );
  });

  it("requires confirmation before clearing generated .strm files", async () => {
    const server = startServer();
    vi.stubGlobal("fetch", server.fetch);
    renderPage();
    await screen.findByText(/尚未生成 STRM/);
    fireEvent.click(screen.getByRole("button", { name: /清除已生成 STRM/ }));
    const dialog = (
      await screen.findByRole("heading", {
        name: "清除已生成的 STRM 文件？",
      })
    ).closest('[role="dialog"]') as HTMLElement;
    if (!dialog) throw new Error("dialog missing");
    expect(dialog.textContent).toContain("/vol1/1000/STRM");
    fireEvent.click(within(dialog).getByRole("button", { name: "取消" }));
    expect(server.posts).toHaveLength(0);
    expect(
      screen.queryByRole("heading", { name: "清除已生成的 STRM 文件？" }),
    ).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: /清除已生成 STRM/ }));
    const dialog2 = (
      await screen.findByRole("heading", {
        name: "清除已生成的 STRM 文件？",
      })
    ).closest('[role="dialog"]') as HTMLElement;
    if (!dialog2) throw new Error("dialog missing");
    fireEvent.click(within(dialog2).getByRole("button", { name: "确认清除" }));
    await waitFor(() =>
      expect(screen.getByRole("status").textContent).toContain(
        "已清除 3 个 STRM 文件",
      ),
    );
    expect(server.posts[0]?.path).toBe("/api/strm/clear-files");
    cleanup();

    const failing = startServer({ clearFilesError: "输出目录不存在" });
    vi.stubGlobal("fetch", failing.fetch);
    renderPage();
    await screen.findByText(/尚未生成 STRM/);
    fireEvent.click(screen.getByRole("button", { name: /清除已生成 STRM/ }));
    const dialog3 = (
      await screen.findByRole("heading", {
        name: "清除已生成的 STRM 文件？",
      })
    ).closest('[role="dialog"]') as HTMLElement;
    if (!dialog3) throw new Error("dialog missing");
    fireEvent.click(within(dialog3).getByRole("button", { name: "确认清除" }));
    await waitFor(() =>
      expect(within(dialog3).getByRole("alert").textContent).toBe(
        "输出目录不存在",
      ),
    );
    expect(
      screen.getByRole("heading", { name: "清除已生成的 STRM 文件？" }),
    ).toBeTruthy();
  });

  it("clears the 302 URL cache and shows the cleared count", async () => {
    const server = startServer({ cleared: 4 });
    vi.stubGlobal("fetch", server.fetch);
    renderPage();
    await screen.findByRole("button", { name: /清空直链缓存 \(2\)/ });
    expect(screen.getByText("302 缓存命中: 5 次")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: /清空直链缓存 \(2\)/ }));
    await waitFor(() =>
      expect(screen.getByRole("status").textContent).toContain(
        "已清空 4 条 302 直链缓存",
      ),
    );
    expect(
      server.posts.some((post) => post.path === "/api/strm/clear-cache"),
    ).toBe(true);
  });

  it("copies safe 302 stream URLs as text only and flags unsafe URLs", async () => {
    const server = startServer({
      status: {
        status: "completed",
        recentFiles: [
          {
            strmName: "Movie.strm",
            strmPath: "/out/Movie.strm",
            streamUrl: "http://192.168.5.250:8999/strm/movie",
          },
          {
            strmName: "Evil.strm",
            strmPath: "/out/Evil.strm",
            streamUrl: "javascript:alert(1)",
          },
        ],
      },
    });
    vi.stubGlobal("fetch", server.fetch);
    const writeText = vi.fn(async () => {});
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText },
    });
    const open = vi.fn();
    vi.stubGlobal("open", open);
    renderPage();
    await screen.findByText("Movie.strm");
    expect(screen.getByText("Evil.strm")).toBeTruthy();
    expect(screen.getByText("串流地址异常")).toBeTruthy();
    expect(screen.queryAllByRole("link")).toHaveLength(0);
    const copyButtons = screen.getAllByRole("button", { name: /复制串流/ });
    expect(copyButtons).toHaveLength(1);
    fireEvent.click(copyButtons[0]!);
    await waitFor(() =>
      expect(writeText).toHaveBeenCalledWith(
        "http://192.168.5.250:8999/strm/movie",
      ),
    );
    expect(screen.getByRole("status").textContent).toContain(
      "302 动态串流链接已复制！可粘贴至播放器测试",
    );
    expect(open).not.toHaveBeenCalled();
    expect(document.querySelector('a[href*="strm"]')).toBeNull();
  });

  it("polls running sync status every 1500ms and stops after unmount", async () => {
    vi.useFakeTimers();
    let calls = 0;
    const fetch = vi.fn(async (_input: unknown, _options?: RequestInit) => {
      calls += 1;
      if (calls === 1) {
        return jsonResponse(
          makePayload(
            {},
            {
              running: true,
              status: "running",
              currentDir: "影视",
              currentFile: "A.mp4",
            },
          ),
        );
      }
      return jsonResponse(
        makePayload(
          {},
          {
            status: "completed",
            reason: "手动",
            scannedFiles: 20,
            createdStrm: 2,
            updatedStrm: 1,
            downloadedSubs: 1,
            scannedDirs: 5,
          },
        ),
      );
    });
    vi.stubGlobal("fetch", fetch);
    const view = renderPage();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(0);
    });
    screen.getByText("正在同步中...");
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1499);
    });
    expect(calls).toBe(1);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1);
    });
    for (let i = 0; i < 4; i += 1) {
      await act(async () => {
        await vi.advanceTimersByTimeAsync(0);
      });
    }
    expect(calls).toBeGreaterThanOrEqual(2);
    view.unmount();
    const afterUnmount = calls;
    await act(async () => {
      await vi.advanceTimersByTimeAsync(10000);
    });
    expect(calls).toBe(afterUnmount);
  });

  it("updates the running sync view from the next 1500ms poll", async () => {
    let calls = 0;
    const fetch = vi.fn(async (_input: unknown, _options?: RequestInit) => {
      calls += 1;
      if (calls === 1) {
        return jsonResponse(
          makePayload(
            {},
            {
              running: true,
              status: "running",
              currentDir: "影视",
              currentFile: "A.mp4",
            },
          ),
        );
      }
      return jsonResponse(
        makePayload(
          {},
          {
            status: "completed",
            reason: "手动",
            scannedFiles: 20,
            createdStrm: 2,
            updatedStrm: 1,
            downloadedSubs: 1,
            scannedDirs: 5,
          },
        ),
      );
    });
    vi.stubGlobal("fetch", fetch);
    renderPage();
    await screen.findByText("正在同步中...");
    await screen.findByText("同步已完成", {}, { timeout: 3500 });
    expect(
      screen.getByText("新增 2 个 · 更新 1 个 · 跳过 0 个 · 字幕 1 个"),
    ).toBeTruthy();
    expect(screen.queryByRole("button", { name: /停止同步/ })).toBeNull();
    expect(calls).toBeGreaterThanOrEqual(2);
  });

  it("refreshes a running sync immediately after navigating away and back", async () => {
    const server = startServer({
      status: { running: true, status: "running", currentDir: "影视" },
    });
    vi.stubGlobal("fetch", server.fetch);
    const client = createClient();
    const first = render(
      <QueryClientProvider client={client}>
        <Notifications>
          <StrmPage />
        </Notifications>
      </QueryClientProvider>,
    );
    await screen.findByText("正在同步中...");
    first.unmount();

    server.setPayload(
      makePayload(
        {},
        {
          status: "completed",
          reason: "手动",
          scannedFiles: 8,
          createdStrm: 1,
        },
      ),
    );
    render(
      <QueryClientProvider client={client}>
        <Notifications>
          <StrmPage />
        </Notifications>
      </QueryClientProvider>,
    );
    await screen.findByText("同步已完成");
    expect(screen.queryByRole("button", { name: /停止同步/ })).toBeNull();
  });

  it("updates the cloud source folder through the shared folder picker", async () => {
    const server = startServer();
    vi.stubGlobal("fetch", server.fetch);
    renderPage();
    await screen.findByLabelText("云端同步目录路径");
    fireEvent.click(screen.getByRole("button", { name: /选择网盘目录/ }));
    const dialog = (
      await screen.findByRole("heading", {
        name: "选择网盘目录",
      })
    ).closest('[role="dialog"]') as HTMLElement;
    if (!dialog) throw new Error("dialog missing");
    const movies = await within(dialog).findByRole("treeitem", {
      name: "影视",
    });
    fireEvent.click(movies);
    fireEvent.click(within(dialog).getByRole("button", { name: "确定选择" }));
    const pathInput = screen.getByLabelText(
      "云端同步目录路径",
    ) as HTMLInputElement;
    expect(pathInput.value).toBe("全部文件/影视");
    fireEvent.click(screen.getByRole("button", { name: /保存配置/ }));
    await waitFor(() =>
      expect(screen.getByRole("status").textContent).toContain(
        "STRM 映射与播放网关配置已保存",
      ),
    );
    const body = server.posts[server.posts.length - 1]?.body;
    expect(body).toMatchObject({
      cloud_parent_id: "movies",
      cloud_folder_path: "全部文件/影视",
    });
  });
});
