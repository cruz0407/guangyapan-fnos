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
import { UpdateCard } from "./UpdateCard";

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

const releaseUrl = "https://github.com/cruz0407/guangyapan-fnos/releases";
const fingerprint = "sha256:0123456789abcdef0123456789abcdef";

const versionNoUpdate = {
  current_version: "1.3.42",
  latest_version: "1.3.42",
  has_update: false,
  release_url: releaseUrl,
  release_title: "",
  release_notes: "",
  published_at: "",
  error: null,
};

const versionHasUpdate = {
  current_version: "1.3.42",
  latest_version: "1.10.0",
  has_update: true,
  release_url: `${releaseUrl}/tag/v1.10.0`,
  release_title: "Release 1.10.0",
  release_notes: "notes",
  published_at: "2025-01-01T00:00:00Z",
  error: null,
};

const idleStatus = {
  ok: true,
  supported: true,
  support_reason: "",
  fallback_manual: false,
  release_url: releaseUrl,
  stage: "idle",
  progress: 0,
  message: "尚未开始更新",
  needs_confirmation: false,
  fingerprint: "",
  target_version: "",
  current_version: "1.3.42",
  package_sha256: "",
  error: "",
  active: false,
  stale: false,
  can_retry: true,
};

interface UpdateServer {
  versionPayload: unknown;
  statusPayload: unknown;
  versionOverride: null | (() => Response | Promise<Response>);
  statusOverride: null | (() => Response | Promise<Response>);
  startOverride: null | (() => Response | Promise<Response>);
  confirmOverride: null | (() => Response | Promise<Response>);
  versionUrls: string[];
  statusCalls: number;
  startBodies: unknown[];
  confirmBodies: unknown[];
}

function installServer(initial: Partial<UpdateServer> = {}) {
  const server: UpdateServer = {
    versionPayload: versionNoUpdate,
    statusPayload: idleStatus,
    versionOverride: null,
    statusOverride: null,
    startOverride: null,
    confirmOverride: null,
    versionUrls: [],
    statusCalls: 0,
    startBodies: [],
    confirmBodies: [],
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
      const body =
        typeof init?.body === "string" ? JSON.parse(init.body) : undefined;
      if (url.pathname === "/api/version/check") {
        server.versionUrls.push(`${url.pathname}${url.search}`);
        if (server.versionOverride) return server.versionOverride();
        return json(server.versionPayload);
      }
      if (url.pathname === "/api/update/status") {
        server.statusCalls += 1;
        if (server.statusOverride) return server.statusOverride();
        return json(server.statusPayload);
      }
      if (url.pathname === "/api/update/start" && method === "POST") {
        server.startBodies.push(body);
        if (server.startOverride) return server.startOverride();
        return json({
          ok: true,
          stage: "checking",
          target_version: "1.10.0",
          current_version: "1.3.42",
        });
      }
      if (url.pathname === "/api/update/confirm" && method === "POST") {
        server.confirmBodies.push(body);
        if (server.confirmOverride) return server.confirmOverride();
        return json({
          ok: true,
          stage: "installing",
          target_version: "1.10.0",
        });
      }
      throw new Error(`unexpected ${method} ${url.pathname}`);
    },
  );
  vi.stubGlobal("fetch", fetchMock);
  return { server, fetchMock };
}

function renderUpdate(version = "1.9.9", githubUrl?: string) {
  const client = createClient();
  const view = render(
    <QueryClientProvider client={client}>
      <Notifications>
        <UpdateCard version={version} githubUrl={githubUrl} />
      </Notifications>
    </QueryClientProvider>,
  );
  return { client, ...view };
}

async function settle() {
  await act(async () => {
    for (let i = 0; i < 20; i += 1) await Promise.resolve();
  });
}

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

