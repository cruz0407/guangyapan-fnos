export type UnknownRecord = Record<string, unknown>;

export function isRecord(value: unknown): value is UnknownRecord {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function present(value: unknown): boolean {
  return value !== null && value !== undefined;
}

export interface AccountRights extends UnknownRecord {
  status?: string;
  reported?: boolean | null;
  is_logged_in?: boolean;
  space?: unknown;
  upload_traffic?: unknown;
  high_speed_download_traffic?: unknown;
  membership?: unknown;
  capabilities?: unknown;
  error?: string | null;
}

export type AccountProfile = {
  is_logged_in: boolean;
  name: string;
  nickname: string;
  rights: AccountRights | null;
  assets: unknown;
} & UnknownRecord;

export function decodeAccountRights(payload: unknown): AccountRights {
  if (!isRecord(payload)) throw new Error("权益信息格式异常");
  if (payload.status !== undefined && typeof payload.status !== "string")
    throw new Error("权益信息格式异常");
  if (
    payload.reported !== undefined &&
    payload.reported !== null &&
    typeof payload.reported !== "boolean"
  )
    throw new Error("权益信息格式异常");
  if (
    payload.error !== undefined &&
    payload.error !== null &&
    typeof payload.error !== "string"
  )
    throw new Error("权益信息格式异常");
  if (
    payload.is_logged_in !== undefined &&
    typeof payload.is_logged_in !== "boolean"
  )
    throw new Error("权益信息格式异常");
  return payload as AccountRights;
}

export function decodeAccountProfile(payload: unknown): AccountProfile {
  if (!isRecord(payload)) throw new Error("账号信息格式异常");
  if (typeof payload.is_logged_in !== "boolean")
    throw new Error("账号信息格式异常");
  for (const key of ["name", "nickname"] as const) {
    if (payload[key] !== undefined && typeof payload[key] !== "string")
      throw new Error("账号信息格式异常");
  }
  const name = typeof payload.name === "string" ? payload.name : "";
  const nickname = typeof payload.nickname === "string" ? payload.nickname : "";
  let rights: AccountRights | null = null;
  if (isRecord(payload.rights)) {
    try {
      rights = decodeAccountRights(payload.rights);
    } catch {
      rights = null;
    }
  }
  const assets =
    isRecord(payload.assets) || payload.assets === null ? payload.assets : null;
  return {
    ...payload,
    is_logged_in: payload.is_logged_in,
    name,
    nickname,
    rights,
    assets,
  };
}

/** Mirrors the legacy `initUser` login predicate (must have a display name). */
export function isLoggedInProfile(
  profile: AccountProfile | null | undefined,
): boolean {
  if (!profile) return false;
  return (
    profile.is_logged_in !== false && Boolean(profile.name || profile.nickname)
  );
}

export function accountDisplayName(
  profile: AccountProfile | null | undefined,
): string {
  if (!profile) return "未登录";
  return profile.name || profile.nickname || "未登录";
}

export function accountDescription(
  profile: AccountProfile | null | undefined,
): string {
  if (isLoggedInProfile(profile))
    return `当前已登录账号【${accountDisplayName(profile)}】。可随时切换或退出登录。`;
  return "当前未登录账号。请点击下方按钮扫码登录。";
}

export function isRightsReportedValue(value: unknown): boolean {
  if (value === null || value === undefined) return false;
  if (isRecord(value)) {
    if (
      Object.prototype.hasOwnProperty.call(value, "reported") &&
      (value.reported === false || value.reported === null)
    )
      return false;
  }
  return true;
}

export function formatBytes(bytes: number): string {
  if (bytes === 0) return "0 B";
  if (!bytes || Number.isNaN(bytes)) return "--";
  const k = 1024;
  const sizes = ["B", "KB", "MB", "GB", "TB", "PB"];
  const index = Math.min(
    sizes.length - 1,
    Math.max(0, Math.floor(Math.log(bytes) / Math.log(k))),
  );
  const size = sizes[index] ?? "PB";
  return `${(bytes / Math.pow(k, index)).toFixed(2)} ${size}`;
}

export function formatRightsBytes(value: unknown): string {
  if (value === null || value === undefined) return "未提供";
  const text = String(value).trim();
  if (!text) return "未提供";
  if (!/^-?\d+$/.test(text)) return text;
  const asNumber = Number(text);
  if (!Number.isSafeInteger(asNumber) || asNumber < 0) return `${text} B`;
  return formatBytes(asNumber);
}

function pad2(value: number): string {
  return String(value).padStart(2, "0");
}

export function formatAccountRightValue(
  value: unknown,
  kind: "space" | "traffic" | "membership" | "capabilities",
): string {
  if (!isRightsReportedValue(value)) return "未提供";
  if (value === null || value === undefined) return "未提供";
  if (Array.isArray(value)) {
    const shown = value.filter(
      (item) => item !== null && item !== undefined && item !== "",
    );
    return shown.length
      ? shown.map((item) => String(item)).join("、")
      : "未提供";
  }
  if (!isRecord(value)) {
    if (kind === "space" || kind === "traffic") return formatRightsBytes(value);
    return String(value);
  }
  if (kind === "space" || kind === "traffic") {
    const total = present(value.total) ? value.total : value.quota;
    const used = present(value.used) ? value.used : value.usedSpace;
    const remaining = present(value.remaining)
      ? value.remaining
      : present(value.remain)
        ? value.remain
        : value.remainingSpace;
    const parts: string[] = [];
    if (present(used)) parts.push(`已用 ${formatRightsBytes(used)}`);
    if (present(total)) parts.push(`总量 ${formatRightsBytes(total)}`);
    if (present(remaining)) parts.push(`剩余 ${formatRightsBytes(remaining)}`);
    if (parts.length) return parts.join(" / ");
    const keys = Object.keys(value).filter(
      (key) => key !== "reported" && present(value[key]),
    );
    return keys.length
      ? keys
          .map((key) => `${key}: ${formatRightsBytes(value[key])}`)
          .join(" · ")
      : "已提供";
  }
  if (kind === "membership") {
    if (value.active === true) {
      let text = "会员已生效";
      const exp = present(value.expire_time)
        ? value.expire_time
        : value.vipExpireTime;
      if (exp) {
        const numeric = Number(exp);
        const date = Number.isFinite(numeric)
          ? new Date(numeric > 1e12 ? numeric : numeric * 1000)
          : null;
        if (date && !Number.isNaN(date.getTime())) {
          text += ` (${date.getFullYear()}-${pad2(date.getMonth() + 1)}-${pad2(date.getDate())})`;
        }
      }
      return text;
    }
    if (value.active === false) {
      const status = present(value.status) ? value.status : value.vipStatus;
      return present(status) ? `普通用户 (状态 ${String(status)})` : "普通用户";
    }
    const keys = Object.keys(value).filter(
      (key) => key !== "reported" && present(value[key]),
    );
    return keys.length
      ? keys
          .slice(0, 3)
          .map((key) => `${key}: ${String(value[key])}`)
          .join(" · ")
      : "已提供";
  }
  if (kind === "capabilities") {
    const keys = Object.keys(value).filter(
      (key) => key !== "reported" && present(value[key]),
    );
    if (!keys.length) return "未提供";
    return keys
      .map((key) => {
        const item = value[key];
        if (item === true) return `${key}: 支持`;
        if (item === false) return `${key}: 不支持`;
        return `${key}: ${String(item)}`;
      })
      .join(" · ");
  }
  return JSON.stringify(value) ?? String(value);
}

export const ACCOUNT_RIGHTS_FIELDS = [
  { key: "space", label: "💾 存储空间：", kind: "space" },
  { key: "upload_traffic", label: "⬆️ 上传流量：", kind: "traffic" },
  {
    key: "high_speed_download_traffic",
    label: "⚡ 高速下载流量：",
    kind: "traffic",
  },
  { key: "membership", label: "👑 会员：", kind: "membership" },
  { key: "capabilities", label: "🧩 能力状态：", kind: "capabilities" },
] as const;

export type AccountRightsField = (typeof ACCOUNT_RIGHTS_FIELDS)[number];

export function formatAccountRightsField(
  rights: AccountRights | null | undefined,
  field: AccountRightsField,
): string {
  if (!rights) return "未提供";
  const status = rights.status;
  if (
    status === "not_logged_in" ||
    status === "unauthorized" ||
    status === "unavailable"
  )
    return "未提供";
  return formatAccountRightValue(rights[field.key], field.kind);
}

export function accountRightsStatusText(
  rights: AccountRights | null | undefined,
  loading = false,
): string {
  if (loading) return "权益信息：加载中...";
  if (!rights || !isRecord(rights)) return "权益信息：未提供";
  if (rights.status === "not_logged_in") return "权益信息：未登录，无法获取";
  if (rights.status === "unauthorized")
    return "权益信息：登录状态已失效，请重新登录";
  if (rights.status === "unavailable")
    return "权益信息：接口暂不可用，未知项显示为未提供";
  if (rights.status === "partial")
    return "权益信息：部分接口暂不可用，未知项显示为未提供";
  if (rights.reported === false) return "权益信息：云端未提供权益数据";
  return "权益信息：已同步";
}

export function unavailableRights(
  status: "not_logged_in" | "unavailable",
  error = "",
): AccountRights {
  return {
    status,
    is_logged_in: false,
    reported: false,
    space: null,
    upload_traffic: null,
    high_speed_download_traffic: null,
    membership: null,
    capabilities: null,
    error,
  };
}

export function failureMessageFromPayload(payload: unknown): string {
  if (!isRecord(payload)) return "";
  for (const key of ["error", "message", "msg"] as const) {
    const value = payload[key];
    if (typeof value === "string" && value.trim()) return value.trim();
  }
  return "";
}

export function decodeAccountRightsFailure(
  status: number,
  payload: unknown,
  fallback: string,
): AccountRights {
  if (status === 401) return unavailableRights("not_logged_in", fallback);
  if (isRecord(payload) && typeof payload.status === "string") {
    try {
      const decoded = decodeAccountRights(payload);
      if (
        [
          "not_logged_in",
          "unauthorized",
          "unavailable",
          "partial",
          "ok",
        ].includes(decoded.status ?? "")
      )
        return decoded;
    } catch {
      /* fall through */
    }
  }
  return unavailableRights(
    "unavailable",
    failureMessageFromPayload(payload) || fallback,
  );
}

// ---- Login flow payload decoders ----

export interface DeviceCodePayload {
  deviceCode: string;
  authUrl: string;
  interval: number;
}

export function decodeDeviceCode(payload: unknown): DeviceCodePayload {
  if (!isRecord(payload)) throw new Error("授权服务暂时不可用，请稍后重试");
  const deviceCode =
    typeof payload.device_code === "string" ? payload.device_code.trim() : "";
  const authUrlRaw =
    typeof payload.verification_uri_complete === "string"
      ? payload.verification_uri_complete
      : payload.verification_url;
  const authUrl = typeof authUrlRaw === "string" ? authUrlRaw.trim() : "";
  const message = failureMessageFromPayload(payload);
  if (!deviceCode || !authUrl)
    throw new Error(message || "授权服务暂时不可用，请稍后重试");
  const rawInterval =
    typeof payload.interval === "number" && Number.isFinite(payload.interval)
      ? Math.floor(payload.interval)
      : 2;
  return { deviceCode, authUrl, interval: Math.max(2, rawInterval) };
}

export type DevicePollStatus =
  "success" | "pending" | "slow_down" | "expired" | "denied" | "failed";

export interface DevicePollResult {
  status: DevicePollStatus;
  error: string;
}

const POLL_STATUSES: DevicePollStatus[] = [
  "success",
  "pending",
  "slow_down",
  "expired",
  "denied",
  "failed",
];

export function decodeDevicePoll(payload: unknown): DevicePollResult {
  if (!isRecord(payload)) throw new Error("登录状态响应格式异常");
  if (typeof payload.status !== "string")
    throw new Error("登录状态响应格式异常");
  const status = (POLL_STATUSES as string[]).includes(payload.status)
    ? (payload.status as DevicePollStatus)
    : "pending";
  const error = failureMessageFromPayload(payload);
  if (status === "failed" && !error)
    return { status, error: "扫码登录失败，请重试" };
  return { status, error };
}

export interface SmsSendPayload {
  verificationId: string;
  isUser: boolean;
}

export function decodeSmsSend(payload: unknown): SmsSendPayload {
  if (!isRecord(payload)) throw new Error("发送验证码失败，请稍后重试");
  const message = failureMessageFromPayload(payload);
  const verificationId =
    typeof payload.verification_id === "string"
      ? payload.verification_id.trim()
      : "";
  if (payload.status !== "success" || !verificationId)
    throw new Error(message || "发送验证码失败，请稍后重试");
  return { verificationId, isUser: payload.is_user !== false };
}

export function decodeSmsLogin(payload: unknown): void {
  if (!isRecord(payload)) throw new Error("验证码登录失败，请检查后重试");
  if (payload.status !== "success")
    throw new Error(
      failureMessageFromPayload(payload) || "验证码登录失败，请检查后重试",
    );
}

export function decodeTokenLogin(payload: unknown): void {
  if (!isRecord(payload)) throw new Error("Token 无效");
  const ok = payload.status === "success" || payload.code === 0;
  if (!ok) throw new Error(failureMessageFromPayload(payload) || "Token 无效");
}

export function decodeLogout(payload: unknown): void {
  if (!isRecord(payload)) throw new Error("退出失败，请重试");
  if (
    payload.status === "failed" ||
    (typeof payload.code === "number" && payload.code !== 0)
  )
    throw new Error(failureMessageFromPayload(payload) || "退出失败，请重试");
}

export interface WebPasswordResult {
  enabled: boolean;
  sessionToken: string;
}

export function decodeWebPasswordResult(payload: unknown): WebPasswordResult {
  if (!isRecord(payload)) throw new Error("保存访问密码失败");
  const message = failureMessageFromPayload(payload);
  if (payload.success !== true || typeof payload.enabled !== "boolean")
    throw new Error(message || "保存访问密码失败");
  if (
    payload.session_token !== undefined &&
    typeof payload.session_token !== "string"
  )
    throw new Error(message || "保存访问密码失败");
  return {
    enabled: payload.enabled,
    sessionToken:
      typeof payload.session_token === "string" ? payload.session_token : "",
  };
}

export const PHONE_PATTERN = /^1[0-9]{10}$/;

export function normalizePhoneDigits(value: string): string {
  return value.replace(/[^0-9]/g, "").slice(0, 11);
}

export function normalizeSmsCode(value: string): string {
  return value.replace(/[^0-9]/g, "").slice(0, 6);
}

export interface PasswordValidationFailure {
  ok: false;
  field: "current" | "new" | "confirm";
  message: string;
}

export type PasswordValidationResult =
  { ok: true; newPassword: string } | PasswordValidationFailure;

export function validatePasswordChange(
  enabled: boolean,
  currentPassword: string,
  newPassword: string,
  confirmPassword: string,
): PasswordValidationResult {
  if (enabled && !currentPassword)
    return {
      ok: false,
      field: "current",
      message: "请先输入当前访问密码以验证身份",
    };
  if (!newPassword || newPassword.length < 4)
    return {
      ok: false,
      field: "new",
      message: "新访问密码长度不能少于 4 位字符",
    };
  if (newPassword !== confirmPassword)
    return {
      ok: false,
      field: "confirm",
      message: "两次输入的新访问密码不一致，请检查",
    };
  return { ok: true, newPassword };
}

export function validatePasswordDisable(
  currentPassword: string,
): PasswordValidationResult {
  if (!currentPassword)
    return {
      ok: false,
      field: "current",
      message: "请在「当前访问密码」输入框中输入原密码后再关闭密码保护",
    };
  return { ok: true, newPassword: "" };
}
