import {
  afterEach,
  beforeAll,
  beforeEach,
  describe,
  expect,
  it,
  vi,
} from "vitest";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { Notifications } from "../../shared/ui";
import { setSession } from "../../api/transport";
import { AccountControls } from "./AccountControls";
import { AccountRightsPanel } from "./AccountRightsCard";
import { LoginDialog } from "./LoginDialog";
import { WebPasswordView } from "./WebPasswordCard";

const qrCalls: Array<{ text: string; width: number; correctLevel: number }> =
  [];

class FakeQRCode {
  static CorrectLevel = { M: 0 };
  constructor(
    element: HTMLElement,
    options: { text: string; width: number; correctLevel: number },
  ) {
    qrCalls.push({
      text: options.text,
      width: options.width,
      correctLevel: options.correctLevel,
    });
    const canvas = document.createElement("canvas");
    canvas.width = options.width;
    element.appendChild(canvas);
  }
}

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

beforeEach(() => {
  qrCalls.length = 0;
  Object.defineProperty(window, "QRCode", {
    configurable: true,
    writable: true,
    value: FakeQRCode,
  });
});

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  setSession("");
  try {
    localStorage.clear();
  } catch {
    /* ignore */
  }
  Reflect.deleteProperty(window, "QRCode");
});

type FetchHandler = (
  url: URL,
  init: RequestInit,
) => Response | Promise<Response>;

function json(payload: unknown, status = 200): Response {
  return Response.json(payload, { status });
}

function stubFetch(handler: FetchHandler) {
  const fn = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const raw =
      typeof input === "string"
        ? input
        : input instanceof URL
          ? input.href
          : input.url;
    return handler(new URL(raw), init ?? {});
  });
  vi.stubGlobal("fetch", fn);
  return fn;
}

function bodyOf(init: RequestInit): Record<string, unknown> {
  return JSON.parse(String(init.body ?? "{}")) as Record<string, unknown>;
}

async function flush() {
  await act(async () => {
    for (let i = 0; i < 10; i += 1) await Promise.resolve();
  });
}

function deviceCodeResponse(interval = 2) {
  return json({
    device_code: "dev-code-1",
    verification_uri_complete: "https://example.invalid/verify?code=abc",
    interval,
  });
}