describe("UpdateCard version and about area", () => {
  it("renders the runtime version, web access info and latest-version state", async () => {
    const { server } = installServer();
    const view = renderUpdate(
      "1.9.9",
      "https://github.com/cruz0407/guangyapan-fnos",
    );
    await screen.findByText("已是最新版本");
    await waitFor(() => expect(screen.getByText(/为最新版本/)).toBeTruthy());
    expect(screen.getByText("v1.9.9")).toBeTruthy();
    expect(view.container.textContent).not.toContain("v1.2.8");
    expect(view.container.textContent).not.toContain("chaos");
    expect(view.container.textContent).not.toContain("深度适配打造");
    expect(screen.getByText("已是最新版本")).toBeTruthy();
    expect(
      screen
        .getByRole("link", { name: "GitHub 官方发布源" })
        .getAttribute("href"),
    ).toBe("https://github.com/cruz0407/guangyapan-fnos");
    expect(screen.getByRole("link", { name: location.origin })).toBeTruthy();
    expect(view.container.textContent?.includes("当前端口: ")).toBe(true);
    expect(server.versionUrls).toEqual(["/api/version/check"]);
    expect(screen.queryByRole("button", { name: "🚀 立即更新" })).toBeNull();
    expect(
      screen.queryByRole("link", { name: "⬇️ 立即获取最新包" }),
    ).toBeNull();
    const check = screen.getByRole("button", {
      name: "🔄 检查最新版本",
    }) as HTMLButtonElement;
    expect(check.disabled).toBe(false);
  });

  it("shows available update with install and manual download, manual force check", async () => {
    const { server } = installServer({
      versionPayload: versionHasUpdate,
    });
    renderUpdate();
    await screen.findByText("发现新版本 v1.10.0");
    expect(screen.getByText(/Release 1\.10\.0/)).toBeTruthy();
    const install = screen.getByRole("button", { name: "🚀 立即更新" });
    expect((install as HTMLButtonElement).disabled).toBe(false);
    expect(
      screen
        .getByRole("link", { name: "⬇️ 立即获取最新包" })
        .getAttribute("href"),
    ).toBe(`${releaseUrl}/tag/v1.10.0`);

    server.versionPayload = {
      ...versionHasUpdate,
      latest_version: "1.11.0",
      release_title: "Release 1.11.0",
      release_url: `${releaseUrl}/tag/v1.11.0`,
    };
    fireEvent.click(screen.getByRole("button", { name: "🔄 检查最新版本" }));
    await screen.findByText("发现新版本 v1.11.0");
    expect(server.versionUrls).toEqual([
      "/api/version/check",
      "/api/version/check?force=1",
    ]);
    expect(screen.getByText("发现新版本 v1.11.0！")).toBeTruthy();
  });

  it("recovers an HTTP 200 version failure payload and shows its hint", async () => {
    const { server } = installServer({
      versionPayload: {
        ...versionNoUpdate,
        error: "无法连接 GitHub API",
        error_hint: "请直接访问 GitHub Releases 页面查看最新发布包",
      },
    });
    renderUpdate();
    await screen.findByText(/请直接访问 GitHub Releases 页面/);
    expect(screen.getByText("已是最新版本")).toBeTruthy();
    expect(screen.queryByRole("alert")).toBeNull();
    server.versionPayload = versionHasUpdate;
    fireEvent.click(screen.getByRole("button", { name: "🔄 检查最新版本" }));
    await screen.findByText("发现新版本 v1.10.0");
  });

  it("shows detection restricted state when the version request rejects", async () => {
    const { server } = installServer({
      versionOverride: () => Promise.reject(new Error("network down")),
    });
    renderUpdate();
    await screen.findByText("检测受限");
    expect(screen.getByText(/网络异常或 GitHub 连接受限/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "🔄 检查最新版本" }));
    await screen.findByText("检查更新超时，请直接访问 GitHub 页面");
    expect(server.versionUrls).toEqual([
      "/api/version/check",
      "/api/version/check?force=1",
    ]);
  });
});

