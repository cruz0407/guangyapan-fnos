/**
 * STRM media library / 302 gateway domain model.
 * Pure decoders keep the page resilient to missing or malformed fields while
 * treating any non-`true` `enabled` value as disabled (backend gate parity).
 */

export const STRM_QUERY_KEY = ["strm", "config"] as const;

export interface StrmConfig {
  enabled: boolean;
  base_url: string;
  output_dir: string;
  cloud_parent_id: string;
  cloud_folder_path: string;
  schedule_interval_min: number;
  download_subtitles: boolean;
  download_metadata: boolean;
  overwrite: boolean;
  clean_orphans: boolean;
  auto_sync_offline: boolean;
  use_proxy: boolean;
}

export interface StrmRecentFile {
  strmName: string;
  strmPath: string;
  streamUrl: string;
}

export interface StrmStatus {
  running: boolean;
  status: string;
  reason: string;
  currentDir: string;
  currentFile: string;
  scannedDirs: number;
  scannedFiles: number;
  createdStrm: number;
  updatedStrm: number;
  skippedStrm: number;
  downloadedSubs: number;
  error: string;
  recentFiles: StrmRecentFile[];
  logs: string[];
}

export interface StrmPayload {
  config: StrmConfig;
  detected_ip: string;
  cache_count: number;
  total_hits: number;
  status: StrmStatus;
}

export interface StrmForm {
  cloud_parent_id: string;
  cloud_folder_path: string;
  output_dir: string;
  base_url: string;
  schedule_interval_min: number;
  download_subtitles: boolean;
  download_metadata: boolean;
  auto_sync_offline: boolean;
  overwrite: boolean;
  clean_orphans: boolean;
  use_proxy: boolean;
}

export interface AccessLocation {
  protocol?: string;
  hostname?: string;
  port?: string;
  origin?: string;
}

export function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

export function errorMessage(error: unknown, fallback = "操作失败") {
  return error instanceof Error && error.message ? error.message : fallback;
}

function text(value: unknown, fallback = "") {
  return typeof value === "string" ? value : fallback;
}

function bool(value: unknown, fallback: boolean) {
  return typeof value === "boolean" ? value : fallback;
}

function count(value: unknown, fallback = 0) {
  if (typeof value === "number" && Number.isFinite(value) && value >= 0) {
    return Math.floor(value);
  }
  if (typeof value === "string") {
    const parsed = Number(value.trim());
    if (Number.isFinite(parsed) && parsed >= 0) return Math.floor(parsed);
  }
  return fallback;
}

export function decodeConfig(raw: unknown): StrmConfig {
  if (!isRecord(raw)) throw new Error("STRM 配置响应格式异常");
  return {
    // Only an explicit boolean `true` enables the gateway; missing/"true"/1 is off.
    enabled: raw.enabled === true,
    base_url: text(raw.base_url),
    output_dir: text(raw.output_dir),
    cloud_parent_id: text(raw.cloud_parent_id),
    cloud_folder_path: text(raw.cloud_folder_path) || "全部文件",
    schedule_interval_min: count(raw.schedule_interval_min),
    download_subtitles: bool(raw.download_subtitles, true),
    download_metadata: bool(raw.download_metadata, false),
    overwrite: bool(raw.overwrite, true),
    clean_orphans: bool(raw.clean_orphans, false),
    auto_sync_offline: bool(raw.auto_sync_offline, true),
    use_proxy: bool(raw.use_proxy, false),
  };
}

export function decodeStatus(raw: unknown): StrmStatus {
  const source = isRecord(raw) ? raw : {};
  const recent: StrmRecentFile[] = [];
  if (Array.isArray(source.recentFiles)) {
    for (const item of source.recentFiles) {
      if (!isRecord(item)) continue;
      const entry: StrmRecentFile = {
        strmName: text(item.strmName),
        strmPath: text(item.strmPath),
        streamUrl: text(item.streamUrl),
      };
      if (entry.strmName || entry.strmPath || entry.streamUrl)
        recent.push(entry);
    }
  }
  const logs: string[] = [];
  if (Array.isArray(source.logs)) {
    for (const line of source.logs) {
      if (typeof line === "string") logs.push(line);
    }
  }
  return {
    running: source.running === true,
    status: text(source.status) || "idle",
    reason: text(source.reason),
    currentDir: text(source.currentDir),
    currentFile: text(source.currentFile),
    scannedDirs: count(source.scannedDirs),
    scannedFiles: count(source.scannedFiles),
    createdStrm: count(source.createdStrm),
    updatedStrm: count(source.updatedStrm),
    skippedStrm: count(source.skippedStrm),
    downloadedSubs: count(source.downloadedSubs),
    error: text(source.error),
    recentFiles: recent,
    logs,
  };
}

