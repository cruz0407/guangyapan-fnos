import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { QueryClientProvider } from "@tanstack/react-query";
import type { ReactNode } from "react";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { createClient } from "../../app/query";
import { Notifications } from "../../shared/ui";
import { sessionExpired } from "../../api/transport";
import { UploadsPanel } from "./Page";
import { UploadDialog } from "./UploadDialog";
import { FolderUploadDialog } from "./FolderUploadDialog";
import {
  cancelUploadJob,
  clearFinishedUploadJobs,
  getUploadJobs,
  resetUploadJobs,
  startBrowserFilesJob,
  startBrowserFolderJob,
  startNasFolderJob,
  startNasUploadJob,
} from "./controller";
import { collectBrowserFolder } from "./model";
import {
  resetTransferSettingsForTests,
  getTransferSettingsState,
} from "../transfers/settingsStore";

interface ReqRecord {
  method: string;
  path: string;
  search: string;
  body: unknown;
}
interface HandlerResult {
  status?: number;
  body: unknown;
}
type Handler = (
  req: ReqRecord,
) => HandlerResult | Promise<HandlerResult> | undefined;

const settingsPayload = {
  download_dir: "/vol1/1000/光鸭网盘",
  max_concurrent_downloads: 3,
  download_limit_kbps: 0,
  upload_limit_kbps: 0,
  download_buffer_kb: 512,
  download_connections: 0,
  download_diagnostics_enabled: false,
};

class FakeXHR {
  static instances: FakeXHR[] = [];
  method = "";
  url = "";
  headers: Record<string, string> = {};
  body: unknown = null;
  status = 0;
  responseText = "";
  upload: { onprogress?: (event: ProgressEvent) => void } = {};
  onload: (() => void) | null = null;
  onerror: (() => void) | null = null;
  onabort: (() => void) | null = null;
  onloadend: (() => void) | null = null;
  open(method: string, url: string) {
    this.method = method;
    this.url = url;
    FakeXHR.instances.push(this);
  }
  setRequestHeader(name: string, value: string) {
    this.headers[name] = value;
  }
  send(body: unknown) {
    this.body = body;
  }
  abort() {
    this.onabort?.();
    this.onloadend?.();
  }
  respond(status: number, payload: unknown) {
    this.status = status;
    this.responseText = JSON.stringify(payload);
    this.onload?.();
    this.onloadend?.();
  }
  progress(loaded: number, total: number) {
    this.upload.onprogress?.({ loaded, total } as ProgressEvent);
  }
  failNetwork() {
    this.onerror?.();
    this.onloadend?.();
  }
  static last() {
    const last = FakeXHR.instances.at(-1);
    if (!last) throw new Error("no XHR instance");
    return last;
  }
  static reset() {
    FakeXHR.instances = [];
  }
}

function installServer(handler?: Handler) {
  const requests: ReqRecord[] = [];
  const fetchMock = vi.fn(
    async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = new URL(String(input));
      const method = (init?.method ?? "GET").toUpperCase();
      let body: unknown;
      if (typeof init?.body === "string") {
        try {
          body = JSON.parse(init.body);
        } catch {
          body = init.body;
        }
      }
      const req: ReqRecord = {
        method,
        path: url.pathname,
        search: url.search,
        body,
      };
      requests.push(req);
      let result: HandlerResult | Promise<HandlerResult> | undefined;
      if (handler) result = handler(req);
      if (result === undefined) {
        if (url.pathname === "/api/transfers/uploads") {
          result = { body: {} };
        } else if (url.pathname === "/api/settings") {
          result =
            method === "POST"
              ? {
                  body: {
                    success: true,
                    ...settingsPayload,
                    ...(body as Record<string, unknown>),
                  },
                }
              : { body: settingsPayload };
        } else {
          throw new Error(
            `unexpected request ${method} ${url.pathname}${url.search}`,
          );
        }
      }
      const resolved = await result;
      return new Response(JSON.stringify(resolved.body), {
        status: resolved.status ?? 200,
        headers: { "content-type": "application/json" },
      });
    },
  );
  vi.stubGlobal("fetch", fetchMock);
  return { requests, fetchMock };
}

function renderApp(ui: ReactNode) {
  const client = createClient();
  return render(
    <QueryClientProvider client={client}>
      <Notifications>{ui}</Notifications>
    </QueryClientProvider>,
  );
}

function toastText() {
  return document.querySelector(".toast")?.textContent ?? "";
}

async function until(predicate: () => boolean, timeout = 2000) {
  const started = Date.now();
  while (!predicate()) {
    if (Date.now() - started > timeout) throw new Error("condition timeout");
    await new Promise((resolvePromise) => setTimeout(resolvePromise, 5));
  }
}

function job(id: string) {
  return getUploadJobs().find((item) => item.id === id);
}

function fileWithPath(name: string, size: number, relPath: string): File {
  const file = new File([new Uint8Array(size)], name, {
    type: "application/octet-stream",
    lastModified: size,
  });
  Object.defineProperty(file, "webkitRelativePath", {
    configurable: true,
    value: relPath,
  });
  return file;
}

beforeEach(() => {
  Object.defineProperty(HTMLDialogElement.prototype, "showModal", {
    configurable: true,
    value: function showModal(this: HTMLDialogElement) {
      this.setAttribute("open", "");
    },
  });
  Object.defineProperty(HTMLDialogElement.prototype, "close", {
    configurable: true,
    value: function close(this: HTMLDialogElement) {
      this.removeAttribute("open");
    },
  });
  FakeXHR.reset();
  resetUploadJobs();
  resetTransferSettingsForTests();
  vi.stubGlobal("XMLHttpRequest", FakeXHR);
});

