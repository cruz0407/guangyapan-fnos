import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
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
import { Notifications } from "../../shared/ui";
import { IntegrationCard } from "./IntegrationCard";

beforeAll(() => {
  if (typeof HTMLDialogElement.prototype.showModal !== "function") {
    Object.defineProperty(HTMLDialogElement.prototype, "showModal", {
      configurable: true,
      value(this: HTMLDialogElement) {
        this.setAttribute("open", "");
      },
    });
  }
  if (typeof HTMLDialogElement.prototype.close !== "function") {
    Object.defineProperty(HTMLDialogElement.prototype, "close", {
      configurable: true,
      value(this: HTMLDialogElement) {
        this.removeAttribute("open");
      },
    });
  }
});

function json(payload: unknown, status = 200): Response {
  return Response.json(payload, { status });
}

interface FakeIntegrationServer {
  enabled: boolean;
  requests: Array<Record<string, unknown>>;
  clients: Array<Record<string, unknown>>;
  calls: Array<{ method: string; path: string; body?: unknown }>;
  toggleResponse?: () => Response | Promise<Response>;
  actionResponses?: Record<string, () => Response | Promise<Response>>;
  configResponse?: () => Response | Promise<Response>;
}

function installServer(initial: Partial<FakeIntegrationServer> = {}) {
  const server: FakeIntegrationServer = {
    enabled: false,
    requests: [],
    clients: [],
    calls: [],
    ...initial,
  };
  const fetchMock = vi.fn(
    async (input: RequestInfo | URL, init?: RequestInit) => {
      let raw: string;
      if (typeof input === "string") raw = input;
      else if (input instanceof URL) raw = input.href;
      else raw = input.url;
      const url = new URL(raw);
      const method = init?.method ?? "GET";
      const bodyText = typeof init?.body === "string" ? init.body : undefined;
      let body: unknown;
      if (bodyText) body = JSON.parse(bodyText);
      server.calls.push({ method, path: url.pathname, body });

      if (url.pathname === "/api/integration-config") {
        if (method === "GET") {
          if (server.configResponse) return server.configResponse();
          return json({ enabled: server.enabled });
        }
        if (method === "POST") {
          if (server.toggleResponse) return server.toggleResponse();
          const next = Boolean(
            (body as { enabled?: boolean } | undefined)?.enabled,
          );
          server.enabled = next;
          return json({ success: true, enabled: next });
        }
      }
      if (url.pathname === "/api/integration/pair/requests" && method === "GET")
        return json({ requests: server.requests });
      if (url.pathname === "/api/integration/clients" && method === "GET")
        return json({ clients: server.clients });

      const approve = url.pathname.match(
        /^\/api\/integration\/pair\/requests\/(.+)\/approve$/,
      );
      if (approve && method === "POST") {
        if (server.actionResponses?.approve)
          return server.actionResponses.approve();
        const id = decodeURIComponent(approve[1] ?? "");
        server.requests = server.requests.filter(
          (item) => item.request_id !== id,
        );
        return json({
          status: "approved",
          request_id: id,
          approved_dir: "/vol1/1000/media",
        });
      }
      const reject = url.pathname.match(
        /^\/api\/integration\/pair\/requests\/(.+)\/reject$/,
      );
      if (reject && method === "POST") {
        if (server.actionResponses?.reject)
          return server.actionResponses.reject();
        const id = decodeURIComponent(reject[1] ?? "");
        server.requests = server.requests.filter(
          (item) => item.request_id !== id,
        );
        return json({ status: "rejected", request_id: id });
      }
      const revoke = url.pathname.match(/^\/api\/integration\/clients\/(.+)$/);
      if (revoke && method === "DELETE") {
        if (server.actionResponses?.revoke)
          return server.actionResponses.revoke();
        const id = decodeURIComponent(revoke[1] ?? "");
        server.clients = server.clients.filter((item) => item.client_id !== id);
        return json({ success: true, client_id: id, revoked: true });
      }
      throw new Error(`unexpected ${method} ${url.pathname}`);
    },
  );
  vi.stubGlobal("fetch", fetchMock);
  return { server, fetchMock };
}

function renderCard() {
  const client = createClient();
  const view = render(
    <QueryClientProvider client={client}>
      <Notifications>
        <IntegrationCard />
      </Notifications>
    </QueryClientProvider>,
  );
  return { client, ...view };
}