describe("UpdateCard install and confirmation", () => {
  it("starts an update, posts empty body, shows progress and disables duplicate starts", async () => {
    const { server } = installServer({ versionPayload: versionHasUpdate });
    renderUpdate();
    await screen.findByText("发现新版本 v1.10.0");
    server.statusOverride = () =>
      json({
        ...idleStatus,
        stage: "downloading",
        progress: 35,
        message: "正在下载更新包...",
        target_version: "1.10.0",
        active: true,
      });
    fireEvent.click(screen.getByRole("button", { name: "🚀 立即更新" }));
    await waitFor(() => expect(server.startBodies).toHaveLength(1));
    expect(server.startBodies[0]).toEqual({});
    await screen.findByText("⬇️ 正在下载更新包");
    expect(screen.getByText("35%")).toBeTruthy();
    expect(
      screen
        .getByRole("progressbar", { name: "更新进度" })
        .getAttribute("aria-valuenow"),
    ).toBe("35");
    expect(screen.getByText("正在下载更新包...")).toBeTruthy();
    const running = screen.getByRole("button", {
      name: "⏳ 更新中...",
    }) as HTMLButtonElement;
    expect(running.disabled).toBe(true);
    fireEvent.click(running);
    expect(server.startBodies).toHaveLength(1);
  });

  it("guards against duplicate start clicks while the start request is in flight", async () => {
    let resolveStart: ((response: Response) => void) | undefined;
    const pending = new Promise<Response>((resolve) => {
      resolveStart = resolve;
    });
    const { server } = installServer({
      versionPayload: versionHasUpdate,
      startOverride: () => pending,
    });
    renderUpdate();
    await screen.findByText("发现新版本 v1.10.0");
    fireEvent.click(screen.getByRole("button", { name: "🚀 立即更新" }));
    await waitFor(() => expect(server.startBodies).toHaveLength(1));
    const starting = screen.getByRole("button", {
      name: "⏳ 正在启动更新...",
    }) as HTMLButtonElement;
    expect(starting.disabled).toBe(true);
    fireEvent.click(starting);
    expect(server.startBodies).toHaveLength(1);
    resolveStart?.(
      json({
        ok: true,
        stage: "checking",
        target_version: "1.10.0",
        current_version: "1.3.42",
      }),
    );
    await waitFor(() =>
      expect(screen.queryByText("⏳ 正在启动更新...")).toBeNull(),
    );
  });

  it("keeps manual download fallback when start is unsupported and reports the reason", async () => {
    const { server } = installServer({
      versionPayload: versionHasUpdate,
      startOverride: () =>
        json(
          {
            error:
              "当前环境缺少 systemd-run，无法后台执行更新，请手动下载安装包更新",
            unsupported: true,
            fallback_manual: true,
            release_url: releaseUrl,
          },
          400,
        ),
    });
    renderUpdate();
    await screen.findByText("发现新版本 v1.10.0");
    fireEvent.click(screen.getByRole("button", { name: "🚀 立即更新" }));
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain("systemd-run");
    expect(screen.getByText("应用内自动更新不可用")).toBeTruthy();
    expect(screen.getAllByText(/systemd-run/).length).toBeGreaterThan(0);
    const download = screen.getByRole("link", { name: "⬇️ 立即获取最新包" });
    expect(download.getAttribute("href")).toBe(releaseUrl);
    const retry = screen.getByRole("button", {
      name: "🚀 立即更新",
    }) as HTMLButtonElement;
    expect(retry.disabled).toBe(false);
    expect(server.startBodies).toEqual([{}]);
  });

  it("renders unsupported server status with reason and hides install", async () => {
    installServer({
      versionPayload: versionHasUpdate,
      statusPayload: {
        ...idleStatus,
        supported: false,
        fallback_manual: true,
        stage: "unsupported",
        support_reason: "未检测到 fnOS 应用中心服务，请手动下载安装包更新",
        target_version: "1.10.0",
        active: false,
      },
    });
    renderUpdate();
    await screen.findByText("ℹ️ 当前环境不支持应用内自动更新");
    expect(screen.queryByRole("button", { name: "🚀 立即更新" })).toBeNull();
    expect(
      screen.getByRole("link", { name: "⬇️ 立即获取最新包" }),
    ).toBeTruthy();
    expect(
      screen.getByText(/应用内自动更新不可用：未检测到 fnOS 应用中心服务/),
    ).toBeTruthy();
    expect(
      screen.getByText("未检测到 fnOS 应用中心服务，请手动下载安装包更新"),
    ).toBeTruthy();
  });

  it("requires fingerprint confirmation with cancel/reopen and submits only fingerprint", async () => {
    const { server } = installServer({
      versionPayload: versionHasUpdate,
      statusPayload: {
        ...idleStatus,
        stage: "awaiting_confirmation",
        progress: 70,
        message: "检测到未签名安装包，需要您确认后才能继续安装",
        needs_confirmation: true,
        fingerprint,
        target_version: "1.10.0",
        active: false,
        stale: false,
      },
    });
    renderUpdate();
    await screen.findByRole("heading", { name: "确认安装未签名更新包" });
    expect(screen.getByText("v1.10.0")).toBeTruthy();
    expect(screen.getByText(fingerprint)).toBeTruthy();
    expect(
      screen
        .getByRole("link", { name: "前往 GitHub Releases 手动下载" })
        .getAttribute("href"),
    ).toBe(releaseUrl);
    const waiting = screen.getByRole("button", {
      name: "⏳ 等待确认",
    }) as HTMLButtonElement;
    expect(waiting.disabled).toBe(true);

    fireEvent.click(screen.getByRole("button", { name: "取消" }));
    expect(
      screen.queryByRole("heading", { name: "确认安装未签名更新包" }),
    ).toBeNull();
    expect(server.confirmBodies).toHaveLength(0);
    const reopen = screen.getByRole("button", { name: "✅ 确认继续更新" });
    fireEvent.click(reopen);
    expect(
      screen.getByRole("heading", { name: "确认安装未签名更新包" }),
    ).toBeTruthy();

    server.statusOverride = () =>
      json({
        ...idleStatus,
        stage: "installing",
        progress: 80,
        message: "正在安装更新...",
        target_version: "1.10.0",
        active: true,
      });
    fireEvent.click(
      screen.getByRole("button", { name: "✅ 我已核对指纹，确认安装" }),
    );
    await waitFor(() => expect(server.confirmBodies).toHaveLength(1));
    expect(server.confirmBodies[0]).toEqual({ fingerprint });
    await screen.findByText("⚙️ 正在安装更新");
    expect(
      screen.queryByRole("heading", { name: "确认安装未签名更新包" }),
    ).toBeNull();
    await waitFor(() => expect(screen.getByText("80%")).toBeTruthy(), {
      timeout: 3000,
    });
  });

  it("keeps confirm open on failure and allows a successful retry", async () => {
    const { server } = installServer({
      versionPayload: versionHasUpdate,
      statusPayload: {
        ...idleStatus,
        stage: "awaiting_confirmation",
        progress: 70,
        message: "检测到未签名安装包，需要您确认后才能继续安装",
        needs_confirmation: true,
        fingerprint,
        target_version: "1.10.0",
        active: false,
      },
      confirmOverride: () =>
        json({ error: "待确认状态已失效", blocked: true }, 409),
    });
    renderUpdate();
    await screen.findByRole("heading", { name: "确认安装未签名更新包" });
    fireEvent.click(
      screen.getByRole("button", { name: "✅ 我已核对指纹，确认安装" }),
    );
    const confirmAlert = await screen.findByRole("alert");
    expect(confirmAlert.textContent).toContain("待确认状态已失效");
    expect(
      screen.getByRole("heading", { name: "确认安装未签名更新包" }),
    ).toBeTruthy();
    const retry = screen.getByRole("button", {
      name: "✅ 我已核对指纹，确认安装",
    }) as HTMLButtonElement;
    await waitFor(() => expect(retry.disabled).toBe(false));
    expect(server.confirmBodies).toHaveLength(1);

    server.confirmOverride = null;
    server.statusOverride = () =>
      json({
        ...idleStatus,
        stage: "installing",
        progress: 80,
        message: "正在安装更新...",
        target_version: "1.10.0",
        active: true,
      });
    fireEvent.click(retry);
    await waitFor(() => expect(server.confirmBodies).toHaveLength(2));
    await screen.findByText("⚙️ 正在安装更新");
    expect(
      screen.queryByRole("heading", { name: "确认安装未签名更新包" }),
    ).toBeNull();
  });
});

