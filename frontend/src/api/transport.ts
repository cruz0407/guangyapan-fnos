export const sessionExpired = "guangya:session-expired";
const key = "gyp_web_session";
let token = "";
try {
  token = localStorage.getItem(key) ?? "";
} catch {
  /* storage blocked by host */
}
let lifetime = new AbortController();
let sessionGeneration = 0;
export function getSessionGeneration(): number {
  return sessionGeneration;
}
export function cancelSessionRequests() {
  sessionGeneration += 1;
  const old = lifetime;
  lifetime = new AbortController();
  old.abort();
}
export function setSession(value: string) {
  cancelSessionRequests();
  token = value;
  try {
    if (value) localStorage.setItem(key, value);
    else localStorage.removeItem(key);
  } catch {
    /* memory only */
  }
}
/**
 * Adopts a Web session token written by another tab/window without aborting
 * in-flight uploads or API requests in this tab (cross-tab storage events).
 */
export function adoptSessionToken(value: string) {
  token = value;
  try {
    if (value) localStorage.setItem(key, value);
    else localStorage.removeItem(key);
  } catch {
    /* memory only */
  }
}
type AbortSignalWithAny = typeof AbortSignal & {
  any?: (signals: AbortSignal[]) => AbortSignal;
};
export interface SignalScope {
  signal: AbortSignal;
  dispose: () => void;
}
/**
 * `AbortSignal.any` compatibility layer for WebViews that predate it (fnOS
 * embedded host). The fallback registers abort listeners and returns a
 * disposable scope so successful requests can release them (no listener leak
 * across polling); native `AbortSignal.any` is returned untouched.
 */
