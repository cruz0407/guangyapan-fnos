export function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

export const DEFAULT_REPO_URL = "https://github.com/cruz0407/guangyapan-fnos";
export const DEFAULT_RELEASE_URL = `${DEFAULT_REPO_URL}/releases`;

export function sanitizeRepoUrl(raw: string | undefined): string {
  if (!raw) return DEFAULT_REPO_URL;
  try {
    const url = new URL(raw);
    if (
      url.protocol === "https:" &&
      url.hostname === "github.com" &&
      url.pathname.length > 1
    )
      return raw.replace(/\/+$/, "");
  } catch {
    /* fall through */
  }
  return DEFAULT_REPO_URL;
}

export function releasesUrlForRepo(repoUrl: string): string {
  return `${repoUrl.replace(/\/+$/, "")}/releases`;
}

export function sanitizeReleaseUrl(
  raw: string | undefined,
  fallback: string,
): string {
  if (!raw) return fallback;
  try {
    const url = new URL(raw);
    if (url.protocol === "https:" && url.hostname === "github.com")
      return url.href;
  } catch {
    /* fall through */
  }
  return fallback;
}

export interface VersionCheck {
  current_version: string;
  latest_version: string;
  has_update: boolean;
  release_url: string;
  release_title: string;
  release_notes: string;
  published_at: string;
  error: string;
  error_hint: string;
}

function optionalString(record: Record<string, unknown>, key: string): string {
  const value = record[key];
  if (value === undefined || value === null) return "";
  if (typeof value !== "string") throw new Error("版本信息格式异常");
  return value;
}

export function decodeVersionCheck(payload: unknown): VersionCheck {
  if (!isRecord(payload)) throw new Error("版本信息格式异常");
  if (
    typeof payload.current_version !== "string" ||
    !payload.current_version.trim()
  )
    throw new Error("版本信息格式异常");
  if (typeof payload.has_update !== "boolean")
    throw new Error("版本信息格式异常");
  if (
    payload.latest_version !== undefined &&
    typeof payload.latest_version !== "string"
  )
    throw new Error("版本信息格式异常");
  if (
    payload.release_url !== undefined &&
    typeof payload.release_url !== "string"
  )
    throw new Error("版本信息格式异常");
  if (
    payload.error !== undefined &&
    payload.error !== null &&
    typeof payload.error !== "string"
  )
    throw new Error("版本信息格式异常");
  const current = payload.current_version.trim();
  return {
    current_version: current,
    latest_version:
      typeof payload.latest_version === "string" &&
      payload.latest_version.trim()
        ? payload.latest_version.trim()
        : current,
    has_update: payload.has_update,
    release_url: optionalString(payload, "release_url"),
    release_title: optionalString(payload, "release_title"),
    release_notes: optionalString(payload, "release_notes"),
    published_at: optionalString(payload, "published_at"),
    error: typeof payload.error === "string" ? payload.error : "",
    error_hint: optionalString(payload, "error_hint"),
  };
}

export interface UpdateStatus {
  supported: boolean;
  support_reason: string;
  fallback_manual: boolean;
  release_url: string;
  stage: string;
  progress: number;
  message: string;
  needs_confirmation: boolean;
  fingerprint: string;
  target_version: string;
  current_version: string;
  package_sha256: string;
  error: string;
  active?: boolean;
  stale: boolean;
  can_retry: boolean;
  blocked_reason: string;
}

function optionalBooleanField(
  record: Record<string, unknown>,
  key: string,
  fallback: boolean,
): boolean {
  const value = record[key];
  if (value === undefined) return fallback;
  if (typeof value !== "boolean") throw new Error("更新状态格式异常");
  return value;
}

export function decodeUpdateStatus(payload: unknown): UpdateStatus {
  if (!isRecord(payload)) throw new Error("更新状态格式异常");
  if (payload.ok !== undefined && payload.ok !== true)
    throw new Error("更新状态格式异常");
  if (payload.stage !== undefined && typeof payload.stage !== "string")
    throw new Error("更新状态格式异常");
  if (payload.progress !== undefined) {
    if (
      typeof payload.progress !== "number" ||
      !Number.isFinite(payload.progress)
    )
      throw new Error("更新状态格式异常");
  }
  if (
    payload.needs_confirmation !== undefined &&
    typeof payload.needs_confirmation !== "boolean"
  )
    throw new Error("更新状态格式异常");
  if (payload.active !== undefined && typeof payload.active !== "boolean")
    throw new Error("更新状态格式异常");
  const progressRaw =
    typeof payload.progress === "number" ? payload.progress : 0;
  const active =
    payload.active === undefined ? undefined : (payload.active as boolean);
  return {
    supported: optionalBooleanField(payload, "supported", true),
    support_reason: optionalString(payload, "support_reason"),
    fallback_manual: optionalBooleanField(payload, "fallback_manual", false),
    release_url: optionalString(payload, "release_url"),
    stage: optionalString(payload, "stage") || "idle",
    progress: Math.max(0, Math.min(100, Math.trunc(progressRaw))),
    message: optionalString(payload, "message"),
    needs_confirmation: optionalBooleanField(
      payload,
      "needs_confirmation",
      false,
    ),
    fingerprint: optionalString(payload, "fingerprint"),
    target_version: optionalString(payload, "target_version"),
    current_version: optionalString(payload, "current_version"),
    package_sha256: optionalString(payload, "package_sha256"),
    error: optionalString(payload, "error"),
    active,
    stale: optionalBooleanField(payload, "stale", false),
    can_retry: optionalBooleanField(payload, "can_retry", false),
    blocked_reason: optionalString(payload, "blocked_reason"),
  };
}