describe("AccountControls cloud login/logout dispatch", () => {
  it("logged out click opens login only and never posts logout", async () => {
    const fetchMock = stubFetch((url, init) => {
      if (url.pathname === "/api/auth/device-code" && init.method === "POST")
        return deviceCodeResponse();
      throw new Error(`unexpected ${url.pathname}`);
    });
    render(
      <Notifications>
        <AccountControls loggedIn={false} onChanged={vi.fn()} />
      </Notifications>,
    );
    const trigger = screen.getByRole("button", { name: "登录云账号" });
    trigger.focus();
    fireEvent.click(trigger);
    await flush();
    expect(
      screen.getByRole("heading", { name: "光鸭网盘 · 账号登录" }),
    ).toBeTruthy();
    expect(screen.queryByText(/确定要退出当前光鸭网盘账号吗/)).toBeNull();
    expect(
      fetchMock.mock.calls.some(([input]) =>
        String(input).includes("/api/auth/logout"),
      ),
    ).toBe(false);
    fireEvent.click(screen.getByRole("button", { name: "取消" }));
    expect(document.activeElement).toBe(trigger);
  });

  it("logged in cancel and Escape close the confirm with no logout request", async () => {
    const fetchMock = stubFetch(() => {
      throw new Error("logout must not be called");
    });
    render(
      <Notifications>
        <AccountControls loggedIn={true} onChanged={vi.fn()} />
      </Notifications>,
    );
    const trigger = screen.getByRole("button", { name: "退出云账号" });
    trigger.focus();
    fireEvent.click(trigger);
    expect(screen.getByText(/确定要退出当前光鸭网盘账号吗/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "取消" }));
    expect(screen.queryByText(/确定要退出当前光鸭网盘账号吗/)).toBeNull();
    expect(document.activeElement).toBe(trigger);
    expect(fetchMock).not.toHaveBeenCalled();
  });

  it("confirm logout posts /api/auth/logout, notifies and refreshes; never web-auth logout", async () => {
    const onChanged = vi.fn();
    const calls: string[] = [];
    stubFetch((url, init) => {
      calls.push(`${init.method ?? "GET"} ${url.pathname}`);
      if (url.pathname === "/api/auth/logout" && init.method === "POST")
        return json({ code: 0, msg: "已退出登录" });
      throw new Error(`unexpected ${url.pathname}`);
    });
    render(
      <Notifications>
        <AccountControls loggedIn={true} onChanged={onChanged} />
      </Notifications>,
    );
    fireEvent.click(screen.getByRole("button", { name: "退出云账号" }));
    fireEvent.click(screen.getByRole("button", { name: "确认退出" }));
    await waitFor(() => expect(onChanged).toHaveBeenCalledTimes(1));
    expect(calls).toEqual(["POST /api/auth/logout"]);
    expect(screen.getByText("已成功退出登录")).toBeTruthy();
    expect(screen.queryByText(/确定要退出当前光鸭网盘账号吗/)).toBeNull();
  });

  it("logout failure shows feedback, keeps confirmation open and allows retry", async () => {
    const onChanged = vi.fn();
    let attempts = 0;
    stubFetch((url) => {
      if (url.pathname !== "/api/auth/logout") throw new Error("unexpected");
      attempts += 1;
      if (attempts === 1) return json({ error: "云端请求失败" }, 500);
      return json({ code: 0, msg: "已退出登录" });
    });
    render(
      <Notifications>
        <AccountControls loggedIn={true} onChanged={onChanged} />
      </Notifications>,
    );
    fireEvent.click(screen.getByRole("button", { name: "退出云账号" }));
    fireEvent.click(screen.getByRole("button", { name: "确认退出" }));
    await screen.findByText(/退出失败: 云端请求失败/);
    expect(onChanged).not.toHaveBeenCalled();
    const retry = screen.getByRole("button", { name: "确认退出" });
    await waitFor(() =>
      expect((retry as HTMLButtonElement).disabled).toBe(false),
    );
    fireEvent.click(retry);
    await waitFor(() => expect(onChanged).toHaveBeenCalledTimes(1));
    expect(attempts).toBe(2);
  });
});

