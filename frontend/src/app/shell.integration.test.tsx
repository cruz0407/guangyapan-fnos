import { it, expect, afterEach, vi } from "vitest";
import {
  render,
  screen,
  cleanup,
  waitFor,
  fireEvent,
  act,
} from "@testing-library/react";
import { useEffect } from "react";
import { QueryClientProvider } from "@tanstack/react-query";
import { HashRouter } from "react-router";
import { SessionGate } from "./SessionGate";
import { FeatureBridge } from "./FeatureBridge";
import { SettingsSyncBridge } from "./SettingsSyncBridge";
import { createClient } from "./query";
import { ErrorBoundary, Notifications } from "../shared/ui";
import FilesPage from "../features/files/Page";
import { sessionExpired } from "../api/transport";
import {
  applyTransferSettingsFromServer,
  getTransferSettingsState,
  resetTransferSettingsForTests,
  resetTransferSettings,
} from "../features/transfers/settingsStore";
import { resetDownloadPromptForTests } from "../features/transfers/downloadLauncher";
import type { Settings } from "../features/settings/model";
import {
  json,
  mockFetch,
  type FetchRoute,
} from "../features/files/test-helpers";

afterEach(() => {
  cleanup();
  resetTransferSettings();
  resetDownloadPromptForTests();
  window.location.hash = "";
});

const baseSettings: Settings = {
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
  version: "1.3.42",
  github_url: "https://github.com/cruz0407/guangyapan-fnos",
};

const filesPayload = {
  list: [
    { fileId: "d-movies", fileName: "Movies", resType: 2, fileSize: 0 },
    { fileId: "f-1", fileName: "a.mp4", resType: 1, fileSize: 1024 },
    { fileId: "f-2", fileName: "clip.mkv", resType: 1, fileSize: 2048 },
  ],
  total: 3,
};

function strmPayload(enabled: boolean) {
  return {
    config: {
      enabled,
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
    },
  };
}

function shellApi(strmEnabled: boolean, onExtra?: FetchRoute) {
  return mockFetch(async (record) => {
    if (record.path === "/api/web-auth/status")
      return json({ enabled: false, authenticated: true });
    if (record.path === "/api/user")
      return json({
        is_logged_in: true,
        name: "合成用户",
        nickname: "合成用户",
        sub: "synthetic-sub",
        assets: { usedSpaceSize: 100, totalSpaceSize: 400, vipStatus: 1 },
      });
    if (record.path === "/api/account/identity-generation")
      return json({ generation: "shell-integration-gen-1" });
    if (record.path === "/api/strm/config")
      return json(strmPayload(strmEnabled));
    if (record.path.startsWith("/api/files?")) return json(filesPayload);
    if (record.path === "/api/settings") return json(baseSettings);
    if (record.path === "/api/transfers/summary")
      return json({
        downloadSpeed: "0 KB/s",
        uploadSpeed: "0 KB/s",
        etaText: "空闲",
      });
    if (record.path === "/api/fs/browse")
      return json({
        currentPath: "",
        folders: [],
        files: [],
        freeBytes: 100,
        totalBytes: 200,
      });
    if (record.path === "/api/cloud-add/tasks")
      return json({ list: [], statusCounts: [] });
    if (record.path === "/api/cloud-add/resolve")
      return json({
        success: true,
        type: "bt",
        title: "Synthetic",
        totalSize: "1",
        formattedTotalSize: "1.00 B",
        url: "magnet:?xt=urn:btih:synthetic",
        hasSubfiles: false,
        files: [],
      });
    if (record.path === "/api/strm/sync") return json({ started: true });
    const extra = await onExtra?.(record);
    return extra;
  });
}

async function renderBridge(strmEnabled: boolean, onExtra?: FetchRoute) {
  const api = shellApi(strmEnabled, onExtra);
  const view = render(
    <Notifications>
      <SessionGate>
        <HashRouter>
          <FeatureBridge>
            <FilesPage />
          </FeatureBridge>
        </HashRouter>
      </SessionGate>
    </Notifications>,
  );
  await waitFor(() =>
    expect(screen.getByRole("heading", { name: "文件" })).toBeTruthy(),
  );
  await screen.findByTitle("a.mp4");
  return { ...api, view };
}