export interface UpdateStartResult {
  ok: true;
  stage: string;
  target_version: string;
  current_version: string;
}

export interface UpdateConfirmResult {
  ok: true;
  stage: string;
  target_version: string;
}

export function decodeUpdateStart(payload: unknown): UpdateStartResult {
  if (!isRecord(payload) || payload.ok !== true)
    throw new Error("启动应用内更新失败");
  return {
    ok: true,
    stage: optionalString(payload, "stage") || "checking",
    target_version: optionalString(payload, "target_version"),
    current_version: optionalString(payload, "current_version"),
  };
}

export function decodeUpdateConfirm(payload: unknown): UpdateConfirmResult {
  if (!isRecord(payload) || payload.ok !== true)
    throw new Error("确认更新失败");
  return {
    ok: true,
    stage: optionalString(payload, "stage") || "installing",
    target_version: optionalString(payload, "target_version"),
  };
}

const STAGE_LABELS: Record<string, string> = {
  checking: "🔍 正在检查新版本",
  downloading: "⬇️ 正在下载更新包",
  verifying: "🔐 正在校验安装包",
  staging: "📦 正在暂存到应用中心",
  awaiting_confirmation: "⚠️ 等待确认未签名安装包",
  installing: "⚙️ 正在安装更新",
  restarting: "🔄 正在完成安装/等待应用重启",
  success: "✅ 更新完成",
  unknown: "⚠️ 需前往应用中心确认",
  unsupported: "ℹ️ 当前环境不支持应用内自动更新",
  failed: "❌ 更新失败",
};

export function updateStageLabel(stage: string): string {
  return STAGE_LABELS[stage] ?? "准备更新";
}

export const ACTIVE_UPDATE_STAGES = new Set([
  "checking",
  "downloading",
  "verifying",
  "staging",
  "installing",
  "restarting",
]);

export function isUpdateActive(status: UpdateStatus): boolean {
  if (status.active === true) return true;
  if (status.active === false) return false;
  return ACTIVE_UPDATE_STAGES.has(status.stage);
}

export function needsFingerprintConfirmation(status: UpdateStatus): boolean {
  return status.needs_confirmation === true && status.fingerprint.length > 0;
}

export function isUpdateLocked(status: UpdateStatus): boolean {
  return (
    isUpdateActive(status) ||
    needsFingerprintConfirmation(status) ||
    status.stage === "unknown"
  );
}

export function displayedUpdateMessage(status: UpdateStatus): string {
  let message = status.message;
  if (status.error && status.error !== message) message = status.error;
  if (!status.supported && status.support_reason)
    message = status.support_reason;
  if (status.stage === "success" && !message)
    message = "更新完成，请重新加载页面或等待应用重启";
  return message;
}

export interface WebAccessInfo {
  protocol: string;
  hostname: string;
  port: string;
  explicitPort: string;
  origin: string;
}

export function getWebAccessInfo(locationLike: {
  origin?: string;
  protocol?: string;
  hostname?: string;
  port?: string;
}): WebAccessInfo {
  const origin =
    locationLike.origin && locationLike.origin !== "null"
      ? locationLike.origin
      : "";
  const protocol =
    locationLike.protocol || (origin.startsWith("https:") ? "https:" : "http:");
  const hostname =
    locationLike.hostname ||
    (origin
      ? origin.replace(/^[a-z]+:\/\//i, "").replace(/:\d+$/, "")
      : "127.0.0.1");
  const explicitPort =
    locationLike.port || (origin.match(/:(\d+)$/) ?? [])[1] || "";
  const port = explicitPort || (protocol === "https:" ? "443" : "80");
  const resolvedOrigin =
    origin ||
    `${protocol}//${hostname}${explicitPort ? `:${explicitPort}` : ""}`;
  return { protocol, hostname, port, explicitPort, origin: resolvedOrigin };
}