async function flush() {
  await act(async () => {
    for (let i = 0; i < 12; i += 1) await Promise.resolve();
  });
}

const sampleRequests = [
  {
    request_id: "pair-one",
    client_name: "JavSP",
    client_version: "2.1.0",
    source_ip: "192.168.1.9",
    proposed_dir: "/vol1/1000/media",
    created_at: 100,
    remaining_seconds: 120,
  },
];

const sampleClients = [
  {
    client_id: "client-one",
    client_name: "EmbyLink",
    client_version: "2.0.0",
    source_ip: "192.168.1.8",
    approved_dir: "/vol1/1000/media",
    connected_at: 50,
    last_seen_at: 90,
  },
];

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

describe("IntegrationCard loading and states", () => {
  it("disabled state shows notice, hides lists and never fetches integration APIs", async () => {
    const { server, fetchMock } = installServer({ enabled: false });
    renderCard();
    await screen.findByText("联动接口已关闭，打开开关后外部客户端即可发起配对");
    expect(server.calls.map((call) => `${call.method} ${call.path}`)).toEqual([
      "GET /api/integration-config",
    ]);
    expect(screen.getByText("未启用")).toBeTruthy();
    const toggle = screen.getByRole("switch", {
      name: "启用联动接口",
    }) as HTMLInputElement;
    expect(toggle.checked).toBe(false);
    expect(screen.queryByText("待确认配对请求")).toBeNull();
    expect(screen.queryByText("已连接客户端")).toBeNull();
    const text = document.body.textContent ?? "";
    expect(text).not.toContain("HTTPS_PROXY");
    expect(text).not.toContain("SSL_CERT_FILE");
    expect(text).not.toContain("隔离代理");
    expect(text).not.toContain("回环代理");
    expect(text).not.toContain("config.json");
    expect(fetchMock).toHaveBeenCalledTimes(1);
  });

  it("enabled state renders pending requests and clients with accessible actions", async () => {
    const { server } = installServer({
      enabled: true,
      requests: sampleRequests,
      clients: sampleClients,
    });
    renderCard();
    await screen.findByText("待确认 1");
    expect(screen.getByText("JavSP v2.1.0")).toBeTruthy();
    expect(screen.getByText("EmbyLink v2.0.0")).toBeTruthy();
    expect(screen.getByText(/192\.168\.1\.9/)).toBeTruthy();
    expect(screen.getAllByText("/vol1/1000/media")).toHaveLength(2);
    expect(screen.getByText("剩余有效期: 2 分 0 秒")).toBeTruthy();
    expect(screen.getByText(/来源: 192\.168\.1\.8 · 连接时间:/)).toBeTruthy();
    expect(
      screen.getByRole("button", { name: "同意 JavSP 的配对请求" }),
    ).toBeTruthy();
    expect(
      screen.getByRole("button", { name: "拒绝 JavSP 的配对请求" }),
    ).toBeTruthy();
    expect(
      screen.getByRole("button", { name: "断开并吊销 EmbyLink" }),
    ).toBeTruthy();
    expect(server.calls.map((call) => call.path)).toEqual([
      "/api/integration-config",
      "/api/integration/pair/requests",
      "/api/integration/clients",
    ]);
  });

  it("shows empty list copy and 未连接 badge when enabled with no records", async () => {
    installServer({ enabled: true });
    renderCard();
    await screen.findByText("未连接");
    expect(screen.getByText("暂无待确认请求")).toBeTruthy();
    expect(screen.getByText("暂无已连接客户端")).toBeTruthy();
  });

  it("shows load failure, retries and recovers", async () => {
    let attempts = 0;
    const { server } = installServer({
      enabled: false,
      configResponse: () => {
        attempts += 1;
        if (attempts === 1) return json({ error: "配置读取失败" }, 500);
        return json({ enabled: false });
      },
    });
    renderCard();
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain("加载联动授权信息失败: 配置读取失败");
    fireEvent.click(screen.getByRole("button", { name: "重试" }));
    await screen.findByText("联动接口已关闭，打开开关后外部客户端即可发起配对");
    expect(attempts).toBe(2);
    expect(
      server.calls.filter((call) => call.path === "/api/integration-config")
        .length,
    ).toBe(2);
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("stops polling after unmount", async () => {
    vi.useFakeTimers();
    const { server } = installServer({ enabled: false });
    const { unmount } = renderCard();
    await flush();
    expect(server.calls).toHaveLength(1);
    unmount();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(20000);
    });
    expect(server.calls).toHaveLength(1);
  });
});