describe("LoginDialog QR flow", () => {
  it("requests a device code, renders QR text and completes after success polling", async () => {
    vi.useFakeTimers();
    const onClose = vi.fn();
    const onLoggedIn = vi.fn();
    let pollCalls = 0;
    const pollBodies: unknown[] = [];
    stubFetch((url, init) => {
      if (url.pathname === "/api/auth/device-code" && init.method === "POST")
        return deviceCodeResponse(2);
      if (url.pathname === "/api/auth/poll-login" && init.method === "POST") {
        pollCalls += 1;
        pollBodies.push(bodyOf(init));
        return json({ status: pollCalls === 1 ? "pending" : "success" });
      }
      throw new Error(`unexpected ${url.pathname}`);
    });
    render(
      <Notifications>
        <LoginDialog onClose={onClose} onLoggedIn={onLoggedIn} />
      </Notifications>,
    );
    await flush();
    expect(qrCalls).toHaveLength(1);
    expect(qrCalls[0]).toMatchObject({
      text: "https://example.invalid/verify?code=abc",
      width: 168,
      correctLevel: 0,
    });
    expect(screen.getByText("⌛ 等待扫码...")).toBeTruthy();
    expect(
      screen.getByRole("img", { name: "登录二维码" }).querySelector("canvas"),
    ).toBeTruthy();

    await act(async () => {
      await vi.advanceTimersByTimeAsync(2000);
    });
    expect(pollCalls).toBe(1);
    expect(pollBodies[0]).toEqual({ device_code: "dev-code-1" });
    expect(screen.getByText("⌛ 等待扫码...")).toBeTruthy();

    await act(async () => {
      await vi.advanceTimersByTimeAsync(2000);
    });
    expect(pollCalls).toBe(2);
    expect(screen.getByText("✅ 登录成功！")).toBeTruthy();
    expect(screen.getByText("🎉 登录成功，欢迎使用光鸭网盘！")).toBeTruthy();
    expect(onLoggedIn).not.toHaveBeenCalled();

    await act(async () => {
      await vi.advanceTimersByTimeAsync(800);
    });
    expect(onLoggedIn).toHaveBeenCalledTimes(1);
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("shows device-code failure as text with retry and never injects markup", async () => {
    let attempts = 0;
    stubFetch((url) => {
      if (url.pathname !== "/api/auth/device-code")
        throw new Error("unexpected");
      attempts += 1;
      if (attempts === 1)
        return json({ error: "<script>alert(1)</script>" }, 500);
      return deviceCodeResponse();
    });
    const view = render(
      <Notifications>
        <LoginDialog onClose={vi.fn()} onLoggedIn={vi.fn()} />
      </Notifications>,
    );
    await screen.findByText("<script>alert(1)</script>");
    expect(view.container.querySelector("script")).toBeNull();
    const retry = screen.getByRole("button", { name: "重试获取二维码" });
    fireEvent.click(retry);
    await waitFor(() => expect(attempts).toBe(2));
    await waitFor(() => expect(qrCalls).toHaveLength(1));
    expect(screen.getByText("⌛ 等待扫码...")).toBeTruthy();
  });

  it("expired QR stops polling until the user refreshes", async () => {
    vi.useFakeTimers();
    let deviceCalls = 0;
    let pollCalls = 0;
    stubFetch((url) => {
      if (url.pathname === "/api/auth/device-code") {
        deviceCalls += 1;
        return deviceCodeResponse(2);
      }
      if (url.pathname === "/api/auth/poll-login") {
        pollCalls += 1;
        return json({ status: "expired", error: "二维码已过期，请点击刷新" });
      }
      throw new Error("unexpected");
    });
    render(
      <Notifications>
        <LoginDialog onClose={vi.fn()} onLoggedIn={vi.fn()} />
      </Notifications>,
    );
    await flush();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(2000);
    });
    expect(pollCalls).toBe(1);
    expect(screen.getAllByText("二维码已过期").length).toBeGreaterThan(0);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(10000);
    });
    expect(pollCalls).toBe(1);
    fireEvent.click(screen.getByRole("button", { name: "点击刷新" }));
    await flush();
    expect(deviceCalls).toBe(2);
  });

  it("closing the dialog aborts in-flight QR polling and success timers", async () => {
    vi.useFakeTimers();
    const onClose = vi.fn();
    const onLoggedIn = vi.fn();
    let pollCalls = 0;
    let pollStatus = "pending";
    stubFetch((url) => {
      if (url.pathname === "/api/auth/device-code")
        return deviceCodeResponse(2);
      if (url.pathname === "/api/auth/poll-login") {
        pollCalls += 1;
        return json({ status: pollStatus });
      }
      throw new Error("unexpected");
    });
    render(
      <Notifications>
        <LoginDialog onClose={onClose} onLoggedIn={onLoggedIn} />
      </Notifications>,
    );
    await flush();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(2000);
    });
    expect(pollCalls).toBe(1);
    fireEvent.click(screen.getByRole("button", { name: "取消" }));
    expect(onClose).toHaveBeenCalledTimes(1);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(10000);
    });
    expect(pollCalls).toBe(1);

    cleanup();
    onClose.mockClear();
    const view = render(
      <Notifications>
        <LoginDialog onClose={onClose} onLoggedIn={onLoggedIn} />
      </Notifications>,
    );
    await flush();
    pollStatus = "success";
    await act(async () => {
      await vi.advanceTimersByTimeAsync(2000);
    });
    expect(screen.getByText("✅ 登录成功！")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "取消" }));
    await act(async () => {
      await vi.advanceTimersByTimeAsync(2000);
    });
    expect(onLoggedIn).not.toHaveBeenCalled();
    view.unmount();
  });
});

