import { afterEach, describe, expect, it, vi } from "vitest";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { QueryClientProvider, useQuery } from "@tanstack/react-query";
import { createClient } from "../../app/query";
import { Notifications } from "../../shared/ui";
import { readSettings } from "./api";
import { SETTINGS_QUERY_KEY } from "./hooks";
import type { Settings } from "./model";
import { SettingsPanel, type SettingsPanelProps } from "./SettingsPanel";

const baseSettings: Settings = {
  download_dir: "/vol1/1000/downloads",
  max_concurrent_downloads: 3,
  max_concurrent_uploads: 2,
  file_page_size: 20,
  download_limit_kbps: 100,
  upload_limit_kbps: 50,
  download_buffer_kb: 512,
  download_connections: 2,
  download_diagnostics_enabled: false,
  use_aria2: false,
  web_password_enabled: false,
  config_path: "/vol1/@appdata/guangyapan/config.json",
  version: "1.9.9",
  github_url: "https://github.com/cruz0407/guangyapan-fnos",
};

function json(payload: unknown, status = 200): Response {
  return Response.json(payload, { status });
}

function savePayload(settings: Settings) {
  return {
    success: true,
    download_dir: settings.download_dir,
    max_concurrent_downloads: settings.max_concurrent_downloads,
    file_page_size: settings.file_page_size,
    download_limit_kbps: settings.download_limit_kbps,
    upload_limit_kbps: settings.upload_limit_kbps,
    download_buffer_kb: settings.download_buffer_kb,
    download_connections: settings.download_connections,
    download_diagnostics_enabled: settings.download_diagnostics_enabled,
  };
}

function installServer(initial: Settings = baseSettings) {
  const server: { current: Settings } = { current: { ...initial } };
  const calls: Array<Record<string, unknown>> = [];
  const fn = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    let raw: string;
    if (typeof input === "string") raw = input;
    else if (input instanceof URL) raw = input.href;
    else raw = input.url;
    const url = new URL(raw);
    if (url.pathname !== "/api/settings")
      throw new Error(`unexpected ${url.pathname}`);
    const patch = JSON.parse(String(init?.body ?? "{}")) as Record<
      string,
      unknown
    >;
    calls.push(patch);
    server.current = { ...server.current, ...patch } as Settings;
    return json(savePayload(server.current));
  });
  vi.stubGlobal("fetch", fn);
  return { fn, calls, server };
}

function renderPanel(
  initial: Settings = baseSettings,
  extraProps: Partial<SettingsPanelProps> = {},
) {
  const client = createClient();
  client.setQueryData(SETTINGS_QUERY_KEY, initial);
  function Harness() {
    const query = useQuery({
      queryKey: SETTINGS_QUERY_KEY,
      queryFn: ({ signal }) => readSettings(signal),
      initialData: initial,
      staleTime: Infinity,
    });
    return (
      <SettingsPanel
        settings={query.data ?? null}
        loading={false}
        error=""
        onRetry={() => {}}
        {...extraProps}
      />
    );
  }
  const view = render(
    <QueryClientProvider client={client}>
      <Notifications>
        <Harness />
      </Notifications>
    </QueryClientProvider>,
  );
  return { client, ...view };
}

function inputValue(label: string): string {
  return (screen.getByLabelText(label) as HTMLInputElement).value;
}

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe("SettingsPanel loading and retry", () => {
  it("shows loading and load-error retry states without rendering forms", () => {
    const onRetry = vi.fn();
    const client = createClient();
    const { rerender } = render(
      <QueryClientProvider client={client}>
        <SettingsPanel
          settings={null}
          loading={true}
          error=""
          onRetry={onRetry}
        />
      </QueryClientProvider>,
    );
    expect(screen.getByRole("status").textContent).toContain("正在读取设置");
    rerender(
      <QueryClientProvider client={client}>
        <SettingsPanel
          settings={null}
          loading={false}
          error="网络失败"
          onRetry={onRetry}
        />
      </QueryClientProvider>,
    );
    expect(screen.getByRole("alert").textContent).toContain(
      "加载设置失败：网络失败",
    );
    fireEvent.click(screen.getByRole("button", { name: "重试加载设置" }));
    expect(onRetry).toHaveBeenCalledTimes(1);
  });
});