describe("IntegrationCard enable switch", () => {
  it("POSTs boolean, disables while busy, refreshes lists and notifies", async () => {
    let resolveToggle: ((response: Response) => void) | undefined;
    const pending = new Promise<Response>((resolve) => {
      resolveToggle = resolve;
    });
    const { server } = installServer({
      enabled: false,
      toggleResponse: () => pending,
    });
    renderCard();
    await screen.findByText("联动接口已关闭，打开开关后外部客户端即可发起配对");
    const toggle = screen.getByRole("switch", {
      name: "启用联动接口",
    }) as HTMLInputElement;
    fireEvent.click(toggle);
    await waitFor(() =>
      expect(server.calls.some((call) => call.method === "POST")).toBe(true),
    );
    expect(toggle.disabled).toBe(true);
    const postCall = server.calls.find((call) => call.method === "POST");
    expect(postCall).toEqual({
      method: "POST",
      path: "/api/integration-config",
      body: { enabled: true },
    });
    fireEvent.click(toggle);
    expect(server.calls.filter((call) => call.method === "POST")).toHaveLength(
      1,
    );
    server.enabled = true;
    resolveToggle?.(json({ success: true, enabled: true }));
    await screen.findByText("已开启联动接口，外部客户端现在可以发起配对");
    await waitFor(() => expect(toggle.checked).toBe(true));
    await waitFor(() => expect(screen.getByText("未连接")).toBeTruthy());
    expect(toggle.disabled).toBe(false);
  });

  it("requires confirmation before disabling and cancel keeps state with no POST", async () => {
    const { server } = installServer({
      enabled: true,
      requests: sampleRequests,
      clients: sampleClients,
    });
    renderCard();
    await screen.findByText("待确认 1");
    const toggle = screen.getByRole("switch", {
      name: "启用联动接口",
    }) as HTMLInputElement;
    fireEvent.click(toggle);
    expect(
      screen.getByRole("heading", { name: "关闭联动接口？" }),
    ).toBeTruthy();
    expect(screen.getByText(/已连接的客户端绑定与作业数据会保留/)).toBeTruthy();
    expect(server.calls.filter((call) => call.method === "POST")).toHaveLength(
      0,
    );
    fireEvent.click(screen.getByRole("button", { name: "取消" }));
    expect(
      screen.queryByRole("heading", { name: "关闭联动接口？" }),
    ).toBeNull();
    expect(toggle.checked).toBe(true);
    expect(server.calls.filter((call) => call.method === "POST")).toHaveLength(
      0,
    );
  });

  it("confirming disable POSTs false, clears lists and rolls UI back on failure", async () => {
    const { server } = installServer({
      enabled: true,
      requests: sampleRequests,
      clients: sampleClients,
    });
    renderCard();
    await screen.findByText("待确认 1");
    const toggle = screen.getByRole("switch", {
      name: "启用联动接口",
    }) as HTMLInputElement;

    server.toggleResponse = () => json({ error: "保存联动开关配置失败" }, 500);
    fireEvent.click(toggle);
    fireEvent.click(screen.getByRole("button", { name: "确认关闭联动接口" }));
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain(
      "切换联动接口失败: 保存联动开关配置失败",
    );
    expect(toggle.checked).toBe(true);
    expect(toggle.disabled).toBe(false);
    expect(screen.getByText("待确认 1")).toBeTruthy();

    server.toggleResponse = undefined;
    fireEvent.click(toggle);
    fireEvent.click(screen.getByRole("button", { name: "确认关闭联动接口" }));
    await screen.findByText("已关闭联动接口");
    await waitFor(() => expect(toggle.checked).toBe(false));
    expect(screen.getByText("未启用")).toBeTruthy();
    expect(screen.queryByText("待确认配对请求")).toBeNull();
    expect(
      server.calls.filter((call) => call.method === "POST").at(-1)?.body,
    ).toEqual({ enabled: false });
  });
});