export function decodeStrmPayload(payload: unknown): StrmPayload {
  if (!isRecord(payload)) throw new Error("STRM 配置响应格式异常");
  if (!isRecord(payload.config)) throw new Error("STRM 配置响应格式异常");
  return {
    config: decodeConfig(payload.config),
    detected_ip: text(payload.detected_ip),
    cache_count: count(payload.cache_count),
    total_hits: count(payload.total_hits),
    status: decodeStatus(payload.status),
  };
}

export function decodeConfigReply(payload: unknown): StrmConfig {
  if (!isRecord(payload)) throw new Error("保存 STRM 配置响应格式异常");
  if (payload.success !== true) {
    throw new Error(text(payload.error) || "保存 STRM 配置失败");
  }
  return decodeConfig(payload.config);
}

export function decodeSyncReply(payload: unknown) {
  if (!isRecord(payload)) throw new Error("启动 STRM 同步响应格式异常");
  if (payload.started !== true) {
    throw new Error(text(payload.error) || "启动 STRM 同步失败");
  }
  return { taskId: text(payload.taskId) };
}

export function decodeClearCacheReply(payload: unknown) {
  if (!isRecord(payload)) throw new Error("清空缓存响应格式异常");
  return count(payload.cleared);
}

export function decodeClearFilesReply(payload: unknown) {
  if (!isRecord(payload)) throw new Error("清除 STRM 文件响应格式异常");
  if (payload.ok !== true) {
    throw new Error(text(payload.error) || "清除 STRM 文件失败");
  }
  const errors: string[] = [];
  if (Array.isArray(payload.errors)) {
    for (const item of payload.errors) {
      if (typeof item === "string") errors.push(item);
    }
  }
  return { deleted: count(payload.deleted), errors };
}

/* ------------------------------------------------------------------ */
/* Gateway base URL derived from the current backend (never hardcoded)  */
/* ------------------------------------------------------------------ */

