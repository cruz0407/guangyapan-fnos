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
import type { ReactNode } from "react";
import { createClient } from "../../app/query";
import { cancelSessionRequests } from "../../api/transport";
import { Notifications } from "../../shared/ui";
import {
  TransferSummary,
  publishDownloadsSummary,
} from "../../app/TransferSummary";
import TransfersPage from "./Page";
import { DownloadConfirmDialog } from "./DownloadConfirmDialog";
import { LimitDialog } from "./LimitDialog";
import { PollGroup } from "./pollGroup";
import {
  resetTransferSettingsForTests,
  getTransferSettingsState,
} from "./settingsStore";
import {
  openDownloadPrompt,
  DownloadFlow,
  resetDownloadPromptForTests,
} from "./downloadLauncher";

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
  download_limit_kbps: 50000,
  upload_limit_kbps: 0,
  download_buffer_kb: 512,
  download_connections: 4,
  download_diagnostics_enabled: false,
};

function summaryPayload(
  downloads: Record<string, unknown>,
  extra: Record<string, unknown> = {},
) {
  return {
    downloadSpeed: "18.8 MB/s",
    uploadSpeed: "2.0 MB/s",
    etaText: "剩余 1.10 GB · 预计 59 秒",
    downloads,
    ...extra,
  };
}

function dl(id: string, extra: Record<string, unknown> = {}) {
  return {
    taskId: id,
    fileName: `${id}-movie.mkv`,
    status: "downloading",
    percent: 42,
    speed: "8.0 MB/s",
    speedBytes: 8388608,
    downloaded: "5.14 GB",
    total: "10.0 GB",
    eta: "1 分 20 秒",
    path: `/vol1/1000/下载/${id}-movie.mkv`,
    seq: 1,
    fileSize: 1000,
    ...extra,
  };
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
        if (url.pathname === "/api/transfers/summary") {
          if (url.search === "?downloads=1") {
            result = { body: summaryPayload({}) };
          } else {
            result = {
              body: {
                downloadSpeed: "1 KB/s",
                uploadSpeed: "0 KB/s",
                etaText: "当前无进行中的任务",
                activeCount: 0,
              },
            };
          }
        } else if (url.pathname === "/api/transfers/uploads") {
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
        } else if (method === "POST") {
          result = { body: { success: true } };
        }
      }
      if (result === undefined) {
        throw new Error(
          `unexpected request ${method} ${url.pathname}${url.search}`,
        );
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
  resetTransferSettingsForTests();
  resetDownloadPromptForTests();
});

afterEach(() => {
  cleanup();
  resetTransferSettingsForTests();
  resetDownloadPromptForTests();
  vi.useRealTimers();
});

function postRequests(requests: ReqRecord[], path: string) {
  return requests.filter((r) => r.method === "POST" && r.path === path);
}

function toastText() {
  return document.querySelector(".toast")?.textContent ?? "";
}

describe("TransferSummary handoff", () => {
  it("downloads page feeds the header from the same snapshot and never runs the badge clock", async () => {
    const { requests } = installServer((req) => {
      if (
        req.path === "/api/transfers/summary" &&
        req.search === "?downloads=1"
      ) {
        return {
          body: summaryPayload({
            a: dl("a", { speed: "18.8 MB/s", eta: "59 秒" }),
          }),
        };
      }
      return undefined;
    });
    renderApp(
      <>
        <header>
          <TransferSummary />
        </header>
        <TransfersPage />
      </>,
    );
    await waitFor(() => expect(screen.getByText("a-movie.mkv")).toBeTruthy());
    await waitFor(() =>
      expect(screen.getAllByText(/18\.8 MB\/s/)[0]!).toBeTruthy(),
    );
    expect(
      requests.filter(
        (r) => r.path === "/api/transfers/summary" && r.search === "?badge=1",
      ),
    ).toHaveLength(0);
    expect(requests.some((r) => r.search === "?downloads=1")).toBe(true);
    expect(screen.getByText(/剩余 1\.10 GB · 预计 59 秒/)).toBeTruthy();
    expect(screen.getAllByText(/59 秒/).length).toBeGreaterThanOrEqual(2);
  });

  it("restores the badge poll when leaving the downloads direction", async () => {
    const { requests } = installServer();
    renderApp(
      <>
        <TransferSummary />
        <TransfersPage />
      </>,
    );
    await waitFor(() =>
      expect(screen.getByText("暂无正在进行的下载任务")).toBeTruthy(),
    );
    expect(requests.some((r) => r.search === "?badge=1")).toBe(false);
    fireEvent.click(screen.getByRole("button", { name: /网盘上传/ }));
    await waitFor(() =>
      expect(requests.some((r) => r.search === "?badge=1")).toBe(true),
    );
  });

  it("ignores publications when the page is not the owner", () => {
    renderApp(<TransferSummary />);
    expect(screen.queryByText(/下载 18/)).toBeNull();
    act(() =>
      publishDownloadsSummary({
        downloadSpeed: "1 KB/s",
        uploadSpeed: "0 KB/s",
        etaText: "x",
      }),
    );
    expect(screen.queryByText(/下载 1 KB\/s/)).toBeNull();
    act(() => publishDownloadsSummary(null));
  });
});