export function combineSignalsWithCleanup(signals: AbortSignal[]): SignalScope {
  const any = (AbortSignal as AbortSignalWithAny).any;
  if (typeof any === "function") {
    return {
      signal: any.call(AbortSignal, signals),
      dispose: () => {},
    };
  }
  const controller = new AbortController();
  const aborted = signals.find((signal) => signal.aborted);
  if (aborted) {
    try {
      controller.abort(aborted.reason);
    } catch {
      controller.abort();
    }
    return { signal: controller.signal, dispose: () => {} };
  }
  const cleanups: Array<() => void> = [];
  let disposed = false;
  const cleanup = () => {
    if (disposed) return;
    disposed = true;
    for (const remove of cleanups.splice(0)) remove();
  };
  for (const signal of signals) {
    const onAbort = () => {
      cleanup();
      try {
        controller.abort(signal.reason);
      } catch {
        controller.abort();
      }
    };
    signal.addEventListener("abort", onAbort, { once: true });
    cleanups.push(() => signal.removeEventListener("abort", onAbort));
  }
  return { signal: controller.signal, dispose: cleanup };
}
export function combineSignals(signals: AbortSignal[]): AbortSignal {
  return combineSignalsWithCleanup(signals).signal;
}
/** `AbortSignal.throwIfAborted` compatibility for older WebViews. */
export function throwIfAborted(signal: AbortSignal): void {
  if (!signal.aborted) return;
  const native = (signal as AbortSignal & { throwIfAborted?: () => void })
    .throwIfAborted;
  if (typeof native === "function") {
    native.call(signal);
    return;
  }
  const reason = (signal as AbortSignal & { reason?: unknown }).reason;
  if (reason instanceof Error) throw reason;
  if (typeof DOMException !== "undefined")
    throw new DOMException("The operation was aborted.", "AbortError");
  const error = new Error("The operation was aborted.");
  error.name = "AbortError";
  throw error;
}
export class ApiError extends Error {
  constructor(
    message: string,
    readonly status: number,
    readonly payload?: unknown,
  ) {
    super(message);
  }
}
function endpoint(path: string) {
  const url = new URL(path, location.origin);
  if (
    url.origin !== location.origin ||
    !path.startsWith("/api/") ||
    !url.pathname.startsWith("/api/")
  )
    throw new Error("仅允许本站 API");
  return url;
}
function headers() {
  const h = new Headers();
  if (token) h.set("X-Web-Session", token);
  return h;
}
function decode<T>(path: string, status: number, text: string): T {
  let data: Record<string, unknown> | undefined;
  try {
    data = JSON.parse(text);
  } catch {
    /* preserve HTTP status for non-JSON errors */
  }
  if (
    status === 401 &&
    ![
      "/api/web-auth/login",
      "/api/web-auth/status",
      "/api/web-auth/password",
    ].includes(path) &&
    (!data || data.web_auth_required === true)
  )
    window.dispatchEvent(new Event(sessionExpired));
  if (status < 200 || status >= 300 || data?.success === false || data?.error) {
    const fallback = status === 403 ? "权限不足" : `请求失败 (${status})`;
    throw new ApiError(
      typeof data?.error === "string" ? data.error : fallback,
      status,
      data,
    );
  }
  if (data == null) throw new ApiError("无效的 JSON 响应", status);
  return data as T;
}
interface Options {
  method?: "GET" | "POST" | "DELETE";
  json?: unknown;
  signal?: AbortSignal;
}
function scoped(signal?: AbortSignal): SignalScope {
  if (!signal) return { signal: lifetime.signal, dispose: () => {} };
  return combineSignalsWithCleanup([signal, lifetime.signal]);
}
function request(path: string, { signal, json, method = "GET" }: Options) {
  const url = endpoint(path);
  const h = headers();
  if (json !== undefined) h.set("Content-Type", "application/json");
  return fetch(url, {
    method,
    signal,
    credentials: "same-origin",
    redirect: "error",
    cache: "no-store",
    headers: h,
    body: JSON.stringify(json),
  });
}
export async function api<T = unknown>(
  path: string,
  options: Options = {},
): Promise<T> {
  const read = !options.method || options.method === "GET";
  const deadline = read ? new AbortController() : null;
  const scope = deadline
    ? combineSignalsWithCleanup([
        lifetime.signal,
        deadline.signal,
        ...(options.signal ? [options.signal] : []),
      ])
    : scoped(options.signal);
  let timer: number | undefined;
  try {
    const responseBody = request(path, {
      ...options,
      signal: scope.signal,
    }).then(async (response) => ({
      status: response.status,
      text: await response.text(),
    }));
    // Bound both fetch and body consumption even in hosts that ignore abort.
    // Never retry a write, or time out a long-running write as if it failed.
    const response = deadline
      ? await Promise.race([
          responseBody,
          new Promise<never>((_, reject) => {
            timer = window.setTimeout(() => {
              reject(new Error("读取超时，请检查网络后重试"));
              deadline.abort();
            }, 30000);
          }),
        ])
      : await responseBody;
    const { text } = response;
    // Ignore a late response (including stale 401) after logout even if the body was buffered.
    throwIfAborted(scope.signal);
    const name = endpoint(path).pathname;
    // A JSON null is an empty collection only on known read endpoints.
    const empty =
      read &&
      response.status === 200 &&
      text.trim() === "null" &&
      [
        "/api/files",
        "/api/files/search",
        "/api/cloud-add/tasks",
        "/api/trash",
        "/api/transfers/uploads",
      ].includes(name);
    return decode<T>(name, response.status, empty ? "{}" : text);
  } finally {
    window.clearTimeout(timer);
    scope.dispose();
  }
}
export async function exportLogs(signal?: AbortSignal) {
  const path = "/api/logs/export";
  const scope = scoped(signal);
  try {
    const response = await request(path, { signal: scope.signal });
    if (
      !response.ok ||
      response.headers.get("content-type")?.includes("application/json")
    ) {
      const text = await response.text();
      throwIfAborted(scope.signal);
      decode(path, response.status, text);
      throw new ApiError("日志导出格式异常", response.status);
    }
    const file = await response.blob();
    throwIfAborted(scope.signal);
    return file;
  } finally {
    scope.dispose();
  }
}
// Upload is intentionally separate: fetch has no portable upload progress callback.
export function upload<T>(
  path: string,
  body: FormData | Blob,
  onProgress: (loaded: number, total: number) => void,
  signal?: AbortSignal,
): Promise<T> {
  return new Promise((resolve, reject) => {
    const url = endpoint(path);
    const scope = scoped(signal);
    const active = scope.signal;
    const xhr = new XMLHttpRequest();
    const abort = () => xhr.abort();
    let settled = false;
    const finish = () => {
      if (settled) return;
      settled = true;
      active.removeEventListener("abort", abort);
      scope.dispose();
    };
    try {
      throwIfAborted(active);
    } catch (error) {
      finish();
      reject(error);
      return;
    }
    xhr.open("POST", url.href);
    headers().forEach((v, k) => {
      xhr.setRequestHeader(k, v);
    });
    xhr.upload.onprogress = (e) => onProgress(e.loaded, e.total);
    xhr.onload = () => {
      finish();
      try {
        throwIfAborted(active);
        resolve(decode<T>(url.pathname, xhr.status, xhr.responseText));
      } catch (error) {
        reject(error);
      }
    };
    xhr.onabort = () => {
      finish();
      reject(new DOMException("上传已取消", "AbortError"));
    };
    xhr.onerror = () => {
      finish();
      reject(new ApiError("上传连接失败", 0));
    };
    xhr.onloadend = () => finish();
    active.addEventListener("abort", abort, { once: true });
    xhr.send(body);
  });
}
