import { ApiError, api } from "../../api/transport";
import { isRecord } from "../files/model";
import {
  parseCreateResult,
  parseSaveReceipt,
  parseShareItems,
  parseTaskStatus,
  type ShareCreateResult,
  type ShareListPage,
  type ShareSaveReceipt,
  type ShareTaskStatus,
} from "./model";

export async function createShare(
  body: Record<string, unknown>,
  signal?: AbortSignal,
): Promise<ShareCreateResult> {
  const payload = await api<unknown>("/api/share/create", {
    method: "POST",
    json: body,
    signal,
  });
  return parseCreateResult(payload);
}

export async function loadShareItems(
  action: "roots" | "search",
  body: Record<string, unknown>,
  signal?: AbortSignal,
): Promise<ShareListPage> {
  const payload = await api<unknown>(`/api/share/${action}`, {
    method: "POST",
    json: body,
    signal,
  });
  return parseShareItems(payload);
}

export async function saveShare(
  body: Record<string, unknown>,
  signal?: AbortSignal,
): Promise<ShareSaveReceipt> {
  const payload = await api<unknown>("/api/share/save", {
    method: "POST",
    json: body,
    signal,
  });
  return parseSaveReceipt(payload);
}

export async function queryShareStatus(
  taskId: string,
  signal?: AbortSignal,
): Promise<ShareTaskStatus> {
  const payload = await api<unknown>("/api/share/status", {
    method: "POST",
    json: { task_id: taskId },
    signal,
  });
  return parseTaskStatus(payload);
}

export interface ShareErrorInfo {
  message: string;
  code: string;
  status: number;
}

export function describeShareError(error: unknown): ShareErrorInfo {
  if (error instanceof ApiError) {
    const payload = isRecord(error.payload) ? error.payload : {};
    const code = typeof payload.code === "string" ? payload.code : "";
    const message =
      typeof payload.error === "string" && payload.error
        ? payload.error
        : error.message || "分享操作失败";
    return { message, code, status: error.status };
  }
  if (error instanceof Error)
    return { message: error.message || "分享操作失败", code: "", status: 0 };
  return { message: "分享操作失败", code: "", status: 0 };
}