describe("UpdateCard stale and terminal states", () => {
  it("allows retry when the server marks an interrupted update stale", async () => {
    const { server } = installServer({
      versionPayload: versionHasUpdate,
      statusPayload: {
        ...idleStatus,
        stage: "downloading",
        progress: 60,
        message: "正在下载...",
        target_version: "1.10.0",
        active: false,
        stale: true,
        can_retry: true,
      },
    });
    renderUpdate();
    await screen.findByText(/上次更新已中断/);
    const install = screen.getByRole("button", {
      name: "🚀 立即更新",
    }) as HTMLButtonElement;
    expect(install.disabled).toBe(false);
    fireEvent.click(install);
    await waitFor(() => expect(server.startBodies).toHaveLength(1));
  });

  it("recovers a failed status payload that carries a transport-visible error", async () => {
    const { server } = installServer({
      versionPayload: versionHasUpdate,
      statusPayload: {
        ...idleStatus,
        stage: "failed",
        progress: 20,
        message: "更新失败",
        error: "SHA256 校验失败",
        target_version: "1.10.0",
        active: false,
        can_retry: true,
      },
    });
    renderUpdate();
    await screen.findByText("❌ 更新失败");
    expect(screen.getAllByText("SHA256 校验失败").length).toBeGreaterThan(0);
    expect(screen.queryByText(/读取更新状态失败/)).toBeNull();
    const install = screen.getByRole("button", {
      name: "🚀 立即更新",
    }) as HTMLButtonElement;
    expect(install.disabled).toBe(false);
    expect(server.statusCalls).toBe(1);
  });

  it("shows unknown state as non-retryable and success with reload action", async () => {
    const first = installServer({
      versionPayload: versionHasUpdate,
      statusPayload: {
        ...idleStatus,
        stage: "unknown",
        progress: 90,
        message: "需前往应用中心确认更新结果，请勿重复提交",
        active: false,
      },
    });
    const view = renderUpdate();
    await screen.findByText("⚠️ 需应用中心确认");
    const unknownButton = screen.getByRole("button", {
      name: "⚠️ 需应用中心确认",
    }) as HTMLButtonElement;
    expect(unknownButton.disabled).toBe(true);
    expect(
      screen.queryByRole("button", { name: "🔄 重新加载页面" }),
    ).toBeNull();
    expect(
      screen.getAllByText("需前往应用中心确认更新结果，请勿重复提交").length,
    ).toBeGreaterThan(0);
    expect(first.server.statusCalls).toBe(1);
    view.unmount();

    installServer({
      versionPayload: versionHasUpdate,
      statusPayload: {
        ...idleStatus,
        stage: "success",
        progress: 100,
        message: "",
        target_version: "1.10.0",
        active: false,
      },
    });
    renderUpdate();
    await screen.findByRole("button", { name: "🔄 重新加载页面" });
    expect(screen.getByText("已更新至 v1.10.0")).toBeTruthy();
    expect(
      screen.getAllByText(/更新完成，请重新加载页面或等待应用重启/).length,
    ).toBeGreaterThan(0);
    expect(
      screen.getAllByText(/✅ 更新完成！请重新加载页面或等待应用重启。/).length,
    ).toBeGreaterThan(0);
  });

  it("shows status load failure and retries", async () => {
    let statusAttempts = 0;
    const { server } = installServer({
      versionPayload: versionHasUpdate,
      statusOverride: () => {
        statusAttempts += 1;
        if (statusAttempts === 1) return json({ error: "状态读取失败" }, 500);
        return json(idleStatus);
      },
    });
    renderUpdate();
    await screen.findByText(/读取更新状态失败：状态读取失败/);
    fireEvent.click(screen.getByRole("button", { name: "重试状态" }));
    await waitFor(() =>
      expect(screen.queryByText(/读取更新状态失败/)).toBeNull(),
    );
    expect(server.statusCalls).toBeGreaterThanOrEqual(2);
  });
});