describe("downloads list rendering", () => {
  it("renders active rows with speed/eta, pending queue position and paused without stale speed", async () => {
    installServer((req) => {
      if (
        req.path === "/api/transfers/summary" &&
        req.search === "?downloads=1"
      ) {
        return {
          body: summaryPayload({
            a: dl("a", { seq: 1, percent: 42 }),
            p: dl("p", {
              seq: 2,
              status: "pending",
              fileName: "p-pending.mkv",
              speed: "排队等待中",
              eta: "--",
              percent: 0,
            }),
            q: dl("q", {
              seq: 3,
              status: "paused",
              fileName: "q-paused.mkv",
              speed: "已暂停",
              eta: "--",
              percent: 55,
            }),
            done: dl("done", {
              seq: 4,
              status: "completed",
              fileName: "done.mkv",
              percent: 100,
            }),
          }),
        };
      }
      return undefined;
    });
    renderApp(<TransfersPage />);
    await waitFor(() => expect(screen.getByText("a-movie.mkv")).toBeTruthy());
    expect(screen.getByText("p-pending.mkv")).toBeTruthy();
    expect(screen.getByText("q-paused.mkv")).toBeTruthy();
    expect(screen.queryByText("done.mkv")).toBeNull();
    expect(screen.getByText("排队中 (#1)")).toBeTruthy();
    expect(screen.getByText("已暂停")).toBeTruthy();
    const rows = screen.getAllByRole("listitem");
    // downloading row has live speed/eta
    const activeRow = rows.find((row) =>
      row.textContent?.includes("a-movie.mkv"),
    );
    expect(activeRow?.textContent).toContain("速度: 8.0 MB/s");
    expect(activeRow?.textContent).toContain("剩余: 1 分 20 秒");
    expect(
      within(activeRow as HTMLElement)
        .getByRole("progressbar")
        .getAttribute("aria-valuenow"),
    ).toBe("42");
    // paused row keeps percent but hides speed/eta and resumes
    const pausedRow = rows.find((row) =>
      row.textContent?.includes("q-paused.mkv"),
    );
    expect(pausedRow?.textContent).not.toContain("速度:");
    expect(pausedRow?.textContent).not.toContain("剩余:");
    expect(pausedRow?.textContent).toContain("55%");
    expect(
      within(pausedRow as HTMLElement).getByRole("button", {
        name: "继续下载 q-paused.mkv",
      }),
    ).toBeTruthy();
    expect(
      within(pausedRow as HTMLElement).queryByRole("button", {
        name: /暂停下载/,
      }),
    ).toBeNull();
    // pending row has no speed but can pause
    const pendingRow = rows.find((row) =>
      row.textContent?.includes("p-pending.mkv"),
    );
    expect(pendingRow?.textContent).not.toContain("速度:");
    expect(
      within(pendingRow as HTMLElement).getByRole("button", {
        name: "暂停下载 p-pending.mkv",
      }),
    ).toBeTruthy();
    // done tab
    fireEvent.click(screen.getByRole("button", { name: /历史记录/ }));
    expect(screen.getByText("done.mkv")).toBeTruthy();
    const doneRow = screen
      .getAllByRole("listitem")
      .find((row) => row.textContent?.includes("done.mkv"));
    expect(doneRow?.textContent).toContain("已完成");
    expect(doneRow?.textContent).toContain("100%");
    expect(doneRow?.textContent).not.toContain("速度:");
    expect(
      within(doneRow as HTMLElement).queryByRole("button", {
        name: /暂停下载/,
      }),
    ).toBeNull();
    expect(
      within(doneRow as HTMLElement).queryByRole("button", {
        name: /重试下载/,
      }),
    ).toBeNull();
  });

  it("shows failed reasons and cancelled retry action with accessible labels", async () => {
    installServer((req) => {
      if (
        req.path === "/api/transfers/summary" &&
        req.search === "?downloads=1"
      ) {
        return {
          body: summaryPayload({
            f: dl("f", {
              status: "failed",
              fileName: "f-failed.mkv",
              error: "连接被重置",
            }),
            c: dl("c", { status: "cancelled", fileName: "c-cancel.mkv" }),
          }),
        };
      }
      return undefined;
    });
    renderApp(<TransfersPage />);
    await waitFor(() =>
      expect(screen.getByText("暂无正在进行的下载任务")).toBeTruthy(),
    );
    // failed and cancelled both live in the history tab
    fireEvent.click(screen.getByRole("button", { name: /历史记录/ }));
    await waitFor(() => expect(screen.getByText("f-failed.mkv")).toBeTruthy());
    const rows = screen.getAllByRole("listitem");
    const failedRow = rows.find((row) =>
      row.textContent?.includes("f-failed.mkv"),
    ) as HTMLElement;
    expect(failedRow.textContent).toContain("下载失败");
    expect(failedRow.textContent).toContain("原因: 连接被重置");
    expect(
      within(failedRow).getByRole("button", { name: "重试下载 f-failed.mkv" }),
    ).toBeTruthy();
    expect(
      within(failedRow).queryByRole("button", { name: /取消下载/ }),
    ).toBeNull();
    const cancelledRow = rows.find((row) =>
      row.textContent?.includes("c-cancel.mkv"),
    ) as HTMLElement;
    expect(cancelledRow.textContent).toContain("已取消");
    expect(
      within(cancelledRow).getByRole("button", {
        name: "重试下载 c-cancel.mkv",
      }),
    ).toBeTruthy();
  });

  it("renders loading, error retry and empty states", async () => {
    let fail = true;
    const { requests } = installServer((req) => {
      if (
        req.path === "/api/transfers/summary" &&
        req.search === "?downloads=1"
      ) {
        if (fail) return { status: 500, body: { error: "boom" } };
        return {
          body: summaryPayload({ t1: dl("t1", { seq: 1 }) }),
        };
      }
      return undefined;
    });
    renderApp(<TransfersPage />);
    await waitFor(() =>
      expect(screen.getByRole("alert").textContent).toContain(
        "加载下载任务失败",
      ),
    );
    expect(screen.getByRole("alert").textContent).toContain("boom");
    fail = false;
    fireEvent.click(screen.getByRole("button", { name: "重试" }));
    await waitFor(() => expect(screen.getByText("t1-movie.mkv")).toBeTruthy());
    expect(
      requests.filter((r) => r.search === "?downloads=1").length,
    ).toBeGreaterThanOrEqual(2);
    fireEvent.click(screen.getByRole("button", { name: /历史记录/ }));
    expect(screen.getByText("暂无下载历史")).toBeTruthy();
  });

  it("copies the exact path to clipboard", async () => {
    const writeText = vi.fn(async () => {});
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText },
    });
    installServer((req) => {
      if (
        req.path === "/api/transfers/summary" &&
        req.search === "?downloads=1"
      ) {
        return {
          body: summaryPayload({
            a: dl("a", { path: "/vol1/1000/下载/a b.mkv" }),
          }),
        };
      }
      return undefined;
    });
    renderApp(<TransfersPage />);
    await waitFor(() => expect(screen.getByText("a-movie.mkv")).toBeTruthy());
    fireEvent.click(screen.getByRole("button", { name: "复制保存路径" }));
    await waitFor(() =>
      expect(writeText).toHaveBeenCalledWith("/vol1/1000/下载/a b.mkv"),
    );
    expect(toastText()).toContain("已复制保存路径");
  });
});

