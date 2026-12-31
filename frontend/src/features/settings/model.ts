export function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

export interface Settings {
  download_dir: string;
  max_concurrent_downloads: number;
  max_concurrent_uploads: number;
  file_page_size: number;
  download_limit_kbps: number;
  upload_limit_kbps: number;
  download_buffer_kb: number;
  download_connections: number;
  download_diagnostics_enabled: boolean;
  use_aria2: boolean;
  web_password_enabled: boolean;
  config_path: string;
  version: string;
  github_url: string;
}

export type SettingsPatch = Partial<
  Pick<
    Settings,
    | "download_dir"
    | "max_concurrent_downloads"
    | "max_concurrent_uploads"
    | "file_page_size"
    | "download_limit_kbps"
    | "upload_limit_kbps"
    | "download_buffer_kb"
    | "download_connections"
    | "download_diagnostics_enabled"
  >
>;

export interface SettingsFormValues {
  downloadDir: string;
  maxConcurrentDownloads: string;
  filePageSize: string;
  downloadLimitKbps: string;
  uploadLimitKbps: string;
  downloadBufferKb: string;
  downloadConnections: string;
}

function requireInteger(
  record: Record<string, unknown>,
  key: string,
  fallback?: number,
): number {
  const value = record[key];
  if (value === undefined) {
    if (fallback !== undefined) return fallback;
    throw new Error("设置响应格式异常");
  }
  if (
    typeof value !== "number" ||
    !Number.isFinite(value) ||
    !Number.isInteger(value) ||
    value < 0
  )
    throw new Error("设置响应格式异常");
  return value;
}

function optionalBoolean(
  record: Record<string, unknown>,
  key: string,
  fallback: boolean,
): boolean {
  const value = record[key];
  if (value === undefined) return fallback;
  if (typeof value !== "boolean") throw new Error("设置响应格式异常");
  return value;
}

function optionalString(record: Record<string, unknown>, key: string): string {
  const value = record[key];
  if (value === undefined) return "";
  if (typeof value !== "string") throw new Error("设置响应格式异常");
  return value;
}

export function decodeSettings(payload: unknown): Settings {
  if (!isRecord(payload)) throw new Error("设置响应格式异常");
  if (typeof payload.download_dir !== "string")
    throw new Error("设置响应格式异常");
  return {
    download_dir: payload.download_dir,
    max_concurrent_downloads: requireInteger(
      payload,
      "max_concurrent_downloads",
    ),
    max_concurrent_uploads: requireInteger(
      payload,
      "max_concurrent_uploads",
      2,
    ),
    file_page_size: requireInteger(payload, "file_page_size"),
    download_limit_kbps: requireInteger(payload, "download_limit_kbps"),
    upload_limit_kbps: requireInteger(payload, "upload_limit_kbps"),
    download_buffer_kb: requireInteger(payload, "download_buffer_kb"),
    download_connections: requireInteger(payload, "download_connections"),
    // D91: missing or non-true values always mean the opt-in switch is off.
    download_diagnostics_enabled: optionalBoolean(
      payload,
      "download_diagnostics_enabled",
      false,
    ),
    use_aria2: optionalBoolean(payload, "use_aria2", false),
    web_password_enabled: optionalBoolean(
      payload,
      "web_password_enabled",
      false,
    ),
    config_path: optionalString(payload, "config_path"),
    version: optionalString(payload, "version"),
    github_url: optionalString(payload, "github_url"),
  };
}

const PATCH_NUMERIC_KEYS = [
  "max_concurrent_downloads",
  "max_concurrent_uploads",
  "file_page_size",
  "download_limit_kbps",
  "upload_limit_kbps",
  "download_buffer_kb",
  "download_connections",
] as const;

export function decodeSettingsSave(payload: unknown): SettingsPatch {
  if (!isRecord(payload) || payload.success !== true)
    throw new Error("保存设置响应格式异常");
  const result: SettingsPatch = {};
  if (payload.download_dir !== undefined) {
    if (typeof payload.download_dir !== "string")
      throw new Error("保存设置响应格式异常");
    result.download_dir = payload.download_dir;
  }
  for (const key of PATCH_NUMERIC_KEYS) {
    const value = payload[key];
    if (value === undefined) continue;
    if (
      typeof value !== "number" ||
      !Number.isFinite(value) ||
      !Number.isInteger(value) ||
      value < 0
    )
      throw new Error("保存设置响应格式异常");
    result[key] = value;
  }
  if (payload.download_diagnostics_enabled !== undefined) {
    if (typeof payload.download_diagnostics_enabled !== "boolean")
      throw new Error("保存设置响应格式异常");
    result.download_diagnostics_enabled = payload.download_diagnostics_enabled;
  }
  return result;
}

export function toFormValues(settings: Settings): SettingsFormValues {
  return {
    downloadDir: settings.download_dir,
    maxConcurrentDownloads: String(settings.max_concurrent_downloads),
    filePageSize: String(settings.file_page_size),
    downloadLimitKbps: String(settings.download_limit_kbps),
    uploadLimitKbps: String(settings.upload_limit_kbps),
    downloadBufferKb: String(settings.download_buffer_kb),
    downloadConnections: String(settings.download_connections),
  };
}

export function formValuesKey(values: SettingsFormValues): string {
  return [
    values.downloadDir,
    values.maxConcurrentDownloads,
    values.filePageSize,
    values.downloadLimitKbps,
    values.uploadLimitKbps,
    values.downloadBufferKb,
    values.downloadConnections,
  ].join("\u001f");
}

export function mergeSettings(
  current: Settings,
  saved: SettingsPatch,
  patch: SettingsPatch,
): Settings {
  return { ...current, ...patch, ...saved };
}

