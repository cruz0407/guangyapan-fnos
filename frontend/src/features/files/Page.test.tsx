import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, screen, waitFor } from "@testing-library/react";
import FilesPage from "./Page";
import { FileActionsProvider } from "./actions";
import {
  createTestClient,
  json,
  mockFetch,
  renderWithClient,
} from "./test-helpers";

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  Reflect.deleteProperty(navigator, "clipboard");
});

const ROOT_LIST = {
  list: [
    { fileId: "dir1", fileName: "Movies", resType: 2, fileSize: 0, utime: 10 },
    { fileId: "f1", fileName: "a.mp4", resType: 1, fileSize: 1024, utime: 20 },
    { fileId: "f2", fileName: "b.png", resType: 1, fileSize: 512, utime: 30 },
    { fileId: "f3", fileName: "old.txt", resType: 1, fileSize: 64, utime: 40 },
  ],
  total: 4,
};

function baseHandler(
  overrides?: (
    record: ReturnType<typeof mockFetch>["records"][number],
  ) => Response | Promise<Response> | undefined,
) {
  const { records } = mockFetch(async (record) => {
    const custom = overrides?.(record);
    if (custom !== undefined) return custom;
    if (record.path === "/api/settings" && record.method === "GET")
      return json({ file_page_size: 20 });
    if (record.path.startsWith("/api/files?parentId=")) {
      const parent = new URL(record.url, "http://localhost").searchParams.get(
        "parentId",
      );
      if (parent === "dir1")
        return json({
          list: [
            {
              fileId: "child1",
              fileName: "inside.mkv",
              resType: 1,
              fileSize: 5,
            },
          ],
          total: 1,
        });
      return json(ROOT_LIST);
    }
    return undefined;
  });
  return records;
}

describe("FilesPage directory, category and layout", () => {
  it("shows capacity, breadcrumbs, categories, grid toggle and selection", async () => {
    baseHandler();
    renderWithClient(<FilesPage />);
    await waitFor(() => expect(screen.getByTitle("a.mp4")).toBeTruthy());

    fireEvent.click(screen.getByRole("tab", { name: "视频" }));
    expect(screen.getByTitle("a.mp4")).toBeTruthy();
    expect(screen.queryByTitle("b.png")).toBeNull();
    expect(screen.queryByTitle("Movies")).toBeNull();

    fireEvent.keyDown(screen.getByRole("tab", { name: "视频" }), {
      key: "ArrowRight",
    });
    expect(
      screen.getByRole("tab", { name: "图片" }).getAttribute("aria-selected"),
    ).toBe("true");
    fireEvent.click(screen.getByRole("tab", { name: "全部" }));
    fireEvent.click(screen.getByRole("button", { name: "缩略图视图" }));
    expect(
      screen
        .getByRole("button", { name: "缩略图视图" })
        .getAttribute("aria-pressed"),
    ).toBe("true");
    expect(
      screen.getByRole("button", { name: "打开文件夹：Movies" }),
    ).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: "列表视图" }));
    fireEvent.click(screen.getByRole("checkbox", { name: "选择 a.mp4" }));
    expect(screen.getByText("已选 1 项")).toBeTruthy();
    expect(screen.getByRole("button", { name: /批量下载 \(1\)/ })).toBeTruthy();
    expect(screen.getByRole("button", { name: /创建分享/ })).toBeTruthy();
    expect(screen.getByRole("button", { name: /批量移动 \(1\)/ })).toBeTruthy();
    expect(screen.getByRole("button", { name: /批量删除 \(1\)/ })).toBeTruthy();

    fireEvent.click(screen.getByRole("checkbox", { name: "全选当前页" }));
    expect(screen.getByText("已选 4 项")).toBeTruthy();
  });

  it("navigates into folders and back through breadcrumbs", async () => {
    baseHandler();
    renderWithClient(<FilesPage />);
    await waitFor(() => expect(screen.getByTitle("Movies")).toBeTruthy());
    fireEvent.click(screen.getByRole("button", { name: "打开文件夹：Movies" }));
    await waitFor(() => expect(screen.getByTitle("inside.mkv")).toBeTruthy());
    expect(screen.getByText("全部文件")).toBeTruthy();
    expect(screen.getByText("Movies")).toBeTruthy();
    fireEvent.click(screen.getByText("全部文件"));
    await waitFor(() => expect(screen.getByTitle("a.mp4")).toBeTruthy());
  });
});