describe("download actions", () => {
  it("pauses with reportable body, optimistically hides speed and refreshes", async () => {
    let paused = false;
    const { requests } = installServer((req) => {
      if (
        req.path === "/api/transfers/summary" &&
        req.search === "?downloads=1"
      ) {
        return {
          body: summaryPayload({
            a: dl("a", { status: paused ? "paused" : "downloading" }),
          }),
        };
      }
      if (req.path === "/api/transfers/pause") {
        paused = true;
        return { body: { success: true } };
      }
      return undefined;
    });
    renderApp(<TransfersPage />);
    await waitFor(() => expect(screen.getByText("a-movie.mkv")).toBeTruthy());
    fireEvent.click(
      screen.getByRole("button", { name: "暂停下载 a-movie.mkv" }),
    );
    await waitFor(() => expect(screen.getByText("已暂停")).toBeTruthy());
    expect(postRequests(requests, "/api/transfers/pause")[0]?.body).toEqual({
      taskId: "a",
    });
    expect(screen.getByText("已暂停").closest("li")?.textContent).not.toContain(
      "速度:",
    );
    expect(toastText()).toContain("任务已暂停");
    await waitFor(() =>
      expect(
        requests.filter((r) => r.search === "?downloads=1").length,
      ).toBeGreaterThanOrEqual(2),
    );
  });

  it("reports pause failure and still refreshes", async () => {
    const { requests } = installServer((req) => {
      if (
        req.path === "/api/transfers/summary" &&
        req.search === "?downloads=1"
      ) {
        return { body: summaryPayload({ a: dl("a") }) };
      }
      if (req.path === "/api/transfers/pause") {
        return { status: 500, body: { error: "disk busy" } };
      }
      return undefined;
    });
    renderApp(<TransfersPage />);
    await waitFor(() => expect(screen.getByText("a-movie.mkv")).toBeTruthy());
    const before = requests.filter((r) => r.search === "?downloads=1").length;
    fireEvent.click(
      screen.getByRole("button", { name: "暂停下载 a-movie.mkv" }),
    );
    await waitFor(() =>
      expect(screen.getByRole("alert").textContent).toContain("暂停失败"),
    );
    expect(screen.getByRole("alert").textContent).toContain("disk busy");
    await waitFor(() =>
      expect(
        requests.filter((r) => r.search === "?downloads=1").length,
      ).toBeGreaterThan(before),
    );
  });

  it("resumes, retries and cancels with business result checks", async () => {
    let status = "paused";
    let cancelResult = 1;
    const { requests } = installServer((req) => {
      if (
        req.path === "/api/transfers/summary" &&
        req.search === "?downloads=1"
      ) {
        return {
          body: summaryPayload({
            a: dl("a", {
              status,
              speed:
                status === "paused"
                  ? "已暂停"
                  : status === "failed"
                    ? ""
                    : "8.0 MB/s",
              error: status === "failed" ? "连接被重置" : "",
            }),
          }),
        };
      }
      if (req.path === "/api/transfers/resume") {
        status = "pending";
        return { body: { success: true } };
      }
      if (req.path === "/api/transfers/retry") {
        return { body: { success: true } };
      }
      if (req.path === "/api/transfers/cancel") {
        return { body: { success: true, cancelled: cancelResult } };
      }
      return undefined;
    });
    renderApp(<TransfersPage />);
    await waitFor(() => expect(screen.getByText("a-movie.mkv")).toBeTruthy());
    fireEvent.click(
      screen.getByRole("button", { name: "继续下载 a-movie.mkv" }),
    );
    await waitFor(() => expect(toastText()).toContain("已继续下载任务"));
    expect(postRequests(requests, "/api/transfers/resume")[0]?.body).toEqual({
      taskId: "a",
    });
    expect(screen.getByText("排队中 (#1)")).toBeTruthy();

    status = "failed";
    fireEvent.click(screen.getByRole("button", { name: /历史记录/ }));
    await waitFor(() => expect(screen.getByText("下载失败")).toBeTruthy(), {
      timeout: 3000,
    });
    fireEvent.click(
      screen.getByRole("button", { name: "重试下载 a-movie.mkv" }),
    );
    await waitFor(() => expect(toastText()).toContain("已重新加入下载队列"));
    expect(postRequests(requests, "/api/transfers/retry")[0]?.body).toEqual({
      taskId: "a",
    });
  });

  it("rejects a cancel when cancelled !== 1 and escalates HTTP failures with reasons", async () => {
    let cancelResult = 0;
    const { requests } = installServer((req) => {
      if (
        req.path === "/api/transfers/summary" &&
        req.search === "?downloads=1"
      ) {
        return { body: summaryPayload({ a: dl("a") }) };
      }
      if (req.path === "/api/transfers/cancel") {
        if (cancelResult < 0) return { status: 500, body: { error: "boom" } };
        return { body: { success: true, cancelled: cancelResult } };
      }
      return undefined;
    });
    renderApp(<TransfersPage />);
    await waitFor(() => expect(screen.getByText("a-movie.mkv")).toBeTruthy());
    fireEvent.click(
      screen.getByRole("button", { name: "取消下载 a-movie.mkv" }),
    );
    await waitFor(() =>
      expect(screen.getByRole("alert").textContent).toContain("取消失败"),
    );
    expect(screen.getByRole("alert").textContent).not.toContain("任务已取消");
    expect(postRequests(requests, "/api/transfers/cancel")[0]?.body).toEqual({
      taskId: "a",
      reportResult: true,
    });

    cancelResult = 1;
    fireEvent.click(
      screen.getByRole("button", { name: "取消下载 a-movie.mkv" }),
    );
    await waitFor(() => expect(toastText()).toContain("任务已取消"));

    cancelResult = -1;
    fireEvent.click(
      screen.getByRole("button", { name: "取消下载 a-movie.mkv" }),
    );
    await waitFor(() =>
      expect(screen.getByRole("alert").textContent).toContain(
        "操作失败或没有可处理的任务",
      ),
    );
    expect(screen.getByRole("alert").textContent).toContain("boom");
  });

  it("cancels all and prevents duplicate in-flight clicks", async () => {
    let resolveCancel:
      ((value: { status?: number; body: unknown }) => void) | undefined;
    const { requests } = installServer((req) => {
      if (
        req.path === "/api/transfers/summary" &&
        req.search === "?downloads=1"
      ) {
        return {
          body: summaryPayload({
            a: dl("a", { taskId: "a", seq: 1 }),
            b: dl("b", { taskId: "b", seq: 2 }),
          }),
        };
      }
      if (req.path === "/api/transfers/cancel-all") {
        return new Promise((resolve) => {
          resolveCancel = resolve;
        });
      }
      return undefined;
    });
    renderApp(<TransfersPage />);
    await waitFor(() => expect(screen.getByText("a-movie.mkv")).toBeTruthy());
    const button = screen.getByRole("button", { name: "全部取消" });
    fireEvent.click(button);
    fireEvent.click(button);
    await waitFor(() =>
      expect(postRequests(requests, "/api/transfers/cancel-all")).toHaveLength(
        1,
      ),
    );
    expect(
      postRequests(requests, "/api/transfers/cancel-all")[0]?.body,
    ).toEqual({});
    resolveCancel?.({ body: { success: true, cancelled: 2 } });
    await waitFor(() => expect(toastText()).toContain("已取消 2 个任务"));
  });
});

