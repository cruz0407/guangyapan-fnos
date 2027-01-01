import { collection, validRows } from "../../api/collection";
import { hasControlChars, isRecord } from "../files/model";

export interface ShareItem {
  id: string;
  name: string;
  isDir: boolean;
  size: number;
}

export interface ShareListPage {
  items: ShareItem[];
  page: number;
  hasMore: boolean;
}

export interface ShareCreateResult {
  title: string;
  shareUrl: string;
  code?: string;
}

export interface ShareSaveReceipt {
  taskId: string;
  state: "SUBMITTED";
  count: number;
}

export type ShareTaskState = "PENDING" | "RUNNING" | "COMPLETED";

export interface ShareTaskStatus {
  taskId: string;
  state: ShareTaskState;
}

export interface ShareCreateForm {
  title: string;
  shareType: 0 | 1 | 2;
  code: string;
  validitySeconds: string;
  guestDownload: boolean;
}

export interface ShareRef {
  share_url: string;
  code?: string;
}

export function validateShareIds(ids: readonly string[]): string | null {
  const seen = new Set<string>();
  if (ids.length < 1 || ids.length > 100)
    return "请选择 1 至 100 个文件或文件夹";
  for (const id of ids) {
    if (typeof id !== "string" || !id.trim() || id.length > 40)
      return "分享文件选择无效";
    if (seen.has(id)) return "分享文件选择无效";
    seen.add(id);
  }
  return null;
}

export function buildCreateBody(
  ids: readonly string[],
  form: ShareCreateForm,
): { body?: Record<string, unknown>; error?: string } {
  const idsError = validateShareIds(ids);
  if (idsError) return { error: idsError };
  const validity = Number(form.validitySeconds);
  if (!Number.isInteger(validity) || validity < 0 || validity > 31_536_000)
    return { error: "有效期须为 0 至 31536000 的整数。" };
  const title = form.title.trim();
  if (title) {
    if (title.length > 255 || hasControlChars(title))
      return { error: "分享标题长度需为 1–255 个字符" };
  }
  const body: Record<string, unknown> = {
    remote_ids: ids.slice(),
    share_type: form.shareType,
    download_type: form.guestDownload ? 0 : 1,
    validity_seconds: validity,
  };
  if (title) body.title = title;
  if (form.shareType === 2) {
    const code = form.code;
    if (!/^[a-zA-Z0-9]{4}$/.test(code))
      return { error: "自定义提取码应为 4 位英文字母或数字。" };
    body.code = code;
  }
  return { body };
}

export function buildRefBody(
  shareUrl: string,
  code: string,
): { ref?: ShareRef; error?: string } {
  const url = shareUrl.trim();
  if (!url) return { error: "请粘贴光鸭分享链接。" };
  if (url.length > 2048) return { error: "分享链接过长" };
  const ref: ShareRef = { share_url: url };
  const trimmedCode = code.trim();
  if (trimmedCode) {
    if (trimmedCode.length > 64) return { error: "提取码过长" };
    ref.code = trimmedCode;
  }
  return { ref };
}

export function buildListRequest(
  ref: ShareRef,
  keyword: string,
  page: number,
): {
  action: "roots" | "search";
  body: Record<string, unknown>;
  error?: string;
} {
  const trimmed = keyword.trim();
  if (!trimmed) return { action: "roots", body: { ...ref } };
  if (trimmed.length > 512)
    return { action: "search", body: {}, error: "搜索关键词过长" };
  return {
    action: "search",
    body: {
      ...ref,
      keyword: trimmed,
      page: Math.max(0, Math.floor(page)),
      page_size: 100,
    },
  };
}

export function buildSaveBody(
  ref: ShareRef,
  remoteIds: readonly string[],
  targetParentId: string,
): { body?: Record<string, unknown>; error?: string } {
  const idsError = validateShareIds(remoteIds);
  if (idsError) return { error: idsError };
  if (targetParentId.includes("*")) return { error: "目标目录无效" };
  return {
    body: {
      ...ref,
      remote_ids: remoteIds.slice(),
      target_parent_id: targetParentId,
    },
  };
}

export function shareInfoText(result: ShareCreateResult): string {
  return `${result.title}\n${result.shareUrl}${
    result.code ? `\n提取码：${result.code}` : ""
  }`;
}

export function parseCreateResult(payload: unknown): ShareCreateResult {
  if (!isRecord(payload)) throw new Error("分享响应格式异常");
  if (
    typeof payload.title !== "string" ||
    typeof payload.shareUrl !== "string" ||
    !payload.shareUrl
  )
    throw new Error("分享响应格式异常");
  const result: ShareCreateResult = {
    title: payload.title,
    shareUrl: payload.shareUrl,
  };
  if (payload.code !== undefined) {
    if (typeof payload.code !== "string") throw new Error("分享响应格式异常");
    if (payload.code) result.code = payload.code;
  }
  return result;
}

export function parseShareItems(value: unknown): ShareListPage {
  const { rows, fields: payload } = collection(
    value,
    ["items", "list"],
    "分享内容响应格式异常",
  );
  const items = validRows(
    rows,
    (raw) => {
      if (
        !isRecord(raw) ||
        typeof raw.id !== "string" ||
        !raw.id ||
        raw.id.length > 40 ||
        hasControlChars(raw.id) ||
        typeof raw.name !== "string"
      )
        return null;
      const isDir = raw.type === "directory" || raw.resType === 2;
      const rawSize = raw.size ?? raw.fileSize ?? 0;
      const size =
        typeof rawSize === "number" && Number.isFinite(rawSize) ? rawSize : 0;
      return { id: raw.id, name: raw.name, isDir, size };
    },
    "分享内容响应格式异常",
  );
  const pageRaw = payload.page;
  const page =
    typeof pageRaw === "number" && Number.isFinite(pageRaw) && pageRaw >= 0
      ? Math.floor(pageRaw)
      : 0;
  const moreRaw = payload.has_more ?? payload.hasMore;
  let hasMore = false;
  if (typeof moreRaw === "boolean") hasMore = moreRaw;
  else if (moreRaw === 1 || moreRaw === "true") hasMore = true;
  return { items, page, hasMore };
}

export function parseSaveReceipt(payload: unknown): ShareSaveReceipt {
  if (!isRecord(payload)) throw new Error("转存提交响应异常");
  if (typeof payload.task_id !== "string" || !payload.task_id.trim())
    throw new Error("转存提交响应异常");
  if (payload.state !== "SUBMITTED") throw new Error("转存提交响应异常");
  const count =
    typeof payload.count === "number" && Number.isFinite(payload.count)
      ? payload.count
      : 0;
  return { taskId: payload.task_id, state: "SUBMITTED", count };
}

export function parseTaskStatus(payload: unknown): ShareTaskStatus {
  if (!isRecord(payload)) throw new Error("转存状态响应异常");
  if (typeof payload.task_id !== "string" || !payload.task_id.trim())
    throw new Error("转存状态响应异常");
  const state = payload.state;
  if (state !== "PENDING" && state !== "RUNNING" && state !== "COMPLETED")
    throw new Error("转存状态响应异常");
  return { taskId: payload.task_id, state };
}

export function mergeShareItems(
  existing: readonly ShareItem[],
  incoming: readonly ShareItem[],
): ShareItem[] {
  const seen = new Set(existing.map((item) => item.id));
  const result = existing.slice();
  for (const item of incoming) {
    if (!seen.has(item.id)) {
      seen.add(item.id);
      result.push(item);
    }
  }
  return result;
}