describe("LoginDialog SMS flow", () => {
  it("validates phone and enforces cooldown, then submits SMS login", async () => {
    vi.useFakeTimers();
    const onClose = vi.fn();
    const onLoggedIn = vi.fn();
    const smsBodies: unknown[] = [];
    const loginBodies: unknown[] = [];
    stubFetch((url, init) => {
      if (url.pathname === "/api/auth/send-sms") {
        smsBodies.push(bodyOf(init));
        return json({
          status: "success",
          verification_id: "vid-1",
          is_user: true,
        });
      }
      if (url.pathname === "/api/auth/sms-login") {
        loginBodies.push(bodyOf(init));
        return json({ status: "success", user: { name: "合成用户" } });
      }
      throw new Error(`unexpected ${url.pathname}`);
    });
    render(
      <Notifications>
        <LoginDialog onClose={onClose} onLoggedIn={onLoggedIn} />
      </Notifications>,
    );
    fireEvent.click(screen.getByRole("tab", { name: "短信验证" }));
    const phone = screen.getByLabelText("手机号码");
    fireEvent.change(phone, { target: { value: "123" } });
    fireEvent.click(screen.getByRole("button", { name: "获取验证码" }));
    expect(screen.getByRole("alert").textContent).toContain(
      "请输入正确的 11 位手机号码",
    );
    expect(document.activeElement).toBe(phone);
    expect(smsBodies).toHaveLength(0);

    fireEvent.change(phone, { target: { value: "13800138000" } });
    fireEvent.click(screen.getByRole("button", { name: "获取验证码" }));
    await flush();
    expect(smsBodies).toEqual([{ phone: "13800138000", phone_prefix: "+86" }]);
    expect(
      screen.getByText("✅ 验证码已发送至您的手机，请注意查收"),
    ).toBeTruthy();
    expect(screen.getByText("📨 短信验证码已发送")).toBeTruthy();
    const sendAgain = screen.getByRole("button", { name: "60s 后重发" });
    expect((sendAgain as HTMLButtonElement).disabled).toBe(true);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1000);
    });
    expect(screen.getByRole("button", { name: "59s 后重发" })).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "59s 后重发" }));
    await flush();
    expect(smsBodies).toHaveLength(1);

    fireEvent.click(screen.getByRole("button", { name: "立即登录" }));
    expect(screen.getByRole("alert").textContent).toContain("请输入短信验证码");
    const code = screen.getByLabelText("短信验证码");
    expect(document.activeElement).toBe(code);
    fireEvent.change(code, { target: { value: "123456" } });
    fireEvent.click(screen.getByRole("button", { name: "立即登录" }));
    await flush();
    expect(loginBodies).toEqual([
      {
        phone: "13800138000",
        phone_prefix: "+86",
        verification_code: "123456",
        verification_id: "vid-1",
        is_user: true,
      },
    ]);
    expect(screen.getByText("✅ 登录成功！正在加载网盘数据...")).toBeTruthy();
    expect(
      screen.getByText("🎉 手机号验证登录成功，欢迎使用光鸭网盘！"),
    ).toBeTruthy();
    expect(onLoggedIn).not.toHaveBeenCalled();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(500);
    });
    expect(onLoggedIn).toHaveBeenCalledTimes(1);
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("surfaces cloud business failure without starting a cooldown", async () => {
    stubFetch((url) => {
      if (url.pathname === "/api/auth/send-sms")
        return json({ status: "failed", error: "手机号错误" });
      throw new Error("unexpected");
    });
    render(
      <Notifications>
        <LoginDialog onClose={vi.fn()} onLoggedIn={vi.fn()} />
      </Notifications>,
    );
    fireEvent.click(screen.getByRole("tab", { name: "短信验证" }));
    fireEvent.change(screen.getByLabelText("手机号码"), {
      target: { value: "13800138000" },
    });
    fireEvent.click(screen.getByRole("button", { name: "获取验证码" }));
    await screen.findByText("❌ 手机号错误");
    const button = screen.getByRole("button", { name: "获取验证码" });
    expect((button as HTMLButtonElement).disabled).toBe(false);
  });
});