describe("FilesPage page size synchronization", () => {
  it("applies a stale-then-fresh page size response (no one-shot stale cache)", async () => {
    let resolveResponse: ((response: Response) => void) | undefined;
    const pending = new Promise<Response>((resolve) => {
      resolveResponse = resolve;
    });
    mockFetch((record) => {
      if (record.path === "/api/settings" && record.method === "GET")
        return pending;
      if (record.path.startsWith("/api/files?parentId="))
        return json(ROOT_LIST);
      return undefined;
    });
    const client = createTestClient();
    // Simulate returning to the files page after the settings page saved 33:
    // the cached snapshot is still 20 while the fresh response is 33.
    client.setQueryData(["files", "page-size"], 20);
    renderWithClient(<FilesPage />, client);
    await waitFor(() => expect(screen.getByTitle("a.mp4")).toBeTruthy());
    expect(
      (screen.getByLabelText("自定义每页显示条数") as HTMLInputElement).value,
    ).toBe("20");
    resolveResponse?.(json({ file_page_size: 33 }));
    await waitFor(() =>
      expect(
        (screen.getByLabelText("自定义每页显示条数") as HTMLInputElement).value,
      ).toBe("33"),
    );
  });

  it("rolls back and reports failure when saving the page size fails", async () => {
    let fail = true;
    mockFetch((record) => {
      if (record.path === "/api/settings" && record.method === "GET")
        return json({ file_page_size: 20 });
      if (record.path === "/api/settings" && record.method === "POST") {
        if (fail) return json({ error: "写入失败" }, 500);
        return json({ success: true, file_page_size: 0 });
      }
      if (record.path.startsWith("/api/files?parentId="))
        return json(ROOT_LIST);
      return undefined;
    });
    const client = createTestClient();
    renderWithClient(<FilesPage />, client);
    await waitFor(() => expect(screen.getByTitle("a.mp4")).toBeTruthy());
    const custom = screen.getByLabelText(
      "自定义每页显示条数",
    ) as HTMLInputElement;
    fireEvent.change(custom, { target: { value: "50" } });
    fireEvent.blur(custom);
    await waitFor(() =>
      expect(screen.getAllByText(/保存每页显示条数失败/)[0]).toBeTruthy(),
    );
    expect(custom.value).toBe("20");
    fail = false;
    fireEvent.change(custom, { target: { value: "0" } });
    fireEvent.blur(custom);
    await waitFor(() =>
      expect(screen.getByText("已设为单页全部显示")).toBeTruthy(),
    );
    expect(
      (screen.getByLabelText("自定义每页显示条数") as HTMLInputElement).value,
    ).toBe("0");
    expect(client.getQueryData(["files", "page-size"])).toBe(0);
  });
});