describe("delete confirmation flow", () => {
  it("defaults the checkbox by status, cancels with zero requests and posts correct fields", async () => {
    let deleted: Record<string, unknown> = {};
    const { requests } = installServer((req) => {
      if (
        req.path === "/api/transfers/summary" &&
        req.search === "?downloads=1"
      ) {
        return {
          body: summaryPayload({
            active: dl("active", { status: "downloading", seq: 1 }),
            done: dl("done", {
              status: "completed",
              fileName: "done.mkv",
              seq: 2,
            }),
            failed: dl("failed", {
              status: "failed",
              fileName: "failed.mkv",
              seq: 3,
            }),
          }),
        };
      }
      if (req.path === "/api/transfers/delete") {
        return { body: { success: true, deleted: true, ...deleted } };
      }
      return undefined;
    });
    renderApp(<TransfersPage />);
    await waitFor(() =>
      expect(screen.getByText("active-movie.mkv")).toBeTruthy(),
    );

    // unfinished rows default to checked
    fireEvent.click(
      screen.getByRole("button", { name: "删除任务 active-movie.mkv" }),
    );
    let dialog = screen.getByRole("dialog");
    let checkbox = within(dialog).getByRole("checkbox") as HTMLInputElement;
    expect(checkbox.checked).toBe(true);
    expect(within(dialog).getByText(/确定要删除以下下载任务吗/)).toBeTruthy();
    expect(
      within(dialog).getAllByText(/active-movie\.mkv/).length,
    ).toBeGreaterThan(0);
    // cancel sends zero requests
    const before = requests.length;
    fireEvent.click(within(dialog).getByRole("button", { name: "取消" }));
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(requests.length).toBe(before);

    // completed rows default to unchecked
    fireEvent.click(screen.getByRole("button", { name: /历史记录/ }));
    fireEvent.click(screen.getByRole("button", { name: "删除任务 done.mkv" }));
    dialog = screen.getByRole("dialog");
    checkbox = within(dialog).getByRole("checkbox") as HTMLInputElement;
    expect(checkbox.checked).toBe(false);
    deleted = {
      fileDeleted: true,
      fileDeleteStatus: "deleted",
    };
    fireEvent.click(within(dialog).getByRole("button", { name: "确定删除" }));
    await waitFor(() => expect(toastText()).toContain("已删除下载任务"));
    expect(toastText()).not.toContain("及 NAS");
    expect(postRequests(requests, "/api/transfers/delete")[0]?.body).toEqual({
      taskId: "done",
      deleteFile: false,
    });
  });

  it("reports every delete outcome and stays open with reasons on failure", async () => {
    const outcome = {
      value: {
        success: true,
        deleted: true,
        fileDeleted: true,
        fileDeleteStatus: "deleted",
      } as Record<string, unknown>,
    };
    let failHttp: number | null = null;
    const { requests } = installServer((req) => {
      if (
        req.path === "/api/transfers/summary" &&
        req.search === "?downloads=1"
      ) {
        return {
          body: summaryPayload({
            a: dl("a", { status: "failed", error: "x" }),
          }),
        };
      }
      if (req.path === "/api/transfers/delete") {
        if (failHttp)
          return { status: failHttp, body: { error: "permission denied" } };
        return { body: outcome.value };
      }
      return undefined;
    });
    renderApp(<TransfersPage />);
    await waitFor(() =>
      expect(screen.getByText("暂无正在进行的下载任务")).toBeTruthy(),
    );
    fireEvent.click(screen.getByRole("button", { name: /历史记录/ }));
    await waitFor(() => expect(screen.getByText("a-movie.mkv")).toBeTruthy());

    const open = () =>
      fireEvent.click(
        screen.getByRole("button", { name: "删除任务 a-movie.mkv" }),
      );
    const confirm = () =>
      fireEvent.click(
        within(screen.getByRole("dialog")).getByRole("button", {
          name: "确定删除",
        }),
      );

    open();
    outcome.value = {
      success: true,
      deleted: true,
      fileDeleted: true,
      fileDeleteStatus: "deleted",
    };
    confirm();
    await waitFor(() =>
      expect(toastText()).toContain("已删除下载任务及 NAS 本地文件"),
    );

    open();
    outcome.value = {
      success: true,
      deleted: true,
      fileDeleted: true,
      fileDeleteStatus: "cleaned",
    };
    confirm();
    await waitFor(() => expect(toastText()).toContain("本地临时文件已清理"));

    open();
    outcome.value = {
      success: true,
      deleted: true,
      fileDeleted: false,
      fileDeleteStatus: "skipped",
      fileDeleteReason: "目标文件已被修改或替换，无法确认归属，未删除",
    };
    confirm();
    await waitFor(() => {
      const text = toastText() ?? "";
      expect(text).toContain("本地文件未删除");
      expect(text).toContain("修改或替换");
      expect(text).not.toContain("及 NAS");
    });

    open();
    outcome.value = {
      success: true,
      deleted: true,
      fileDeleted: false,
      fileDeleteStatus: "partial",
      fileDeleteReason: "目标路径存在既有文件，未删除",
    };
    confirm();
    await waitFor(() => expect(toastText()).toContain("部分本地文件未删除"));

    open();
    outcome.value = {
      success: true,
      deleted: true,
      fileDeleted: false,
      fileDeleteStatus: "failed",
      fileDeleteReason: "权限不足",
    };
    confirm();
    await waitFor(() => expect(toastText()).toContain("本地文件删除失败"));

    // HTTP failure keeps dialog open with reason and refreshes
    open();
    failHttp = 500;
    const before = requests.filter((r) => r.search === "?downloads=1").length;
    confirm();
    await waitFor(() =>
      expect(
        within(screen.getByRole("dialog")).getByRole("alert").textContent,
      ).toContain("permission denied"),
    );
    expect(screen.getByRole("dialog")).toBeTruthy();
    await waitFor(() =>
      expect(
        requests.filter((r) => r.search === "?downloads=1").length,
      ).toBeGreaterThan(before),
    );
    // business failure (success true, deleted false)
    failHttp = null;
    outcome.value = { success: true, deleted: false };
    confirm();
    await waitFor(() =>
      expect(
        within(screen.getByRole("dialog")).getByRole("alert").textContent,
      ).toContain("删除失败"),
    );
  });

  it("clears completed history with unchecked default and clear-specific wording", async () => {
    let clearPayload: Record<string, unknown> = { success: true, cleared: 2 };
    const { requests } = installServer((req) => {
      if (
        req.path === "/api/transfers/summary" &&
        req.search === "?downloads=1"
      ) {
        return {
          body: summaryPayload({
            a: dl("a", { status: "completed", fileName: "a.mkv", seq: 1 }),
            b: dl("b", { status: "failed", fileName: "b.mkv", seq: 2 }),
            c: dl("c", { status: "downloading", fileName: "c.mkv", seq: 3 }),
          }),
        };
      }
      if (req.path === "/api/transfers/clear-completed") {
        return { body: clearPayload };
      }
      return undefined;
    });
    renderApp(<TransfersPage />);
    await waitFor(() => expect(screen.getByText("c.mkv")).toBeTruthy());
    fireEvent.click(screen.getByRole("button", { name: /历史记录/ }));
    fireEvent.click(screen.getByRole("button", { name: /清空下载历史/ }));
    let dialog = screen.getByRole("dialog");
    expect(within(dialog).getByText("清空已完成与历史记录")).toBeTruthy();
    expect(within(dialog).getByText(/共 2 条下载任务记录/)).toBeTruthy();
    expect(
      (within(dialog).getByRole("checkbox") as HTMLInputElement).checked,
    ).toBe(false);
    expect(dialog.textContent).not.toContain("NAS 路径");
    fireEvent.click(within(dialog).getByRole("button", { name: "确定删除" }));
    await waitFor(() => expect(toastText()).toContain("已清空 2 条历史记录"));
    expect(
      postRequests(requests, "/api/transfers/clear-completed")[0]?.body,
    ).toEqual({
      deleteFile: false,
    });
    expect(toastText()).not.toContain("及 NAS");

    // deleteFile true with zero files cleared must not claim disk deletion
    fireEvent.click(screen.getByRole("button", { name: /清空下载历史/ }));
    dialog = screen.getByRole("dialog");
    fireEvent.click(within(dialog).getByRole("checkbox"));
    clearPayload = { success: true, cleared: 1, filesDeleted: 0 };
    fireEvent.click(within(dialog).getByRole("button", { name: "确定删除" }));
    await waitFor(() => {
      const text = toastText() ?? "";
      expect(text).toContain("已清空 1 条历史记录");
      expect(text).toContain("未发现可删除的本地文件");
      expect(text).not.toContain("及 NAS");
    });
    expect(
      postRequests(requests, "/api/transfers/clear-completed")[1]?.body,
    ).toEqual({
      deleteFile: true,
    });
  });

  it("clears nothing and sends no dialog when there is no history", async () => {
    installServer((req) => {
      if (
        req.path === "/api/transfers/summary" &&
        req.search === "?downloads=1"
      ) {
        return { body: summaryPayload({}) };
      }
      return undefined;
    });
    renderApp(<TransfersPage />);
    await waitFor(() =>
      expect(screen.getByText("暂无正在进行的下载任务")).toBeTruthy(),
    );
    fireEvent.click(screen.getByRole("button", { name: /历史记录/ }));
    expect(screen.queryByRole("button", { name: /清空下载历史/ })).toBeNull();
  });
});