function lenientInt(raw: string): number | null {
  const parsed = Number.parseInt(raw, 10);
  return Number.isFinite(parsed) ? parsed : null;
}

export interface ValidationFailure<Field extends string = string> {
  ok: false;
  field: Field;
  message: string;
}

export type GeneralPatchResult =
  | {
      ok: true;
      patch: SettingsPatch;
      normalized: {
        downloadDir: string;
        maxConcurrentDownloads: number;
        filePageSize: number;
      };
    }
  | ValidationFailure<"downloadDir">;

export function buildGeneralPatch(
  form: SettingsFormValues,
  baseline: Settings,
): GeneralPatchResult {
  const downloadDir = form.downloadDir.trim();
  if (!downloadDir)
    return {
      ok: false,
      field: "downloadDir",
      message: "下载目录路径不能为空，请输入 NAS 本地文件夹路径",
    };
  const parsedMax = lenientInt(form.maxConcurrentDownloads);
  const maxConcurrentDownloads =
    parsedMax === null || parsedMax < 1 ? 1 : Math.min(16, parsedMax);
  const parsedPage = lenientInt(form.filePageSize);
  const filePageSize =
    parsedPage === null || parsedPage < 0 ? 20 : Math.min(5000, parsedPage);
  const patch: SettingsPatch = {};
  if (downloadDir !== baseline.download_dir) patch.download_dir = downloadDir;
  if (maxConcurrentDownloads !== baseline.max_concurrent_downloads)
    patch.max_concurrent_downloads = maxConcurrentDownloads;
  if (filePageSize !== baseline.file_page_size)
    patch.file_page_size = filePageSize;
  return {
    ok: true,
    patch,
    normalized: { downloadDir, maxConcurrentDownloads, filePageSize },
  };
}

export type TransferField =
  "downloadLimit" | "uploadLimit" | "buffer" | "connections";
export type TransferPatchResult =
  | {
      ok: true;
      patch: SettingsPatch;
      normalized: {
        downloadLimitKbps: number;
        uploadLimitKbps: number;
        downloadBufferKb: number;
        downloadConnections: number;
      };
    }
  | ValidationFailure<TransferField>;

function clampLimit(raw: string): number {
  const parsed = lenientInt(raw);
  if (parsed === null || parsed < 0) return 0;
  return Math.min(1024 * 1024, parsed);
}

export function parseBufferInput(
  raw: string,
): { ok: true; value: number } | ValidationFailure<"buffer"> {
  const text = raw.trim();
  if (!/^\d+$/.test(text))
    return {
      ok: false,
      field: "buffer",
      message: "下载缓冲上限必须为 64-8192 之间的整数 (KB)",
    };
  const value = Number.parseInt(text, 10);
  if (value < 64 || value > 8192)
    return {
      ok: false,
      field: "buffer",
      message: `下载缓冲上限范围 64-8192 KB，当前输入 ${value} KB`,
    };
  return { ok: true, value };
}

export function parseConnectionsInput(
  raw: string,
): { ok: true; value: number } | ValidationFailure<"connections"> {
  const text = raw.trim();
  if (text === "") return { ok: true, value: 0 };
  if (!/^\d+$/.test(text))
    return {
      ok: false,
      field: "connections",
      message: "下载连接数必须为 0-16 之间的整数（0 自动）",
    };
  const value = Number.parseInt(text, 10);
  if (value < 0 || value > 16)
    return {
      ok: false,
      field: "connections",
      message: `下载连接数范围 0-16，当前输入 ${value}`,
    };
  return { ok: true, value };
}

export function buildTransferPatch(
  form: SettingsFormValues,
  baseline: Settings,
): TransferPatchResult {
  const downloadLimitKbps = clampLimit(form.downloadLimitKbps);
  const uploadLimitKbps = clampLimit(form.uploadLimitKbps);
  const buffer = parseBufferInput(form.downloadBufferKb);
  if (!buffer.ok) return buffer;
  const connections = parseConnectionsInput(form.downloadConnections);
  if (!connections.ok) return connections;
  const patch: SettingsPatch = {};
  if (downloadLimitKbps !== baseline.download_limit_kbps)
    patch.download_limit_kbps = downloadLimitKbps;
  if (uploadLimitKbps !== baseline.upload_limit_kbps)
    patch.upload_limit_kbps = uploadLimitKbps;
  if (buffer.value !== baseline.download_buffer_kb)
    patch.download_buffer_kb = buffer.value;
  if (connections.value !== baseline.download_connections)
    patch.download_connections = connections.value;
  return {
    ok: true,
    patch,
    normalized: {
      downloadLimitKbps,
      uploadLimitKbps,
      downloadBufferKb: buffer.value,
      downloadConnections: connections.value,
    },
  };
}

export function patchIsEmpty(patch: SettingsPatch): boolean {
  return Object.keys(patch).length === 0;
}

export function formatTransferLimit(kbps: number): string {
  const value = Number.isFinite(kbps) ? Math.max(0, Math.trunc(kbps)) : 0;
  if (value <= 0) return "不限速";
  if (value >= 1024) {
    const mb = value / 1024;
    return `${Number.isInteger(mb) ? mb : mb.toFixed(1)} MB/s`;
  }
  return `${value} KB/s`;
}

export function formatDownloadConnections(value: number): string {
  const clamped = Number.isFinite(value)
    ? Math.min(16, Math.max(0, Math.trunc(value)))
    : 0;
  return clamped === 0 ? "自动" : String(clamped);
}

export function transferLimitStatusText(settings: Settings): string {
  return `当前：下载 ${formatTransferLimit(settings.download_limit_kbps)} · 上传 ${formatTransferLimit(settings.upload_limit_kbps)} · 缓冲 ${settings.download_buffer_kb} KB · 连接 ${formatDownloadConnections(settings.download_connections)}`;
}