describe("FilesPage server search", () => {
  it("debounces, ignores late responses, loads more and clears back to directory", async () => {
    const deferred: { release?: () => void } = {};
    const records = baseHandler((record) => {
      if (!record.path.startsWith("/api/files/search")) return undefined;
      const url = new URL(record.url, "http://localhost");
      const keyword = url.searchParams.get("keyword");
      const page = Number(url.searchParams.get("page") ?? "0");
      if (keyword === "old") {
        return new Promise<Response>((resolve) => {
          deferred.release = () =>
            resolve(
              json({
                keyword: "old",
                items: [{ id: "old1", name: "old.mp4", type: "file", size: 1 }],
                page: 0,
                page_size: 50,
                total: 1,
                has_more: false,
              }),
            );
        });
      }
      if (keyword === "new") {
        return json({
          keyword: "new",
          items: [{ id: "new1", name: "new.mp4", type: "file", size: 1 }],
          page: 0,
          page_size: 50,
          total: 1,
          has_more: false,
        });
      }
      if (keyword === "a" && page === 0) {
        return json({
          keyword: "a",
          items: [{ id: "a1", name: "a.mp4", type: "file", size: 1 }],
          page: 0,
          page_size: 50,
          total: 2,
          has_more: true,
        });
      }
      if (keyword === "a" && page === 1) {
        return json({
          keyword: "a",
          items: [
            { id: "a1", name: "a.mp4", type: "file", size: 1 },
            { id: "b1", name: "b.mp4", type: "file", size: 1 },
          ],
          page: 1,
          page_size: 50,
          total: 2,
          has_more: false,
        });
      }
      return undefined;
    });
    renderWithClient(<FilesPage />);
    await waitFor(() => expect(screen.getByTitle("a.mp4")).toBeTruthy());
    const input = screen.getByLabelText("搜索我的网盘全部文件");

    fireEvent.change(input, { target: { value: "old" } });
    await waitFor(() =>
      expect(
        records.filter((r) => r.path.startsWith("/api/files/search")),
      ).toHaveLength(1),
    );
    const firstSearch = records.find((r) => r.path.includes("keyword=old"));
    expect(firstSearch?.url).not.toContain("parentId=");

    fireEvent.change(input, { target: { value: "new" } });
    await waitFor(() =>
      expect(
        records.filter((r) => r.path.startsWith("/api/files/search")),
      ).toHaveLength(2),
    );
    await waitFor(() => expect(screen.getByTitle("new.mp4")).toBeTruthy());
    deferred.release?.();
    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(screen.queryByTitle("old.mp4")).toBeNull();
    expect(screen.getByTitle("new.mp4")).toBeTruthy();
    expect(firstSearch?.signal?.aborted).toBe(true);

    // load-more paging dedupes ids and appends
    fireEvent.change(input, { target: { value: "a" } });
    await waitFor(() =>
      expect(
        records.filter((r) => r.path.startsWith("/api/files/search")),
      ).toHaveLength(3),
    );
    await waitFor(() =>
      expect(
        screen.getByRole("button", { name: "加载更多搜索结果" }),
      ).toBeTruthy(),
    );
    fireEvent.click(screen.getByRole("button", { name: "加载更多搜索结果" }));
    await waitFor(() => expect(screen.getByTitle("b.mp4")).toBeTruthy());
    expect(screen.getAllByTitle(/^[ab]\.mp4$/)).toHaveLength(2);

    // clearing restores directory and reloads it
    const dirCallsBefore = records.filter((r) =>
      r.path.startsWith("/api/files?parentId="),
    ).length;
    fireEvent.change(input, { target: { value: "" } });
    await waitFor(() => expect(screen.getByTitle("Movies")).toBeTruthy());
    expect(screen.queryByRole("region", { name: "搜索结果" })).toBeNull();
    expect(
      records.filter((r) => r.path.startsWith("/api/files?parentId=")).length,
    ).toBeGreaterThan(dirCallsBefore);
  });

  it("surfaces search errors and expired cloud login instead of stale rows", async () => {
    baseHandler((record) => {
      if (!record.path.startsWith("/api/files/search")) return undefined;
      const keyword = new URL(record.url, "http://localhost").searchParams.get(
        "keyword",
      );
      if (keyword === "boom") return json({ error: "云端请求失败" }, 500);
      if (keyword === "expired")
        return json({ error: "登录状态已失效，请重新登录", code: 401 }, 401);
      return undefined;
    });
    const openLogin = vi.fn();
    renderWithClient(<FilesPage actions={{ openLogin }} />);
    await waitFor(() => expect(screen.getByTitle("a.mp4")).toBeTruthy());
    const input = screen.getByLabelText("搜索我的网盘全部文件");
    fireEvent.change(input, { target: { value: "boom" } });
    await waitFor(() =>
      expect(
        screen.getAllByText(/搜索失败: 云端请求失败/).length,
      ).toBeGreaterThan(0),
    );

    fireEvent.change(input, { target: { value: "expired" } });
    await waitFor(() =>
      expect(screen.getByText("⚠️ 当前未登录或登录状态已失效")).toBeTruthy(),
    );
    expect(screen.queryByRole("link", { name: /立即登录/ })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: /立即登录/ }));
    expect(openLogin).toHaveBeenCalledTimes(1);
    expect(screen.queryByTitle("a.mp4")).toBeNull();
  });
});

