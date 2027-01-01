import {
  isRecord,
  parseFileItem,
  toNumber,
  type FileItem,
} from "../files/model";

export interface TrashItem extends FileItem {
  leftTime: number;
}

export interface TrashList {
  list: TrashItem[];
  total: number;
}

type TrashField = string | number | boolean | object | null | undefined;

function normalizeKey(key: string): string {
  return key.toLowerCase().replace(/[_-]/g, "");
}

/** Read a field by canonical aliases, then case/underscore-insensitively. */
function lookup(
  record: Record<string, unknown>,
  keys: readonly string[],
): TrashField {
  for (const key of keys) {
    const value = record[key] as TrashField;
    if (value !== undefined && value !== null && value !== "") return value;
  }
  const wanted = new Set(keys.map(normalizeKey));
  for (const [key, rawValue] of Object.entries(record)) {
    const value = rawValue as TrashField;
    if (value === undefined || value === null || value === "") continue;
    if (wanted.has(normalizeKey(key))) return value;
  }
  return undefined;
}

function stringifyId(value: TrashField): TrashField {
  if (typeof value === "number" && Number.isFinite(value)) return String(value);
  return value;
}

/**
 * Map upstream trash item aliases (id/name/type/size and case variants) onto
 * the legacy `fileId/fileName/resType/fileSize/utime/ctime` fields that
 * `parseFileItem` already understands, so one odd field name cannot reject a
 * whole page of otherwise valid items.
 */
function canonicalItem(raw: Record<string, unknown>): Record<string, unknown> {
  const fileId = stringifyId(lookup(raw, ["fileId", "file_id", "id"]));
  const fileName = lookup(raw, ["fileName", "file_name", "name"]);
  const resType = lookup(raw, ["resType", "res_type", "type"]);
  const fileSize = lookup(raw, ["fileSize", "file_size", "size"]);
  const parentId = stringifyId(lookup(raw, ["parentId", "parent_id"]));
  const utime = lookup(raw, ["utime", "updateTime", "update_time", "mtime"]);
  const ctime = lookup(raw, ["ctime", "createTime", "create_time"]);
  return {
    ...raw,
    fileId: fileId === undefined ? raw.fileId : fileId,
    fileName: fileName === undefined ? raw.fileName : fileName,
    resType: resType === undefined ? raw.resType : resType,
    fileSize: fileSize === undefined ? raw.fileSize : fileSize,
    parentId: parentId === undefined ? raw.parentId : parentId,
    utime: utime === undefined ? raw.utime : utime,
    ctime: ctime === undefined ? raw.ctime : ctime,
  };
}

export function parseTrashItem(raw: unknown): TrashItem | null {
  if (!isRecord(raw)) return null;
  const base = parseFileItem(canonicalItem(raw));
  if (!base) return null;
  const left = toNumber(
    lookup(raw, [
      "leftTime",
      "left_time",
      "lefttime",
      "remainTime",
      "remain_time",
    ]),
  );
  return {
    ...base,
    leftTime: left !== undefined && left >= 0 ? left : 0,
  };
}

interface TrashResponse {
  list: TrashField[];
  total: TrashField;
}

function extractTrashResponse(payload: unknown): TrashResponse {
  if (Array.isArray(payload)) return { list: payload, total: undefined };
  if (!isRecord(payload)) throw new Error("回收站数据格式异常");
  const total = (record: Record<string, unknown>) =>
    lookup(record, ["total", "totalCount", "total_count"]);
  for (const candidate of [payload, payload.data]) {
    if (!isRecord(candidate)) continue;
    const list = lookup(candidate, ["list"]);
    if (Array.isArray(list)) {
      const outerTotal = total(payload);
      return {
        list,
        total: outerTotal === undefined ? total(candidate) : outerTotal,
      };
    }
  }
  if (Array.isArray(payload.data)) {
    return { list: payload.data, total: total(payload) };
  }
  return {
    list: [],
    total:
      total(payload) ??
      (isRecord(payload.data) ? total(payload.data) : undefined),
  };
}

/**
 * Decode `/api/trash` lists tolerantly like the legacy page did: a missing,
 * null, empty or nested `data.list` response is an empty trash (normal empty
 * state), and one malformed item is skipped instead of failing the page. Real
 * HTTP/network/permission errors still propagate from the transport layer.
 */
export function parseTrashList(payload: unknown): TrashList {
  const response = extractTrashResponse(payload);
  const list: TrashItem[] = [];
  for (const raw of response.list) {
    const item = parseTrashItem(raw);
    if (item) list.push(item);
  }
  const total = toNumber(response.total);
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