describe("SettingsPanel general settings", () => {
  it("submits only the changed path field and reports success", async () => {
    const { fn, calls, server } = installServer();
    renderPanel();
    fireEvent.change(screen.getByLabelText("NAS 本地下载目录"), {
      target: { value: "  /vol1/1000/new  " },
    });
    fireEvent.click(screen.getByRole("button", { name: "保存配置" }));
    await waitFor(() => expect(calls).toHaveLength(1));
    expect(calls[0]).toEqual({ download_dir: "/vol1/1000/new" });
    expect(fn).toHaveBeenCalledTimes(1);
    expect(server.current.download_dir).toBe("/vol1/1000/new");
    expect(screen.getByText("NAS 下载目录、并发与分页设置已保存")).toBeTruthy();
    await waitFor(() =>
      expect(inputValue("NAS 本地下载目录")).toBe("/vol1/1000/new"),
    );
  });

  it("includes file_page_size=0 when changed and skips unchanged fields", async () => {
    const { calls } = installServer();
    const view = renderPanel();
    fireEvent.change(screen.getByLabelText("文件列表每页显示数量"), {
      target: { value: "0" },
    });
    fireEvent.click(screen.getByRole("button", { name: "保存配置" }));
    await waitFor(() => expect(calls).toHaveLength(1));
    expect(calls[0]).toEqual({ file_page_size: 0 });
    view.unmount();

    const second = installServer();
    renderPanel();
    fireEvent.change(screen.getByLabelText("下载限速 KB/s"), {
      target: { value: "0" },
    });
    fireEvent.change(screen.getByLabelText("下载连接数"), {
      target: { value: "0" },
    });
    fireEvent.click(screen.getByRole("button", { name: "保存限速" }));
    await waitFor(() => expect(second.calls).toHaveLength(1));
    expect(second.calls[0]).toEqual({
      download_limit_kbps: 0,
      download_connections: 0,
    });
  });

  it("does not send a request when nothing changed", async () => {
    const { fn } = installServer();
    renderPanel();
    fireEvent.click(screen.getByRole("button", { name: "保存配置" }));
    fireEvent.click(screen.getByRole("button", { name: "保存限速" }));
    expect(fn).not.toHaveBeenCalled();
    expect(screen.getAllByText("没有需要保存的更改")).toHaveLength(1);
  });

  it("rolls back edited inputs when saving fails", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn(async () => json({ success: false, error: "配置只读" }, 500)),
    );
    renderPanel();
    fireEvent.change(screen.getByLabelText("NAS 本地下载目录"), {
      target: { value: "/vol1/1000/changed" },
    });
    fireEvent.change(screen.getByLabelText("最大同时下载个数"), {
      target: { value: "8" },
    });
    fireEvent.click(screen.getByRole("button", { name: "保存配置" }));
    await screen.findByText("保存失败: 配置只读");
    expect(inputValue("NAS 本地下载目录")).toBe("/vol1/1000/downloads");
    expect(inputValue("最大同时下载个数")).toBe("3");
    expect(
      (screen.getByRole("button", { name: "保存配置" }) as HTMLButtonElement)
        .disabled,
    ).toBe(false);
  });

  it("validates an empty download directory and focuses the input", () => {
    const { fn } = installServer();
    renderPanel();
    fireEvent.change(screen.getByLabelText("NAS 本地下载目录"), {
      target: { value: "   " },
    });
    fireEvent.click(screen.getByRole("button", { name: "保存配置" }));
    expect(screen.getByRole("alert").textContent).toContain(
      "下载目录路径不能为空",
    );
    expect(document.activeElement).toBe(
      screen.getByLabelText("NAS 本地下载目录"),
    );
    expect(fn).not.toHaveBeenCalled();
  });

  it("supports an optional folder picker hook", async () => {
    installServer();
    const onPickFolder = vi.fn(() => "/picked/folder");
    renderPanel(baseSettings, { onPickFolder });
    fireEvent.click(screen.getByRole("button", { name: "浏览..." }));
    await waitFor(() =>
      expect(inputValue("NAS 本地下载目录")).toBe("/picked/folder"),
    );
    expect(onPickFolder).toHaveBeenCalledWith("/vol1/1000/downloads");
  });

  it("guards against duplicate in-flight submits", async () => {
    let resolvePost: ((response: Response) => void) | undefined;
    const pending = new Promise<Response>((resolve) => {
      resolvePost = resolve;
    });
    let posts = 0;
    vi.stubGlobal(
      "fetch",
      vi.fn(async (_input: RequestInfo | URL, init?: RequestInit) => {
        posts += 1;
        if (init?.method !== "POST") throw new Error("unexpected");
        return pending;
      }),
    );
    renderPanel();
    fireEvent.change(screen.getByLabelText("NAS 本地下载目录"), {
      target: { value: "/vol1/1000/new" },
    });
    const button = screen.getByRole("button", { name: "保存配置" });
    fireEvent.click(button);
    await waitFor(() => expect(posts).toBe(1));
    expect((button as HTMLButtonElement).disabled).toBe(true);
    expect(button.textContent).toBe("保存中...");
    fireEvent.click(button);
    expect(posts).toBe(1);
    resolvePost?.(
      json(savePayload({ ...baseSettings, download_dir: "/vol1/1000/new" })),
    );
    await waitFor(() =>
      expect(
        (screen.getByRole("button", { name: "保存配置" }) as HTMLButtonElement)
          .disabled,
      ).toBe(false),
    );
  });
});