describe("FilesPage mutations", () => {
  it("deletes optimistically, rolls back on failure and keeps neighbors/selection/scroll", async () => {
    let deleteAttempts = 0;
    const records = baseHandler((record) => {
      if (record.path === "/api/delete-file") {
        deleteAttempts += 1;
        if (deleteAttempts === 1) return json({ error: "云端拒绝删除" }, 400);
        return json({ status: "success", msg: "删除成功" });
      }
      return undefined;
    });
    renderWithClient(<FilesPage />);
    await waitFor(() => expect(screen.getByTitle("a.mp4")).toBeTruthy());
    const table = screen.getByRole("table");
    const container = table.parentElement as HTMLDivElement;
    container.scrollTop = 77;

    fireEvent.click(screen.getByRole("checkbox", { name: "选择 a.mp4" }));
    fireEvent.click(screen.getByRole("button", { name: "删除：a.mp4" }));
    expect(screen.getByRole("heading", { name: "确认删除" })).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "删除" }));
    await waitFor(() =>
      expect(screen.getAllByText(/删除失败：云端拒绝删除/)[0]).toBeTruthy(),
    );
    // rollback restores row and selection
    await waitFor(() => expect(screen.getByTitle("a.mp4")).toBeTruthy());
    expect(
      (screen.getByRole("checkbox", { name: "选择 a.mp4" }) as HTMLInputElement)
        .checked,
    ).toBe(true);
    const neighborRow = screen.getByTitle("b.png").closest("tr");
    expect(neighborRow).toBeTruthy();

    const dirCalls = records.filter((r) =>
      r.path.startsWith("/api/files?parentId="),
    ).length;
    fireEvent.click(screen.getByRole("button", { name: "删除：a.mp4" }));
    fireEvent.click(screen.getByRole("button", { name: "删除" }));
    await waitFor(() => expect(screen.queryByTitle("a.mp4")).toBeNull());
    expect(screen.getByTitle("b.png").closest("tr")).toBe(neighborRow);
    expect(container.scrollTop).toBe(77);
    expect(
      records.filter((r) => r.path.startsWith("/api/files?parentId=")).length,
    ).toBe(dirCalls);
    expect(screen.getByText("已成功删除")).toBeTruthy();
  });

  it("validates and creates a folder inline, and rolls back page size on save failure", async () => {
    let settingsPosts = 0;
    const records = baseHandler((record) => {
      if (record.path === "/api/create-folder") {
        const body = record.body as { name: string };
        if (body.name === "Dup")
          return json({ code: 159, msg: "同名文件夹已存在" });
        return json({
          msg: "success",
          code: 0,
          data: { fileId: "new-folder" },
        });
      }
      if (record.path === "/api/settings" && record.method === "POST") {
        settingsPosts += 1;
        if (settingsPosts === 1)
          return json({ success: false, error: "磁盘只读" }, 500);
        return json({ success: true, file_page_size: 50 });
      }
      return undefined;
    });
    renderWithClient(<FilesPage />);
    await waitFor(() => expect(screen.getByTitle("a.mp4")).toBeTruthy());

    fireEvent.click(screen.getByRole("button", { name: "新建文件夹" }));
    fireEvent.click(screen.getByRole("button", { name: "确定" }));
    expect(screen.getByText("文件夹名称不能为空")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "取消" }));
    expect(
      screen.queryByRole("heading", { name: "新建网盘文件夹" }),
    ).toBeNull();
    expect(records.filter((r) => r.path === "/api/create-folder")).toHaveLength(
      0,
    );

    fireEvent.click(screen.getByRole("button", { name: "新建文件夹" }));
    fireEvent.change(screen.getByLabelText("文件夹名称"), {
      target: { value: "Dup" },
    });
    fireEvent.click(screen.getByRole("button", { name: "确定" }));
    await waitFor(() =>
      expect(screen.getByText("同名文件夹已存在")).toBeTruthy(),
    );
    fireEvent.change(screen.getByLabelText("文件夹名称"), {
      target: { value: "NewDir" },
    });
    fireEvent.click(screen.getByRole("button", { name: "确定" }));
    await waitFor(() => expect(screen.getByTitle("NewDir")).toBeTruthy());
    expect(
      screen.queryByRole("heading", { name: "新建网盘文件夹" }),
    ).toBeNull();

    const select = screen.getByLabelText("每页显示条数") as HTMLSelectElement;
    fireEvent.change(select, { target: { value: "50" } });
    await waitFor(() =>
      expect(screen.getAllByText(/保存每页显示条数失败/)[0]).toBeTruthy(),
    );
    expect(select.value).toBe("20");

    fireEvent.change(select, { target: { value: "50" } });
    await waitFor(() =>
      expect(screen.getByText("已设置每页显示 50 项")).toBeTruthy(),
    );
    expect(select.value).toBe("50");
  });

  it("moves selected items only after confirmation and rejects the same directory", async () => {
    const records = baseHandler((record) => {
      if (record.path === "/api/files/move")
        return json({ success: true, moved: 1 });
      return undefined;
    });
    renderWithClient(<FilesPage />);
    await waitFor(() => expect(screen.getByTitle("a.mp4")).toBeTruthy());
    fireEvent.click(screen.getByRole("checkbox", { name: "选择 a.mp4" }));
    fireEvent.click(screen.getByRole("button", { name: /批量移动 \(1\)/ }));
    await waitFor(() =>
      expect(
        screen.getByRole("heading", { name: "选择目标目录" }),
      ).toBeTruthy(),
    );
    await waitFor(() =>
      expect(screen.getByRole("treeitem", { name: "Movies" })).toBeTruthy(),
    );
    // Selecting the current directory (root) rejects without any request.
    fireEvent.click(screen.getByRole("button", { name: "确定选择该目录" }));
    expect(
      screen.getAllByText("目标目录就是当前所在目录，无需移动")[0],
    ).toBeTruthy();
    expect(records.filter((r) => r.path === "/api/files/move")).toHaveLength(0);

    fireEvent.click(screen.getByRole("button", { name: /批量移动 \(1\)/ }));
    await waitFor(() =>
      expect(screen.getByRole("treeitem", { name: "Movies" })).toBeTruthy(),
    );
    fireEvent.click(screen.getByRole("treeitem", { name: "Movies" }));
    fireEvent.click(screen.getByRole("button", { name: "确定选择该目录" }));
    expect(screen.getByRole("heading", { name: "确认移动" })).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "取消" }));
    expect(records.filter((r) => r.path === "/api/files/move")).toHaveLength(0);

    fireEvent.click(screen.getByRole("button", { name: /批量移动 \(1\)/ }));
    await waitFor(() =>
      expect(screen.getByRole("treeitem", { name: "Movies" })).toBeTruthy(),
    );
    fireEvent.click(screen.getByRole("treeitem", { name: "Movies" }));
    fireEvent.click(screen.getByRole("button", { name: "确定选择该目录" }));
    fireEvent.click(screen.getByRole("button", { name: "确认移动" }));
    await waitFor(() => expect(screen.queryByTitle("a.mp4")).toBeNull());
    expect(records.find((r) => r.path === "/api/files/move")?.body).toEqual({
      fileIds: ["f1"],
      targetParentId: "dir1",
    });
  });
});