describe("LoginDialog token flow and keyboard navigation", () => {
  it("navigates tabs with arrow keys and exposes accessible names", () => {
    stubFetch((url) => {
      if (url.pathname === "/api/auth/device-code") return deviceCodeResponse();
      throw new Error("unexpected");
    });
    render(
      <Notifications>
        <LoginDialog onClose={vi.fn()} onLoggedIn={vi.fn()} />
      </Notifications>,
    );
    const qrTab = screen.getByRole("tab", { name: "扫码登录" });
    qrTab.focus();
    fireEvent.keyDown(qrTab, { key: "ArrowRight" });
    const smsTab = screen.getByRole("tab", { name: "短信验证" });
    expect(smsTab.getAttribute("aria-selected")).toBe("true");
    expect(document.activeElement).toBe(smsTab);
    expect(screen.getByLabelText("手机号码")).toBeTruthy();
    expect(screen.getByLabelText("短信验证码")).toBeTruthy();
    fireEvent.keyDown(smsTab, { key: "End" });
    const tokenTab = screen.getByRole("tab", { name: "Token 导入" });
    expect(document.activeElement).toBe(tokenTab);
    expect(screen.getByLabelText("Access Token")).toBeTruthy();
    expect(screen.getByLabelText("Refresh Token")).toBeTruthy();
    fireEvent.keyDown(tokenTab, { key: "Home" });
    expect(document.activeElement).toBe(qrTab);
  });

  it("validates token, retries after failure and keeps credentials out of URLs", async () => {
    const onClose = vi.fn();
    const onLoggedIn = vi.fn();
    let attempts = 0;
    const calls: Array<{ href: string; body: unknown }> = [];
    stubFetch((url, init) => {
      if (url.pathname === "/api/auth/device-code") return deviceCodeResponse();
      if (url.pathname === "/api/auth/token-login") {
        attempts += 1;
        calls.push({ href: url.href, body: bodyOf(init) });
        if (attempts === 1)
          return json({ status: "failed", error: "Token 验证失败" });
        return json({ status: "success", user: { name: "合成用户" } });
      }
      throw new Error(`unexpected ${url.pathname}`);
    });
    render(
      <Notifications>
        <LoginDialog onClose={onClose} onLoggedIn={onLoggedIn} />
      </Notifications>,
    );
    fireEvent.click(screen.getByRole("tab", { name: "Token 导入" }));
    fireEvent.click(screen.getByRole("button", { name: "确认登录" }));
    expect(screen.getByRole("alert").textContent).toContain(
      "请输入 Access Token",
    );
    expect(calls).toHaveLength(0);

    fireEvent.change(screen.getByLabelText("Access Token"), {
      target: { value: "  synthetic-access  " },
    });
    fireEvent.change(screen.getByLabelText("Refresh Token"), {
      target: { value: "synthetic-refresh" },
    });
    fireEvent.click(screen.getByRole("button", { name: "确认登录" }));
    await screen.findByText("登录失败: Token 验证失败");
    expect(onLoggedIn).not.toHaveBeenCalled();
    expect(localStorage.getItem("gyp_web_session")).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: "确认登录" }));
    await waitFor(() => expect(onLoggedIn).toHaveBeenCalledTimes(1));
    expect(onClose).toHaveBeenCalledTimes(1);
    expect(calls).toHaveLength(2);
    expect(calls[1]).toEqual({
      href: `${location.origin}/api/auth/token-login`,
      body: {
        access_token: "synthetic-access",
        refresh_token: "synthetic-refresh",
      },
    });
    expect(localStorage.getItem("gyp_web_session")).toBeNull();
  });
});