describe("IntegrationCard pairing actions", () => {
  it("approves a request with encoded id, guards duplicates and refreshes", async () => {
    let resolveApprove: ((response: Response) => void) | undefined;
    const pending = new Promise<Response>((resolve) => {
      resolveApprove = resolve;
    });
    const { server } = installServer({
      enabled: true,
      requests: [{ ...sampleRequests[0], request_id: "pair one/1" }],
      actionResponses: { approve: () => pending },
    });
    renderCard();
    const approve = await screen.findByRole("button", {
      name: "同意 JavSP 的配对请求",
    });
    fireEvent.click(approve);
    await waitFor(() =>
      expect(server.calls.some((call) => call.path.includes("/approve"))).toBe(
        true,
      ),
    );
    const approveCall = server.calls.find((call) =>
      call.path.includes("/approve"),
    );
    expect(approveCall?.method).toBe("POST");
    expect(approveCall?.path).toBe(
      `/api/integration/pair/requests/${encodeURIComponent("pair one/1")}/approve`,
    );
    expect(approveCall?.body).toEqual({});
    expect((approve as HTMLButtonElement).disabled).toBe(true);
    fireEvent.click(approve);
    expect(
      server.calls.filter((call) => call.path.includes("/approve")),
    ).toHaveLength(1);
    server.requests = [];
    resolveApprove?.(
      json({
        status: "approved",
        request_id: "pair one/1",
        approved_dir: "/vol1/1000/media",
      }),
    );
    await screen.findByText("已批准联动连接，等待客户端取回凭据");
    await screen.findByText("暂无待确认请求");
    expect(screen.queryByText("JavSP v2.1.0")).toBeNull();
  });

  it("rejects only after confirmation and requires revoke confirmation for clients", async () => {
    const { server } = installServer({
      enabled: true,
      requests: sampleRequests,
      clients: sampleClients,
    });
    renderCard();
    await screen.findByText("待确认 1");
    fireEvent.click(
      screen.getByRole("button", { name: "拒绝 JavSP 的配对请求" }),
    );
    expect(
      screen.getByRole("heading", { name: "拒绝联动配对请求？" }),
    ).toBeTruthy();
    expect(server.calls.some((call) => call.path.includes("/reject"))).toBe(
      false,
    );
    fireEvent.click(screen.getByRole("button", { name: "确认拒绝" }));
    await screen.findByText("已拒绝联动配对请求");
    await screen.findByText("暂无待确认请求");
    const rejectCall = server.calls.find((call) =>
      call.path.includes("/reject"),
    );
    expect(rejectCall?.path).toBe(
      "/api/integration/pair/requests/pair-one/reject",
    );
    expect(rejectCall?.body).toEqual({});

    fireEvent.click(
      screen.getByRole("button", { name: "断开并吊销 EmbyLink" }),
    );
    expect(
      screen.getByRole("heading", { name: "断开并吊销客户端？" }),
    ).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "确认断开并吊销" }));
    await screen.findByText("已断开并吊销客户端凭据");
    await screen.findByText("暂无已连接客户端");
    const revokeCall = server.calls.find((call) => call.method === "DELETE");
    expect(revokeCall?.path).toBe("/api/integration/clients/client-one");
    expect(screen.getByText("未连接")).toBeTruthy();
  });

  it("shows action failure feedback and re-enables controls", async () => {
    const { server } = installServer({
      enabled: true,
      requests: sampleRequests,
      actionResponses: {
        approve: () =>
          json(
            { error: "配对请求已过期", code: "expired", status: "expired" },
            410,
          ),
      },
    });
    renderCard();
    const approve = await screen.findByRole("button", {
      name: "同意 JavSP 的配对请求",
    });
    fireEvent.click(approve);
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain("批准失败: 配对请求已过期");
    expect(server.requests).toHaveLength(1);
    await waitFor(() =>
      expect((approve as HTMLButtonElement).disabled).toBe(false),
    );
    expect(
      screen.getByRole("button", { name: "拒绝 JavSP 的配对请求" }),
    ).toBeTruthy();
  });

  it("manual refresh reloads state and reports refresh failures", async () => {
    const { server } = installServer({ enabled: false });
    renderCard();
    await screen.findByText("未启用");
    fireEvent.click(screen.getByRole("button", { name: "🔄 刷新联动授权" }));
    await waitFor(() =>
      expect(
        server.calls.filter((call) => call.path === "/api/integration-config"),
      ).toHaveLength(2),
    );
    server.configResponse = () => json({ error: "刷新失败" }, 500);
    fireEvent.click(screen.getByRole("button", { name: "🔄 刷新联动授权" }));
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain("加载联动授权信息失败: 刷新失败");
  });
});
