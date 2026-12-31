import { ApiError, api } from "../../api/transport";
import {
  clampPageSize,
  hasControlChars,
  isRecord,
  normalizeIdList,
  parseFileList,
  parseSearchPage,
  validateFileId,
  type FileListPage,
  type SearchPage,
} from "./model";

export interface CreateFolderResult {
  ok: boolean;
  id: string;
  message: string;
}

export interface TextPreviewSuccess {
  ok: true;
  name: string;
  bytes: number;
  content: string;
}

export interface TextPreviewFailure {
  ok: false;
  code: string;
  message: string;
}

export type TextPreviewItem = TextPreviewSuccess | TextPreviewFailure;

export interface TextPreviewResult {
  items: TextPreviewItem[];
}

export async function listFiles(
  parentId: string,
  signal?: AbortSignal,
): Promise<FileListPage> {
  const payload = await api<unknown>(
    `/api/files?parentId=${encodeURIComponent(parentId)}`,
    { signal },
  );
  return parseFileList(payload);
}

export interface SearchParams {
  keyword: string;
  fileTypes?: readonly number[];
  page: number;
  pageSize: number;
  signal?: AbortSignal;
}

export async function searchFiles(params: SearchParams): Promise<SearchPage> {
  const keyword = params.keyword.trim();
  if (!keyword) throw new Error("搜索关键词不能为空");
  const query = new URLSearchParams();
  query.set("keyword", keyword);
  query.set("page", String(Math.max(0, Math.floor(params.page))));
  query.set("pageSize", String(params.pageSize));
  if (params.fileTypes && params.fileTypes.length > 0) {
    const valid = params.fileTypes.filter(
      (kind) => Number.isInteger(kind) && kind >= 1 && kind <= 11,
    );
    if (valid.length > 0) query.set("fileTypes", valid.join(","));
  }
  const payload = await api<unknown>(`/api/files/search?${query.toString()}`, {
    signal: params.signal,
  });
  return parseSearchPage(payload, {
    keyword,
    page: params.page,
    pageSize: params.pageSize,
  });
}

export function deleteSucceeded(payload: unknown): boolean {
  if (!isRecord(payload)) return false;
  const code = payload.code;
  if (code !== undefined && code !== null && code !== 0 && code !== "0")
    return false;
  if (payload.status !== undefined && payload.status !== "success")
    return false;
  if (typeof payload.success === "boolean" && !payload.success) return false;
  return true;
}

export async function deleteFiles(
  ids: readonly string[],
  signal?: AbortSignal,
): Promise<void> {
  const clean = normalizeIdList(ids);
  if (clean.length === 0) throw new Error("请选择要删除的文件");
  let payload: unknown;
  try {
    payload = await api<unknown>("/api/delete-file", {
      method: "POST",
      json: { fileId: clean.length === 1 ? clean[0] : clean },
      signal,
    });
  } catch (error) {
    if (error instanceof ApiError && isRecord(error.payload)) {
      throw new Error(
        typeof error.payload.msg === "string" && error.payload.msg
          ? error.payload.msg
          : error.message,
      );
    }
    throw error;
  }
  if (!deleteSucceeded(payload)) {
    const message =
      isRecord(payload) && typeof payload.msg === "string" && payload.msg
        ? payload.msg
        : "删除失败";
    throw new Error(message);
  }
}

function extractFolderId(payload: unknown): string {
  if (!isRecord(payload)) return "";
  const direct = validateFileId(payload.fileId);
  if (direct) return direct;
  const data = payload.data;
  if (isRecord(data)) {
    const nested = validateFileId(data.fileId);
    if (nested) return nested;
    if (isRecord(data.data)) {
      const deeper = validateFileId(data.data.fileId);
      if (deeper) return deeper;
    }
  }
  return "";
}

export async function createFolder(
  name: string,
  parentId: string,
  signal?: AbortSignal,
): Promise<CreateFolderResult> {
  let payload: unknown;
  try {
    payload = await api<unknown>("/api/create-folder", {
      method: "POST",
      json: { name, parentId },
      signal,
    });
  } catch (error) {
    if (error instanceof ApiError && isRecord(error.payload)) {
      const message =
        (typeof error.payload.msg === "string" && error.payload.msg) ||
        (typeof error.payload.error === "string" && error.payload.error) ||
        error.message;
      return { ok: false, id: "", message };
    }
    throw error;
  }
  const record = isRecord(payload) ? payload : {};
  const ok =
    record.msg === "success" || record.code === 0 || record.code === "0";
  if (!ok) {
    const message =
      (typeof record.msg === "string" && record.msg) ||
      (typeof record.error === "string" && record.error) ||
      (record.code === 159 ? "同名文件夹已存在" : "创建失败");
    return { ok: false, id: "", message };
  }
  return { ok: true, id: extractFolderId(payload), message: "文件夹创建成功" };
}

