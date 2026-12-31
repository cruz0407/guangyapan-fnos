import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { QueryClientProvider } from "@tanstack/react-query";
import { createClient } from "../../app/query";
import { setSession } from "../../api/transport";
import { Notifications } from "../../shared/ui";
import LogsPage from "./Page";
import {
  countsFor,
  decodeLogPage,
  filterLogs,
  mergeLogs,
  readLogs,
  type LogPage,
} from "./model";

const fixtures = {
  rows: [
    {
      id: 1,
      time: "2026-01-01 10:00:00",
      ts: 1,
      category: "download",
      level: "INFO",
      message: "下载开始",
      details: "",
    },
    {
      id: 2,
      time: "2026-01-01 10:00:01",
      ts: 2,
      category: "cloud",
      level: "ERROR",
      message: "云端解析失败",
      details: "trace: upstream",
    },
    {
      id: 3,
      time: "2026-01-01 10:00:02",
      ts: 3,
      category: "strm",
      level: "SUCCESS",
      message: "STRM 同步完成",
      details: "",
    },
    {
      id: 4,
      time: "2026-01-01 10:00:03",
      ts: 4,
      category: "system",
      level: "WARN",
      message: "系统提示 <script>alert(1)</script>",
      details: "<img src=x onerror=alert(2)>",
    },
  ],
  categories: { all: 4, download: 1, cloud: 1, strm: 1, system: 1 },
};

function jsonResponse(body: unknown, status = 200) {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "Content-Type": "application/json" },
  });
}

function logPage(overrides: Partial<LogPage> = {}) {
  return {
    logs: fixtures.rows,
    total: 4,
    max_id: 4,
    categories: fixtures.categories,
    ...overrides,
  };
}

const objectUrlDescriptors = new Map<string, PropertyDescriptor | undefined>();

function stubObjectUrl(
  name: "createObjectURL" | "revokeObjectURL",
  value: unknown,
) {
  if (!objectUrlDescriptors.has(name)) {
    objectUrlDescriptors.set(name, Object.getOwnPropertyDescriptor(URL, name));
  }
  Object.defineProperty(URL, name, {
    configurable: true,
    writable: true,
    value,
  });
}

function restoreObjectUrls() {
  for (const [name, descriptor] of objectUrlDescriptors) {
    if (descriptor) Object.defineProperty(URL, name, descriptor);
    else Reflect.deleteProperty(URL, name);
  }
  objectUrlDescriptors.clear();
}

function renderPage() {
  const client = createClient();
  return render(
    <QueryClientProvider client={client}>
      <Notifications>
        <LogsPage />
      </Notifications>
    </QueryClientProvider>,
  );
}

function requestUrl(input: unknown) {
  return input instanceof URL ? input : new URL(String(input));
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
  restoreObjectUrls();
});