describe("UpdateCard polling lifecycle", () => {
  it("polls active progress at 1500ms, stops after terminal state and cleans up on unmount", async () => {
    vi.useFakeTimers();
    const { server } = installServer({
      versionPayload: versionHasUpdate,
      statusPayload: {
        ...idleStatus,
        stage: "downloading",
        progress: 35,
        message: "正在下载更新包...",
        target_version: "1.10.0",
        active: true,
      },
    });
    const view = renderUpdate();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(50);
    });
    await settle();
    expect(screen.getByText("35%")).toBeTruthy();
    const callsAfterMount = server.statusCalls;
    expect(callsAfterMount).toBeGreaterThanOrEqual(1);

    server.statusPayload = {
      ...idleStatus,
      stage: "installing",
      progress: 80,
      message: "正在安装更新...",
      target_version: "1.10.0",
      active: true,
    };
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1600);
    });
    await settle();
    expect(screen.getByText("⚙️ 正在安装更新")).toBeTruthy();
    expect(screen.getByText("80%")).toBeTruthy();
    expect(server.statusCalls).toBeGreaterThan(callsAfterMount);

    server.statusPayload = {
      ...idleStatus,
      stage: "success",
      progress: 100,
      message: "",
      target_version: "1.10.0",
      active: false,
    };
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1600);
    });
    await settle();
    expect(screen.getByText("✅ 更新完成")).toBeTruthy();
    const callsAfterTerminal = server.statusCalls;
    await act(async () => {
      await vi.advanceTimersByTimeAsync(5000);
    });
    expect(server.statusCalls).toBe(callsAfterTerminal);
    view.unmount();
  });

  it("aborts polling when unmounted while still active", async () => {
    vi.useFakeTimers();
    const { server } = installServer({
      versionPayload: versionHasUpdate,
      statusPayload: {
        ...idleStatus,
        stage: "downloading",
        progress: 35,
        message: "正在下载更新包...",
        target_version: "1.10.0",
        active: true,
      },
    });
    const { unmount } = renderUpdate();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(50);
    });
    await settle();
    const calls = server.statusCalls;
    unmount();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(10000);
    });
    expect(server.statusCalls).toBe(calls);
  });
});