describe("concurrency, limits and diagnostics", () => {
  it("saves concurrency from the toolbar and rolls back on failure", async () => {
    let fail = false;
    const { requests } = installServer((req) => {
      if (req.path === "/api/settings" && req.method === "POST") {
        if (fail) return { status: 500, body: { error: "locked" } };
        return {
          body: {
            success: true,
            ...settingsPayload,
            ...(req.body as Record<string, unknown>),
          },
        };
      }
      return undefined;
    });
    renderApp(<TransfersPage />);
    await waitFor(() =>
      expect(screen.getByText("暂无正在进行的下载任务")).toBeTruthy(),
    );
    const input = screen.getByLabelText("同时下载任务上限") as HTMLInputElement;
    await waitFor(() => expect(input.value).toBe("3"));
    fail = true;
    fireEvent.change(input, { target: { value: "8" } });
    fireEvent.blur(input);
    await waitFor(() =>
      expect(screen.getByRole("alert").textContent).toContain(
        "保存并发设置失败",
      ),
    );
    expect(screen.getByRole("alert").textContent).toContain("locked");
    expect(input.value).toBe("3");
    expect(getTransferSettingsState().settings?.max_concurrent_downloads).toBe(
      3,
    );

    fail = false;
    fireEvent.change(input, { target: { value: "99" } });
    fireEvent.blur(input);
    await waitFor(() =>
      expect(toastText()).toContain("已将同时下载任务上限设为 16 个"),
    );
    expect(input.value).toBe("16");
    const posts = postRequests(requests, "/api/settings");
    expect(posts[0]?.body).toEqual({ max_concurrent_downloads: 8 });
    expect(posts[1]?.body).toEqual({ max_concurrent_downloads: 16 });
    expect(getTransferSettingsState().settings?.max_concurrent_downloads).toBe(
      16,
    );
  });

  it("shares the concurrency state between the toolbar and the download confirm dialog", async () => {
    const { requests } = installServer((req) => {
      if (req.path === "/api/fs/check-file") {
        return { body: { exists: false, path: "/x", suggestedName: "a" } };
      }
      if (req.path === "/api/fs/browse") {
        return {
          body: {
            currentPath: "/vol1/1000/光鸭网盘",
            folders: [],
            files: [],
            freeBytes: 1000,
            totalBytes: 2000,
          },
        };
      }
      if (req.path === "/api/download-task") {
        return { body: { taskId: "new-task" } };
      }
      if (req.path === "/api/settings" && req.method === "POST") {
        return {
          body: {
            success: true,
            ...settingsPayload,
            ...(req.body as Record<string, unknown>),
          },
        };
      }
      return undefined;
    });
    renderApp(
      <>
        <TransfersPage />
        <DownloadConfirmDialog
          items={[
            { fileId: "f1", fileName: "a.mkv", resType: 1, fileSize: 100 },
          ]}
          defaultDownloadDir="/fallback"
          defaultConcurrent={3}
          onClose={() => {}}
        />
      </>,
    );
    await waitFor(() =>
      expect(document.getElementById("dl-confirm-concurrent")).toBeTruthy(),
    );
    const confirmInput = document.getElementById(
      "dl-confirm-concurrent",
    ) as HTMLInputElement;
    fireEvent.change(confirmInput, { target: { value: "8" } });
    fireEvent.click(screen.getByRole("button", { name: "立即下载到 NAS" }));
    await waitFor(() =>
      expect(postRequests(requests, "/api/download-task")).toHaveLength(1),
    );
    expect(postRequests(requests, "/api/settings")[0]?.body).toEqual({
      max_concurrent_downloads: 8,
    });
    expect(getTransferSettingsState().settings?.max_concurrent_downloads).toBe(
      8,
    );
  });

  it("shows the limit chip with consistent units and saves both limits", async () => {
    let fail = false;
    const { requests } = installServer((req) => {
      if (req.path === "/api/settings" && req.method === "POST") {
        if (fail) return { status: 500, body: { error: "保存失败原因" } };
        return {
          body: {
            success: true,
            ...settingsPayload,
            ...(req.body as Record<string, unknown>),
          },
        };
      }
      return undefined;
    });
    renderApp(<TransfersPage />);
    await waitFor(() =>
      expect(screen.getByText("下载 48.8 MB/s · 上传 不限速")).toBeTruthy(),
    );
    fireEvent.click(screen.getByRole("button", { name: /下载 48\.8 MB\/s/ }));
    const dialog = screen.getByRole("dialog");
    expect(within(dialog).getByText("传输限速")).toBeTruthy();
    const download = within(dialog).getByLabelText(
      "下载限速 KB/s",
    ) as HTMLInputElement;
    const upload = within(dialog).getByLabelText(
      "上传限速 KB/s",
    ) as HTMLInputElement;
    expect(download.value).toBe("50000");
    expect(upload.value).toBe("0");
    fail = true;
    fireEvent.change(download, { target: { value: "2048" } });
    fireEvent.change(upload, { target: { value: "512" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "保存限速" }));
    await waitFor(() =>
      expect(within(dialog).getByRole("alert").textContent).toContain(
        "保存限速失败",
      ),
    );
    expect(download.value).toBe("50000");
    expect(upload.value).toBe("0");

    fail = false;
    fireEvent.change(download, { target: { value: "2048" } });
    fireEvent.change(upload, { target: { value: "0" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "保存限速" }));
    await waitFor(() =>
      expect(toastText()).toContain("限速已保存：下载 2 MB/s / 上传 不限速"),
    );
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(postRequests(requests, "/api/settings").at(-1)?.body).toEqual({
      download_limit_kbps: 2048,
      upload_limit_kbps: 0,
    });
    expect(screen.getByText("下载 2 MB/s · 上传 不限速")).toBeTruthy();
  });

  it("saves download diagnostics as a single field and rolls back on failure", async () => {
    let fail = false;
    const { requests } = installServer((req) => {
      if (req.path === "/api/settings" && req.method === "POST") {
        if (fail) return { status: 500, body: { error: "nope" } };
        const body = req.body as Record<string, unknown>;
        return {
          body: {
            success: true,
            ...settingsPayload,
            download_diagnostics_enabled:
              body.download_diagnostics_enabled === true,
          },
        };
      }
      return undefined;
    });
    renderApp(<TransfersPage />);
    await waitFor(() =>
      expect(screen.getByText(/下载 48\.8 MB\/s/)).toBeTruthy(),
    );
    fireEvent.click(screen.getByRole("button", { name: /下载 48\.8 MB\/s/ }));
    const dialog = screen.getByRole("dialog");
    const checkbox = within(dialog).getByLabelText(
      "开启下载详情诊断日志",
    ) as HTMLInputElement;
    expect(checkbox.checked).toBe(false);
    fireEvent.click(checkbox);
    await waitFor(() => expect(checkbox.checked).toBe(true));
    expect(postRequests(requests, "/api/settings")[0]?.body).toEqual({
      download_diagnostics_enabled: true,
    });
    expect(
      Object.keys(postRequests(requests, "/api/settings")[0]?.body as object),
    ).toEqual(["download_diagnostics_enabled"]);
    expect(toastText()).toContain("已开启下载详情诊断日志");

    fail = true;
    fireEvent.click(checkbox);
    await waitFor(() =>
      expect(within(dialog).getByRole("alert").textContent).toContain(
        "保存下载详情诊断开关失败",
      ),
    );
    expect(checkbox.checked).toBe(true);
    expect(
      getTransferSettingsState().settings?.download_diagnostics_enabled,
    ).toBe(true);
    expect(postRequests(requests, "/api/settings")[1]?.body).toEqual({
      download_diagnostics_enabled: false,
    });
  });
});