export async function moveFiles(
  ids: readonly string[],
  targetParentId: string,
  signal?: AbortSignal,
): Promise<void> {
  const clean = normalizeIdList(ids);
  if (clean.length === 0) throw new Error("请选择要移动的文件");
  const payload = await api<unknown>("/api/files/move", {
    method: "POST",
    json: { fileIds: clean, targetParentId },
    signal,
  });
  if (!isRecord(payload) || payload.success !== true)
    throw new Error(
      isRecord(payload) && typeof payload.error === "string"
        ? payload.error
        : "移动失败",
    );
}

export async function getDownloadUrl(
  fileId: string,
  signal?: AbortSignal,
): Promise<string | null> {
  const id = validateFileId(fileId);
  if (!id) throw new Error("无效的文件 ID");
  const payload = await api<unknown>(
    `/api/download-url?fileId=${encodeURIComponent(id)}`,
    { signal },
  );
  if (!isRecord(payload)) return null;
  const url = payload.signedURL;
  if (typeof url !== "string" || !url.trim()) return null;
  return url;
}

function parsePreviewResult(raw: unknown): TextPreviewSuccess | null {
  if (!isRecord(raw)) return null;
  if (typeof raw.name !== "string" || typeof raw.content !== "string")
    return null;
  const bytes = raw.bytes;
  if (typeof bytes !== "number" || !Number.isFinite(bytes) || bytes < 0)
    return null;
  if (raw.content_trust !== undefined && raw.content_trust !== "untrusted")
    return null;
  return { ok: true, name: raw.name, bytes, content: raw.content };
}

export function normalizeTextPreview(
  payload: unknown,
  batch: boolean,
): TextPreviewResult {
  if (!batch) {
    const success = parsePreviewResult(payload);
    if (success) return { items: [success] };
    throw new Error("文本预览响应格式异常");
  }
  if (!isRecord(payload) || !Array.isArray(payload.items))
    throw new Error("文本预览响应格式异常");
  const items: TextPreviewItem[] = [];
  for (const raw of payload.items) {
    if (!isRecord(raw)) throw new Error("文本预览响应格式异常");
    if (raw.state === "SUCCEEDED" || raw.state === undefined) {
      const success = parsePreviewResult(raw.result);
      if (!success) throw new Error("文本预览响应格式异常");
      items.push(success);
    } else if (raw.state === "FAILED") {
      const code = typeof raw.code === "string" ? raw.code : "PREVIEW_FAILED";
      const message =
        typeof raw.message === "string" && raw.message
          ? raw.message
          : "读取失败";
      items.push({ ok: false, code, message });
    } else {
      throw new Error("文本预览响应格式异常");
    }
  }
  return { items };
}

export async function fetchTextPreview(
  selection: readonly string[],
  signal?: AbortSignal,
): Promise<TextPreviewResult> {
  const ids = selection.slice(0, 10);
  if (selection.length < 1 || selection.length > 10)
    throw new Error("每次请选择 1–10 个文件。");
  for (const id of ids) {
    if (
      typeof id !== "string" ||
      !id.trim() ||
      id.length > 40 ||
      hasControlChars(id) ||
      id.charCodeAt(0) === 0x20
    )
      throw new Error("每次请选择 1–10 个文件。");
  }
  const batch = ids.length > 1;
  const payload = await api<unknown>("/api/files/text", {
    method: "POST",
    json: batch ? { remote_ids: ids } : { remote_id: ids[0] },
    signal,
  });
  return normalizeTextPreview(payload, batch);
}

export async function getFilePageSize(signal?: AbortSignal): Promise<number> {
  const payload = await api<unknown>("/api/settings", { signal });
  if (!isRecord(payload)) throw new Error("设置数据格式异常");
  const raw = payload.file_page_size;
  if (raw === undefined || raw === null) return 20;
  if (typeof raw !== "number" && typeof raw !== "string")
    throw new Error("设置数据格式异常");
  return clampPageSize(raw);
}

export async function saveFilePageSize(
  size: number,
  signal?: AbortSignal,
): Promise<number> {
  const value = clampPageSize(size);
  const payload = await api<unknown>("/api/settings", {
    method: "POST",
    json: { file_page_size: value },
    signal,
  });
  if (!isRecord(payload) || payload.success !== true)
    throw new Error("保存每页显示条数失败");
  return clampPageSize(payload.file_page_size);
}
