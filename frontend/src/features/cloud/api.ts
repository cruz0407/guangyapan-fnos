import { api, upload } from "../../api/transport";
import {
  decodeClearFinishedReply,
  decodeControlAck,
  decodeFolderList,
  decodeResolved,
  decodeSubmitReply,
  decodeTaskList,
  isRecord,
  type FolderNode,
  type ResolvedResource,
  type SubmitPayload,
  type SubmitReply,
  type TaskListPage,
} from "./model";

export async function resolveCloudUrl(
  url: string,
  signal?: AbortSignal,
): Promise<ResolvedResource> {
  return decodeResolved(
    await api<unknown>("/api/cloud-add/resolve", {
      method: "POST",
      json: { url },
      signal,
    }),
  );
}

export async function resolveCloudTorrent(
  file: File,
  signal?: AbortSignal,
  onProgress?: (loaded: number, total: number) => void,
): Promise<ResolvedResource> {
  const form = new FormData();
  form.append("torrent", file, file.name || "task.torrent");
  return decodeResolved(
    await upload<unknown>(
      "/api/cloud-add/resolve",
      form,
      onProgress ?? (() => {}),
      signal,
    ),
  );
}

export async function submitCloudAdd(
  payload: SubmitPayload,
  signal?: AbortSignal,
): Promise<SubmitReply> {
  return decodeSubmitReply(
    await api<unknown>("/api/cloud-add/magnet", {
      method: "POST",
      json: payload,
      signal,
    }),
  );
}

export async function listCloudTasks(
  signal: AbortSignal,
): Promise<TaskListPage> {
  return decodeTaskList(await api<unknown>("/api/cloud-add/tasks", { signal }));
}

export async function pauseCloudTask(
  taskId: string,
  signal?: AbortSignal,
): Promise<{ unsupported: boolean }> {
  const reply = await api<unknown>("/api/cloud-add/pause", {
    method: "POST",
    json: { taskId },
    signal,
  });
  return decodeControlAck(reply);
}

export async function retryCloudTask(
  taskId: string,
  signal?: AbortSignal,
): Promise<void> {
  const reply = await api<unknown>("/api/cloud-add/retry", {
    method: "POST",
    json: { taskId },
    signal,
  });
  if (!isRecord(reply)) throw new Error("重试响应格式异常");
}

export async function deleteCloudTask(
  taskId: string,
  deleteFile: boolean,
  signal?: AbortSignal,
): Promise<void> {
  const reply = await api<unknown>("/api/cloud-add/delete", {
    method: "POST",
    json: { taskId, deleteFile },
    signal,
  });
  if (!isRecord(reply)) throw new Error("删除响应格式异常");
}

export async function clearFinishedCloudTasks(signal?: AbortSignal) {
  const reply = await api<unknown>("/api/cloud-add/clear-finished", {
    method: "POST",
    json: {},
    signal,
  });
  return decodeClearFinishedReply(reply);
}

export async function loadCloudFolders(
  parentId: string,
  signal?: AbortSignal,
): Promise<FolderNode[]> {
  return decodeFolderList(
    await api<unknown>(`/api/files?parentId=${encodeURIComponent(parentId)}`, {
      signal,
    }),
  );
}

export function readCloudQuota(signal?: AbortSignal) {
  return api<unknown>("/api/user", { signal });
}
