import { api } from "../../api/transport";
import { finiteNumber, recordOf, textValue } from "./format";
import {
  parseDownloadsSnapshot,
  parseTransferSettings,
  type DownloadItem,
  type DownloadsSnapshot,
  type TransferAction,
  type TransferSettings,
} from "./model";

export async function fetchDownloadSummary(
  signal: AbortSignal,
): Promise<DownloadsSnapshot> {
  const payload = await api<unknown>("/api/transfers/summary?downloads=1", {
    signal,
  });
  return parseDownloadsSnapshot(payload);
}

export async function fetchSettings(
  signal?: AbortSignal,
): Promise<TransferSettings> {
  return parseTransferSettings(await api<unknown>("/api/settings", { signal }));
}

export async function postSettings(
  body: Record<string, unknown>,
  signal?: AbortSignal,
): Promise<Record<string, unknown>> {
  const payload = recordOf(
    await api<unknown>("/api/settings", { method: "POST", json: body, signal }),
  );
  if (!payload) throw new Error("设置响应格式异常");
  return payload;
}

export async function postTransferActionRequest(
  action: TransferAction,
  body: Record<string, unknown>,
  signal?: AbortSignal,
): Promise<unknown> {
  return api<unknown>(`/api/transfers/${action}`, {
    method: "POST",
    json: body,
    signal,
  });
}

export interface DownloadSubmitResult {
  taskId: string;
}

export async function submitDownloadTask(
  item: DownloadItem,
  targetDir: string,
  signal?: AbortSignal,
): Promise<DownloadSubmitResult> {
  const payload = recordOf(
    await api<unknown>("/api/download-task", {
      method: "POST",
      json: {
        fileId: item.fileId,
        fileName: item.fileName,
        targetDir,
        fileSize: item.fileSize,
      },
      signal,
    }),
  );
  const taskId = textValue(payload?.taskId, "");
  if (!taskId) throw new Error("启动下载失败，未返回任务编号");
  return { taskId };
}

export interface BatchSubmitResult {
  queuedCount: number;
  skippedCount: number;
  taskIds: string[];
  expandingFolders: boolean;
}

export async function submitBatchDownloadTasks(
  items: DownloadItem[],
  targetDir: string,
  conflictPolicy: string,
  signal?: AbortSignal,
): Promise<BatchSubmitResult> {
  const payload = recordOf(
    await api<unknown>("/api/batch-download-task", {
      method: "POST",
      json: { items, targetDir, conflictPolicy },
      signal,
    }),
  );
  if (!payload || payload.success !== true) {
    throw new Error("批量下载提交失败");
  }
  const taskIds = Array.isArray(payload.taskIds)
    ? payload.taskIds.filter((id): id is string => typeof id === "string")
    : [];
  return {
    queuedCount: Math.max(0, finiteNumber(payload.queuedCount, 0)),
    skippedCount: Math.max(0, finiteNumber(payload.skippedCount, 0)),
    taskIds,
    expandingFolders: payload.expandingFolders === true,
  };
}
