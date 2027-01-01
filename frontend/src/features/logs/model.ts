import { validRows } from "../../api/collection";
import { api, throwIfAborted } from "../../api/transport";

export interface LogRow {
  id: number;
  message: string;
  time?: string;
  category?: string;
  level?: string;
  details?: string;
}

export interface LogCategories {
  all: number;
  download: number;
  cloud: number;
  strm: number;
  system: number;
}

export interface LogPage {
  logs: LogRow[];
  max_id: number;
  total?: number;
  categories?: Partial<LogCategories>;
}

export type LogCategory = "all" | "download" | "cloud" | "strm" | "system";
export type LogLevel = "ALL" | "INFO" | "SUCCESS" | "WARN" | "ERROR";

export const LOG_CATEGORIES: readonly { id: LogCategory; label: string }[] = [
  { id: "all", label: "全部" },
  { id: "download", label: "下载传输" },
  { id: "cloud", label: "云端离线" },
  { id: "strm", label: "STRM同步" },
  { id: "system", label: "系统服务" },
];

export const LOG_LEVELS: readonly { id: LogLevel; label: string }[] = [
  { id: "ALL", label: "全部级别" },
  { id: "INFO", label: "INFO 提示" },
  { id: "SUCCESS", label: "SUCCESS 成功" },
  { id: "WARN", label: "WARN 警告" },
  { id: "ERROR", label: "ERROR 异常" },
];

export const LOG_INITIAL_LIMIT = 600;
export const LOG_INCREMENTAL_LIMIT = 300;
export const LOG_LIMIT = 1000;

const CATEGORY_KEYS = ["all", "download", "cloud", "strm", "system"] as const;

export function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function optionalText(value: unknown): string | undefined {
  return typeof value === "string" ? value : undefined;
}

function nonNegativeCount(value: unknown): number | undefined {
  return typeof value === "number" && Number.isFinite(value) && value >= 0
    ? Math.floor(value)
    : undefined;
}

/** Validate the `GET /api/logs` envelope; invalid rows never reach the UI. */
export function decodeLogPage(payload: unknown): LogPage {
  if (!isRecord(payload)) throw new Error("日志格式异常");
  const maxId = payload.max_id;
  if (typeof maxId !== "number" || !Number.isSafeInteger(maxId) || maxId < 0) {
    throw new Error("日志格式异常");
  }
  if (!Array.isArray(payload.logs)) throw new Error("日志格式异常");
  const logs: LogRow[] = validRows(
    payload.logs,
    (raw) => {
      if (
        !isRecord(raw) ||
        typeof raw.id !== "number" ||
        !Number.isSafeInteger(raw.id) ||
        typeof raw.message !== "string"
      ) {
        return null;
      }
      const row: LogRow = { id: raw.id, message: raw.message };
      const time = optionalText(raw.time);
      if (time !== undefined) row.time = time;
      const category = optionalText(raw.category);
      if (category !== undefined) row.category = category;
      const level = optionalText(raw.level);
      if (level !== undefined) row.level = level;
      const details = optionalText(raw.details);
      if (details) row.details = details;
      return row;
    },
    "日志格式异常",
  );
  let categories: Partial<LogCategories> | undefined;
  if (isRecord(payload.categories)) {
    const decoded: Partial<LogCategories> = {};
    for (const key of CATEGORY_KEYS) {
      const count = nonNegativeCount(payload.categories[key]);
      if (count !== undefined) decoded[key] = count;
    }
    if (Object.keys(decoded).length > 0) categories = decoded;
  }
  const total = nonNegativeCount(payload.total) ?? logs.length;
  return {
    logs,
    max_id: maxId,
    total,
    ...(categories ? { categories } : {}),
  };
}

/**
 * Merge an incremental page. Rows are keyed by id (dedupe), capped at the
 * newest 1000 entries, and discarded when the server sequence restarts
 * (`max_id` drops below the previous cursor).
 */
export function mergeLogs(prev: LogPage | undefined, page: LogPage): LogPage {
  const keepRows =
    prev && prev.max_id > 0 && prev.max_id <= page.max_id ? prev.logs : [];
  const byId = new Map<number, LogRow>();
  for (const row of keepRows) byId.set(row.id, row);
  for (const row of page.logs) byId.set(row.id, row);
  const logs = [...byId.values()].sort((a, b) => a.id - b.id).slice(-LOG_LIMIT);
  const categories = page.categories ?? prev?.categories;
  return {
    logs,
    max_id: page.max_id,
    total: page.total ?? prev?.total ?? logs.length,
    ...(categories ? { categories } : {}),
  };
}

export async function readLogs(
  prev: LogPage | undefined,
  signal: AbortSignal,
): Promise<LogPage> {
  const since = prev?.max_id ?? 0;
  const limit = since > 0 ? LOG_INCREMENTAL_LIMIT : LOG_INITIAL_LIMIT;
  const page = decodeLogPage(
    await api<unknown>(
      `/api/logs?category=all&level=ALL&since_id=${since}&limit=${limit}`,
      { signal },
    ),
  );
  // The service restarted or the buffer was cleared: re-read from zero.
  if (since > page.max_id) return readLogs(undefined, signal);
  throwIfAborted(signal);
  return mergeLogs(prev, page);
}

export interface LogFilter {
  category: LogCategory;
  level: LogLevel;
  keyword: string;
}

export function filterLogs(rows: readonly LogRow[], filter: LogFilter) {
  const keyword = filter.keyword.trim().toLowerCase();
  return rows.filter((row) => {
    if (
      filter.category !== "all" &&
      (row.category ?? "").toLowerCase() !== filter.category
    ) {
      return false;
    }
    if (
      filter.level !== "ALL" &&
      (row.level ?? "").toUpperCase() !== filter.level
    ) {
      return false;
    }
    if (keyword) {
      const message = (row.message ?? "").toLowerCase();
      const details = (row.details ?? "").toLowerCase();
      if (!message.includes(keyword) && !details.includes(keyword))
        return false;
    }
    return true;
  });
}

export function countsFor(
  page: LogPage | undefined,
  rows: readonly LogRow[],
): LogCategories {
  const counts: LogCategories = {
    all: 0,
    download: 0,
    cloud: 0,
    strm: 0,
    system: 0,
  };
  for (const row of rows) {
    const category = (row.category ?? "").toLowerCase();
    if (category === "download" || category === "cloud" || category === "strm")
      counts[category] += 1;
    else if (category === "system") counts.system += 1;
  }
  counts.all = rows.length;
  if (page?.categories) {
    for (const key of CATEGORY_KEYS) {
      const value = page.categories[key];
      if (typeof value === "number") counts[key] = value;
    }
  }
  return counts;
}

export function errorMessage(error: unknown, fallback = "操作失败") {
  return error instanceof Error && error.message ? error.message : fallback;
}

export function formatLogRowMeta(row: LogRow) {
  return [row.time, row.category].filter(Boolean).join(" · ");
}