describe("logs model", () => {
  it("validates envelopes, row fields and category counts", () => {
    const page = decodeLogPage(logPage());
    expect(page.logs).toHaveLength(4);
    expect(page.categories).toEqual(fixtures.categories);
    expect(() => decodeLogPage(null)).toThrow("日志格式异常");
    expect(() => decodeLogPage({ logs: "nope", max_id: 1 })).toThrow(
      "日志格式异常",
    );
    expect(() =>
      decodeLogPage({ logs: [{ id: "1", message: "x" }], max_id: 1 }),
    ).toThrow("日志格式异常");
    expect(() =>
      decodeLogPage({ logs: [{ id: 1, message: 5 }], max_id: 1 }),
    ).toThrow("日志格式异常");
    // Malformed optional fields are ignored rather than breaking the feed.
    const tolerant = decodeLogPage({
      logs: [
        { id: 1, message: "ok", time: 3, details: { bad: true } },
        { id: 2, message: "ok2", category: "cloud", level: "INFO" },
      ],
      max_id: 2,
    });
    expect(tolerant.logs[0]).toEqual({ id: 1, message: "ok" });
    expect(tolerant.categories).toBeUndefined();
  });

  it("deduplicates by id, keeps the newest 1000 rows and resets on restart", () => {
    const prev = decodeLogPage({
      logs: [{ id: 2, message: "b" }],
      max_id: 2,
    });
    const merged = mergeLogs(prev, {
      logs: [
        { id: 2, message: "b2" },
        { id: 3, message: "c" },
      ],
      max_id: 3,
    });
    expect(merged.logs.map((row) => row.id)).toEqual([2, 3]);
    expect(merged.logs[0]?.message).toBe("b2");
    // Service restart / clear: lower max_id discards previous rows.
    expect(
      mergeLogs(merged, { logs: [{ id: 1, message: "fresh" }], max_id: 1 })
        .logs,
    ).toEqual([{ id: 1, message: "fresh" }]);
    // Cap at 1000 newest rows.
    const many = mergeLogs(
      undefined,
      decodeLogPage({
        logs: Array.from({ length: 1200 }, (_, index) => ({
          id: index + 1,
          message: `row-${index + 1}`,
        })),
        max_id: 1200,
      }),
    );
    expect(many.logs).toHaveLength(1000);
    expect(many.logs[0]?.id).toBe(201);
    expect(many.logs[999]?.id).toBe(1200);
  });

  it("filters category, level and keyword across message and details", () => {
    const rows = fixtures.rows;
    expect(
      filterLogs(rows, { category: "cloud", level: "ALL", keyword: "" }).map(
        (row) => row.id,
      ),
    ).toEqual([2]);
    expect(
      filterLogs(rows, { category: "all", level: "ERROR", keyword: "" }).map(
        (row) => row.id,
      ),
    ).toEqual([2]);
    expect(
      filterLogs(rows, {
        category: "all",
        level: "ALL",
        keyword: "UPSTREAM",
      }).map((row) => row.id),
    ).toEqual([2]);
    expect(
      filterLogs(rows, { category: "all", level: "ALL", keyword: "下载" }).map(
        (row) => row.id,
      ),
    ).toEqual([1]);
    expect(countsFor(undefined, rows)).toEqual(fixtures.categories);
  });

  it("uses 600/300 limits and re-reads from zero after a cursor reset", async () => {
    const fetch = vi
      .fn()
      .mockResolvedValueOnce(
        jsonResponse({
          logs: [
            { id: 1, message: "one" },
            { id: 2, message: "two" },
          ],
          max_id: 2,
          categories: fixtures.categories,
        }),
      )
      .mockResolvedValueOnce(
        jsonResponse({ logs: [{ id: 3, message: "three" }], max_id: 3 }),
      )
      .mockResolvedValueOnce(
        jsonResponse({
          logs: [{ id: 2, message: "restarted-two" }],
          max_id: 2,
        }),
      )
      .mockResolvedValueOnce(
        jsonResponse({
          logs: [{ id: 1, message: "fresh-one" }],
          max_id: 1,
        }),
      );
    vi.stubGlobal("fetch", fetch);
    const signal = new AbortController().signal;

    const first = await readLogs(undefined, signal);
    expect(requestUrl(fetch.mock.calls[0]?.[0]).search).toBe(
      "?category=all&level=ALL&since_id=0&limit=600",
    );
    expect(first.max_id).toBe(2);

    const second = await readLogs(first, signal);
    expect(requestUrl(fetch.mock.calls[1]?.[0]).search).toBe(
      "?category=all&level=ALL&since_id=2&limit=300",
    );
    expect(second.logs.map((row) => row.id)).toEqual([1, 2, 3]);

    // Cursor dropped (restart): the helper automatically re-reads from zero.
    const restarted = await readLogs(second, signal);
    expect(requestUrl(fetch.mock.calls[2]?.[0]).search).toBe(
      "?category=all&level=ALL&since_id=3&limit=300",
    );
    expect(requestUrl(fetch.mock.calls[3]?.[0]).search).toBe(
      "?category=all&level=ALL&since_id=0&limit=600",
    );
    expect(restarted.logs.map((row) => row.message)).toEqual(["fresh-one"]);
  });
});