describe("SettingsPanel section-scoped drafts", () => {
  it("keeps an unsaved transfer-limit draft when saving the general section", async () => {
    const { calls } = installServer();
    renderPanel();
    fireEvent.change(screen.getByLabelText("下载限速 KB/s"), {
      target: { value: "357" },
    });
    fireEvent.change(screen.getByLabelText("文件列表每页显示数量"), {
      target: { value: "40" },
    });
    fireEvent.click(screen.getByRole("button", { name: "保存配置" }));
    await waitFor(() => expect(calls).toHaveLength(1));
    expect(calls[0]).toEqual({ file_page_size: 40 });
    expect(inputValue("文件列表每页显示数量")).toBe("40");
    // The other section's unsaved draft survives the unrelated save.
    expect(inputValue("下载限速 KB/s")).toBe("357");
    expect(inputValue("上传限速 KB/s")).toBe("50");
  });

  it("keeps the transfer draft when the general section save fails", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn(async () => json({ success: false, error: "分页只读" }, 500)),
    );
    renderPanel();
    fireEvent.change(screen.getByLabelText("下载限速 KB/s"), {
      target: { value: "357" },
    });
    fireEvent.change(screen.getByLabelText("文件列表每页显示数量"), {
      target: { value: "40" },
    });
    fireEvent.click(screen.getByRole("button", { name: "保存配置" }));
    await screen.findByText("保存失败: 分页只读");
    // General rolls back to its own baseline; transfer draft is untouched.
    expect(inputValue("文件列表每页显示数量")).toBe("20");
    expect(inputValue("下载限速 KB/s")).toBe("357");
  });

  it("keeps the general draft when the transfer save fails and rolls back only transfer", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn(async () => json({ success: false, error: "限速只读" }, 500)),
    );
    renderPanel();
    fireEvent.change(screen.getByLabelText("文件列表每页显示数量"), {
      target: { value: "40" },
    });
    fireEvent.change(screen.getByLabelText("下载限速 KB/s"), {
      target: { value: "357" },
    });
    fireEvent.click(screen.getByRole("button", { name: "保存限速" }));
    await screen.findByText("保存限速失败: 限速只读");
    expect(inputValue("下载限速 KB/s")).toBe("100");
    expect(inputValue("文件列表每页显示数量")).toBe("40");
  });
});

