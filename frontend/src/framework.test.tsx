import { it, expect, vi, afterEach } from "vitest";
import { render, screen, cleanup, waitFor } from "@testing-library/react";
import {
  api,
  combineSignals,
  combineSignalsWithCleanup,
  setSession,
  sessionExpired,
  exportLogs,
  throwIfAborted,
  upload,
} from "./api/transport";
import { mergeLogs } from "./features/logs/model";
import { SessionGate } from "./app/SessionGate";
import { startPoll } from "./shared/poll";
afterEach(() => {
  cleanup();
  setSession("");
  vi.useRealTimers();
});
it("never forwards credentials to another origin", async () => {
  const fetch = vi.fn();
  vi.stubGlobal("fetch", fetch);
  setSession("synthetic");
  await expect(api("//example.invalid/api/logs")).rejects.toThrow();
  expect(fetch).not.toHaveBeenCalled();
});
it("distinguishes permissions, business failure, invalid responses and expired sessions", async () => {
  const expired = vi.fn();
  window.addEventListener(sessionExpired, expired, { once: true });
  const fetch = vi
    .fn()
    .mockResolvedValueOnce(Response.json({ error: "拒绝" }, { status: 403 }))
    .mockResolvedValueOnce(Response.json({ success: false, error: "无效" }))
    .mockResolvedValueOnce(new Response("html"))
    .mockResolvedValueOnce(
      Response.json({ web_auth_required: true }, { status: 401 }),
    );
  vi.stubGlobal("fetch", fetch);
  await expect(api("/api/logs")).rejects.toMatchObject({ status: 403 });
  await expect(api("/api/logs")).rejects.toThrow("无效");
  await expect(api("/api/logs")).rejects.toThrow("JSON");
  expect(expired).not.toHaveBeenCalled();
  await expect(api("/api/logs")).rejects.toThrow();
  expect(expired).toHaveBeenCalledTimes(1);
});
it("gates private data before login", async () => {
  const fetch = vi.fn(async () =>
    Response.json({ enabled: true, authenticated: false }),
  );
  vi.stubGlobal("fetch", fetch);
  render(
    <SessionGate>
      <p>private</p>
    </SessionGate>,
  );
  await waitFor(() => expect(screen.getByLabelText("访问密码")).toBeTruthy());
  expect(screen.queryByText("private")).toBeNull();
  expect(fetch).toHaveBeenCalledTimes(1);
});
it("rejects late responses after account changes even when a transport ignores abort", async () => {
  vi.stubGlobal(
    "fetch",
    vi.fn(async () => Response.json({ old: true })),
  );
  const pending = api("/api/user");
  setSession("replacement");
  await expect(pending).rejects.toMatchObject({ name: "AbortError" });
});
it("exports with a session header and no credential in the URL", async () => {
  setSession("fixture");
  const fetch = vi.fn(
    async (_url: URL, _options: RequestInit) => new Response("synthetic"),
  );
  vi.stubGlobal("fetch", fetch);
  const result = await exportLogs();
  expect(result.size).toBe(9);
  const [url, opts] = fetch.mock.calls[0] ?? [];
  expect(url?.search).toBe("");
  expect(new Headers(opts?.headers).get("X-Web-Session")).toBe("fixture");
});
it("rejects pre-cancelled uploads before sending", async () => {
  const send = vi.spyOn(XMLHttpRequest.prototype, "send");
  await expect(
    upload("/api/upload", new Blob(), vi.fn(), AbortSignal.abort()),
  ).rejects.toMatchObject({ name: "AbortError" });
  expect(send).not.toHaveBeenCalled();
});
it("pauses on hidden and resumes once", async () => {
  vi.useFakeTimers();
  const hidden = vi.spyOn(document, "hidden", "get").mockReturnValue(true);
  const run = vi.fn(async () => {});
  const stop = startPoll(run, 100);
  await vi.advanceTimersByTimeAsync(1000);
  expect(run).not.toHaveBeenCalled();
  hidden.mockReturnValue(false);
  document.dispatchEvent(new Event("visibilitychange"));
  await vi.advanceTimersByTimeAsync(1);
  expect(run).toHaveBeenCalledTimes(1);
  hidden.mockReturnValue(true);
  document.dispatchEvent(new Event("visibilitychange"));
  await vi.advanceTimersByTimeAsync(1000);
  expect(run).toHaveBeenCalledTimes(1);
  stop();
});
it("deduplicates logs and discards rows on restart", () => {
  const row = { id: 2, message: "ok" };
  const prev = { logs: [row], max_id: 2 };
  expect(mergeLogs(prev, prev).logs).toHaveLength(1);
  expect(mergeLogs(prev, { logs: [], max_id: 0 }).logs).toEqual([]);
});
it("does not overlap slow polls and aborts on disposal", async () => {
  vi.useFakeTimers();
  const run = vi.fn((_signal: AbortSignal) => new Promise<void>(() => {}));
  const stop = startPoll(run, 100);
  await vi.advanceTimersByTimeAsync(500);
  expect(run).toHaveBeenCalledTimes(1);
  stop();
  expect(run.mock.calls[0]?.[0].aborted).toBe(true);
});