describe("download confirmation dialog", () => {
  function installDownloadServer(
    options: {
      exists?: boolean;
      suggestedName?: string;
      freeBytes?: number;
      totalBytes?: number;
    } = {},
  ) {
    return installServer((req) => {
      if (req.path === "/api/fs/check-file") {
        return {
          body: {
            exists: options.exists === true,
            path: "/x",
            suggestedName: options.suggestedName ?? "a (1).mkv",
          },
        };
      }
      if (req.path === "/api/fs/browse") {
        return {
          body: {
            currentPath: "/vol1/1000/光鸭网盘",
            folders: [{ name: "电影", path: "/vol1/1000/光鸭网盘/电影" }],
            files: [],
            freeBytes: options.freeBytes ?? 100000,
            totalBytes: options.totalBytes ?? 200000,
          },
        };
      }
      if (req.path === "/api/download-task") {
        return { body: { taskId: "task-1" } };
      }
      if (req.path === "/api/batch-download-task") {
        return {
          body: {
            success: true,
            queuedCount: 2,
            skippedCount: 1,
            taskIds: ["t1", "t2"],
            expandingFolders: false,
          },
        };
      }
      return undefined;
    });
  }

  it("submits a single file download and updates default settings when requested", async () => {
    const { requests } = installDownloadServer();
    const onSubmitted = vi.fn();
    const onClose = vi.fn();
    renderApp(
      <DownloadConfirmDialog
        items={[
          { fileId: "f1", fileName: "a.mkv", resType: 1, fileSize: 1024 },
        ]}
        defaultDownloadDir="/vol1/1000/光鸭网盘"
        defaultConcurrent={3}
        onSubmitted={onSubmitted}
        onClose={onClose}
      />,
    );
    await waitFor(() =>
      expect(screen.getByText(/下载文件到 NAS/)).toBeTruthy(),
    );
    fireEvent.click(
      screen.getByRole("checkbox", { name: /将该目录设为以后的默认下载路径/ }),
    );
    fireEvent.click(screen.getByRole("button", { name: "立即下载到 NAS" }));
    await waitFor(() => expect(onClose).toHaveBeenCalled());
    expect(onSubmitted).toHaveBeenCalledWith("已成功添加到本地 NAS 下载队列");
    const check = requests.find((r) => r.path === "/api/fs/check-file");
    expect(check?.search).toContain(
      "targetDir=%2Fvol1%2F1000%2F%E5%85%89%E9%B8%AD%E7%BD%91%E7%9B%98",
    );
    expect(check?.search).toContain("fileName=a.mkv");
    expect(postRequests(requests, "/api/download-task")[0]?.body).toEqual({
      fileId: "f1",
      fileName: "a.mkv",
      targetDir: "/vol1/1000/光鸭网盘",
      fileSize: 1024,
    });
    expect(postRequests(requests, "/api/settings")[0]?.body).toEqual({
      max_concurrent_downloads: 3,
      download_dir: "/vol1/1000/光鸭网盘",
    });
  });

  it("handles duplicate files: cancel sends zero download requests, rename/overwrite submit correct names", async () => {
    const { requests } = installDownloadServer({
      exists: true,
      suggestedName: "a (1).mkv",
    });
    const onClose = vi.fn();
    renderApp(
      <DownloadConfirmDialog
        items={[{ fileId: "f1", fileName: "a.mkv", resType: 1, fileSize: 1 }]}
        defaultDownloadDir="/d"
        defaultConcurrent={3}
        onClose={onClose}
      />,
    );
    await waitFor(() =>
      expect(screen.getByText(/下载文件到 NAS/)).toBeTruthy(),
    );
    fireEvent.click(screen.getByRole("button", { name: "立即下载到 NAS" }));
    await waitFor(() =>
      expect(screen.getByText("目标文件已存在")).toBeTruthy(),
    );
    expect(screen.getByText(/新文件名: a \(1\)\.mkv/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "取消下载" }));
    expect(onClose).toHaveBeenCalled();
    expect(postRequests(requests, "/api/download-task")).toHaveLength(0);

    // reopen and rename
    onClose.mockClear();
    cleanup();
    const second = installDownloadServer({
      exists: true,
      suggestedName: "a (1).mkv",
    });
    renderApp(
      <DownloadConfirmDialog
        items={[{ fileId: "f1", fileName: "a.mkv", resType: 1, fileSize: 1 }]}
        defaultDownloadDir="/d"
        defaultConcurrent={3}
        onClose={onClose}
      />,
    );
    await waitFor(() =>
      expect(screen.getByText(/下载文件到 NAS/)).toBeTruthy(),
    );
    fireEvent.click(screen.getByRole("button", { name: "立即下载到 NAS" }));
    await waitFor(() =>
      expect(screen.getByText("目标文件已存在")).toBeTruthy(),
    );
    fireEvent.click(screen.getByRole("button", { name: /保留两份/ }));
    await waitFor(() => expect(onClose).toHaveBeenCalled());
    expect(
      postRequests(second.requests, "/api/download-task")[0]?.body,
    ).toMatchObject({
      fileName: "a (1).mkv",
      fileId: "f1",
    });
  });

  it("overwrites from the duplicate dialog with the original name", async () => {
    const { requests } = installDownloadServer({ exists: true });
    const onClose = vi.fn();
    renderApp(
      <DownloadConfirmDialog
        items={[{ fileId: "f1", fileName: "a.mkv", resType: 1, fileSize: 1 }]}
        defaultDownloadDir="/d"
        defaultConcurrent={3}
        onClose={onClose}
      />,
    );
    await waitFor(() =>
      expect(screen.getByText(/下载文件到 NAS/)).toBeTruthy(),
    );
    fireEvent.click(screen.getByRole("button", { name: "立即下载到 NAS" }));
    await waitFor(() =>
      expect(screen.getByText("目标文件已存在")).toBeTruthy(),
    );
    fireEvent.click(screen.getByRole("button", { name: /覆盖原文件/ }));
    await waitFor(() => expect(onClose).toHaveBeenCalled());
    expect(postRequests(requests, "/api/download-task")[0]?.body).toMatchObject(
      {
        fileName: "a.mkv",
      },
    );
  });

  it("submits batches with the selected conflict policy and reports skipped/expanding counts", async () => {
    let result = {
      success: true,
      queuedCount: 2,
      skippedCount: 1,
      taskIds: ["t1", "t2"],
      expandingFolders: true,
    };
    const { requests } = installServer((req) => {
      if (req.path === "/api/settings" && req.method === "GET") {
        return { body: { ...settingsPayload, download_dir: "/d" } };
      }
      if (req.path === "/api/fs/browse") {
        return {
          body: {
            currentPath: "/d",
            folders: [],
            files: [],
            freeBytes: 100,
            totalBytes: 200,
          },
        };
      }
      if (req.path === "/api/batch-download-task") {
        return { body: result };
      }
      return undefined;
    });
    const onSubmitted = vi.fn();
    const onClose = vi.fn();
    renderApp(
      <DownloadConfirmDialog
        items={[
          { fileId: "f1", fileName: "a.mkv", resType: 1, fileSize: 10 },
          { fileId: "d1", fileName: "文件夹", resType: 2, fileSize: 0 },
        ]}
        defaultDownloadDir="/d"
        defaultConcurrent={3}
        onSubmitted={onSubmitted}
        onClose={onClose}
      />,
    );
    await waitFor(() =>
      expect(screen.getByText(/批量下载到 NAS \(共 2 项\)/)).toBeTruthy(),
    );
    const select = screen.getByLabelText(
      /同名文件处理策略/,
    ) as HTMLSelectElement;
    fireEvent.change(select, { target: { value: "rename" } });
    fireEvent.click(screen.getByRole("button", { name: /立即批量下载/ }));
    await waitFor(() => expect(onClose).toHaveBeenCalled());
    expect(onSubmitted).toHaveBeenCalledWith(
      "🚀 已加入 2 个下载任务到队列（已跳过 1 个同名文件），深层子目录正在后台持续加入队列！",
    );
    expect(postRequests(requests, "/api/batch-download-task")[0]?.body).toEqual(
      {
        items: [
          { fileId: "f1", fileName: "a.mkv", resType: 1, fileSize: 10 },
          { fileId: "d1", fileName: "文件夹", resType: 2, fileSize: 0 },
        ],
        targetDir: "/d",
        conflictPolicy: "rename",
      },
    );

    // failure surfaces an alert
    onClose.mockClear();
    result = {
      success: true,
      queuedCount: 0,
      skippedCount: 0,
      taskIds: [],
      expandingFolders: false,
    };
    cleanup();
    installServer((req) => {
      if (req.path === "/api/settings" && req.method === "GET") {
        return { body: { ...settingsPayload, download_dir: "/d" } };
      }
      if (req.path === "/api/fs/browse") {
        return {
          body: {
            currentPath: "/d",
            folders: [],
            files: [],
            freeBytes: 100,
            totalBytes: 200,
          },
        };
      }
      if (req.path === "/api/batch-download-task") {
        return { status: 400, body: { error: "批量下载条目过多" } };
      }
      return undefined;
    });
    renderApp(
      <DownloadConfirmDialog
        items={[
          { fileId: "f1", fileName: "a.mkv", resType: 1, fileSize: 10 },
          { fileId: "f2", fileName: "b.mkv", resType: 1, fileSize: 10 },
        ]}
        defaultDownloadDir="/d"
        defaultConcurrent={3}
        onClose={onClose}
      />,
    );
    await waitFor(() =>
      expect(screen.getByText(/批量下载到 NAS/)).toBeTruthy(),
    );
    fireEvent.click(screen.getByRole("button", { name: /立即批量下载/ }));
    await waitFor(() =>
      expect(screen.getByRole("alert").textContent).toContain(
        "批量下载提交失败",
      ),
    );
    expect(screen.getByRole("alert").textContent).toContain("批量下载条目过多");
    expect(onClose).not.toHaveBeenCalled();
  });

  it("warns and disables submit when the target disk has insufficient space", async () => {
    installDownloadServer({ freeBytes: 50, totalBytes: 1000 });
    renderApp(
      <DownloadConfirmDialog
        items={[
          { fileId: "f1", fileName: "big.mkv", resType: 1, fileSize: 500 },
        ]}
        defaultDownloadDir="/d"
        defaultConcurrent={3}
        onClose={() => {}}
      />,
    );
    await waitFor(() =>
      expect(screen.getByRole("alert").textContent).toContain("空间不足"),
    );
    expect(
      (
        screen.getByRole("button", {
          name: "立即下载到 NAS",
        }) as HTMLButtonElement
      ).disabled,
    ).toBe(true);
  });

  it("opens the NAS folder picker and applies the selected directory", async () => {
    installServer((req) => {
      if (req.path === "/api/fs/browse") {
        const params = new URLSearchParams(req.search);
        const path = params.get("path") ?? "";
        if (path === "") {
          return {
            body: {
              currentPath: "",
              folders: [
                {
                  name: "电影",
                  path: "/vol1/1000/光鸭网盘/电影",
                  is_dir: true,
                },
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
            freeBytes: 1000,
            totalBytes: 2000,
          },
        };
      }
      return undefined;
    });
    renderApp(
      <DownloadConfirmDialog
        items={[{ fileId: "f1", fileName: "a.mkv", resType: 1, fileSize: 1 }]}
        defaultDownloadDir="/vol1/1000/光鸭网盘"
        defaultConcurrent={3}
        onClose={() => {}}
      />,
    );
    await waitFor(() =>
      expect(screen.getByText("下载文件到 NAS")).toBeTruthy(),
    );
    fireEvent.click(screen.getByRole("button", { name: /浏览目录/ }));
    const dialogs = screen.getAllByRole("dialog");
    const picker = dialogs.find((d) =>
      d.textContent?.includes("选择 NAS 目录 / 文件夹"),
    );
    expect(picker).toBeTruthy();
    await waitFor(() =>
      expect(within(picker as HTMLElement).getByText("电影")).toBeTruthy(),
    );
    fireEvent.click(
      within(picker as HTMLElement).getByRole("button", { name: "电影" }),
    );
    fireEvent.click(
      within(picker as HTMLElement).getByRole("button", {
        name: "确定选择该目录",
      }),
    );
    await waitFor(() => expect(screen.getAllByRole("dialog")).toHaveLength(1));
    expect(
      (document.getElementById("dl-confirm-target") as HTMLInputElement).value,
    ).toBe("/vol1/1000/光鸭网盘/电影");
  });

  it("launches from the files-view prompt and closes on submit", async () => {
    installDownloadServer();
    renderApp(<DownloadFlow />);
    let opened = false;
    act(() => {
      opened = openDownloadPrompt([
        { fileId: "f1", fileName: "a.mkv", resType: 1, fileSize: 1 },
      ]);
    });
    expect(opened).toBe(true);
    await waitFor(() =>
      expect(screen.getByText("下载文件到 NAS")).toBeTruthy(),
    );
    fireEvent.click(screen.getByRole("button", { name: "立即下载到 NAS" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(openDownloadPrompt([])).toBe(false);
  });
});

describe("transfer poll group backpressure", () => {
  it("serializes jobs, keeps one in flight and applies completion-based cadence", async () => {
    vi.useFakeTimers();
    vi.spyOn(Math, "random").mockReturnValue(0);
    const group = new PollGroup();
    const events: string[] = [];
    let releaseFirst: (() => void) | undefined;
    const first = group.subscribe({
      period: 1500,
      jitter: 0.2,
      run: async () => {
        events.push("a-start");
        await new Promise<void>((resolve) => {
          releaseFirst = resolve;
        });
        events.push("a-end");
      },
    });
    const second = group.subscribe({
      period: 1500,
      jitter: 0.2,
      run: async () => {
        events.push("b-start");
      },
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1);
    });
    expect(events).toEqual(["a-start"]);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(3000);
    });
    expect(events).toEqual(["a-start"]);
    releaseFirst?.();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1);
    });
    expect(events).toEqual(["a-start", "a-end", "b-start"]);
    // next ticks happen only after completion + period
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1497);
    });
    expect(events.filter((e) => e === "a-start")).toHaveLength(1);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(3);
    });
    expect(events.filter((e) => e === "a-start")).toHaveLength(2);
    first.dispose();
    second.dispose();
  });

  it("pauses while hidden, aborts the in-flight request and resumes immediately", async () => {
    vi.useFakeTimers();
    const group = new PollGroup();
    const hidden = vi.spyOn(document, "hidden", "get").mockReturnValue(false);
    const signals: AbortSignal[] = [];
    let runs = 0;
    const sub = group.subscribe({
      period: 1500,
      jitter: 0,
      run: (signal) => {
        runs += 1;
        signals.push(signal);
        return new Promise<void>((_resolve, reject) => {
          signal.addEventListener("abort", () =>
            reject(new DOMException("aborted", "AbortError")),
          );
        });
      },
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1);
    });
    expect(runs).toBe(1);
    hidden.mockReturnValue(true);
    document.dispatchEvent(new Event("visibilitychange"));
    expect(signals[0]?.aborted).toBe(true);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(10000);
    });
    expect(runs).toBe(1);
    hidden.mockReturnValue(false);
    document.dispatchEvent(new Event("visibilitychange"));
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1);
    });
    expect(runs).toBe(2);
    sub.dispose();
  });

  it("aborts on watchdog timeout and on dispose without rescheduling", async () => {
    vi.useFakeTimers();
    const group = new PollGroup();
    const signals: AbortSignal[] = [];
    const sub = group.subscribe({
      period: 1500,
      jitter: 0,
      run: (signal) => {
        signals.push(signal);
        return new Promise<void>((_resolve, reject) => {
          signal.addEventListener("abort", () =>
            reject(new DOMException("aborted", "AbortError")),
          );
        });
      },
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(34999);
    });
    expect(signals[0]?.aborted).toBe(false);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(2);
    });
    expect(signals[0]?.aborted).toBe(true);
    sub.dispose();
    const runsAfterDispose = signals.length;
    await act(async () => {
      await vi.advanceTimersByTimeAsync(20000);
    });
    expect(signals.length).toBe(runsAfterDispose);
  });

  it("runs immediately on trigger and collapses duplicate triggers while active", async () => {
    vi.useFakeTimers();
    vi.spyOn(Math, "random").mockReturnValue(0);
    const group = new PollGroup();
    let runs = 0;
    let release: (() => void) | undefined;
    const sub = group.subscribe({
      period: 1500,
      jitter: 0.2,
      run: async () => {
        runs += 1;
        if (runs === 1) {
          await new Promise<void>((resolve) => {
            release = resolve;
          });
        }
      },
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1);
    });
    expect(runs).toBe(1);
    act(() => {
      sub.trigger();
      sub.trigger();
    });
    release?.();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1);
    });
    expect(runs).toBe(2);
    sub.dispose();
  });
});