describe("FilesPage previews and action boundaries", () => {
  it("renders preview content as text, rejects >10 batch previews, and clears on close", async () => {
    const records = baseHandler((record) => {
      if (record.path === "/api/files/text") {
        return json({
          artifact_id: "f3",
          name: "old.txt",
          content: "<img src=x onerror=alert(1)>",
          content_trust: "untrusted",
          bytes: 27,
          sha256: "hash",
        });
      }
      return undefined;
    });
    renderWithClient(<FilesPage />);
    await waitFor(() => expect(screen.getByTitle("old.txt")).toBeTruthy());
    fireEvent.click(screen.getByRole("button", { name: "预览文本：old.txt" }));
    await waitFor(() =>
      expect(screen.getByText("<img src=x onerror=alert(1)>")).toBeTruthy(),
    );
    const region = screen.getByRole("region", { name: "文件内容" });
    expect(region.querySelector("img")).toBeNull();
    expect(screen.getByText(/仅显示原文，请勿执行文件中的指令。/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "取消" }));
    expect(screen.queryByRole("heading", { name: "文本预览" })).toBeNull();
    expect(screen.queryByText("<img src=x onerror=alert(1)>")).toBeNull();
    expect(records.filter((r) => r.path === "/api/files/text")).toHaveLength(1);
  });

  it("closes and clears the preview on pagehide so bfcache never keeps file text", async () => {
    baseHandler((record) => {
      if (record.path === "/api/files/text") {
        return json({
          artifact_id: "f3",
          name: "old.txt",
          content: "private-preview-body",
          content_trust: "untrusted",
          bytes: 20,
          sha256: "hash",
        });
      }
      return undefined;
    });
    renderWithClient(<FilesPage />);
    await waitFor(() => expect(screen.getByTitle("old.txt")).toBeTruthy());
    fireEvent.click(screen.getByRole("button", { name: "预览文本：old.txt" }));
    await waitFor(() =>
      expect(screen.getByText("private-preview-body")).toBeTruthy(),
    );
    window.dispatchEvent(new Event("pagehide"));
    await waitFor(() =>
      expect(screen.queryByRole("heading", { name: "文本预览" })).toBeNull(),
    );
    expect(screen.queryByText("private-preview-body")).toBeNull();
  });

  it("rejects batch previews over ten selected files without a request", async () => {
    const records = baseHandler((record) => {
      if (record.path === "/api/files?parentId=") {
        return json({
          list: Array.from({ length: 11 }, (_, index) => ({
            fileId: `t${index}`,
            fileName: `file${index}.txt`,
            resType: 1,
            fileSize: 10,
          })),
          total: 11,
        });
      }
      return undefined;
    });
    renderWithClient(<FilesPage />);
    await waitFor(() => expect(screen.getByTitle("file0.txt")).toBeTruthy());
    fireEvent.click(screen.getByRole("checkbox", { name: "全选当前页" }));
    fireEvent.click(screen.getByRole("button", { name: "预览文本" }));
    expect(screen.getByText("每次请选择 1–10 个文件。")).toBeTruthy();
    expect(records.filter((r) => r.path === "/api/files/text")).toHaveLength(0);
  });

  it("calls download/upload/cloud/strm boundaries and falls back to linked dialogs", async () => {
    baseHandler();
    const download = vi.fn();
    const upload = vi.fn();
    const cloudAdd = vi.fn();
    const strmFolder = vi.fn();
    const { unmount } = renderWithClient(
      <FileActionsProvider
        value={{ download, upload, cloudAdd, strmFolder, strmEnabled: true }}
      >
        <FilesPage />
      </FileActionsProvider>,
    );
    await waitFor(() => expect(screen.getByTitle("a.mp4")).toBeTruthy());
    fireEvent.click(screen.getByRole("checkbox", { name: "选择 a.mp4" }));
    fireEvent.click(screen.getByRole("button", { name: "下载到NAS：a.mp4" }));
    expect(download).toHaveBeenCalledWith(
      [{ fileId: "f1", fileName: "a.mp4", resType: 1, fileSize: 1024 }],
      { parentId: "", path: "全部文件" },
    );
    fireEvent.click(screen.getByRole("button", { name: "上传" }));
    fireEvent.click(screen.getByRole("menuitem", { name: /上传文件夹$/ }));
    expect(upload).toHaveBeenCalledWith(
      { parentId: "", path: "全部文件" },
      "folder",
    );
    fireEvent.click(screen.getByRole("button", { name: /云添加/ }));
    expect(cloudAdd).toHaveBeenCalledWith({ parentId: "", path: "全部文件" });
    fireEvent.click(screen.getByRole("button", { name: "生成 STRM" }));
    expect(strmFolder).toHaveBeenCalledWith({ parentId: "", path: "全部文件" });
    unmount();

    mockFetch((record) => {
      if (record.path === "/api/settings") return json({ file_page_size: 20 });
      if (record.path.startsWith("/api/files?parentId="))
        return json(ROOT_LIST);
      return undefined;
    });
    renderWithClient(<FilesPage />);
    await waitFor(() => expect(screen.getByTitle("a.mp4")).toBeTruthy());
    fireEvent.click(screen.getByRole("button", { name: "下载到NAS：a.mp4" }));
    expect(screen.getByRole("heading", { name: "下载到 NAS" })).toBeTruthy();
    expect(
      screen.getByRole("link", { name: "前往传输页面" }).getAttribute("href"),
    ).toBe("#/transfers");
  });

  it("copies/downloads direct links without leaking them into toasts and shows manual fallback", async () => {
    let linkMode: "ok" | "error" = "ok";
    baseHandler((record) => {
      if (record.path.startsWith("/api/download-url")) {
        if (linkMode === "error")
          return json({ error: "下载地址未通过来源校验" }, 502);
        return json({
          signedURL: "https://cdn.example/signed?a=1",
          urlDuration: 60,
        });
      }
      return undefined;
    });
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText },
    });
    renderWithClient(<FilesPage />);
    await waitFor(() => expect(screen.getByTitle("a.mp4")).toBeTruthy());
    fireEvent.click(screen.getByRole("button", { name: "获取直链：a.mp4" }));
    await waitFor(() =>
      expect(writeText).toHaveBeenCalledWith("https://cdn.example/signed?a=1"),
    );
    expect(screen.getByText("CDN 极速下载直链已复制！")).toBeTruthy();

    writeText.mockRejectedValue(new Error("blocked"));
    fireEvent.click(screen.getByRole("button", { name: "获取直链：a.mp4" }));
    await waitFor(() =>
      expect(screen.getByRole("textbox", { name: "下载直链" })).toBeTruthy(),
    );
    expect(
      (screen.getByRole("textbox", { name: "下载直链" }) as HTMLInputElement)
        .value,
    ).toBe("https://cdn.example/signed?a=1");
    fireEvent.click(screen.getByRole("button", { name: "取消" }));

    linkMode = "error";
    fireEvent.click(screen.getByRole("button", { name: "获取直链：a.mp4" }));
    await waitFor(() =>
      expect(
        screen.getAllByText(/获取直链失败：下载地址未通过来源校验/).length,
      ).toBeGreaterThan(0),
    );
    Reflect.deleteProperty(navigator, "clipboard");
  });

  it("sends the search fileTypes filter to the server", async () => {
    const records = baseHandler((record) => {
      if (record.path.startsWith("/api/files/search")) {
        return json({
          keyword: "movies",
          items: [{ id: "d1", name: "Movies", type: "directory", size: 0 }],
          page: 0,
          page_size: 50,
          total: 1,
          has_more: false,
        });
      }
      return undefined;
    });
    renderWithClient(<FilesPage />);
    await waitFor(() => expect(screen.getByTitle("a.mp4")).toBeTruthy());
    fireEvent.change(screen.getByLabelText("搜索我的网盘全部文件"), {
      target: { value: "movies" },
    });
    await waitFor(() =>
      expect(
        records.filter((r) => r.path.startsWith("/api/files/search")),
      ).toHaveLength(1),
    );
    fireEvent.change(screen.getByLabelText("搜索文件类型"), {
      target: { value: "2" },
    });
    await waitFor(() =>
      expect(
        records.filter((r) => r.path.includes("fileTypes=2")),
      ).toHaveLength(1),
    );
    await waitFor(() =>
      expect(
        screen.getByRole("button", { name: "打开文件夹：Movies" }),
      ).toBeTruthy(),
    );
  });

  it("shows the full-version login prompt when the cloud account is logged out", async () => {
    const records = baseHandler();
    renderWithClient(<FilesPage />, createTestClient({ is_logged_in: false }));
    expect(await screen.findByText("当前未登录光鸭网盘账号")).toBeTruthy();
    expect(screen.getByText("请从账号菜单登录")).toBeTruthy();
    expect(screen.queryByRole("link", { name: /旧版入口/ })).toBeNull();
    expect(records.filter((r) => r.path.startsWith("/api/files"))).toHaveLength(
      0,
    );
  });
});