describe("WebPasswordView", () => {
  it("validates current/new/confirm fields without sending a request", () => {
    const fetchMock = stubFetch(() => {
      throw new Error("must not fetch");
    });
    render(
      <Notifications>
        <WebPasswordView passwordEnabled={true} />
      </Notifications>,
    );
    fireEvent.click(screen.getByRole("button", { name: "💾 保存/更新密码" }));
    expect(screen.getByRole("alert").textContent).toContain(
      "请先输入当前访问密码",
    );
    expect(document.activeElement).toBe(screen.getByLabelText("当前访问密码"));
    fireEvent.change(screen.getByLabelText("当前访问密码"), {
      target: { value: "old-pass" },
    });
    fireEvent.change(screen.getByLabelText("新访问密码"), {
      target: { value: "abc" },
    });
    fireEvent.change(screen.getByLabelText("确认新访问密码"), {
      target: { value: "abc" },
    });
    fireEvent.click(screen.getByRole("button", { name: "💾 保存/更新密码" }));
    expect(screen.getByRole("alert").textContent).toContain(
      "新访问密码长度不能少于 4 位字符",
    );
    fireEvent.change(screen.getByLabelText("新访问密码"), {
      target: { value: "abcd" },
    });
    fireEvent.change(screen.getByLabelText("确认新访问密码"), {
      target: { value: "abce" },
    });
    fireEvent.click(screen.getByRole("button", { name: "💾 保存/更新密码" }));
    expect(screen.getByRole("alert").textContent).toContain(
      "两次输入的新访问密码不一致",
    );
    expect(fetchMock).not.toHaveBeenCalled();
  });

  it("saves a new password, rotates the session token and clears fields", async () => {
    const onEnabledChange = vi.fn();
    const bodies: unknown[] = [];
    stubFetch((url, init) => {
      if (url.pathname !== "/api/web-auth/password")
        throw new Error("unexpected");
      bodies.push(bodyOf(init));
      return json({
        success: true,
        enabled: true,
        session_token: "rotated-token",
      });
    });
    render(
      <Notifications>
        <WebPasswordView
          passwordEnabled={false}
          onEnabledChange={onEnabledChange}
        />
      </Notifications>,
    );
    expect(screen.queryByLabelText("当前访问密码")).toBeNull();
    fireEvent.change(screen.getByLabelText("新访问密码"), {
      target: { value: "new-pass" },
    });
    fireEvent.change(screen.getByLabelText("确认新访问密码"), {
      target: { value: "new-pass" },
    });
    fireEvent.click(screen.getByRole("button", { name: "💾 保存/更新密码" }));
    await waitFor(() => expect(onEnabledChange).toHaveBeenCalledWith(true));
    expect(bodies).toEqual([
      { current_password: "", new_password: "new-pass" },
    ]);
    expect(localStorage.getItem("gyp_web_session")).toBe("rotated-token");
    expect(
      (screen.getByLabelText("新访问密码") as HTMLInputElement).value,
    ).toBe("");
    expect(
      (screen.getByLabelText("确认新访问密码") as HTMLInputElement).value,
    ).toBe("");
    expect(screen.getByText("🔐 Web 访问密码已生效！")).toBeTruthy();
    expect(screen.getByText("🔐 已启用密码保护")).toBeTruthy();
  });

  it("shows 403 current-password failure and keeps session unchanged", async () => {
    setSession("existing-token");
    stubFetch((url) => {
      if (url.pathname !== "/api/web-auth/password")
        throw new Error("unexpected");
      return json({ success: false, error: "当前密码输入错误" }, 403);
    });
    render(
      <Notifications>
        <WebPasswordView passwordEnabled={true} />
      </Notifications>,
    );
    fireEvent.change(screen.getByLabelText("当前访问密码"), {
      target: { value: "wrong-pass" },
    });
    fireEvent.change(screen.getByLabelText("新访问密码"), {
      target: { value: "new-pass" },
    });
    fireEvent.change(screen.getByLabelText("确认新访问密码"), {
      target: { value: "new-pass" },
    });
    fireEvent.click(screen.getByRole("button", { name: "💾 保存/更新密码" }));
    await screen.findByText("保存访问密码失败: 当前密码输入错误");
    expect(localStorage.getItem("gyp_web_session")).toBe("existing-token");
  });

  it("disables password protection after confirmation and clears the token", async () => {
    setSession("existing-token");
    const onEnabledChange = vi.fn();
    let passwordCalls = 0;
    const bodies: unknown[] = [];
    stubFetch((url, init) => {
      if (url.pathname !== "/api/web-auth/password")
        throw new Error("unexpected");
      passwordCalls += 1;
      bodies.push(bodyOf(init));
      return json({ success: true, enabled: false, session_token: "" });
    });
    render(
      <Notifications>
        <WebPasswordView
          passwordEnabled={true}
          onEnabledChange={onEnabledChange}
        />
      </Notifications>,
    );
    fireEvent.change(screen.getByLabelText("当前访问密码"), {
      target: { value: "old-pass" },
    });
    fireEvent.click(screen.getByRole("button", { name: "🔓 关闭密码保护" }));
    expect(
      screen.getByRole("heading", { name: "关闭 Web 访问密码保护？" }),
    ).toBeTruthy();
    expect(passwordCalls).toBe(0);
    fireEvent.click(screen.getByRole("button", { name: "确认关闭密码保护" }));
    await waitFor(() => expect(onEnabledChange).toHaveBeenCalledWith(false));
    expect(bodies).toEqual([
      { current_password: "old-pass", new_password: "" },
    ]);
    expect(localStorage.getItem("gyp_web_session")).toBeNull();
    expect(screen.getByText("🔓 未启用")).toBeTruthy();
    expect(screen.queryByLabelText("当前访问密码")).toBeNull();
    expect(screen.getByText("🔓 已关闭 Web 访问密码保护")).toBeTruthy();
  });

  it("requires current password before opening the disable confirmation and locks session", async () => {
    const onLock = vi.fn(async () => {});
    stubFetch(() => {
      throw new Error("must not fetch");
    });
    render(
      <Notifications>
        <WebPasswordView passwordEnabled={true} onLock={onLock} />
      </Notifications>,
    );
    fireEvent.click(screen.getByRole("button", { name: "🔓 关闭密码保护" }));
    expect(screen.getByRole("alert").textContent).toContain(
      "输入原密码后再关闭密码保护",
    );
    expect(
      screen.queryByRole("heading", { name: "关闭 Web 访问密码保护？" }),
    ).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "🔒 锁定当前会话" }));
    await waitFor(() => expect(onLock).toHaveBeenCalledTimes(1));
  });

  it("reports lock failure and hides the lock control when disabled", async () => {
    const onLock = vi.fn(async () => {
      throw new Error("locked failed");
    });
    const view = render(
      <Notifications>
        <WebPasswordView passwordEnabled={true} onLock={onLock} />
      </Notifications>,
    );
    fireEvent.click(screen.getByRole("button", { name: "🔒 锁定当前会话" }));
    await screen.findByText("锁定失败，请重试");
    view.unmount();
    render(
      <Notifications>
        <WebPasswordView passwordEnabled={false} onLock={onLock} />
      </Notifications>,
    );
    expect(
      screen.queryByRole("button", { name: "🔒 锁定当前会话" }),
    ).toBeNull();
    expect(
      screen.queryByRole("button", { name: "🔓 关闭密码保护" }),
    ).toBeNull();
  });
});