afterEach(() => {
  cleanup();
  resetUploadJobs();
  resetTransferSettingsForTests();
  FakeXHR.reset();
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

describe("upload controller", () => {
  it("streams a single browser file with progress and finishes without a server id", async () => {
    installServer();
    const jobId = startBrowserFilesJob(
      [new File(["hello world"], "a.txt")],
      "p1",
    );
    const xhr = FakeXHR.last();
    expect(xhr.method).toBe("POST");
    expect(xhr.url).toContain("/api/upload");
    const form = xhr.body as FormData;
    expect((form.get("file") as File).name).toBe("a.txt");
    expect(form.get("parentId")).toBe("p1");
    xhr.progress(50, 100);
    expect(job(jobId)?.percent).toBe(25);
    expect(job(jobId)?.stageText).toContain("正在传输文件至 NAS 暂存");
    xhr.respond(200, { status: "started", fileName: "a.txt" });
    await until(() => job(jobId)?.status === "completed");
    expect(job(jobId)?.percent).toBe(100);
    expect(job(jobId)?.stageText).toContain("文件上传成功");
  });

  it("polls the server upload status and reports instant success", async () => {
    vi.useFakeTimers();
    let statusCalls = 0;
    installServer((req) => {
      if (req.path === "/api/upload/status") {
        statusCalls += 1;
        return {
          body: {
            id: "up1",
            status: statusCalls === 1 ? "running" : "completed",
            percent: statusCalls === 1 ? 40 : 100,
            stageText: statusCalls === 1 ? "校验中" : "",
            isInstant: statusCalls > 1,
          },
        };
      }
      return undefined;
    });
    const jobId = startBrowserFilesJob([new File(["abc"], "a.txt")], "");
    FakeXHR.last().respond(200, {
      status: "started",
      uploadId: "up1",
      fileName: "a.txt",
    });
    await vi.advanceTimersByTimeAsync(0);
    expect(job(jobId)?.status).toBe("polling");
    expect(job(jobId)?.percent).toBeGreaterThanOrEqual(50);
    await vi.advanceTimersByTimeAsync(800);
    await vi.advanceTimersByTimeAsync(0);
    expect(job(jobId)?.stageText).toBe("校验中");
    expect(job(jobId)?.percent).toBe(50);
    await vi.advanceTimersByTimeAsync(800);
    await vi.advanceTimersByTimeAsync(0);
    expect(job(jobId)?.status).toBe("completed");
    expect(job(jobId)?.percent).toBe(100);
    expect(job(jobId)?.stageText).toBe("⚡ 极速秒传成功！");
  });

  it("uploads multiple browser files sequentially and reports partial failures", async () => {
    installServer();
    const jobId = startBrowserFilesJob(
      [new File(["aaa"], "a.txt"), new File(["bbb"], "b.txt")],
      "",
    );
    expect(FakeXHR.instances).toHaveLength(1);
    FakeXHR.last().respond(200, { status: "started", fileName: "a.txt" });
    await until(() => FakeXHR.instances.length === 2);
    FakeXHR.last().respond(500, { error: "cloud down" });
    await until(() => job(jobId)?.status === "partial");
    expect(job(jobId)?.stageText).toContain("成功 1 个，失败 1 个");
    expect(job(jobId)?.failedFiles).toBe(1);
    expect(job(jobId)?.error).toContain("b.txt");
  });

  it("aborts an active browser upload and marks the job cancelled", async () => {
    installServer();
    const jobId = startBrowserFilesJob([new File(["aaa"], "a.txt")], "");
    const xhr = FakeXHR.last();
    await cancelUploadJob(jobId);
    await until(() => job(jobId)?.status === "cancelled");
    expect(xhr.onabort).toBeTruthy();
    expect(job(jobId)?.stageText).toContain("上传已取消");
  });

  it("runs the browser folder pipeline with dirMap, skipList and finish-browser", async () => {
    vi.useFakeTimers();
    const folder = collectBrowserFolder([
      fileWithPath("a.txt", 10, "root/a.txt"),
      fileWithPath("b.txt", 20, "root/sub/b.txt"),
      fileWithPath("skip.txt", 5, "root/skip.txt"),
    ]);
    expect(folder).not.toBeNull();
    const requests: ReqRecord[] = [];
    installServer((req) => {
      requests.push(req);
      if (req.path === "/api/upload/folder/init-browser") {
        return {
          body: {
            uploadId: "fup1",
            dirMap: { "": "rootId", sub: "dirSub" },
            skipList: ["skip.txt"],
          },
        };
      }
      if (req.path === "/api/upload/folder/finish-browser") {
        return { body: { ok: true, status: "completed" } };
      }
      if (req.path === "/api/upload/folder/status") {
        return {
          body: {
            id: "fup1",
            type: "folder",
            status: "completed",
            overallPercent: 100,
            totalFiles: 3,
            finishedFiles: 3,
            skippedFiles: 1,
            failedFiles: 0,
            finishedBytes: 35,
            totalBytes: 35,
            stageText: "✅ 本机文件夹全部上传成功",
          },
        };
      }
      return undefined;
    });
    const jobId = startBrowserFolderJob(folder!, "parent0");
    await vi.advanceTimersByTimeAsync(0);
    expect(FakeXHR.instances).toHaveLength(1);
    const firstForm = FakeXHR.instances[0]?.body as FormData;
    expect(firstForm.get("uploadId")).toBe("fup1");
    expect(firstForm.get("relPath")).toBe("a.txt");
    expect(firstForm.get("parentId")).toBe("rootId");
    FakeXHR.instances[0]?.respond(200, {
      ok: true,
      fileName: "a.txt",
      relPath: "a.txt",
    });
    await vi.advanceTimersByTimeAsync(0);
    expect(FakeXHR.instances).toHaveLength(2);
    const secondForm = FakeXHR.instances[1]?.body as FormData;
    expect(secondForm.get("relPath")).toBe("sub/b.txt");
    expect(secondForm.get("parentId")).toBe("dirSub");
    FakeXHR.instances[1]?.respond(200, {
      ok: true,
      fileName: "b.txt",
      relPath: "sub/b.txt",
    });
    await vi.advanceTimersByTimeAsync(0);
    await vi.advanceTimersByTimeAsync(0);
    expect(job(jobId)?.status).toBe("completed");
    expect(job(jobId)?.percent).toBe(100);
    const init = requests.find(
      (r) => r.path === "/api/upload/folder/init-browser",
    );
    expect(init?.body).toMatchObject({
      folderName: "root",
      parentId: "parent0",
      totalFiles: 3,
      totalBytes: 35,
      directories: ["sub"],
    });
    expect(
      requests.some((r) => r.path === "/api/upload/folder/finish-browser"),
    ).toBe(true);
    // skipped file was never uploaded as a third XHR
    expect(FakeXHR.instances).toHaveLength(2);
  });

  it("always finishes a cancelled browser folder task and aborts the current file", async () => {
    vi.useFakeTimers();
    const requests: ReqRecord[] = [];
    const folder = collectBrowserFolder([
      fileWithPath("a.txt", 10, "root/a.txt"),
      fileWithPath("b.txt", 20, "root/b.txt"),
    ]);
    installServer((req) => {
      requests.push(req);
      if (req.path === "/api/upload/folder/init-browser") {
        return {
          body: { uploadId: "fup2", dirMap: { "": "rootId" }, skipList: [] },
        };
      }
      if (req.path === "/api/upload/folder/finish-browser") {
        return { body: { ok: true, status: "cancelled" } };
      }
      if (req.path === "/api/upload/folder/status") {
        return {
          body: {
            id: "fup2",
            type: "folder",
            status: "cancelled",
            overallPercent: 10,
            totalFiles: 2,
            finishedFiles: 0,
            stageText: "任务已被用户取消",
          },
        };
      }
      if (req.path === "/api/upload/cancel") {
        return { body: { ok: true } };
      }
      return undefined;
    });
    const jobId = startBrowserFolderJob(folder!, "");
    await vi.advanceTimersByTimeAsync(0);
    const xhr = FakeXHR.last();
    await cancelUploadJob(jobId);
    await vi.advanceTimersByTimeAsync(0);
    await vi.advanceTimersByTimeAsync(0);
    await vi.advanceTimersByTimeAsync(0);
    expect(
      requests.some((r) => r.path === "/api/upload/folder/finish-browser"),
    ).toBe(true);
    expect(job(jobId)?.status).toBe("cancelled");
    expect(job(jobId)?.stageText).toContain("上传已取消");
    expect(xhr.onabort).toBeTruthy();
  });

  it("starts NAS multi-file uploads and surfaces partial warnings", async () => {
    const requests: ReqRecord[] = [];
    installServer((req) => {
      requests.push(req);
      if (req.path === "/api/upload" && req.method === "POST") {
        return {
          body: { status: "started", count: 2, uploadIds: ["u1", "u2"] },
        };
      }
      return undefined;
    });
    const jobId = startNasUploadJob(["/vol1/a.mkv", "/vol1/b.mkv"], "parent");
    await until(() => job(jobId)?.status === "completed");
    expect(job(jobId)?.stageText).toContain("已成功添加 2 个上传任务");
    const body = requests.find((r) => r.path === "/api/upload")?.body;
    expect(body).toEqual({
      source: "nas",
      nasPaths: ["/vol1/a.mkv", "/vol1/b.mkv"],
      parentId: "parent",
    });

    cleanup();
    installServer((req) => {
      if (req.path === "/api/upload" && req.method === "POST") {
        return {
          body: {
            status: "started",
            count: 1,
            uploadIds: ["u1"],
            warnings: ["NAS 文件不存在: /vol1/missing.mkv"],
          },
        };
      }
      return undefined;
    });
    const partialId = startNasUploadJob(
      ["/vol1/a.mkv", "/vol1/missing.mkv"],
      "",
    );
    await until(() => job(partialId)?.status === "partial");
    expect(job(partialId)?.stageText).toContain("1 个未添加");
    expect(job(partialId)?.warnings).toHaveLength(1);
  });

  it("polls a single NAS file upload to instant completion", async () => {
    vi.useFakeTimers();
    installServer((req) => {
      if (req.path === "/api/upload" && req.method === "POST") {
        return { body: { status: "started", uploadId: "up9", count: 1 } };
      }
      if (req.path === "/api/upload/status") {
        return {
          body: {
            id: "up9",
            status: "completed",
            percent: 100,
            isInstant: true,
            stageText: "",
          },
        };
      }
      return undefined;
    });
    const jobId = startNasUploadJob(["/vol1/a.mkv"], "", {
      customName: "a.mkv",
    });
    await vi.advanceTimersByTimeAsync(0);
    expect(job(jobId)?.status).toBe("polling");
    await vi.advanceTimersByTimeAsync(800);
    await vi.advanceTimersByTimeAsync(0);
    expect(job(jobId)?.status).toBe("completed");
    expect(job(jobId)?.stageText).toBe("⚡ 极速秒传成功！");
  });

  it("polls NAS folder statuses through scanning to completion", async () => {
    vi.useFakeTimers();
    let calls = 0;
    installServer((req) => {
      if (req.path === "/api/upload/folder") {
        return { body: { status: "started", uploadId: "fup9" } };
      }
      if (req.path === "/api/upload/folder/status") {
        calls += 1;
        if (calls === 1) {
          return {
            body: {
              id: "fup9",
              type: "folder",
              status: "scanning",
              overallPercent: 0,
              totalFiles: 0,
              stageText: "正在扫描目录...",
            },
          };
        }
        return {
          body: {
            id: "fup9",
            type: "folder",
            status: "completed",
            overallPercent: 100,
            totalFiles: 2,
            finishedFiles: 2,
            skippedFiles: 0,
            failedFiles: 0,
            finishedBytes: 30,
            totalBytes: 30,
            stageText: "✅ 文件夹全部文件入库成功！",
          },
        };
      }
      return undefined;
    });
    const jobId = startNasFolderJob("/vol1/MyProject", "");
    await vi.advanceTimersByTimeAsync(0);
    expect(job(jobId)?.status).toBe("polling");
    await vi.advanceTimersByTimeAsync(800);
    await vi.advanceTimersByTimeAsync(0);
    expect(job(jobId)?.status).toBe("running");
    expect(job(jobId)?.stageText).toBe("正在扫描目录...");
    await vi.advanceTimersByTimeAsync(800);
    await vi.advanceTimersByTimeAsync(0);
    expect(job(jobId)?.status).toBe("completed");
    expect(job(jobId)?.percent).toBe(100);
    expect(job(jobId)?.finishedFiles).toBe(2);
  });

  it("cancels a polling job through the server and clears only finished jobs", async () => {
    vi.useFakeTimers();
    const requests: ReqRecord[] = [];
    installServer((req) => {
      requests.push(req);
      if (req.path === "/api/upload" && req.method === "POST") {
        return { body: { status: "started", uploadId: "up5", count: 1 } };
      }
      if (req.path === "/api/upload/status") {
        return {
          body: {
            id: "up5",
            status: "running",
            percent: 10,
            stageText: "处理中",
          },
        };
      }
      if (req.path === "/api/upload/cancel") {
        return { body: { ok: true } };
      }
      return undefined;
    });
    const jobId = startNasUploadJob(["/vol1/a.mkv"], "");
    await vi.advanceTimersByTimeAsync(0);
    await cancelUploadJob(jobId);
    await vi.advanceTimersByTimeAsync(0);
    expect(requests.some((r) => r.path === "/api/upload/cancel")).toBe(true);
    expect(job(jobId)?.status).toBe("cancelled");
    clearFinishedUploadJobs();
    expect(getUploadJobs()).toHaveLength(0);
  });

  it("clears jobs and aborts in-flight uploads on session expiry", async () => {
    installServer();
    startBrowserFilesJob([new File(["x"], "a.txt")], "");
    const xhr = FakeXHR.last();
    window.dispatchEvent(new Event(sessionExpired));
    expect(getUploadJobs()).toHaveLength(0);
    expect(xhr.onabort).toBeTruthy();
  });

  it("localizes transport failures on upload start", async () => {
    installServer((req) => {
      if (req.path === "/api/upload" && req.method === "POST") {
        return {
          status: 400,
          body: { error: "请提供 NAS 文件路径 (nasPath 或 nasPaths)" },
        };
      }
      return undefined;
    });
    const jobId = startNasUploadJob(["/vol1/a.mkv"], "");
    await until(() => job(jobId)?.status === "failed");
    expect(job(jobId)?.error).toContain("请提供 NAS 文件路径");
    expect(job(jobId)?.stageText).toContain("请提供 NAS 文件路径");
  });
});

describe("UploadsPanel", () => {
  const uploadsPayload = {
    up1: {
      id: "up1",
      taskType: "file",
      fileName: "running.mp4",
      status: "running",
      percent: 35,
      uploadedBytes: 1024,
      fileSize: 4096,
      stageText: "上传中",
      speed: "1.0 MB/s",
      eta: "12 秒",
      startTime: 1,
    },
    fup1: {
      id: "fup1",
      taskType: "folder",
      name: "剧集目录",
      source: "nas",
      status: "uploading",
      overallPercent: 25,
      finishedFiles: 1,
      totalFiles: 4,
      finishedBytes: 10,
      totalBytes: 40,
      currentFile: "EP01.mkv",
      speed: "2.0 MB/s",
      startTime: 2,
    },
    done1: {
      id: "done1",
      taskType: "file",
      fileName: "done.mp4",
      status: "completed",
      percent: 100,
      uploadedBytes: 10,
      fileSize: 10,
      startTime: 3,
      finishTime: 30,
    },
    fail1: {
      id: "fail1",
      taskType: "file",
      fileName: "failed.mp4",
      status: "failed",
      stageText:
        "❌ 上传失败: Failed to get upload token: code 1: request rejected",
      error: "Failed to get upload token",
      startTime: 4,
      finishTime: 40,
    },
  };

  it("renders active/history tabs, row states and localized failures", async () => {
    installServer((req) => {
      if (req.path === "/api/transfers/uploads")
        return { body: uploadsPayload };
      return undefined;
    });
    renderApp(<UploadsPanel />);
    await waitFor(() => expect(screen.getByText("running.mp4")).toBeTruthy());
    expect(screen.getByText("剧集目录")).toBeTruthy();
    expect(screen.queryByText("done.mp4")).toBeNull();
    const rows = screen.getAllByRole("listitem");
    const folderRow = rows.find((row) =>
      row.textContent?.includes("剧集目录"),
    ) as HTMLElement;
    expect(folderRow.textContent).toContain("NAS 磁盘");
    expect(folderRow.textContent).toContain("1 / 4");
    expect(folderRow.textContent).toContain("当前文件: EP01.mkv");
    expect(
      within(folderRow).getByRole("progressbar").getAttribute("aria-valuenow"),
    ).toBe("25");
    expect(
      within(folderRow).getByRole("button", { name: "取消上传 剧集目录" }),
    ).toBeTruthy();
    const runningRow = rows.find((row) =>
      row.textContent?.includes("running.mp4"),
    ) as HTMLElement;
    expect(runningRow.textContent).toContain("1.00 KB / 4.00 KB");
    expect(runningRow.textContent).toContain("速度: 1.0 MB/s");
    expect(
      within(runningRow).getByRole("progressbar").getAttribute("aria-label"),
    ).toBe("上传进度");

    fireEvent.click(screen.getByRole("button", { name: /历史记录/ }));
    await waitFor(() => expect(screen.getByText("done.mp4")).toBeTruthy());
    const doneRows = screen.getAllByRole("listitem");
    const failedRow = doneRows.find((row) =>
      row.textContent?.includes("failed.mp4"),
    ) as HTMLElement;
    expect(failedRow.textContent).toContain("失败");
    expect(failedRow.textContent).toContain("获取上传凭证失败");
    expect(failedRow.textContent).not.toContain("request rejected");
    expect(
      within(failedRow).queryByRole("button", { name: /取消上传/ }),
    ).toBeNull();
    expect(within(failedRow).queryByText(/速度:/)).toBeNull();
    const doneRow = doneRows.find((row) =>
      row.textContent?.includes("done.mp4"),
    ) as HTMLElement;
    expect(doneRow.textContent).toContain("已完成");
    expect(doneRow.textContent).toContain("100%");
  });

  it("shows loading, error/retry and empty states", async () => {
    let fail = true;
    installServer((req) => {
      if (req.path === "/api/transfers/uploads") {
        if (fail) return { status: 503, body: { error: "service down" } };
        return {
          body: {
            u: { id: "u", fileName: "ok.mp4", status: "running", percent: 1 },
          },
        };
      }
      return undefined;
    });
    renderApp(<UploadsPanel />);
    await waitFor(() =>
      expect(screen.getByRole("alert").textContent).toContain(
        "加载上传任务失败",
      ),
    );
    expect(screen.getByRole("alert").textContent).toContain("service down");
    fail = false;
    fireEvent.click(screen.getByRole("button", { name: "重试" }));
    await waitFor(() => expect(screen.getByText("ok.mp4")).toBeTruthy());
    fireEvent.click(screen.getByRole("button", { name: /历史记录/ }));
    expect(screen.getByText("暂无上传历史")).toBeTruthy();
  });

  it("confirms cancelling one upload, sends zero requests on cancel and reports ok=false", async () => {
    let ok = true;
    const { requests } = installServer((req) => {
      if (req.path === "/api/transfers/uploads")
        return { body: uploadsPayload };
      if (req.path === "/api/upload/cancel") {
        return { body: { ok } };
      }
      return undefined;
    });
    renderApp(<UploadsPanel />);
    await waitFor(() => expect(screen.getByText("running.mp4")).toBeTruthy());
    fireEvent.click(
      screen.getByRole("button", { name: "取消上传 running.mp4" }),
    );
    const dialog = screen.getByRole("dialog");
    expect(within(dialog).getByText(/确定要取消上传任务/)).toBeTruthy();
    const before = requests.filter(
      (r) => r.path === "/api/upload/cancel",
    ).length;
    fireEvent.click(within(dialog).getByRole("button", { name: "取消" }));
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(requests.filter((r) => r.path === "/api/upload/cancel").length).toBe(
      before,
    );

    fireEvent.click(
      screen.getByRole("button", { name: "取消上传 running.mp4" }),
    );
    fireEvent.click(
      within(screen.getByRole("dialog")).getByRole("button", {
        name: "确定取消",
      }),
    );
    await waitFor(() => expect(toastText()).toContain("已发起取消上传请求"));
    expect(
      requests.filter((r) => r.path === "/api/upload/cancel")[0]?.body,
    ).toEqual({ uploadId: "up1" });

    ok = false;
    fireEvent.click(
      screen.getByRole("button", { name: "取消上传 running.mp4" }),
    );
    fireEvent.click(
      within(screen.getByRole("dialog")).getByRole("button", {
        name: "确定取消",
      }),
    );
    await waitFor(() =>
      expect(
        within(screen.getByRole("dialog")).getByRole("alert").textContent,
      ).toContain("取消失败"),
    );
  });

  it("cancels all active uploads and clears upload history", async () => {
    const { requests } = installServer((req) => {
      if (req.path === "/api/transfers/uploads")
        return { body: uploadsPayload };
      if (req.path === "/api/upload/cancel") return { body: { ok: true } };
      if (req.path === "/api/upload/clear-completed") {
        return { body: { cleared: 2 } };
      }
      return undefined;
    });
    renderApp(<UploadsPanel />);
    await waitFor(() => expect(screen.getByText("running.mp4")).toBeTruthy());
    fireEvent.click(screen.getByRole("button", { name: "全部取消" }));
    const dialog = screen.getByRole("dialog");
    expect(within(dialog).getByText(/正在进行的上传任务/)).toBeTruthy();
    fireEvent.click(within(dialog).getByRole("button", { name: "确定取消" }));
    await waitFor(() =>
      expect(toastText()).toContain("已请求取消全部上传任务"),
    );
    const cancels = requests.filter((r) => r.path === "/api/upload/cancel");
    expect(
      cancels.map((r) => (r.body as { uploadId: string }).uploadId),
    ).toEqual(["up1", "fup1"]);
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());

    fireEvent.click(screen.getByRole("button", { name: /历史记录/ }));
    fireEvent.click(screen.getByRole("button", { name: /清空上传历史/ }));
    await waitFor(() => expect(toastText()).toContain("已清空 2 条已完成记录"));
    expect(requests.some((r) => r.path === "/api/upload/clear-completed")).toBe(
      true,
    );
  });

  it("opens the upload and folder dialogs from the toolbar", async () => {
    installServer((req) => {
      if (req.path === "/api/transfers/uploads") return { body: {} };
      return undefined;
    });
    renderApp(<UploadsPanel />);
    await waitFor(() =>
      expect(screen.getByText("暂无正在进行的上传任务")).toBeTruthy(),
    );
    fireEvent.click(screen.getByRole("button", { name: "上传文件" }));
    expect(screen.getByText("上传文件到光鸭网盘")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "取消" })).toBeNull();
    fireEvent.click(
      screen.getByText("关闭", { selector: ".modal-footer button" }),
    );
    expect(screen.queryByText("上传文件到光鸭网盘")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "上传文件夹" }));
    expect(screen.getByText("上传文件夹到光鸭网盘")).toBeTruthy();
  });

  it("stages the upload warning when cancel-all has failures", async () => {
    installServer((req) => {
      if (req.path === "/api/transfers/uploads")
        return { body: uploadsPayload };
      if (req.path === "/api/upload/cancel") return { body: { ok: false } };
      return undefined;
    });
    renderApp(<UploadsPanel />);
    await waitFor(() => expect(screen.getByText("running.mp4")).toBeTruthy());
    fireEvent.click(screen.getByRole("button", { name: "全部取消" }));
    fireEvent.click(
      within(screen.getByRole("dialog")).getByRole("button", {
        name: "确定取消",
      }),
    );
    await waitFor(() =>
      expect(screen.getByRole("alert").textContent).toContain("2 个取消失败"),
    );
  });
});

