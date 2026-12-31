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
import { setSession } from "../../api/transport";
import { Notifications } from "../../shared/ui";
import CloudPage from "./Page";
import {
  cleanCloudAddError,
  decodeResolved,
  decodeSubmitReply,
  decodeTaskList,
  expireOptimisticTasks,
  formatBytes,
  normalizeOfflineTask,
  offlineTaskView,
  pauseUnsupportedReason,
  prepareSubmission,
  reconcileTasks,
  taskCounts,
  type OfflineTask,
} from "./model";

const SNOS_334 = {
  taskId: "1985040382926712915",
  status: 1,
  progress: "0%",
  totalSize: "26242646022",
  fileId: "1985040393043357778",
  errCode: "0",
  fileName: "489155.com@SNOS-334.mp4",
  files: [
    {
      name: "489155.com@SNOS-334.mp4",
      size: "26242646022",
      progress: "0%",
      status: "1",
    },
  ],
};

const DONE_TASK = {
  taskId: "1985040393043357799",
  status: 2,
  progress: 100,
  fileId: "1985040393043357778",
  fileName: "Done-24GB.mp4",
  totalSize: "26242646022",
};

const FAILED_TASK = {
  taskId: "t-fail",
  status: 3,
  errCode: 353,
  errMsg: "文件违规",
  fileName: "Bad.mp4",
  totalSize: 0,
};

const PARTIAL_TASK = {
  taskId: "t-part",
  status: 5,
  progress: 60,
  fileId: "f-part",
  fileName: "Part.mp4",
  files: [
    { name: "a.mp4", size: "1048576" },
    { name: "b.mp4", size: "1048576" },
  ],
};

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

function baseFetch(
  handler: (
    url: URL,
    options?: RequestInit,
  ) => Response | Promise<Response> | undefined,
) {
  return vi.fn(async (input: unknown, options?: RequestInit) => {
    const url = requestUrl(input);
    const custom = handler(url, options);
    if (custom) return custom;
    if (url.pathname === "/api/user") {
      return jsonResponse({
        is_logged_in: true,
        assets: {
          totalSpaceSize: 100 * 1024 ** 3,
          usedSpaceSize: 10 * 1024 ** 3,
        },
      });
    }
    if (url.pathname === "/api/files") return jsonResponse({ list: [] });
    if (url.pathname === "/api/cloud-add/tasks")
      return jsonResponse({ list: [], statusCounts: [] });
    throw new Error(`unexpected ${options?.method ?? "GET"} ${url.pathname}`);
  });
}

