import { api, exportLogs } from "../../api/transport";
import { isRecord } from "./model";

function pad(value: number) {
  return String(value).padStart(2, "0");
}

/** Local-time attachment name (mirrors the backend export filename shape). */
export function exportFilename(date: Date) {
  return (
    `guangyapan_logs_${date.getFullYear()}${pad(date.getMonth() + 1)}${pad(date.getDate())}_` +
    `${pad(date.getHours())}${pad(date.getMinutes())}${pad(date.getSeconds())}.txt`
  );
}

export async function clearLogs(signal?: AbortSignal): Promise<void> {
  const reply = await api<unknown>("/api/logs/clear", {
    method: "POST",
    json: {},
    signal,
  });
  if (!isRecord(reply) || reply.success !== true) {
    throw new Error("清空日志失败");
  }
}

export interface LogExport {
  blob: Blob;
  filename: string;
}

/**
 * Export through the shared authenticated transport: same-origin GET with the
 * `X-Web-Session` header, never a credential in the URL. The caller owns the
 * returned Blob and must revoke its object URL.
 */
export async function downloadLogs(signal?: AbortSignal): Promise<LogExport> {
  const blob = await exportLogs(signal);
  return { blob, filename: exportFilename(new Date()) };
}