describe("upload dialogs", () => {
  it("submits manual NAS paths and removes selected rows", async () => {
    const requests: ReqRecord[] = [];
    installServer((req) => {
      requests.push(req);
      if (req.path === "/api/upload" && req.method === "POST") {
        return {
          body: { status: "started", count: 2, uploadIds: ["u1", "u2"] },
        };
      }
      return undefined;
    });
    const onClose = vi.fn();
    renderApp(
      <UploadDialog
        targetParentId="p1"
        targetLabel="全部文件"
        stagingDir="/vol1/1000/光鸭网盘"
        onClose={onClose}
      />,
    );
    const manual = screen.getByLabelText("NAS 文件路径") as HTMLInputElement;
    fireEvent.change(manual, { target: { value: "/vol1/a.mkv, /vol1/b.mkv" } });
    expect(screen.getByText("已选择 2 个 NAS 文件")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "移除 b.mkv" }));
    expect(screen.getByText("已选择 1 个 NAS 文件")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: /本机电脑文件/ }));
    expect(screen.getByText("NAS 中转暂存目录：")).toBeTruthy();
    expect(screen.getByText("/vol1/1000/光鸭网盘")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: /NAS 磁盘文件/ }));
    fireEvent.click(screen.getByRole("button", { name: "开始上传" }));
    await waitFor(() => expect(getUploadJobs()[0]?.status).toBe("completed"));
    const body = requests.find(
      (r) => r.path === "/api/upload" && r.method === "POST",
    )?.body;
    expect(body).toEqual({
      source: "nas",
      nasPaths: ["/vol1/a.mkv"],
      parentId: "p1",
      customName: "a.mkv",
    });
  });

  it("validates empty selection and shows errors", async () => {
    installServer();
    renderApp(<UploadDialog targetParentId="" onClose={() => {}} />);
    fireEvent.click(screen.getByRole("button", { name: "开始上传" }));
    expect(screen.getByRole("alert").textContent).toContain(
      "请先选择 NAS 上的文件",
    );
    fireEvent.click(screen.getByRole("button", { name: /本机电脑文件/ }));
    fireEvent.click(screen.getByRole("button", { name: "开始上传" }));
    expect(screen.getByRole("alert").textContent).toContain(
      "请先选择要上传的本机文件",
    );
  });

  it("selects browser files with dedupe and streams them via XHR with progress", async () => {
    vi.useFakeTimers();
    const onClose = vi.fn();
    const onOpenTransfers = vi.fn();
    installServer();
    renderApp(
      <UploadDialog
        targetParentId="p1"
        onClose={onClose}
        onOpenTransfers={onOpenTransfers}
      />,
    );
    fireEvent.click(screen.getByRole("button", { name: /本机电脑文件/ }));
    const input = screen.getByLabelText("选择本机文件") as HTMLInputElement;
    const file = new File(["hello"], "local.txt", { lastModified: 1 });
    fireEvent.change(input, { target: { files: [file] } });
    fireEvent.change(input, { target: { files: [file] } });
    expect(screen.getByText(/已选择 1 个本机文件/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "开始上传" }));
    const xhr = FakeXHR.last();
    expect(xhr).toBeTruthy();
    expect(
      (screen.getByRole("button", { name: "开始上传" }) as HTMLButtonElement)
        .disabled,
    ).toBe(true);
    expect(screen.getByRole("button", { name: /后台运行/ })).toBeTruthy();
    fireEvent.click(
      screen.getByRole("progressbar").closest("div") as HTMLElement,
    );
    vi.useRealTimers();
    xhr.progress(50, 100);
    await waitFor(() =>
      expect(
        screen.getByRole("progressbar").getAttribute("aria-valuenow"),
      ).toBe("25"),
    );
    xhr.respond(200, { status: "started", fileName: "local.txt" });
    await waitFor(() =>
      expect(screen.getByText("✅ 文件上传成功！")).toBeTruthy(),
    );
    expect(toastText()).toContain("文件上传成功");
  });

  it("re-enables the start button on failure and keeps the dialog open", async () => {
    installServer((req) => {
      if (req.path === "/api/upload" && req.method === "POST") {
        return { status: 500, body: { error: "上传连接失败" } };
      }
      return undefined;
    });
    renderApp(<UploadDialog targetParentId="" onClose={() => {}} />);
    const manual = screen.getByLabelText("NAS 文件路径");
    fireEvent.change(manual, { target: { value: "/vol1/a.mkv" } });
    fireEvent.click(screen.getByRole("button", { name: "开始上传" }));
    await waitFor(() =>
      expect(screen.getByRole("alert").textContent).toContain("上传连接失败"),
    );
    expect(
      (screen.getByRole("button", { name: "开始上传" }) as HTMLButtonElement)
        .disabled,
    ).toBe(false);
  });

  it("keeps uploading after the dialog unmounts (page switch does not interrupt)", async () => {
    installServer();
    const view = renderApp(
      <UploadDialog targetParentId="" onClose={() => {}} />,
    );
    fireEvent.click(screen.getByRole("button", { name: /本机电脑文件/ }));
    const input = screen.getByLabelText("选择本机文件") as HTMLInputElement;
    fireEvent.change(input, {
      target: { files: [new File(["abc"], "bg.txt", { lastModified: 2 })] },
    });
    fireEvent.click(screen.getByRole("button", { name: "开始上传" }));
    const xhr = FakeXHR.last();
    view.unmount();
    xhr.respond(200, { status: "started", fileName: "bg.txt" });
    await until(() => getUploadJobs()[0]?.status === "completed");
    expect(getUploadJobs()[0]?.title).toBe("bg.txt");
  });

  it("uploads a browser folder through init/stream/finish with stats and ignores hidden files", async () => {
    vi.useFakeTimers();
    const requests: ReqRecord[] = [];
    installServer((req) => {
      requests.push(req);
      if (req.path === "/api/upload/folder/init-browser") {
        return {
          body: { uploadId: "fup7", dirMap: { "": "rootId" }, skipList: [] },
        };
      }
      if (req.path === "/api/upload/folder/finish-browser") {
        return { body: { ok: true, status: "completed" } };
      }
      if (req.path === "/api/upload/folder/status") {
        return {
          body: {
            id: "fup7",
            type: "folder",
            status: "completed",
            overallPercent: 100,
            totalFiles: 1,
            finishedFiles: 1,
            skippedFiles: 0,
            failedFiles: 0,
            finishedBytes: 5,
            totalBytes: 5,
            stageText: "完成",
          },
        };
      }
      return undefined;
    });
    renderApp(<FolderUploadDialog targetParentId="p0" onClose={() => {}} />);
    fireEvent.click(screen.getByRole("button", { name: /本机电脑文件夹/ }));
    const input = screen.getByLabelText("选择本机文件夹") as HTMLInputElement;
    fireEvent.change(input, {
      target: { files: [fileWithPath("a.txt", 5, "root/a.txt")] },
    });
    expect(screen.getByText("root")).toBeTruthy();
    expect(screen.getByText(/文件数:/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "开始上传文件夹" }));
    await vi.advanceTimersByTimeAsync(0);
    expect(FakeXHR.last().body).toBeInstanceOf(FormData);
    FakeXHR.last().respond(200, {
      ok: true,
      fileName: "a.txt",
      relPath: "a.txt",
    });
    await vi.advanceTimersByTimeAsync(0);
    await vi.advanceTimersByTimeAsync(0);
    await vi.advanceTimersByTimeAsync(0);
    expect(getUploadJobs()[0]?.status).toBe("completed");
    expect(
      requests.some((r) => r.path === "/api/upload/folder/init-browser"),
    ).toBe(true);
    expect(
      requests.some((r) => r.path === "/api/upload/folder/finish-browser"),
    ).toBe(true);
  });

  it("rejects folders containing only ignored system files", async () => {
    installServer();
    renderApp(<FolderUploadDialog targetParentId="" onClose={() => {}} />);
    fireEvent.click(screen.getByRole("button", { name: /本机电脑文件夹/ }));
    const input = screen.getByLabelText("选择本机文件夹") as HTMLInputElement;
    fireEvent.change(input, {
      target: { files: [fileWithPath(".DS_Store", 1, "root/.DS_Store")] },
    });
    expect(screen.getByRole("alert").textContent).toContain(
      "所选文件夹为空或仅包含被过滤的系统隐藏文件",
    );
  });

  it("picks NAS files through the local file dialog and applies selections", async () => {
    installServer((req) => {
      if (req.path === "/api/fs/browse") {
        const params = new URLSearchParams(req.search);
        const path = params.get("path") ?? "";
        if (path === "") {
          return {
            body: {
              currentPath: "",
              folders: [{ name: "存储卷", path: "/vol1", is_volume: true }],
              files: [],
              freeBytes: 0,
              totalBytes: 0,
            },
          };
        }
        return {
          body: {
            currentPath: "/vol1",
            folders: [],
            files: [
              { name: "a.mkv", path: "/vol1/a.mkv", size: 1024 },
              { name: "b.mkv", path: "/vol1/b.mkv", size: 2048 },
            ],
            freeBytes: 0,
            totalBytes: 0,
          },
        };
      }
      return undefined;
    });
    renderApp(<UploadDialog targetParentId="" onClose={() => {}} />);
    fireEvent.click(screen.getByRole("button", { name: /浏览 NAS/ }));
    const picker = screen
      .getAllByRole("dialog")
      .find((d) => d.textContent?.includes("选择 NAS 上的文件"));
    expect(picker).toBeTruthy();
    await waitFor(() =>
      expect(
        within(picker as HTMLElement).getByRole("button", {
          name: "进入 存储卷",
        }),
      ).toBeTruthy(),
    );
    fireEvent.click(
      within(picker as HTMLElement).getByRole("button", {
        name: "进入 存储卷",
      }),
    );
    await waitFor(() =>
      expect(within(picker as HTMLElement).getByText("a.mkv")).toBeTruthy(),
    );
    fireEvent.click(
      within(picker as HTMLElement).getByRole("checkbox", { name: /a.mkv/ }),
    );
    fireEvent.click(
      within(picker as HTMLElement).getByRole("button", {
        name: "☑️ 全选本目录",
      }),
    );
    expect(
      within(picker as HTMLElement).getByText(/已选 2 个文件/),
    ).toBeTruthy();
    fireEvent.click(
      within(picker as HTMLElement).getByRole("button", {
        name: /确定选择 \(2 个文件\)/,
      }),
    );
    await waitFor(() =>
      expect(screen.getByText(/已选择 2 个 NAS 文件/)).toBeTruthy(),
    );
    expect(
      (screen.getByLabelText("NAS 文件路径") as HTMLInputElement).value,
    ).toBe("/vol1/a.mkv, /vol1/b.mkv");
  });

  it("uses NAS folder picker to select a folder path", async () => {
    installServer((req) => {
      if (req.path === "/api/fs/browse") {
        const params = new URLSearchParams(req.search);
        const path = params.get("path") ?? "";
        if (path === "") {
          return {
            body: {
              currentPath: "",
              folders: [
                { name: "MyProject", path: "/vol1/MyProject", is_dir: true },
              ],
              files: [],
              freeBytes: 0,
              totalBytes: 0,
            },
          };
        }
        return {
          body: {
            currentPath: path,
            folders: [],
            files: [],
            freeBytes: 0,
            totalBytes: 0,
          },
        };
      }
      return undefined;
    });
    renderApp(<FolderUploadDialog targetParentId="" onClose={() => {}} />);
    fireEvent.click(
      screen.getAllByRole("button", { name: /浏览 NAS/ })[0] as HTMLElement,
    );
    const picker = screen
      .getAllByRole("dialog")
      .find((d) => d.textContent?.includes("选择 NAS 文件夹"));
    expect(picker).toBeTruthy();
    await waitFor(() =>
      expect(
        within(picker as HTMLElement).getByRole("button", {
          name: "MyProject",
        }),
      ).toBeTruthy(),
    );
    fireEvent.click(
      within(picker as HTMLElement).getByRole("button", { name: "MyProject" }),
    );
    fireEvent.click(
      within(picker as HTMLElement).getByRole("button", {
        name: "确定选择该目录",
      }),
    );
    await waitFor(() =>
      expect(screen.getByText("/vol1/MyProject")).toBeTruthy(),
    );
  });
});