describe("dialog and a11y behaviour", () => {
  it("limit dialog exposes labels and closes without saving on cancel", async () => {
    installServer();
    const onClose = vi.fn();
    renderApp(<LimitDialog onClose={onClose} />);
    await waitFor(() =>
      expect(screen.getByLabelText("下载限速 KB/s")).toBeTruthy(),
    );
    expect(screen.getByLabelText("上传限速 KB/s")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "取消" }));
    expect(onClose).toHaveBeenCalled();
  });
});

describe("download confirmation precheck safety", () => {
  const browseBody = {
    currentPath: "/d",
    folders: [],
    files: [],
    freeBytes: 100000,
    totalBytes: 200000,
  };
  function renderConfirm(onSubmitted = vi.fn(), onClose = vi.fn()) {
    renderApp(
      <DownloadConfirmDialog
        items={[
          { fileId: "f1", fileName: "a.mkv", resType: 1, fileSize: 1024 },
        ]}
        defaultDownloadDir="/d"
        defaultConcurrent={3}
        onSubmitted={onSubmitted}
        onClose={onClose}
      />,
    );
    return { onSubmitted, onClose };
  }
  async function waitDialog() {
    await waitFor(() =>
      expect(screen.getByText(/下载文件到 NAS/)).toBeTruthy(),
    );
  }

  it("401/403 precheck failures send zero settings or download writes and show a retryable error", async () => {
    let mode: "401" | "403" | "ok" = "401";
    const { requests } = installServer((req) => {
      if (req.path === "/api/fs/browse") return { body: browseBody };
      if (req.path === "/api/fs/check-file") {
        if (mode === "401")
          return { status: 401, body: { web_auth_required: true } };
        if (mode === "403") return { status: 403, body: { error: "无权限" } };
        return {
          body: { exists: false, path: "/d/a.mkv", suggestedName: "a.mkv" },
        };
      }
      if (req.path === "/api/download-task")
        return { body: { taskId: "task-1" } };
      return undefined;
    });
    const { onSubmitted } = renderConfirm();
    await waitDialog();
    // Requesting a pref change must still not write when the precheck fails.
    fireEvent.change(screen.getByLabelText(/同时下载任务上限/), {
      target: { value: "5" },
    });
    fireEvent.click(screen.getByRole("button", { name: "立即下载到 NAS" }));
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain("检查目标文件失败");
    expect(postRequests(requests, "/api/download-task")).toHaveLength(0);
    expect(postRequests(requests, "/api/settings")).toHaveLength(0);
    expect(onSubmitted).not.toHaveBeenCalled();
    expect(screen.queryByText(/已成功添加到本地 NAS 下载队列/)).toBeNull();

    // 403: still zero writes, visible error and retry works once allowed.
    mode = "403";
    const before = requests.length;
    fireEvent.click(screen.getByRole("button", { name: "立即下载到 NAS" }));
    await waitFor(() =>
      expect(screen.getByRole("alert").textContent).toContain("无权限"),
    );
    expect(
      postRequests(requests.slice(before), "/api/download-task"),
    ).toHaveLength(0);
    expect(postRequests(requests.slice(before), "/api/settings")).toHaveLength(
      0,
    );

    mode = "ok";
    fireEvent.click(screen.getByRole("button", { name: "立即下载到 NAS" }));
    await waitFor(() => expect(onSubmitted).toHaveBeenCalledTimes(1));
    expect(postRequests(requests, "/api/download-task")).toHaveLength(1);
    expect(postRequests(requests, "/api/settings")).toHaveLength(1);
  });

  it("aborting or changing the session generation during precheck stops all writes", async () => {
    let resolveCheck: ((response: Response) => void) | undefined;
    const pending = new Promise<Response>((resolve) => {
      resolveCheck = resolve;
    });
    let checkCalls = 0;
    const { requests } = installServer((req) => {
      if (req.path === "/api/fs/browse") return { body: browseBody };
      if (req.path === "/api/fs/check-file") {
        checkCalls += 1;
        return pending;
      }
      return undefined;
    });
    const { onSubmitted } = renderConfirm();
    await waitDialog();
    fireEvent.click(screen.getByRole("button", { name: "立即下载到 NAS" }));
    await waitFor(() => expect(checkCalls).toBe(1));
    // Simulate Web lock / cloud account switch invalidating the session.
    cancelSessionRequests();
    resolveCheck?.(
      new Response(
        JSON.stringify({
          exists: false,
          path: "/d/a.mkv",
          suggestedName: "a.mkv",
        }),
        { status: 200, headers: { "content-type": "application/json" } },
      ),
    );
    await waitFor(() =>
      expect(screen.getByRole("alert").textContent).toContain("登录状态已变化"),
    );
    expect(postRequests(requests, "/api/download-task")).toHaveLength(0);
    expect(postRequests(requests, "/api/settings")).toHaveLength(0);
    expect(onSubmitted).not.toHaveBeenCalled();
    void resolveCheck;
  });

  it("settings write failure after a passed precheck sends no download write", async () => {
    const { requests } = installServer((req) => {
      if (req.path === "/api/fs/browse") return { body: browseBody };
      if (req.path === "/api/fs/check-file")
        return {
          body: { exists: false, path: "/d/a.mkv", suggestedName: "a.mkv" },
        };
      if (req.path === "/api/settings" && req.method === "POST")
        return { status: 403, body: { error: "设置只读" } };
      if (req.path === "/api/download-task")
        return { body: { taskId: "task-1" } };
      return undefined;
    });
    const { onSubmitted } = renderConfirm();
    await waitDialog();
    fireEvent.change(screen.getByLabelText(/同时下载任务上限/), {
      target: { value: "5" },
    });
    fireEvent.click(screen.getByRole("button", { name: "立即下载到 NAS" }));
    await waitFor(() =>
      expect(screen.getByRole("alert").textContent).toContain(
        "保存下载设置失败",
      ),
    );
    expect(postRequests(requests, "/api/download-task")).toHaveLength(0);
    expect(postRequests(requests, "/api/settings")).toHaveLength(1);
    expect(onSubmitted).not.toHaveBeenCalled();
  });

  it("a precheck response arriving after unmount cannot submit", async () => {
    let resolveCheck: ((response: Response) => void) | undefined;
    const pending = new Promise<Response>((resolve) => {
      resolveCheck = resolve;
    });
    const { requests } = installServer((req) => {
      if (req.path === "/api/fs/browse") return { body: browseBody };
      if (req.path === "/api/fs/check-file") return pending;
      return undefined;
    });
    const { unmount } = renderApp(
      <DownloadConfirmDialog
        items={[{ fileId: "f1", fileName: "a.mkv", resType: 1, fileSize: 1 }]}
        defaultDownloadDir="/d"
        defaultConcurrent={3}
        onClose={vi.fn()}
      />,
    );
    await waitDialog();
    fireEvent.click(screen.getByRole("button", { name: "立即下载到 NAS" }));
    await waitFor(() =>
      expect(requests.some((r) => r.path === "/api/fs/check-file")).toBe(true),
    );
    unmount();
    resolveCheck?.(
      new Response(
        JSON.stringify({
          exists: false,
          path: "/d/a.mkv",
          suggestedName: "a.mkv",
        }),
        { status: 200, headers: { "content-type": "application/json" } },
      ),
    );
    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(postRequests(requests, "/api/download-task")).toHaveLength(0);
  });
});
