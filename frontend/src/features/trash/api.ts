import { api } from "../../api/transport";
import { isRecord, normalizeIdList } from "../files/model";
import { parseTrashList, type TrashList } from "./model";

export async function listTrash(signal?: AbortSignal): Promise<TrashList> {
  const payload = await api<unknown>("/api/trash?page=0&pageSize=200", {
    signal,
  });
  return parseTrashList(payload);
}

function assertTrashSuccess(payload: unknown, fallback: string): void {
  if (!isRecord(payload) || payload.status !== "success")
    throw new Error(fallback);
}

export async function restoreTrash(
  ids: readonly string[],
  signal?: AbortSignal,
): Promise<void> {
  const clean = normalizeIdList(ids);
  if (clean.length === 0) throw new Error("请选择要还原的项目");
  const payload = await api<unknown>("/api/trash/restore", {
    method: "POST",
    json: { fileIds: clean },
    signal,
  });
  assertTrashSuccess(payload, "还原失败");
}

export async function deleteTrashForever(
  ids: readonly string[],
  signal?: AbortSignal,
): Promise<void> {
  const clean = normalizeIdList(ids);
  if (clean.length === 0) throw new Error("请选择要彻底删除的项目");
  const payload = await api<unknown>("/api/trash/delete", {
    method: "POST",
    json: { fileIds: clean },
    signal,
  });
  assertTrashSuccess(payload, "彻底删除失败");
}

export async function clearTrash(signal?: AbortSignal): Promise<void> {
  const payload = await api<unknown>("/api/trash/clear", {
    method: "POST",
    signal,
  });
  assertTrashSuccess(payload, "清空回收站失败");
}
