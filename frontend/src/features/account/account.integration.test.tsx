import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { SessionGate } from "../../app/SessionGate";
import { AccountMenu, WebLockButton } from "./AccountMenu";
import { setSession } from "../../api/transport";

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

afterEach(() => {
  cleanup();
  setSession("");
  try {
    localStorage.clear();
  } catch {
    /* ignore */
  }
  vi.unstubAllGlobals();
});

describe("AccountMenu with SessionGate", () => {
  it("logged out dispatches only to login and Web lock stays independent", async () => {
    const calls: string[] = [];
    vi.stubGlobal(
      "fetch",
      vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
        let raw: string;
        if (typeof input === "string") raw = input;
        else if (input instanceof URL) raw = input.href;
        else raw = input.url;
        const url = new URL(raw);
        const key = `${init?.method ?? "GET"} ${url.pathname}`;
        calls.push(key);
        if (url.pathname === "/api/web-auth/status")
          return json({ enabled: true, authenticated: true });
        if (url.pathname === "/api/user")
          return json({
            is_logged_in: false,
            name: "未登录",
            nickname: "未登录",
          });
        if (url.pathname === "/api/account/identity-generation")
          return json({ generation: "account-integration-gen-1" });
        if (url.pathname === "/api/auth/device-code" && init?.method === "POST")
          return json({
            device_code: "dev-code",
            verification_uri_complete: "https://example.invalid/verify",
            interval: 2,
          });
        if (url.pathname === "/api/web-auth/logout" && init?.method === "POST")
          return json({ success: true });
        throw new Error(`unexpected ${key}`);
      }),
    );
    render(
      <SessionGate>
        <AccountMenu />
        <WebLockButton />
      </SessionGate>,
    );
    const login = await screen.findByRole("button", { name: "登录云账号" });
    fireEvent.click(login);
    await screen.findByRole("heading", { name: "光鸭网盘 · 账号登录" });
    expect(calls.some((call) => call === "POST /api/auth/logout")).toBe(false);
    expect(screen.queryByText(/确定要退出当前光鸭网盘账号吗/)).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "取消" }));
    expect(
      screen.queryByRole("heading", { name: "光鸭网盘 · 账号登录" }),
    ).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: "锁定" }));
    await screen.findByLabelText("访问密码");
    expect(
      calls.filter((call) => call === "POST /api/web-auth/logout"),
    ).toHaveLength(1);
    expect(
      calls.filter((call) => call === "POST /api/auth/logout"),
    ).toHaveLength(0);
    expect(localStorage.getItem("gyp_web_session")).toBeNull();
  });

  it("logged in confirms before logout and returns to the login state", async () => {
    let loggedIn = true;
    const calls: string[] = [];
    vi.stubGlobal(
      "fetch",
      vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
        let raw: string;
        if (typeof input === "string") raw = input;
        else if (input instanceof URL) raw = input.href;
        else raw = input.url;
        const url = new URL(raw);
        const key = `${init?.method ?? "GET"} ${url.pathname}`;
        calls.push(key);
        if (url.pathname === "/api/web-auth/status")
          return json({ enabled: true, authenticated: true });
        if (url.pathname === "/api/user")
          return loggedIn
            ? json({
                is_logged_in: true,
                name: "合成用户",
                nickname: "合成用户",
                sub: "synthetic-account-sub",
              })
            : json({ is_logged_in: false, name: "未登录", nickname: "未登录" });
        if (url.pathname === "/api/account/identity-generation")
          return json({
            generation: loggedIn
              ? "account-integration-gen-logged-in"
              : "account-integration-gen-logged-out",
          });
        if (url.pathname === "/api/auth/logout" && init?.method === "POST") {
          loggedIn = false;
          return json({ code: 0, msg: "已退出登录" });
        }
        throw new Error(`unexpected ${key}`);
      }),
    );
    render(
      <SessionGate>
        <AccountMenu />
      </SessionGate>,
    );
    await screen.findByText("合成用户");
    const logout = screen.getByRole("button", { name: "退出云账号" });
    fireEvent.click(logout);
    expect(screen.getByText(/确定要退出当前光鸭网盘账号吗/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "取消" }));
    expect(calls.some((call) => call === "POST /api/auth/logout")).toBe(false);
    fireEvent.click(logout);
    fireEvent.click(screen.getByRole("button", { name: "确认退出" }));
    await screen.findByRole("button", { name: "登录云账号" });
    expect(
      calls.filter((call) => call === "POST /api/auth/logout"),
    ).toHaveLength(1);
    expect(calls.some((call) => call === "POST /api/web-auth/logout")).toBe(
      false,
    );
    expect(screen.queryByText(/确定要退出当前光鸭网盘账号吗/)).toBeNull();
  });
});