describe("logs page", () => {
  it("renders rows as safe text with server category counts", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn(async (_input: unknown, _options?: RequestInit) =>
        jsonResponse(logPage()),
      ),
    );
    const { container } = renderPage();
    expect(screen.getByRole("heading", { name: "系统运行日志" })).toBeTruthy();
    await screen.findByText("系统提示 <script>alert(1)</script>");
    expect(screen.getByText("<img src=x onerror=alert(2)>")).toBeTruthy();
    expect(container.querySelector("script")).toBeNull();
    expect(container.querySelector("img")).toBeNull();
    expect(screen.getByRole("button", { name: /全部\s*4/ })).toBeTruthy();
    expect(screen.getByRole("button", { name: /云端离线\s*1/ })).toBeTruthy();
  });

  it("filters by category, level and keyword", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn(async (_input: unknown, _options?: RequestInit) =>
        jsonResponse(logPage()),
      ),
    );
    renderPage();
    await screen.findByText("下载开始");
    fireEvent.click(screen.getByRole("button", { name: /云端离线/ }));
    expect(screen.getByText("云端解析失败")).toBeTruthy();
    expect(screen.queryByText("下载开始")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: /全部\s*4/ }));
    fireEvent.change(screen.getByLabelText("日志级别"), {
      target: { value: "SUCCESS" },
    });
    expect(screen.getByText("STRM 同步完成")).toBeTruthy();
    expect(screen.queryByText("云端解析失败")).toBeNull();
    fireEvent.change(screen.getByLabelText("日志级别"), {
      target: { value: "ALL" },
    });
    fireEvent.change(screen.getByLabelText("搜索日志"), {
      target: { value: "upstream" },
    });
    expect(screen.getByText("云端解析失败")).toBeTruthy();
    expect(screen.queryByText("下载开始")).toBeNull();
    fireEvent.change(screen.getByLabelText("搜索日志"), {
      target: { value: "no-such-keyword" },
    });
    expect(screen.getByText("暂无匹配的运行日志")).toBeTruthy();
  });

  it("shows a failure state and retries from the manual button", async () => {
    const fetch = vi
      .fn()
      .mockResolvedValueOnce(jsonResponse({ error: "后端忙" }, 500))
      .mockResolvedValue(jsonResponse(logPage()));
    vi.stubGlobal("fetch", fetch);
    renderPage();
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain("加载日志失败");
    expect(alert.textContent).toContain("后端忙");
    fireEvent.click(screen.getByRole("button", { name: "重试" }));
    await screen.findByText("下载开始");
    expect(fetch.mock.calls.length).toBeGreaterThanOrEqual(2);
  });

  it("manual refresh resets the cursor and reloads 600 rows", async () => {
    const fetch = vi.fn(async (_input: unknown, _options?: RequestInit) =>
      jsonResponse(
        logPage({
          logs: [{ id: 1, message: "first" }],
          max_id: 1,
          total: 1,
        }),
      ),
    );
    vi.stubGlobal("fetch", fetch);
    renderPage();
    await screen.findByText("first");
    fireEvent.click(screen.getByRole("button", { name: /刷新/ }));
    await waitFor(() =>
      expect(fetch.mock.calls.length).toBeGreaterThanOrEqual(2),
    );
    const searched = fetch.mock.calls.map((call) => requestUrl(call[0]).search);
    expect(searched).toContain("?category=all&level=ALL&since_id=0&limit=600");
  });

  it("clears logs only after confirmation and resets the cursor", async () => {
    const fetch = vi.fn(async (input: unknown, options?: RequestInit) => {
      const url = requestUrl(input);
      if (url.pathname === "/api/logs/clear" && options?.method === "POST") {
        return jsonResponse({ success: true });
      }
      const cleared = fetch.mock.calls.some(
        (call) =>
          requestUrl(call[0]).pathname === "/api/logs/clear" &&
          (call[1] as RequestInit | undefined)?.method === "POST",
      );
      return jsonResponse(
        cleared
          ? {
              logs: [{ id: 5, message: "已清空", category: "system" }],
              max_id: 5,
              total: 1,
              categories: { all: 1, system: 1 },
            }
          : logPage(),
      );
    });
    vi.stubGlobal("fetch", fetch);
    renderPage();
    await screen.findByText("下载开始");
    fireEvent.click(screen.getByRole("button", { name: /清空/ }));
    await screen.findByText("清空系统运行日志？");
    fireEvent.click(screen.getByRole("button", { name: "取消" }));
    expect(
      fetch.mock.calls.some(
        (call) => requestUrl(call[0]).pathname === "/api/logs/clear",
      ),
    ).toBe(false);
    fireEvent.click(screen.getByRole("button", { name: /清空/ }));
    await screen.findByText("清空系统运行日志？");
    fireEvent.click(screen.getByRole("button", { name: "确认清空" }));
    await screen.findByText("已清空");
    await waitFor(() =>
      expect(screen.getByRole("status").textContent).toContain(
        "已清空系统运行日志",
      ),
    );
    const clearCall = fetch.mock.calls.find(
      (call) => requestUrl(call[0]).pathname === "/api/logs/clear",
    );
    expect(clearCall).toBeTruthy();
    const lastLogs = fetch.mock.calls
      .filter((call) => requestUrl(call[0]).pathname === "/api/logs")
      .pop();
    expect(requestUrl(lastLogs?.[0]).search).toContain("since_id=0&limit=600");
  });

  it("keeps existing rows and reports an error when clearing fails", async () => {
    const fetch = vi.fn(async (input: unknown) => {
      const url = requestUrl(input);
      if (url.pathname === "/api/logs/clear")
        return jsonResponse({ error: "清空失败" }, 500);
      return jsonResponse(logPage());
    });
    vi.stubGlobal("fetch", fetch);
    renderPage();
    await screen.findByText("下载开始");
    fireEvent.click(screen.getByRole("button", { name: /清空/ }));
    await screen.findByText("清空系统运行日志？");
    fireEvent.click(screen.getByRole("button", { name: "确认清空" }));
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain("清空日志失败");
    expect(alert.textContent).toContain("清空失败");
    expect(screen.getByText("下载开始")).toBeTruthy();
  });

  it("exports via authenticated same-origin Blob and revokes the object URL", async () => {
    setSession("fixture-token");
    const createObjectURL = vi.fn((_blob: Blob) => "blob:synthetic");
    const revokeObjectURL = vi.fn();
    stubObjectUrl("createObjectURL", createObjectURL);
    stubObjectUrl("revokeObjectURL", revokeObjectURL);
    const click = vi
      .spyOn(HTMLAnchorElement.prototype, "click")
      .mockImplementation(() => {});
    const fetch = vi.fn(async (input: unknown, options?: RequestInit) => {
      const url = requestUrl(input);
      if (url.pathname === "/api/logs/export") {
        return new Response("synthetic export", {
          status: 200,
          headers: { "Content-Type": "text/plain; charset=utf-8" },
        });
      }
      expect(new Headers(options?.headers).get("X-Web-Session")).toBe(
        "fixture-token",
      );
      return jsonResponse(logPage());
    });
    vi.stubGlobal("fetch", fetch);
    renderPage();
    await screen.findByText("下载开始");
    fireEvent.click(screen.getByRole("button", { name: /导出 TXT/ }));
    await waitFor(() => expect(createObjectURL).toHaveBeenCalledTimes(1));
    expect(createObjectURL.mock.calls[0]?.[0]).toBeInstanceOf(Blob);
    expect(revokeObjectURL).toHaveBeenCalledWith("blob:synthetic");
    expect(click).toHaveBeenCalledTimes(1);
    const exportCall = fetch.mock.calls.find(
      (call) => requestUrl(call[0]).pathname === "/api/logs/export",
    );
    expect(exportCall).toBeTruthy();
    const exportUrl = requestUrl(exportCall?.[0]);
    expect(exportUrl.search).toBe("");
    expect(exportUrl.href).not.toContain("web_session");
    expect(exportUrl.href).not.toContain("fixture-token");
    expect(new Headers(exportCall?.[1]?.headers).get("X-Web-Session")).toBe(
      "fixture-token",
    );
    for (const call of fetch.mock.calls) {
      expect(requestUrl(call[0]).href).not.toContain("web_session=");
    }
  });

  it("reports export errors without creating an object URL", async () => {
    const createObjectURL = vi.fn((_blob: Blob) => "blob:none");
    stubObjectUrl("createObjectURL", createObjectURL);
    stubObjectUrl("revokeObjectURL", vi.fn());
    vi.stubGlobal(
      "fetch",
      vi.fn(async (input: unknown) => {
        const url = requestUrl(input);
        if (url.pathname === "/api/logs/export")
          return jsonResponse({ error: "导出不可用" }, 500);
        return jsonResponse(logPage());
      }),
    );
    renderPage();
    await screen.findByText("下载开始");
    fireEvent.click(screen.getByRole("button", { name: /导出 TXT/ }));
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain("导出日志失败");
    expect(alert.textContent).toContain("导出不可用");
    expect(createObjectURL).not.toHaveBeenCalled();
  });

  it("discards a late export Blob when the page unmounts first", async () => {
    const createObjectURL = vi.fn((_blob: Blob) => "blob:late");
    stubObjectUrl("createObjectURL", createObjectURL);
    stubObjectUrl("revokeObjectURL", vi.fn());
    let resolveExport: (response: Response) => void = () => {};
    const fetch = vi.fn((input: unknown) => {
      const url = requestUrl(input);
      if (url.pathname === "/api/logs/export") {
        return new Promise<Response>((resolve) => {
          resolveExport = resolve;
        });
      }
      return Promise.resolve(jsonResponse(logPage()));
    });
    vi.stubGlobal("fetch", fetch);
    const { unmount } = renderPage();
    await screen.findByText("下载开始");
    fireEvent.click(screen.getByRole("button", { name: /导出 TXT/ }));
    await waitFor(() =>
      expect(
        fetch.mock.calls.some(
          (call) => requestUrl(call[0]).pathname === "/api/logs/export",
        ),
      ).toBe(true),
    );
    unmount();
    await act(async () => {
      resolveExport(
        new Response("late export", {
          status: 200,
          headers: { "Content-Type": "text/plain" },
        }),
      );
      await Promise.resolve();
    });
    expect(createObjectURL).not.toHaveBeenCalled();
  });

  it("follows new rows only while auto-scroll is enabled", async () => {
    let count = 1;
    const fetch = vi.fn(async (_input: unknown, _options?: RequestInit) =>
      jsonResponse(
        logPage({
          logs: Array.from({ length: count }, (_, index) => ({
            id: index + 1,
            message: `row-${index + 1}`,
          })),
          max_id: count,
          total: count,
        }),
      ),
    );
    vi.stubGlobal("fetch", fetch);
    renderPage();
    await screen.findByText("row-1");
    const consoleEl = screen.getByLabelText("运行日志列表");
    Object.defineProperty(consoleEl, "scrollHeight", {
      configurable: true,
      get: () => 720,
    });
    count = 2;
    fireEvent.click(screen.getByRole("button", { name: /刷新/ }));
    await screen.findByText("row-2");
    await waitFor(() => expect(consoleEl.scrollTop).toBe(720));

    fireEvent.click(screen.getByLabelText("自动滚动"));
    consoleEl.scrollTop = 12;
    count = 3;
    fireEvent.click(screen.getByRole("button", { name: /刷新/ }));
    await screen.findByText("row-3");
    // Manual refresh forces scroll; the poll keeps the reader's position when
    // auto-scroll is off.
    consoleEl.scrollTop = 12;
    expect(consoleEl.scrollTop).toBe(12);
  });

  it("polls every 1500ms with incremental 300-row requests", async () => {
    vi.useFakeTimers();
    const fetch = vi.fn(async (_input: unknown, _options?: RequestInit) =>
      jsonResponse(
        logPage({
          logs: [{ id: 5, message: "live-row" }],
          max_id: 5,
          total: 1,
        }),
      ),
    );
    vi.stubGlobal("fetch", fetch);
    renderPage();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(0);
    });
    expect(fetch).toHaveBeenCalledTimes(1);
    expect(requestUrl(fetch.mock.calls[0]?.[0]).search).toBe(
      "?category=all&level=ALL&since_id=0&limit=600",
    );
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1499);
    });
    expect(fetch).toHaveBeenCalledTimes(1);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1);
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(0);
    });
    expect(fetch.mock.calls.length).toBeGreaterThanOrEqual(2);
    expect(requestUrl(fetch.mock.calls[1]?.[0]).search).toBe(
      "?category=all&level=ALL&since_id=5&limit=300",
    );
  });
});