function renderPage() {
  const client = createClient();
  const view = render(
    <QueryClientProvider client={client}>
      <Notifications>
        <CloudPage />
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
  setSession("");
  vi.useRealTimers();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe("cloud model", () => {
  it("validates resolve payloads and keeps huge sizes/string numbers", () => {
    const resolved = decodeResolved({
      success: true,
      type: "bt",
      title: "SNOS-334 合集",
      totalSize: "26242646022",
      url: "magnet:?xt=urn:btih:fixture",
      hasSubfiles: true,
      files: [
        {
          fileIndex: "0",
          fileName: "SNOS-334.mp4",
          fileSize: "26242646022",
          selected: true,
        },
        { fileIndex: 1, fileName: "readme.txt", fileSize: 128 },
      ],
    });
    expect(resolved.totalSize).toBe(26242646022);
    expect(resolved.formattedTotalSize).toBe("24.44 GB");
    expect(resolved.files[0]?.fileIndex).toBe(0);
    expect(resolved.files[0]?.formattedSize).toBe("24.44 GB");
    expect(resolved.files[1]?.selected).toBe(true);
    expect(formatBytes(26242646022)).toBe("24.44 GB");
    expect(() => decodeResolved({ success: false, error: "解析失败" })).toThrow(
      "解析失败",
    );
    expect(() => decodeResolved({ success: true, url: "" })).toThrow();
    expect(() =>
      decodeResolved({ success: true, url: "x", files: "bad" }),
    ).toThrow();
  });

  it("cleans resolve errors without duplicating prefixes", () => {
    expect(cleanCloudAddError("解析资源失败: 上游超时")).toBe(
      "解析失败：上游超时",
    );
    expect(cleanCloudAddError("云端请求失败: 配额不足")).toBe(
      "解析失败：配额不足",
    );
    expect(cleanCloudAddError("", "解析种子失败")).toBe(
      "解析种子失败，请稍后重试",
    );
  });

  it("prepares deduped submissions and enforces at least one selection", () => {
    const resource = decodeResolved({
      success: true,
      type: "bt",
      title: "Pack",
      url: "magnet:?xt=urn:btih:pack",
      hasSubfiles: true,
      files: [
        { fileIndex: 2, fileName: "b.mp4", fileSize: 10, selected: true },
        { fileIndex: 1, fileName: "a.mp4", fileSize: 20, selected: false },
      ],
    });
    expect(
      prepareSubmission(resource, {
        parentId: "p1",
        newName: "",
        selected: [],
        wrapFolder: false,
      }),
    ).toEqual({ ok: false, error: "请至少勾选一个要下载的文件！" });
    const prepared = prepareSubmission(resource, {
      parentId: "p1",
      newName: " 改名 ",
      selected: [2, 2, 1],
      wrapFolder: true,
    });
    expect(prepared).toEqual({
      ok: true,
      payload: {
        url: "magnet:?xt=urn:btih:pack",
        parentId: "p1",
        fileIndexes: [2, 1],
        newName: "改名",
        wrapFolderName: "改名",
      },
    });
    const single = decodeResolved({
      success: true,
      type: "url",
      title: "Movie",
      url: "https://example.invalid/movie.mp4",
      hasSubfiles: false,
      files: [
        { fileIndex: 0, fileName: "Movie.mp4", fileSize: 5, selected: true },
      ],
    });
    expect(
      prepareSubmission(single, {
        parentId: "",
        newName: "",
        selected: [],
        wrapFolder: true,
      }),
    ).toEqual({
      ok: true,
      payload: {
        url: "https://example.invalid/movie.mp4",
        parentId: "",
        fileIndexes: null,
        wrapFolderName: "Movie",
      },
    });
  });

  it("normalizes task payloads including empty accounts and malformed rows", () => {
    const liveEmpty = decodeTaskList({
      statusCounts: [{}, { status: 1 }],
    });
    expect(liveEmpty.tasks).toEqual([]);
    expect(() => decodeTaskList({ unexpected: true })).toThrow(
      "云端任务列表响应格式无效",
    );
    const page = decodeTaskList({
      list: [SNOS_334, { fileName: "missing-id" }, DONE_TASK],
    });
    expect(page.tasks).toHaveLength(2);
    expect(page.skipped).toBe(1);
    const snos = page.tasks[0]!;
    expect(snos.taskId).toBe("1985040382926712915");
    expect(snos.status).toBe(1);
    expect(snos.errCode).toBe(0);
    expect(snos.totalSize).toBe(26242646022);
    const view = offlineTaskView(snos);
    expect(view.isDone).toBe(false);
    expect(view.isRunning).toBe(true);
    expect(view.progress).toBe(0);
    expect(formatBytes(view.totalSize)).toBe("24.44 GB");
    // Legacy aliases (`tasks` / `items`) are accepted too.
    expect(
      decodeTaskList({ tasks: [{ taskId: "alias", status: 2 }] }).tasks[0]
        ?.status,
    ).toBe(2);
    expect(
      decodeTaskList({
        items: [{ taskId: "items", status: 1, progress: "42.5%" }],
      }).tasks[0]?.progress,
    ).toBe(42.5);
  });

  it("classifies running, done, partial, failed and paused tasks", () => {
    const tasks = [SNOS_334, DONE_TASK, FAILED_TASK, PARTIAL_TASK].map((item) =>
      normalizeOfflineTask(item)!,
    );
    const views = tasks.map(offlineTaskView);
    expect(views.map((view) => view.isDone)).toEqual([
      false,
      true,
      false,
      false,
    ]);
    expect(views[2]?.isFailed).toBe(true);
    expect(views[2]?.errMsg).toBe("文件违规");
    expect(views[3]?.isPartial).toBe(true);
    expect(views[3]?.progress).toBe(60);
    expect(views[3]?.totalSize).toBe(2097152);
    expect(taskCounts(tasks)).toEqual({ all: 4, run: 1, done: 2, fail: 1 });
    const paused = offlineTaskView({ ...tasks[0]!, status: 4 });
    expect(paused.isPaused).toBe(true);
    expect(paused.isFinished).toBe(false);
  });

  it("reconciles optimistic cards within the 20s grace window", () => {
    const optimistic: OfflineTask = {
      taskId: "new-1",
      fileName: "New",
      status: 0,
      errCode: 0,
      errMsg: "",
      progress: 0,
      totalSize: 0,
      _optimistic: true,
      _optimisticAt: 1_000,
    };
    const previous = [optimistic];
    const kept = reconcileTasks(previous, decodeTaskList({ list: [] }), 10_000);
    expect(kept.tasks.map((task) => task.taskId)).toEqual(["new-1"]);
    expect(kept.expiredOptimistic).toBeUndefined();
    const expired = reconcileTasks(
      previous,
      decodeTaskList({ list: [] }),
      21_001,
    );
    expect(expired.tasks).toEqual([]);
    expect(expired.expiredOptimistic).toBe(1);
    const replaced = reconcileTasks(
      previous,
      decodeTaskList({ list: [{ taskId: "new-1", status: 1 }] }),
      10_000,
    );
    expect(replaced.tasks).toHaveLength(1);
    expect(replaced.tasks[0]?.status).toBe(1);
    expect(expireOptimisticTasks(previous, 10_000).expired).toBe(0);
    expect(expireOptimisticTasks(previous, 21_001).expired).toBe(1);
  });

  it("decodes submit replies and rejects missing task ids", () => {
    expect(
      decodeSubmitReply({ data: { taskId: "1985040382926712915" } }).taskId,
    ).toBe("1985040382926712915");
    expect(decodeSubmitReply({ data: { taskId: 42 } }).taskId).toBe("42");
    expect(() => decodeSubmitReply({ msg: "空间不足" })).toThrow(
      "添加离线任务失败: 空间不足",
    );
    expect(
      pauseUnsupportedReason({
        message: "请求失败 (200)",
        payload: { code: 128, error: "128" },
      }),
    ).toBe("该任务当前状态不支持客户端主动暂停");
    expect(pauseUnsupportedReason(new Error("其他错误"))).toBe("");
  });
});

describe("cloud page", () => {
  it("renders large running, done, failed and partial tasks truthfully", async () => {
    vi.stubGlobal(
      "fetch",
      baseFetch((url) => {
        if (url.pathname === "/api/cloud-add/tasks") {
          return jsonResponse({
            list: [SNOS_334, DONE_TASK, FAILED_TASK, PARTIAL_TASK],
            statusCounts: [],
          });
        }
        return undefined;
      }),
    );
    renderPage();
    await screen.findByText("489155.com@SNOS-334.mp4");
    expect(screen.getByText("下载中 0%")).toBeTruthy();
    expect(screen.getAllByText("文件大小: 24.44 GB")).toHaveLength(2);
    expect(screen.getByText("任务ID: 1985040382926712915")).toBeTruthy();
    expect(screen.getByRole("button", { name: /暂停 489155/ })).toBeTruthy();
    expect(screen.queryByRole("button", { name: /下载到 NAS/ })).toBeNull();
    expect(screen.getByText("已完成")).toBeTruthy();
    expect(screen.getByText("任务失败")).toBeTruthy();
    expect(screen.getByText("部分完成 60%")).toBeTruthy();
    expect(screen.getByText("错误: 文件违规")).toBeTruthy();
    expect(screen.getByRole("button", { name: /全部 \(4\)/ })).toBeTruthy();
    expect(screen.getByRole("button", { name: /进行中 \(1\)/ })).toBeTruthy();
    expect(screen.getByRole("button", { name: /已完成 \(2\)/ })).toBeTruthy();
    expect(screen.getByRole("button", { name: /失败 \(1\)/ })).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: /失败 \(1\)/ }));
    expect(screen.getByText("Bad.mp4")).toBeTruthy();
    expect(screen.queryByText("Done-24GB.mp4")).toBeNull();
  });

  it("accepts the live empty account payload (statusCounts only)", async () => {
    vi.stubGlobal(
      "fetch",
      baseFetch((url) => {
        if (url.pathname === "/api/cloud-add/tasks") {
          return jsonResponse({ statusCounts: [{}, { status: 1 }] });
        }
        return undefined;
      }),
    );
    renderPage();
    await screen.findByText("暂无该状态下的离线任务");
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("shows a load error with retry and refreshes manually", async () => {
    let calls = 0;
    const fetch = baseFetch((url) => {
      if (url.pathname === "/api/cloud-add/tasks") {
        calls += 1;
        if (calls === 1) return jsonResponse({ error: "云端不可用" }, 503);
        return jsonResponse({ list: [DONE_TASK] });
      }
      return undefined;
    });
    vi.stubGlobal("fetch", fetch);
    renderPage();
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain("加载云端任务失败");
    expect(alert.textContent).toContain("云端不可用");
    expect(alert.textContent).toContain("");
    fireEvent.click(screen.getByRole("button", { name: /重试/ }));
    await screen.findByText("Done-24GB.mp4");
    expect(calls).toBeGreaterThanOrEqual(2);
  });

  it("polls the cloud task list every 5s with jitter on the active page", async () => {
    vi.useFakeTimers();
    vi.spyOn(Math, "random").mockReturnValue(0.5);
    const fetch = baseFetch((url) => {
      if (url.pathname === "/api/cloud-add/tasks")
        return jsonResponse({ list: [] });
      return undefined;
    });
    vi.stubGlobal("fetch", fetch);
    const view = renderPage();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(0);
    });
    expect(fetch).toHaveBeenCalledTimes(1);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(5499);
    });
    expect(fetch).toHaveBeenCalledTimes(1);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1);
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(0);
    });
    expect(fetch.mock.calls.length).toBeGreaterThanOrEqual(2);
    view.unmount();
    const callsAfterUnmount = fetch.mock.calls.length;
    await act(async () => {
      await vi.advanceTimersByTimeAsync(20000);
    });
    expect(fetch.mock.calls.length).toBe(callsAfterUnmount);
  });

  it("resolves a magnet, selects files, dedupes submission and inserts an optimistic card", async () => {
    const posts: { url: string; body: Record<string, unknown> }[] = [];
    let taskPosts = 0;
    const fetch = baseFetch((url, options) => {
      if (url.pathname === "/api/files") {
        return jsonResponse({
          list: [
            { fileId: "cloud-1", fileName: "来自：云添加", resType: 2 },
            { fileId: "docs", fileName: "文档", resType: 2 },
            { fileId: "file-1", fileName: "ignore.mp4", resType: 1 },
          ],
        });
      }
      if (url.pathname === "/api/cloud-add/tasks") {
        taskPosts += 1;
        return jsonResponse({ list: [] });
      }
      if (url.pathname === "/api/cloud-add/resolve") {
        return jsonResponse({
          success: true,
          type: "bt",
          title: "SNOS-334",
          totalSize: "26242646022",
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
      if (
        url.pathname === "/api/cloud-add/magnet" &&
        options?.method === "POST"
      ) {
        posts.push({ url: url.pathname, body: requestJson(options) });
        return jsonResponse({
          data: { taskId: "1985040382926712915" },
          wrapFolderName: "改名任务",
        });
      }
      return undefined;
    });
    vi.stubGlobal("fetch", fetch);
    renderPage();
    await screen.findByText("暂无该状态下的离线任务");
    expect(taskPosts).toBe(1);

    fireEvent.click(screen.getByRole("button", { name: "⚡ 新建云添加" }));
    await screen.findByRole("heading", { name: "云添加任务解析" });

    fireEvent.change(screen.getByLabelText("磁力链接或下载网址"), {
      target: { value: "magnet:?xt=urn:btih:fixture" },
    });
    fireEvent.click(screen.getByRole("button", { name: /下一步：解析任务/ }));
    await screen.findByText("共 2 个文件");
    expect(screen.getAllByText("24.44 GB").length).toBeGreaterThanOrEqual(2);
    await waitFor(() =>
      expect(
        screen.getByRole("button", { name: /添加到: 全部文件\/来自：云添加/ }),
      ).toBeTruthy(),
    );
    expect(
      screen.getByRole("button", { name: /添加到: 全部文件\/来自：云添加/ })
        .textContent,
    ).toContain("剩余: 90.00 GB");

    fireEvent.click(screen.getByLabelText("选择 readme.txt"));
    expect(screen.getByText("已选1项")).toBeTruthy();
    expect(screen.getByRole("button", { name: /立即添加/ })).toBeTruthy();
    fireEvent.change(screen.getByLabelText("任务名称"), {
      target: { value: "改名任务" },
    });
    fireEvent.click(screen.getByLabelText("同名文件夹"));

    const submit = screen.getByRole("button", { name: "立即添加" });
    fireEvent.click(submit);
    fireEvent.click(submit);
    await waitFor(() => expect(posts).toHaveLength(1));
    expect(posts[0]?.body).toEqual({
      url: "magnet:?xt=urn:btih:fixture",
      parentId: "cloud-1",
      fileIndexes: [0],
      newName: "改名任务",
      wrapFolderName: "改名任务",
    });
    await waitFor(() =>
      expect(
        screen.queryByRole("heading", { name: "云添加任务解析" }),
      ).toBeNull(),
    );
    expect(screen.getByText("改名任务")).toBeTruthy();
    expect(screen.getByText("下载中 0%")).toBeTruthy();
    expect(screen.getByRole("status").textContent).toContain(
      "离线任务添加成功！已放入文件夹「改名任务」",
    );
    // No immediate second task-list request: the optimistic card waits for the 5s poll.
    expect(taskPosts).toBe(1);
  });

  it("requires at least one selected file and disables submission", async () => {
    const posts: unknown[] = [];
    vi.stubGlobal(
      "fetch",
      baseFetch((url, options) => {
        if (url.pathname === "/api/cloud-add/resolve") {
          return jsonResponse({
            success: true,
            type: "bt",
            title: "Pack",
            url: "magnet:?xt=urn:btih:pack",
            hasSubfiles: true,
            files: [
              { fileIndex: 0, fileName: "a.mp4", fileSize: 1, selected: true },
              { fileIndex: 1, fileName: "b.mp4", fileSize: 1, selected: true },
            ],
          });
        }
        if (
          url.pathname === "/api/cloud-add/magnet" &&
          options?.method === "POST"
        ) {
          posts.push(requestJson(options));
          return jsonResponse({ data: { taskId: "x" } });
        }
        return undefined;
      }),
    );
    renderPage();
    await screen.findByText("暂无该状态下的离线任务");
    fireEvent.click(screen.getByRole("button", { name: "⚡ 新建云添加" }));
    fireEvent.change(screen.getByLabelText("磁力链接或下载网址"), {
      target: { value: "magnet:?xt=urn:btih:pack" },
    });
    fireEvent.click(screen.getByRole("button", { name: /下一步：解析任务/ }));
    await screen.findByText("共 2 个文件");
    fireEvent.click(screen.getByLabelText("选择 a.mp4"));
    fireEvent.click(screen.getByLabelText("选择 b.mp4"));
    expect(screen.getByText("已选0项")).toBeTruthy();
    const disabled = screen.getByRole("button", {
      name: "请至少勾选 1 项",
    }) as HTMLButtonElement;
    expect(disabled.disabled).toBe(true);
    fireEvent.click(disabled);
    expect(posts).toHaveLength(0);
  });

  it("cleans the resolved state and shows a readable error when resolving fails", async () => {
    vi.stubGlobal(
      "fetch",
      baseFetch((url) => {
        if (url.pathname === "/api/cloud-add/resolve") {
          return jsonResponse({ error: "解析资源失败: 上游超时" }, 500);
        }
        return undefined;
      }),
    );
    renderPage();
    await screen.findByText("暂无该状态下的离线任务");
    fireEvent.click(screen.getByRole("button", { name: "⚡ 新建云添加" }));
    fireEvent.change(screen.getByLabelText("磁力链接或下载网址"), {
      target: { value: "magnet:?xt=urn:btih:broken" },
    });
    fireEvent.click(screen.getByRole("button", { name: /下一步：解析任务/ }));
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toBe("解析失败：上游超时");
    expect(screen.getByLabelText("磁力链接或下载网址")).toBeTruthy();
    expect(screen.queryByText(/共 \d+ 个文件/)).toBeNull();
    expect(screen.queryByRole("button", { name: "立即添加" })).toBeNull();
  });

  it("rejects an empty magnet without posting a request", async () => {
    const fetch = baseFetch(() => undefined);
    vi.stubGlobal("fetch", fetch);
    renderPage();
    await screen.findByText("暂无该状态下的离线任务");
    const callsBefore = fetch.mock.calls.length;
    fireEvent.click(screen.getByRole("button", { name: "⚡ 新建云添加" }));
    await screen.findByRole("heading", { name: "云添加任务解析" });
    await waitFor(() =>
      expect(
        fetch.mock.calls.some(
          (call) => requestUrl(call[0]).pathname === "/api/files",
        ),
      ).toBe(true),
    );
    fireEvent.click(screen.getByRole("button", { name: /下一步：解析任务/ }));
    expect((await screen.findByRole("alert")).textContent).toBe(
      "请输入磁力链接或下载网址",
    );
    expect(
      fetch.mock.calls.some(
        (call) => requestUrl(call[0]).pathname === "/api/cloud-add/resolve",
      ),
    ).toBe(false);
    expect(
      fetch.mock.calls.some(
        (call) => requestUrl(call[0]).pathname === "/api/cloud-add/magnet",
      ),
    ).toBe(false);
    expect(callsBefore).toBeGreaterThan(0);
  });

  it("uploads a .torrent via multipart resolve and guards the 50MB limit", async () => {
    class FakeXHR {
      static instances: FakeXHR[] = [];
      status = 0;
      responseText = "";
      method = "";
      url = "";
      headers = new Map<string, string>();
      body: unknown = null;
      onload: (() => void) | null = null;
      onerror: (() => void) | null = null;
      onabort: (() => void) | null = null;
      onloadend: (() => void) | null = null;
      upload: {
        onprogress: ((event: { loaded: number; total: number }) => void) | null;
      } = { onprogress: null };
      open(method: string, url: string) {
        this.method = method;
        this.url = url;
      }
      setRequestHeader(key: string, value: string) {
        this.headers.set(key.toLowerCase(), value);
      }
      abort() {
        this.onabort?.();
      }
      send(body: unknown) {
        this.body = body;
        FakeXHR.instances.push(this);
        queueMicrotask(() => {
          this.status = 200;
          this.responseText = JSON.stringify({
            success: true,
            type: "bt",
            title: "Pack",
            totalSize: 64,
            url: "magnet:?xt=urn:btih:pack",
            hasSubfiles: true,
            files: [
              {
                fileIndex: 0,
                fileName: "pack.mp4",
                fileSize: 64,
                selected: true,
              },
            ],
          });
          this.onload?.();
        });
      }
    }
    vi.stubGlobal("XMLHttpRequest", FakeXHR);
    setSession("fixture-web");
    vi.stubGlobal(
      "fetch",
      baseFetch(() => undefined),
    );
    renderPage();
    await screen.findByText("暂无该状态下的离线任务");
    fireEvent.click(screen.getByRole("button", { name: "⚡ 新建云添加" }));
    fireEvent.click(
      screen.getByRole("button", { name: "BT 种子文件 (.torrent)" }),
    );
    const input = screen.getByLabelText("选择 .torrent 种子文件");
    const big = new File(["x"], "big.torrent");
    Object.defineProperty(big, "size", { value: 51 * 1024 * 1024 });
    fireEvent.change(input, { target: { files: [big] } });
    fireEvent.click(screen.getByRole("button", { name: /下一步：解析任务/ }));
    expect((await screen.findByRole("alert")).textContent).toBe(
      "种子文件大小超出上限 (50MB)",
    );
    expect(FakeXHR.instances).toHaveLength(0);

    const small = new File(["d4:infod4:name4:Pack"], "pack.torrent");
    fireEvent.change(input, { target: { files: [small] } });
    fireEvent.click(screen.getByRole("button", { name: /下一步：解析任务/ }));
    await screen.findByText("共 1 个文件");
    expect(FakeXHR.instances).toHaveLength(1);
    const sent = FakeXHR.instances[0]!;
    expect(sent.method).toBe("POST");
    expect(sent.url).toContain("/api/cloud-add/resolve");
    expect(sent.headers.get("x-web-session")).toBe("fixture-web");
    expect(sent.body).toBeInstanceOf(FormData);
    const form = sent.body as FormData;
    expect(form.get("torrent")).toBeInstanceOf(File);
    expect((form.get("torrent") as File).name).toBe("pack.torrent");
    expect(screen.getByText("pack.mp4")).toBeTruthy();
  });

  it("rolls back an optimistic pause when the backend rejects it", async () => {
    vi.stubGlobal(
      "fetch",
      baseFetch((url, options) => {
        if (url.pathname === "/api/cloud-add/tasks") {
          return jsonResponse({ list: [SNOS_334] });
        }
        if (
          url.pathname === "/api/cloud-add/pause" &&
          options?.method === "POST"
        ) {
          expect(requestJson(options)).toEqual({
            taskId: "1985040382926712915",
          });
          return jsonResponse({ error: "服务异常" }, 500);
        }
        return undefined;
      }),
    );
    renderPage();
    await screen.findByText("下载中 0%");
    fireEvent.click(screen.getByRole("button", { name: /暂停 489155/ }));
    expect(screen.getByText("已暂停 0%")).toBeTruthy();
    await waitFor(() =>
      expect(screen.getByRole("alert").textContent).toContain(
        "暂停任务失败: 服务异常",
      ),
    );
    expect(screen.getByText("下载中 0%")).toBeTruthy();
    expect(screen.getByRole("button", { name: /暂停 489155/ })).toBeTruthy();
  });

  it("reports code 128 pause rejection with the legacy message", async () => {
    vi.stubGlobal(
      "fetch",
      baseFetch((url, options) => {
        if (url.pathname === "/api/cloud-add/tasks") {
          return jsonResponse({ list: [SNOS_334] });
        }
        if (
          url.pathname === "/api/cloud-add/pause" &&
          options?.method === "POST"
        ) {
          return jsonResponse({ code: 128, error: "128 当前状态不支持" });
        }
        return undefined;
      }),
    );
    renderPage();
    await screen.findByText("下载中 0%");
    fireEvent.click(screen.getByRole("button", { name: /暂停 489155/ }));
    await waitFor(() =>
      expect(screen.getByRole("alert").textContent).toBe(
        "该任务当前状态不支持客户端主动暂停",
      ),
    );
    expect(screen.getByText("下载中 0%")).toBeTruthy();
  });

  it("retries a failed task and rolls back when retry fails", async () => {
    let failRetry = true;
    vi.stubGlobal(
      "fetch",
      baseFetch((url, options) => {
        if (url.pathname === "/api/cloud-add/tasks") {
          return jsonResponse({ list: [FAILED_TASK] });
        }
        if (
          url.pathname === "/api/cloud-add/retry" &&
          options?.method === "POST"
        ) {
          expect(requestJson(options)).toEqual({ taskId: "t-fail" });
          if (failRetry) return jsonResponse({ error: "重试无效" }, 500);
          return jsonResponse({ success: true });
        }
        return undefined;
      }),
    );
    renderPage();
    await screen.findByText("任务失败");
    fireEvent.click(screen.getByRole("button", { name: /继续 Bad/ }));
    await waitFor(() =>
      expect(screen.getByRole("alert").textContent).toContain(
        "继续/重试任务失败: 重试无效",
      ),
    );
    expect(screen.getByText("任务失败")).toBeTruthy();
    failRetry = false;
    fireEvent.click(screen.getByRole("button", { name: /继续 Bad/ }));
    await waitFor(() =>
      expect(screen.getByRole("status").textContent).toContain(
        "已恢复下载任务",
      ),
    );
    expect(screen.getByText("下载中 0%")).toBeTruthy();
  });

  it("confirms delete with optional file deletion and restores on failure", async () => {
    let failDelete = true;
    const deletes: Record<string, unknown>[] = [];
    vi.stubGlobal(
      "fetch",
      baseFetch((url, options) => {
        if (url.pathname === "/api/cloud-add/tasks") {
          return jsonResponse({ list: [DONE_TASK] });
        }
        if (
          url.pathname === "/api/cloud-add/delete" &&
          options?.method === "POST"
        ) {
          const body = requestJson(options);
          deletes.push(body);
          if (failDelete) return jsonResponse({ error: "删除失败" }, 500);
          return jsonResponse({ success: true });
        }
        return undefined;
      }),
    );
    renderPage();
    await screen.findByText("Done-24GB.mp4");
    fireEvent.click(screen.getByRole("button", { name: /删除 Done-24GB/ }));
    const dialog = (
      await screen.findByRole("heading", {
        name: "删除离线任务",
      })
    ).closest('[role="dialog"]') as HTMLElement;
    if (!dialog) throw new Error("dialog missing");
    const checkbox = within(dialog).getByLabelText(
      "同时删除网盘已下载的对应文件",
    ) as HTMLInputElement;
    expect(checkbox.checked).toBe(false);
    fireEvent.click(within(dialog).getByRole("button", { name: "取消" }));
    expect(deletes).toHaveLength(0);
    expect(screen.getByText("Done-24GB.mp4")).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: /删除 Done-24GB/ }));
    const dialog2 = (
      await screen.findByRole("heading", {
        name: "删除离线任务",
      })
    ).closest('[role="dialog"]') as HTMLElement;
    if (!dialog2) throw new Error("dialog missing");
    fireEvent.click(
      within(dialog2).getByLabelText("同时删除网盘已下载的对应文件"),
    );
    fireEvent.click(within(dialog2).getByRole("button", { name: "确定删除" }));
    await waitFor(() =>
      expect(within(dialog2).getByRole("alert").textContent).toContain(
        "删除失败: 删除失败",
      ),
    );
    expect(screen.getAllByText("Done-24GB.mp4").length).toBeGreaterThan(0);
    expect(deletes[0]).toEqual({
      taskId: "1985040393043357799",
      deleteFile: true,
    });

    failDelete = false;
    fireEvent.click(within(dialog2).getByRole("button", { name: "确定删除" }));
    await waitFor(() =>
      expect(screen.queryAllByText("Done-24GB.mp4")).toHaveLength(0),
    );
    expect(screen.getByRole("status").textContent).toContain(
      "已成功删除离线任务及网盘文件",
    );
    expect(screen.queryByRole("heading", { name: "删除离线任务" })).toBeNull();
  });

  it("clears finished records after confirmation and restores on failure", async () => {
    let failClear = true;
    const clearBodies: Record<string, unknown>[] = [];
    vi.stubGlobal(
      "fetch",
      baseFetch((url, options) => {
        if (url.pathname === "/api/cloud-add/tasks") {
          return jsonResponse({
            list: [SNOS_334, DONE_TASK, FAILED_TASK, PARTIAL_TASK],
          });
        }
        if (
          url.pathname === "/api/cloud-add/clear-finished" &&
          options?.method === "POST"
        ) {
          clearBodies.push(requestJson(options));
          if (failClear) return jsonResponse({ error: "清理失败" }, 500);
          return jsonResponse({ cleared: 3, failed: 0 });
        }
        return undefined;
      }),
    );
    renderPage();
    await screen.findByText("Done-24GB.mp4");
    fireEvent.click(screen.getByRole("button", { name: "🧹 清理记录" }));
    const dialog = (
      await screen.findByRole("heading", {
        name: "清理已完成/失败的任务记录？",
      })
    ).closest('[role="dialog"]') as HTMLElement;
    if (!dialog) throw new Error("dialog missing");
    fireEvent.click(within(dialog).getByRole("button", { name: "取消" }));
    expect(clearBodies).toHaveLength(0);
    expect(screen.getByText("Done-24GB.mp4")).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: "🧹 清理记录" }));
    const dialog2 = (
      await screen.findByRole("heading", {
        name: "清理已完成/失败的任务记录？",
      })
    ).closest('[role="dialog"]') as HTMLElement;
    if (!dialog2) throw new Error("dialog missing");
    fireEvent.click(within(dialog2).getByRole("button", { name: "确认清理" }));
    await waitFor(() =>
      expect(within(dialog2).getByRole("alert").textContent).toContain(
        "清理失败: 清理失败",
      ),
    );
    expect(screen.getByText("Done-24GB.mp4")).toBeTruthy();
    expect(screen.getByText("Bad.mp4")).toBeTruthy();
    expect(clearBodies[0]).toEqual({});

    failClear = false;
    fireEvent.click(within(dialog2).getByRole("button", { name: "确认清理" }));
    await waitFor(() => expect(screen.queryByText("Done-24GB.mp4")).toBeNull());
    expect(screen.queryByText("Bad.mp4")).toBeNull();
    expect(screen.queryByText("Part.mp4")).toBeNull();
    expect(screen.getByText("489155.com@SNOS-334.mp4")).toBeTruthy();
    expect(screen.getByRole("status").textContent).toContain(
      "已清理 3 条任务记录",
    );
  });

  it("does not open a confirmation when there is nothing to clear", async () => {
    vi.stubGlobal(
      "fetch",
      baseFetch((url) => {
        if (url.pathname === "/api/cloud-add/tasks") {
          return jsonResponse({ list: [SNOS_334] });
        }
        return undefined;
      }),
    );
    renderPage();
    await screen.findByText("489155.com@SNOS-334.mp4");
    fireEvent.click(screen.getByRole("button", { name: "🧹 清理记录" }));
    expect(
      screen.queryByRole("heading", { name: "清理已完成/失败的任务记录？" }),
    ).toBeNull();
    expect(screen.getByRole("status").textContent).toContain(
      "没有可清理的已完成/失败记录",
    );
  });
});