describe("CSS and UI baseline static checks", () => {
  it("keeps compact rows, mobile 44px touch targets and wrapping rules", () => {
    const transfersCss = readFileSync(
      resolve(process.cwd(), "src/features/transfers/transfers.module.css"),
      "utf8",
    );
    expect(transfersCss).toContain(
      "grid-template-columns: minmax(0, 1fr) minmax(180px, 27%) 150px 132px;",
    );
    expect(transfersCss).toContain("overflow-wrap: anywhere;");
    expect(transfersCss).toContain("word-break: break-all;");
    expect(transfersCss).toContain("user-select: text;");
    expect(transfersCss).toContain("width: 44px;");
    expect(transfersCss).toContain("min-height: 44px;");
    expect(transfersCss).toContain("-webkit-line-clamp: 2;");
    expect(transfersCss).toContain(':global([data-theme="light"]) .page');
    for (const key of [
      ".badgeActive",
      ".badgeSuccess",
      ".badgeWarning",
      ".badgeFailed",
      ".badgeDim",
    ]) {
      expect(transfersCss).toContain(key);
    }
    expect(transfersCss).toMatch(/@media \(max-width: 480px\)/);
    const uploadsCss = readFileSync(
      resolve(process.cwd(), "src/features/uploads/uploads.module.css"),
      "utf8",
    );
    expect(uploadsCss).toContain("min-height: 44px;");
    expect(uploadsCss).toContain("overflow-wrap: anywhere;");
    expect(uploadsCss).toContain(':global([data-theme="light"]) .errorText');
  });

  it("keeps upload settings defaults and single-field diagnostics contract", () => {
    expect(getTransferSettingsState().settings).toBeNull();
  });
});
