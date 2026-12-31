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
/**
 * `AbortSignal.any` compatibility layer for WebViews that predate it (fnOS
 * embedded host). Falls back to a manual composite controller.
 */
export function combineSignals(signals: AbortSignal[]): AbortSignal {
  const any = (AbortSignal as AbortSignalWithAny).any;
  if (typeof any === "function") return any.call(AbortSignal, signals);
  const controller = new AbortController();
  const aborted = signals.find((signal) => signal.aborted);
  if (aborted) {
    try {
      controller.abort(aborted.reason);
    } catch {
      controller.abort();
    }
    return controller.signal;
  }
  const cleanups: Array<() => void> = [];
  const cleanup = () => {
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
  return controller.signal;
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
function scoped(signal?: AbortSignal) {
  return signal ? combineSignals([signal, lifetime.signal]) : lifetime.signal;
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
  const signal = scoped(options.signal);
  const response = await request(path, { ...options, signal });
  const text = await response.text();
  // Ignore a late response (including stale 401) after logout even if the body was buffered.
  throwIfAborted(signal);
  return decode<T>(endpoint(path).pathname, response.status, text);
}
export async function exportLogs(signal?: AbortSignal) {
  const path = "/api/logs/export";
  const active = scoped(signal);
  const response = await request(path, { signal: active });
  if (
    !response.ok ||
    response.headers.get("content-type")?.includes("application/json")
  ) {
    const text = await response.text();
    throwIfAborted(active);
    decode(path, response.status, text);
    throw new ApiError("日志导出格式异常", response.status);
  }
  const file = await response.blob();
  throwIfAborted(active);
  return file;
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
    const active = scoped(signal);
    throwIfAborted(active);
    const xhr = new XMLHttpRequest();
    xhr.open("POST", url.href);
    headers().forEach((v, k) => {
      xhr.setRequestHeader(k, v);
    });
    const abort = () => xhr.abort();
    xhr.upload.onprogress = (e) => onProgress(e.loaded, e.total);
    xhr.onload = () => {
      try {
        throwIfAborted(active);
        resolve(decode<T>(url.pathname, xhr.status, xhr.responseText));
      } catch (error) {
        reject(error);
      }
    };
    xhr.onabort = () => reject(new DOMException("上传已取消", "AbortError"));
    xhr.onerror = () => reject(new ApiError("上传连接失败", 0));
    xhr.onloadend = () => active.removeEventListener("abort", abort);
    active.addEventListener("abort", abort, { once: true });
    xhr.send(body);
  });
}
