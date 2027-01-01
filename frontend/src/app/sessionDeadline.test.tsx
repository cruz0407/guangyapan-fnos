import { afterEach, expect, it, vi } from "vitest";
import { act, cleanup, render, screen, waitFor } from "@testing-library/react";
import { SessionGate, useSession } from "./SessionGate";
import { setSession } from "../api/transport";
function Rotate() {
  const session = useSession();
  return (
    <button
      type="button"
      onClick={() => {
        setSession("");
        session.updatePasswordEnabled(true);
      }}
    >
      rotate
    </button>
  );
}
it("Web password rotation cancels background identity fetch without losing the verified tree", async () => {
  let checks = 0;
  vi.stubGlobal("fetch", async (url: URL, opts: RequestInit) => {
    if (url.pathname === "/api/user" && ++checks === 2)
      return new Promise((_, reject) =>
        opts.signal?.addEventListener("abort", () =>
          reject(new DOMException("cancelled", "AbortError")),
        ),
      );
    return Response.json({
      enabled: false,
      authenticated: true,
      is_logged_in: false,
      generation: "1".repeat(64),
    });
  });
  render(
    <SessionGate>
      <Rotate />
    </SessionGate>,
  );
  const btn = await screen.findByRole("button", { name: "rotate" });
  await waitFor(() => {
    window.dispatchEvent(new Event("online"));
    expect(checks).toBe(2);
  });
  await act(async () => {
    btn.click();
  });
  expect(screen.queryByRole("alert")).toBeNull();
  expect(btn.isConnected).toBe(true);
});
afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.unstubAllGlobals();
});
for (const endpoint of [
  "/api/web-auth/status",
  "/api/account/identity-generation",
])
  it(`fails closed on hung ${endpoint} even if abort is ignored`, async () => {
    vi.useFakeTimers();
    let signal: AbortSignal | undefined;
    vi.stubGlobal("fetch", async (url: URL, opts: RequestInit) => {
      if (url.pathname === endpoint) {
        signal = opts.signal!;
        return new Promise(() => {});
      }
      return Response.json({
        enabled: false,
        authenticated: true,
        generation: "1".repeat(64),
      });
    });
    render(<SessionGate>private</SessionGate>);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(0);
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(5000);
    });
    expect(screen.getByRole("alert").textContent).toContain("超时");
    expect(signal?.aborted).toBe(true);
    expect(screen.queryByText("private")).toBeNull();
  });
it("admits a fresh tree after local verification without waiting for the profile", async () => {
  let users = 0;
  vi.stubGlobal("fetch", async (url: URL) => {
    if (url.pathname === "/api/user") {
      users++;
      return new Promise(() => {});
    }
    return Response.json({
      enabled: false,
      authenticated: true,
      generation: "1".repeat(64),
    });
  });
  render(<SessionGate>private</SessionGate>);
  expect(await screen.findByText("private")).toBeTruthy();
  expect(users).toBe(1);
});
it("does not swallow a spontaneous WebView AbortError during identity boot", async () => {
  vi.stubGlobal("fetch", async (url: URL) => {
    if (url.pathname === "/api/account/identity-generation")
      throw new DOMException("interrupted", "AbortError");
    return Response.json({
      enabled: false,
      authenticated: true,
      generation: "1".repeat(64),
    });
  });
  render(<SessionGate>private</SessionGate>);
  expect(
    await screen.findByRole("button", { name: "重试身份验证" }),
  ).toBeTruthy();
});