export function accessInfo(loc: AccessLocation = window.location) {
  const origin = loc.origin && loc.origin !== "null" ? loc.origin : "";
  const protocol =
    loc.protocol || (origin.startsWith("https:") ? "https:" : "http:");
  const hostname =
    loc.hostname ||
    origin.replace(/^[a-z]+:\/\//i, "").replace(/:\d+$/, "") ||
    "127.0.0.1";
  const explicitPort = loc.port || origin.match(/:(\d+)$/)?.[1] || "";
  const port = explicitPort || (protocol === "https:" ? "443" : "80");
  const resolvedOrigin =
    origin ||
    `${protocol}//${hostname}${explicitPort ? `:${explicitPort}` : ""}`;
  return { protocol, hostname, port, explicitPort, origin: resolvedOrigin };
}

export function buildAccessUrl(
  host?: string,
  loc: AccessLocation = window.location,
) {
  const info = accessInfo(loc);
  const targetHost = host || info.hostname || "127.0.0.1";
  const portSuffix = info.explicitPort ? `:${info.explicitPort}` : "";
  return `${info.protocol}//${targetHost}${portSuffix}`;
}

export function autoBaseUrl(
  detectedIp: string,
  loc: AccessLocation = window.location,
) {
  const hostIp =
    detectedIp && detectedIp !== "127.0.0.1"
      ? detectedIp
      : accessInfo(loc).hostname || "127.0.0.1";
  return buildAccessUrl(hostIp, loc);
}

export function initialBaseUrl(
  config: StrmConfig,
  detectedIp: string,
  loc: AccessLocation = window.location,
) {
  if (config.base_url) return config.base_url;
  return buildAccessUrl(detectedIp || accessInfo(loc).hostname, loc);
}

/* ------------------------------------------------------------------ */
/* Form helpers                                                         */
/* ------------------------------------------------------------------ */

export function formFromConfig(
  config: StrmConfig,
  detectedIp: string,
  loc: AccessLocation = window.location,
): StrmForm {
  return {
    cloud_parent_id: config.cloud_parent_id,
    cloud_folder_path: config.cloud_folder_path || "全部文件",
    output_dir: config.output_dir,
    base_url: initialBaseUrl(config, detectedIp, loc),
    schedule_interval_min: config.schedule_interval_min,
    download_subtitles: config.download_subtitles,
    download_metadata: config.download_metadata,
    auto_sync_offline: config.auto_sync_offline,
    overwrite: config.overwrite,
    clean_orphans: config.clean_orphans,
    use_proxy: config.use_proxy,
  };
}

export function configPayloadFromForm(form: StrmForm) {
  return {
    cloud_parent_id: form.cloud_parent_id || "",
    cloud_folder_path: form.cloud_folder_path.trim() || "全部文件",
    output_dir: form.output_dir.trim(),
    base_url: form.base_url.trim(),
    schedule_interval_min: Math.max(
      0,
      Math.trunc(form.schedule_interval_min) || 0,
    ),
    download_subtitles: form.download_subtitles,
    download_metadata: form.download_metadata,
    auto_sync_offline: form.auto_sync_offline,
    overwrite: form.overwrite,
    clean_orphans: form.clean_orphans,
    use_proxy: form.use_proxy,
  };
}

export function formsEqual(a: StrmForm, b: StrmForm) {
  const keys = Object.keys(a) as (keyof StrmForm)[];
  return keys.every((key) => a[key] === b[key]);
}

export function syncRequestFromForm(form: StrmForm, reason = "全量/增量同步") {
  return {
    cloudParentId: form.cloud_parent_id || "",
    cloudFolderPath: form.cloud_folder_path.trim() || "全部文件",
    outputDir: form.output_dir.trim(),
    reason,
  };
}

/* ------------------------------------------------------------------ */
/* Status presentation                                                  */
/* ------------------------------------------------------------------ */

export type BadgeTone = "active" | "success" | "failed" | "warning";

export function statusBadge(payload: StrmPayload): {
  label: string;
  tone: BadgeTone;
} {
  if (payload.status.running) return { label: "正在同步中...", tone: "active" };
  if (!payload.config.enabled) return { label: "已关闭", tone: "warning" };
  if (payload.status.status === "completed")
    return { label: "同步已完成", tone: "success" };
  if (payload.status.status === "failed")
    return { label: "同步异常", tone: "failed" };
  if (payload.status.status === "cancelled")
    return { label: "已停止", tone: "warning" };
  return { label: "就绪", tone: "success" };
}

export function startButtonState(payload: StrmPayload) {
  if (!payload.config.enabled) {
    return { disabled: true, label: "STRM 已关闭" };
  }
  if (payload.status.running) {
    return { disabled: true, label: "同步执行中..." };
  }
  return { disabled: false, label: "立即同步 STRM 影视库" };
}

export function activityText(payload: StrmPayload) {
  const st = payload.status;
  if (st.running) {
    return {
      action: `正在扫描目录: ${st.currentDir || "全部文件"} (${st.reason || "同步"})`,
      file: `当前处理: ${st.currentFile || "读取列表中..."}`,
    };
  }
  if (st.status === "completed") {
    return {
      action: `上次同步完成 (${st.reason || "手动"}) · 共扫描 ${st.scannedFiles} 个文件`,
      file:
        `新增 ${st.createdStrm} 个 · 更新 ${st.updatedStrm} 个 · ` +
        `跳过 ${st.skippedStrm} 个 · 字幕 ${st.downloadedSubs} 个`,
    };
  }
  if (st.status === "failed") {
    return {
      action: "同步失败",
      file: st.error || "请检查网盘登录状态或目录权限",
    };
  }
  return {
    action: "当前无运行中的同步任务",
    file: "点击右上角「立即同步 STRM 影视库」或在文件列表中对任意文件夹点击「🎬 STRM」即可生成。",
  };
}

export function statsOf(payload: StrmPayload) {
  return {
    created: payload.status.createdStrm + payload.status.updatedStrm,
    skipped: payload.status.skippedStrm,
    subs: payload.status.downloadedSubs,
    scanned: payload.status.scannedDirs,
  };
}

/** Only absolute http(s) URLs are offered for copying (never as an href). */
export function safeStreamUrl(raw: string) {
  const value = raw.trim();
  if (!value) return "";
  for (const char of value) {
    if (char.charCodeAt(0) < 0x20) return "";
  }
  try {
    const parsed = new URL(value);
    if (parsed.protocol !== "http:" && parsed.protocol !== "https:") return "";
    return parsed.href;
  } catch {
    return "";
  }
}

export async function copyText(text: string) {
  if (typeof navigator !== "undefined" && navigator.clipboard?.writeText) {
    try {
      await navigator.clipboard.writeText(text);
      return true;
    } catch {
      /* fall back to execCommand */
    }
  }
  try {
    const area = document.createElement("textarea");
    area.value = text;
    area.setAttribute("readonly", "");
    area.style.position = "fixed";
    area.style.top = "0";
    area.style.left = "0";
    area.style.opacity = "0";
    document.body.appendChild(area);
    area.select();
    const ok =
      typeof document.execCommand === "function" &&
      document.execCommand("copy");
    area.remove();
    return ok;
  } catch {
    return false;
  }
}