it("combines abort signals without AbortSignal.any (embedded WebView fallback)", async () => {
  const anyDescriptor = Object.getOwnPropertyDescriptor(AbortSignal, "any");
  Object.defineProperty(AbortSignal, "any", {
    configurable: true,
    value: undefined,
  });
  try {
    const lifetime = new AbortController();
    const local = new AbortController();
    const combined = combineSignals([local.signal, lifetime.signal]);
    expect(combined.aborted).toBe(false);
    local.abort();
    await Promise.resolve();
    expect(combined.aborted).toBe(true);

    const already = new AbortController();
    already.abort();
    const combinedAlready = combineSignals([already.signal, lifetime.signal]);
    expect(combinedAlready.aborted).toBe(true);

    // A real request still succeeds with both AbortSignal.any and
    // throwIfAborted missing in the host WebView.
    vi.stubGlobal(
      "fetch",
      vi.fn(async () => Response.json({ ok: true })),
    );
    await expect(
      api<{ ok: boolean }>("/api/user", {
        signal: new AbortController().signal,
      }),
    ).resolves.toEqual({ ok: true });
  } finally {
    if (anyDescriptor) Object.defineProperty(AbortSignal, "any", anyDescriptor);
  }
});

it("throws AbortError without AbortSignal.throwIfAborted (embedded WebView fallback)", () => {
  const descriptor = Object.getOwnPropertyDescriptor(
    AbortSignal.prototype,
    "throwIfAborted",
  );
  Object.defineProperty(AbortSignal.prototype, "throwIfAborted", {
    configurable: true,
    value: undefined,
  });
  try {
    const controller = new AbortController();
    expect(() => throwIfAborted(controller.signal)).not.toThrow();
    controller.abort();
    try {
      throwIfAborted(controller.signal);
      throw new Error("expected abort throw");
    } catch (error) {
      expect((error as Error).name).toBe("AbortError");
    }
  } finally {
    if (descriptor)
      Object.defineProperty(
        AbortSignal.prototype,
        "throwIfAborted",
        descriptor,
      );
  }
});

function patchAbortListenerCounts(): {
  counts: Map<AbortSignal, number>;
  restore: () => void;
} {
  const counts = new Map<AbortSignal, number>();
  const addOriginal = AbortSignal.prototype.addEventListener;
  const removeOriginal = AbortSignal.prototype.removeEventListener;
  const anyDescriptor = Object.getOwnPropertyDescriptor(AbortSignal, "any");
  Object.defineProperty(AbortSignal, "any", {
    configurable: true,
    value: undefined,
  });
  AbortSignal.prototype.addEventListener = function (
    this: AbortSignal,
    type: string,
    listener: EventListenerOrEventListenerObject | null,
    options?: boolean | AddEventListenerOptions,
  ) {
    if (type === "abort") counts.set(this, (counts.get(this) ?? 0) + 1);
    return addOriginal.call(this, type, listener as EventListener, options);
  } as typeof AbortSignal.prototype.addEventListener;
  AbortSignal.prototype.removeEventListener = function (
    this: AbortSignal,
    type: string,
    listener: EventListenerOrEventListenerObject | null,
    options?: boolean | EventListenerOptions,
  ) {
    if (type === "abort") counts.set(this, (counts.get(this) ?? 0) - 1);
    return removeOriginal.call(this, type, listener as EventListener, options);
  } as typeof AbortSignal.prototype.removeEventListener;
  return {
    counts,
    restore: () => {
      AbortSignal.prototype.addEventListener = addOriginal;
      AbortSignal.prototype.removeEventListener = removeOriginal;
      if (anyDescriptor)
        Object.defineProperty(AbortSignal, "any", anyDescriptor);
    },
  };
}