it("wires the files upload action to the upload dialog and cloud folder tree", async () => {
  const { records } = await renderBridge(false);
  fireEvent.click(screen.getByRole("button", { name: "上传" }));
  fireEvent.click(screen.getByRole("menuitem", { name: "上传文件" }));
  const dialog = await screen.findByRole("dialog", {
    name: "上传文件到光鸭网盘",
  });
  expect(dialog.textContent).toContain("全部文件");
  fireEvent.click(screen.getByRole("button", { name: /更改目录/ }));
  const tree = await screen.findByRole("dialog", {
    name: "选择上传目标目录",
  });
  expect(tree.textContent).toContain("Movies");
  const movies = await screen.findByRole("treeitem", { name: "Movies" });
  fireEvent.click(movies);
  fireEvent.click(screen.getByRole("button", { name: "确定选择该目录" }));
  await waitFor(() =>
    expect(
      screen.getByRole("dialog", { name: "上传文件到光鸭网盘" }).textContent,
    ).toContain("全部文件/Movies"),
  );
  fireEvent.click(screen.getByRole("button", { name: "取消" }));
  expect(records.some((r) => r.path.startsWith("/api/upload"))).toBe(false);
});

it("opens the shared download confirmation for a single file and cancels with zero writes", async () => {
  const { records } = await renderBridge(false);
  fireEvent.click(screen.getByRole("button", { name: "下载到NAS：a.mp4" }));
  const dialog = await screen.findByRole("dialog", {
    name: "下载文件到 NAS",
  });
  expect(dialog.textContent).toContain("a.mp4");
  expect(screen.getByRole("button", { name: "取消" })).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "取消" }));
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  expect(records.some((r) => r.path.startsWith("/api/download-task"))).toBe(
    false,
  );
});

it("opens the cloud add dialog with the current folder and hides STRM quick actions when disabled", async () => {
  const { records } = await renderBridge(false);
  expect(screen.queryByRole("button", { name: "生成 STRM" })).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "云添加 (磁链/BT)" }));
  const dialog = await screen.findByRole("dialog", {
    name: "云添加任务解析",
  });
  expect(dialog).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "取消" }));
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  expect(records.some((r) => r.path.startsWith("/api/cloud-add/tasks"))).toBe(
    false,
  );
});

it("posts the legacy quick STRM overrides from the files row action", async () => {
  const { records } = await renderBridge(true);
  await screen.findByRole("button", { name: "生成 STRM" });
  fireEvent.click(screen.getByRole("button", { name: "生成 STRM：Movies" }));
  await screen.findByRole("dialog", {
    name: "一键生成 STRM 流媒体映射",
  });
  expect(
    (screen.getByLabelText("STRM 输出目录") as HTMLInputElement).value,
  ).toBe("/vol1/1000/STRM");
  fireEvent.click(screen.getByRole("button", { name: "确认生成" }));
  await waitFor(() =>
    expect(records.some((r) => r.path === "/api/strm/sync")).toBe(true),
  );
  const post = records.find((r) => r.path === "/api/strm/sync");
  expect(post?.body).toMatchObject({
    cloudParentId: "d-movies",
    cloudFolderPath: "全部文件/Movies",
    outputDir: "/vol1/1000/STRM",
    keepRootFolder: true,
    downloadSubtitles: true,
  });
  expect(window.location.hash).toBe("#/strm");
});

it("mirrors the settings cache and the transfer settings store in both directions", async () => {
  const client = createClient();
  client.setQueryData<Settings>(["settings"], { ...baseSettings });
  resetTransferSettingsForTests();
  render(
    <QueryClientProvider client={client}>
      <SettingsSyncBridge />
    </QueryClientProvider>,
  );
  await waitFor(() =>
    expect(getTransferSettingsState().settings?.max_concurrent_downloads).toBe(
      3,
    ),
  );
  expect(getTransferSettingsState().settings?.download_dir).toBe(
    "/vol1/1000/downloads",
  );
  act(() => {
    applyTransferSettingsFromServer({
      max_concurrent_downloads: 9,
      download_limit_kbps: 100,
    });
  });
  await waitFor(() =>
    expect(
      client.getQueryData<Settings>(["settings"])?.max_concurrent_downloads,
    ).toBe(9),
  );
  expect(client.getQueryData<Settings>(["settings"])?.download_limit_kbps).toBe(
    100,
  );
});