describe("SettingsPanel transfer limits and diagnostics", () => {
  it("submits changed limits, updates status line and reports normalized toast", async () => {
    const { calls } = installServer();
    renderPanel();
    fireEvent.change(screen.getByLabelText("下载限速 KB/s"), {
      target: { value: "2048" },
    });
    fireEvent.change(screen.getByLabelText("下载缓冲上限 KB"), {
      target: { value: "1024" },
    });
    fireEvent.change(screen.getByLabelText("下载连接数"), {
      target: { value: "4" },
    });
    fireEvent.click(screen.getByRole("button", { name: "保存限速" }));
    await waitFor(() => expect(calls).toHaveLength(1));
    expect(calls[0]).toEqual({
      download_limit_kbps: 2048,
      download_buffer_kb: 1024,
      download_connections: 4,
    });
    await screen.findByText(
      "当前：下载 2 MB/s · 上传 50 KB/s · 缓冲 1024 KB · 连接 4",
    );
    expect(
      screen.getByText(
        "限速已保存：下载 2 MB/s / 上传 50 KB/s · 缓冲 1024 KB · 连接 4",
      ),
    ).toBeTruthy();
  });

  it("validates buffer and connection inputs before sending", () => {
    const { fn } = installServer();
    renderPanel();
    fireEvent.change(screen.getByLabelText("下载缓冲上限 KB"), {
      target: { value: "abc" },
    });
    fireEvent.click(screen.getByRole("button", { name: "保存限速" }));
    expect(screen.getByRole("alert").textContent).toContain(
      "下载缓冲上限必须为 64-8192 之间的整数 (KB)",
    );
    expect(document.activeElement).toBe(
      screen.getByLabelText("下载缓冲上限 KB"),
    );
    fireEvent.change(screen.getByLabelText("下载连接数"), {
      target: { value: "20" },
    });
    fireEvent.change(screen.getByLabelText("下载缓冲上限 KB"), {
      target: { value: "512" },
    });
    fireEvent.click(screen.getByRole("button", { name: "保存限速" }));
    expect(screen.getByRole("alert").textContent).toContain(
      "下载连接数范围 0-16，当前输入 20",
    );
    expect(document.activeElement).toBe(screen.getByLabelText("下载连接数"));
    expect(fn).not.toHaveBeenCalled();
  });

  it("rolls back transfer inputs when the save request fails", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn(async () => json({ success: false, error: "写入失败" }, 500)),
    );
    renderPanel();
    fireEvent.change(screen.getByLabelText("下载限速 KB/s"), {
      target: { value: "999" },
    });
    fireEvent.change(screen.getByLabelText("下载缓冲上限 KB"), {
      target: { value: "2048" },
    });
    fireEvent.click(screen.getByRole("button", { name: "保存限速" }));
    await screen.findByText("保存限速失败: 写入失败");
    expect(inputValue("下载限速 KB/s")).toBe("100");
    expect(inputValue("下载缓冲上限 KB")).toBe("512");
  });

  it("defaults diagnostics to off and writes only that field on toggle", async () => {
    const { calls } = installServer();
    renderPanel();
    const toggle = screen.getByRole("switch", {
      name: "下载详情诊断日志",
    }) as HTMLInputElement;
    expect(toggle.checked).toBe(false);
    fireEvent.change(screen.getByLabelText("NAS 本地下载目录"), {
      target: { value: "/dirty/path" },
    });
    fireEvent.click(toggle);
    await waitFor(() => expect(calls).toHaveLength(1));
    expect(calls[0]).toEqual({ download_diagnostics_enabled: true });
    await waitFor(() => expect(toggle.checked).toBe(true));
    expect(screen.getByText("已开启下载详情诊断日志")).toBeTruthy();
    expect(inputValue("NAS 本地下载目录")).toBe("/dirty/path");
  });

  it("rolls back the diagnostics switch on failure and keeps it usable", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn(async () => json({ success: false, error: "写入失败" }, 500)),
    );
    renderPanel();
    const toggle = screen.getByRole("switch", {
      name: "下载详情诊断日志",
    }) as HTMLInputElement;
    fireEvent.click(toggle);
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toBe("保存下载详情诊断开关失败: 写入失败");
    expect(toggle.checked).toBe(false);
    expect(toggle.disabled).toBe(false);
  });
});