describe("AccountRightsPanel", () => {
  it("renders status, formatted fields, loading state and actions", () => {
    const onRefresh = vi.fn();
    const onRetry = vi.fn();
    const { rerender } = render(
      <AccountRightsPanel
        description="当前已登录账号【合成用户】。"
        statusText="权益信息：已同步"
        fields={[
          {
            key: "space",
            label: "存储空间",
            value: "已用 1.00 MB / 总量 1.00 GB",
          },
          { key: "membership", label: "会员", value: "会员已生效" },
        ]}
        rightsLoading={false}
        onRefresh={onRefresh}
        accountError="读取账号失败"
        onRetryAccount={onRetry}
        controls={<button type="button">自定义账号操作</button>}
      />,
    );
    expect(screen.getByText("权益信息：已同步")).toBeTruthy();
    expect(screen.getByText("已用 1.00 MB / 总量 1.00 GB")).toBeTruthy();
    expect(screen.getByText("读取账号失败")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "重试账号查询" }));
    expect(onRetry).toHaveBeenCalledTimes(1);
    fireEvent.click(screen.getByRole("button", { name: "🔄 刷新权益" }));
    expect(onRefresh).toHaveBeenCalledTimes(1);
    expect(screen.getByRole("button", { name: "自定义账号操作" })).toBeTruthy();

    rerender(
      <AccountRightsPanel
        description="当前未登录账号。"
        statusText="权益信息：加载中..."
        fields={[{ key: "space", label: "存储空间", value: "未提供" }]}
        rightsLoading={true}
        onRefresh={onRefresh}
      />,
    );
    expect(
      (
        screen.getByRole("button", {
          name: "正在刷新权益…",
        }) as HTMLButtonElement
      ).disabled,
    ).toBe(true);
  });
});
