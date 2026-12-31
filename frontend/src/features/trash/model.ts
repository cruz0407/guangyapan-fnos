import { parseFileItem, toNumber, type FileItem } from "../files/model";

export interface TrashItem extends FileItem {
  leftTime: number;
}

export interface TrashList {
  list: TrashItem[];
  total: number;
}

export function parseTrashItem(raw: unknown): TrashItem | null {
  const base = parseFileItem(raw);
  if (!base || typeof raw !== "object" || raw === null) return null;
  const left = toNumber((raw as Record<string, unknown>).leftTime);
  return {
    ...base,
    leftTime: left !== undefined && left >= 0 ? left : 0,
  };
}

export function parseTrashList(payload: unknown): TrashList {
  if (typeof payload !== "object" || payload === null || Array.isArray(payload))
    throw new Error("回收站数据格式异常");
  const record = payload as Record<string, unknown>;
  if (!Array.isArray(record.list)) throw new Error("回收站数据格式异常");
  const list: TrashItem[] = [];
  for (const raw of record.list) {
    const item = parseTrashItem(raw);
    if (!item) throw new Error("回收站数据格式异常");
    list.push(item);
  }
  const total = toNumber(record.total);
  return {
    list,
    total: total !== undefined && total >= 0 ? Math.floor(total) : list.length,
  };
}

export function filterTrash(
  items: readonly TrashItem[],
  query: string,
): TrashItem[] {
  const needle = query.trim().toLowerCase();
  if (!needle) return items.slice();
  return items.filter((item) => item.fileName.toLowerCase().includes(needle));
}

export function leftDaysText(leftTime: number): string {
  if (!leftTime) return "--";
  const days = Math.ceil(leftTime / 86400);
  return days > 0 ? `${days} 天` : "即将过期";
}

export function removeTrashItems(
  items: readonly TrashItem[],
  ids: Iterable<string>,
): TrashItem[] {
  const removed = new Set(Array.from(ids, String));
  return items.filter((item) => !removed.has(item.fileId));
}