it("clears module-level feature state when the Web session locks", async () => {
  mockFetch(async (record) => {
    if (record.path === "/api/web-auth/status")
      return json({ enabled: true, authenticated: true });
    if (record.path === "/api/user")
      return json({
        is_logged_in: true,
        name: "合成用户",
        nickname: "合成用户",
      });
    if (record.path === "/api/account/identity-generation")
      return json({ generation: "shell-integration-gen-2" });
    return undefined;
  });
  resetTransferSettingsForTests({
    download_dir: "/vol1/1000/downloads",
    max_concurrent_downloads: 5,
    download_limit_kbps: 0,
    upload_limit_kbps: 0,
    download_buffer_kb: 512,
    download_connections: 0,
    download_diagnostics_enabled: false,
  });
  render(
    <SessionGate>
      <p>private area</p>
    </SessionGate>,
  );
  await waitFor(() => expect(screen.getByText("private area")).toBeTruthy());
  act(() => {
    window.dispatchEvent(new Event(sessionExpired));
  });
  await waitFor(() => expect(screen.getByLabelText("访问密码")).toBeTruthy());
  expect(getTransferSettingsState()).toEqual({
    status: "idle",
    settings: null,
    error: "",
  });
});

it("mirrors the files page size between the settings cache and the files cache", async () => {
  const client = createClient();
  client.setQueryData<Settings>(["settings"], {
    ...baseSettings,
    file_page_size: 33,
  });
  client.setQueryData(["files", "page-size"], 20);
  const view = render(
    <QueryClientProvider client={client}>
      <SettingsSyncBridge />
    </QueryClientProvider>,
  );
  await waitFor(() =>
    expect(client.getQueryData(["files", "page-size"])).toBe(33),
  );
  act(() => {
    client.setQueryData(["files", "page-size"], 0);
  });
  await waitFor(() =>
    expect(client.getQueryData<Settings>(["settings"])?.file_page_size).toBe(0),
  );
  view.unmount();
});

it("renders a missing lazy chunk as a reversible /legacy/ fallback without reloading", () => {
  function Broken(): never {
    throw new Error("Failed to fetch dynamically imported module");
  }
  // React logs the caught error; silence the expected console noise.
  const spy = vi.spyOn(console, "error").mockImplementation(() => {});
  render(
    <ErrorBoundary>
      <Broken />
    </ErrorBoundary>,
  );
  spy.mockRestore();
  expect(screen.getByRole("alert").textContent).toContain("页面资源加载失败");
  expect(
    screen.getByRole("link", { name: "进入旧版入口" }).getAttribute("href"),
  ).toBe("/legacy/");
  expect(screen.getByRole("button", { name: "重新加载页面" })).toBeTruthy();
});

it("keeps the non-chunk page error message with a /legacy/ fallback", () => {
  function Broken(): never {
    throw new Error("boom");
  }
  const spy = vi.spyOn(console, "error").mockImplementation(() => {});
  render(
    <ErrorBoundary>
      <Broken />
    </ErrorBoundary>,
  );
  spy.mockRestore();
  expect(screen.getByRole("alert").textContent).toContain("页面加载失败");
  expect(
    screen.getByRole("link", { name: "进入旧版入口" }).getAttribute("href"),
  ).toBe("/legacy/");
});

it("treats a sub-only identity change as a new identity without extra profile fetches", async () => {
  let sub = "identity-A";
  let mounts = 0;
  const { records } = mockFetch(async (record) => {
    if (record.path === "/api/web-auth/status")
      return json({ enabled: false, authenticated: true });
    if (record.path === "/api/user")
      return json({
        is_logged_in: true,
        name: "同名用户",
        nickname: "同名用户",
        sub,
      });
    if (record.path === "/api/account/identity-generation")
      return json({ generation: "constant-local-generation" });
    return undefined;
  });
  function Probe() {
    useEffect(() => {
      mounts += 1;
    }, []);
    return <p>private probe</p>;
  }
  render(
    <SessionGate>
      <Probe />
    </SessionGate>,
  );
  await screen.findByText("private probe");
  expect(records.filter((r) => r.path === "/api/user")).toHaveLength(1);
  expect(mounts).toBe(1);

  // Same identity focus verification: one /api/user, no remount.
  act(() => {
    window.dispatchEvent(new Event("focus"));
  });
  await waitFor(() =>
    expect(records.filter((r) => r.path === "/api/user")).toHaveLength(2),
  );
  expect(mounts).toBe(1);

  // Same display name, different sub: identity changes and the tree remounts
  // from the verified payload without a second /api/user request.
  await act(async () => {
    await new Promise((resolve) => setTimeout(resolve, 450));
  });
  sub = "identity-B";
  act(() => {
    window.dispatchEvent(new Event("focus"));
  });
  await waitFor(() => expect(mounts).toBe(2));
  expect(records.filter((r) => r.path === "/api/user")).toHaveLength(3);
  expect(
    records.filter((r) => r.path === "/api/account/identity-generation"),
  ).toHaveLength(1);
});
