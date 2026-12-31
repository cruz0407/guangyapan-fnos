import { api } from "../../api/transport";
export interface LogRow {
  id: number;
  message: string;
  time?: string;
  category?: string;
  level?: string;
  details?: string;
}
export interface LogPage {
  logs: LogRow[];
  max_id: number;
}
export function mergeLogs(prev: LogPage | undefined, page: LogPage): LogPage {
  const rows =
    prev && prev.max_id > 0 && prev.max_id <= page.max_id ? prev.logs : [];
  return {
    max_id: page.max_id,
    logs: [
      ...new Map([...rows, ...page.logs].map((row) => [row.id, row])).values(),
    ].slice(-1000),
  };
}
export async function readLogs(
  prev: LogPage | undefined,
  signal: AbortSignal,
): Promise<LogPage> {
  const since = prev?.max_id ?? 0;
  const page = await api<LogPage>(
    `/api/logs?category=all&level=ALL&since_id=${since}&limit=${since ? 300 : 600}`,
    { signal },
  );
  if (
    !Number.isSafeInteger(page.max_id) ||
    !Array.isArray(page.logs) ||
    page.logs.some(
      (row) =>
        !Number.isSafeInteger(row?.id) || typeof row.message !== "string",
    )
  )
    throw new Error("日志格式异常");
  if (since > page.max_id) return readLogs(undefined, signal);
  signal.throwIfAborted();
  return mergeLogs(prev, page);
}