it("releases combined abort listeners on dispose and after successful/failed api calls", async () => {
  const patched = patchAbortListenerCounts();
  try {
    const source = new AbortController();
    const scope = combineSignalsWithCleanup([
      source.signal,
      new AbortController().signal,
    ]);
    expect(patched.counts.get(source.signal)).toBe(1);
    scope.dispose();
    expect(patched.counts.get(source.signal)).toBe(0);
    scope.dispose();
    expect(patched.counts.get(source.signal)).toBe(0);

    vi.stubGlobal(
      "fetch",
      vi
        .fn()
        .mockResolvedValueOnce(Response.json({ ok: true }))
        .mockRejectedValueOnce(new TypeError("network down")),
    );
    const local = new AbortController();
    await api("/api/user", { signal: local.signal });
    await expect(api("/api/user", { signal: local.signal })).rejects.toThrow();
    const live = Array.from(patched.counts.values()).filter(
      (value) => value > 0,
    );
    expect(live).toEqual([]);
  } finally {
    patched.restore();
  }
});

it("releases fallback abort listeners after upload success, error and abort", async () => {
  const patched = patchAbortListenerCounts();
  const originalXhr = globalThis.XMLHttpRequest;
  class FakeXhr {
    status = 200;
    responseText = JSON.stringify({ uploadId: "u1" });
    upload: { onprogress?: (event: ProgressEvent) => void } = {};
    onload?: () => void;
    onabort?: () => void;
    onerror?: () => void;
    onloadend?: () => void;
    aborted = false;
    mode: "success" | "error" | "abort" = "success";
    open() {}
    setRequestHeader() {}
    abort() {
      this.aborted = true;
      this.onabort?.();
      this.onloadend?.();
    }
    send() {
      if (this.mode === "success") {
        this.onload?.();
        this.onloadend?.();
      } else if (this.mode === "error") {
        this.onerror?.();
        this.onloadend?.();
      }
    }
  }
  let lastXhr: FakeXhr | undefined;
  class TrackedXhr extends FakeXhr {
    constructor() {
      super();
      lastXhr = this;
    }
  }
  try {
    vi.stubGlobal("XMLHttpRequest", TrackedXhr);
    const ok = await upload<{ uploadId: string }>(
      "/api/upload",
      new Blob(["a"]),
      vi.fn(),
      new AbortController().signal,
    );
    expect(ok.uploadId).toBe("u1");

    if (lastXhr) lastXhr.mode = "error";
    const controller = new AbortController();
    vi.stubGlobal(
      "XMLHttpRequest",
      class extends TrackedXhr {
        constructor() {
          super();
          if (lastXhr) lastXhr.mode = "error";
        }
      },
    );
    await expect(
      upload("/api/upload", new Blob(["b"]), vi.fn(), controller.signal),
    ).rejects.toThrow();

    vi.stubGlobal(
      "XMLHttpRequest",
      class extends TrackedXhr {
        constructor() {
          super();
          if (lastXhr) lastXhr.mode = "abort";
        }
      },
    );
    const abortController = new AbortController();
    const pending = upload(
      "/api/upload",
      new Blob(["c"]),
      vi.fn(),
      abortController.signal,
    );
    abortController.abort();
    await expect(pending).rejects.toMatchObject({ name: "AbortError" });
    const live = Array.from(patched.counts.values()).filter(
      (value) => value > 0,
    );
    expect(live).toEqual([]);
  } finally {
    vi.stubGlobal("XMLHttpRequest", originalXhr);
    patched.restore();
  }
});
