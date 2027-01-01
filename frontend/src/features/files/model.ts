import { collection, validRows } from "../../api/collection";
// Pure file-domain helpers: strict response decoding, filtering, paging and
// name validation. No DOM or network access here so every rule is unit-testable.

export type ResType = 1 | 2;

export interface FileItem {
  fileId: string;
  fileName: string;
  resType: ResType;
  fileSize: number;
  parentId: string;
  utime: number;
  ctime: number;
}

export interface FileListPage {
  list: FileItem[];
  total: number;
}

export interface SearchPage {
  keyword: string;
  items: FileItem[];
  page: number;
  pageSize: number;
  total: number | null;
  hasMore: boolean;
}

export const FILE_SEARCH_TYPE_LABELS: Readonly<Record<string, string>> = {
  "1": "图片",
  "2": "视频",
  "3": "音频",
  "4": "文档",
  "5": "压缩包",
  "6": "字幕",
  "7": "字体",
  "8": "安装包",
  "9": "种子",
  "10": "代码",
  "11": "其他",
};

export const VIDEO_EXTS = [
  "mp4",
  "mkv",
  "avi",
  "mov",
  "wmv",
  "flv",
  "webm",
  "ts",
  "m4v",
  "rmvb",
  "iso",
] as const;
export const IMG_EXTS = [
  "jpg",
  "jpeg",
  "png",
  "gif",
  "bmp",
  "webp",
  "svg",
  "heic",
] as const;
export const DOC_EXTS = [
  "pdf",
  "doc",
  "docx",
  "xls",
  "xlsx",
  "ppt",
  "pptx",
  "txt",
  "md",
  "epub",
] as const;
export const AUDIO_EXTS = [
  "mp3",
  "flac",
  "wav",
  "aac",
  "ogg",
  "m4a",
  "wma",
  "ape",
] as const;
export const INSTALL_EXTS = [
  "fpk",
  "apk",
  "exe",
  "msi",
  "dmg",
  "pkg",
  "deb",
  "rpm",
  "zip",
  "rar",
  "7z",
  "tar",
  "gz",
] as const;

export type FileCategory =
  "all" | "recent" | "video" | "img" | "doc" | "audio" | "installer";

export const FILE_CATEGORIES: readonly {
  id: FileCategory;
  label: string;
}[] = [
  { id: "all", label: "全部" },
  { id: "recent", label: "最近" },
  { id: "video", label: "视频" },
  { id: "img", label: "图片" },
  { id: "doc", label: "文档" },
  { id: "audio", label: "音频" },
  { id: "installer", label: "安装包" },
];

export const CATEGORY_LABELS: Readonly<Record<FileCategory, string>> = {
  all: "全部",
  recent: "最近",
  video: "视频",
  img: "图片",
  doc: "文档",
  audio: "音频",
  installer: "安装包",
};

export function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

export function hasControlChars(value: string, includeSpace = false): boolean {
  const limit = includeSpace ? 0x20 : 0x1f;
  for (let index = 0; index < value.length; index += 1) {
    const code = value.charCodeAt(index);
    if (code <= limit || code === 0x7f) return true;
  }
  return false;
}

function truthyFlag(value: unknown): boolean {
  if (typeof value === "boolean") return value;
  if (value === 1 || value === "true") return true;
  return false;
}

export function toNumber(value: unknown): number | undefined {
  if (typeof value === "number")
    return Number.isFinite(value) ? value : undefined;
  if (typeof value === "string") {
    const trimmed = value.trim();
    if (!trimmed) return undefined;
    const parsed = Number(trimmed);
    return Number.isFinite(parsed) ? parsed : undefined;
  }
  return undefined;
}

function toId(value: unknown): string {
  if (typeof value === "string") {
    const trimmed = value.trim();
    if (trimmed && trimmed.length <= 512 && !hasControlChars(trimmed))
      return trimmed;
    return "";
  }
  if (typeof value === "number" && Number.isSafeInteger(value))
    return String(value);
  return "";
}

function toResType(value: unknown): ResType {
  if (
    value === 2 ||
    value === "2" ||
    value === "directory" ||
    value === "dir" ||
    value === "folder"
  )
    return 2;
  return 1;
}

function toSize(value: unknown): number {
  const parsed = toNumber(value);
  if (parsed === undefined || parsed < 0) return 0;
  return Math.floor(parsed);
}

function toTime(value: unknown): number {
  const parsed = toNumber(value);
  if (parsed === undefined || parsed < 0) return 0;
  return parsed;
}

/** Decode one file-like object. Returns null when it is not renderable. */
export function parseFileItem(
  raw: unknown,
  fallbackParent = "",
): FileItem | null {
  if (!isRecord(raw)) return null;
  const fileId = toId(raw.fileId ?? raw.file_id ?? raw.id);
  if (!fileId) return null;
  const rawName = raw.fileName ?? raw.file_name ?? raw.name;
  if (typeof rawName !== "string" || rawName.length === 0) return null;
  const parent = toId(raw.parentId ?? raw.parent_id);
  return {
    fileId,
    fileName: rawName,
    resType: toResType(raw.resType ?? raw.res_type ?? raw.type),
    fileSize: toSize(raw.fileSize ?? raw.file_size ?? raw.size),
    parentId: parent || fallbackParent,
    utime: toTime(raw.utime ?? raw.updateTime ?? raw.update_time),
    ctime: toTime(raw.ctime ?? raw.createTime ?? raw.create_time),
  };
}

export function parseFileList(payload: unknown): FileListPage {
  const { rows, fields } = collection(
    payload,
    ["list", "items", "records"],
    "目录数据格式异常",
  );
  const list = validRows(rows, parseFileItem, "目录数据格式异常");
  const total = toNumber(fields.total ?? fields.totalCount);
  return {
    list,
    total: total !== undefined && total >= 0 ? Math.floor(total) : list.length,
  };
}

export interface SearchRequest {
  keyword: string;
  page: number;
  pageSize: number;
}

export function parseSearchPage(
  value: unknown,
  request: SearchRequest,
): SearchPage {
  const { rows, fields: payload } = collection(
    value,
    ["items", "list", "records"],
    "搜索数据格式异常",
  );
  const items = validRows(rows, parseFileItem, "搜索数据格式异常");
  const page = toNumber(payload.page);
  const pageSize = toNumber(payload.page_size ?? payload.pageSize);
  const rawTotal = payload.total;
  let total: number | null = null;
  if (rawTotal !== null && rawTotal !== undefined) {
    const parsed = toNumber(rawTotal);
    if (parsed === undefined || parsed < 0) throw new Error("搜索数据格式异常");
    total = Math.floor(parsed);
  }
  const rawMore = payload.has_more ?? payload.hasMore;
  const hasMore = truthyFlag(rawMore);
  const keyword =
    typeof payload.keyword === "string" && payload.keyword
      ? payload.keyword
      : request.keyword;
  return {
    keyword,
    items,
    page: page === undefined ? request.page : Math.max(0, Math.floor(page)),
    pageSize:
      pageSize === undefined
        ? request.pageSize
        : Math.max(1, Math.min(100, Math.floor(pageSize))),
    total,
    hasMore,
  };
}

export function mergeSearchItems(
  existing: readonly FileItem[],
  incoming: readonly FileItem[],
): FileItem[] {
  const seen = new Set(existing.map((item) => item.fileId));
  const merged = existing.slice();
  for (const item of incoming) {
    if (!seen.has(item.fileId)) {
      seen.add(item.fileId);
      merged.push(item);
    }
  }
  return merged;
}

export function fileExt(fileName: string): string {
  const dot = fileName.lastIndexOf(".");
  if (dot <= 0 || dot === fileName.length - 1) return "";
  return fileName.slice(dot + 1).toLowerCase();
}

export function isVideoFile(fileName: string): boolean {
  return (VIDEO_EXTS as readonly string[]).includes(fileExt(fileName));
}

export function matchesCategory(
  item: FileItem,
  category: FileCategory,
): boolean {
  if (category === "all" || category === "recent") return true;
  if (item.resType === 2) return false;
  const ext = fileExt(item.fileName);
  switch (category) {
    case "video":
      return (VIDEO_EXTS as readonly string[]).includes(ext);
    case "img":
      return (IMG_EXTS as readonly string[]).includes(ext);
    case "doc":
      return (DOC_EXTS as readonly string[]).includes(ext);
    case "audio":
      return (AUDIO_EXTS as readonly string[]).includes(ext);
    case "installer":
      return (INSTALL_EXTS as readonly string[]).includes(ext);
  }
}

export function filterFiles(
  files: readonly FileItem[],
  category: FileCategory,
  localQuery = "",
): FileItem[] {
  let filtered = files.filter((item) => matchesCategory(item, category));
  if (category === "recent") {
    filtered = filtered
      .slice()
      .sort((a, b) => (b.utime || b.ctime || 0) - (a.utime || a.ctime || 0));
  }
  const query = localQuery.trim().toLowerCase();
  if (query) {
    filtered = filtered.filter((item) =>
      item.fileName.toLowerCase().includes(query),
    );
  }
  return filtered;
}

export function clampPageSize(value: unknown): number {
  const parsed =
    typeof value === "string" ? parseInt(value, 10) : toNumber(value);
  if (parsed === undefined || !Number.isFinite(parsed) || parsed < 0) return 20;
  const integer = Math.floor(parsed);
  return integer > 5000 ? 5000 : integer;
}

export function totalPages(count: number, pageSize: number): number {
  if (!pageSize || pageSize <= 0) return 1;
  return Math.max(1, Math.ceil(count / pageSize));
}

export interface Pagination<T> {
  pageFiles: T[];
  page: number;
  pageCount: number;
  startIdx: number;
  endIdx: number;
  all: boolean;
}

export function paginate<T>(
  items: readonly T[],
  requestedPage: number,
  pageSize: number,
): Pagination<T> {
  const pageCount = totalPages(items.length, pageSize);
  const requested = Number.isFinite(requestedPage)
    ? Math.floor(requestedPage)
    : 1;
  const page = Math.min(Math.max(1, requested), pageCount);
  if (!pageSize || pageSize <= 0) {
    return {
      pageFiles: items.slice(),
      page: 1,
      pageCount: 1,
      startIdx: items.length ? 1 : 0,
      endIdx: items.length,
      all: true,
    };
  }
  const start = (page - 1) * pageSize;
  const end = Math.min(items.length, start + pageSize);
  return {
    pageFiles: items.slice(start, end),
    page,
    pageCount,
    startIdx: items.length ? start + 1 : 0,
    endIdx: end,
    all: false,
  };
}

export function pageWindow(
  page: number,
  pageCount: number,
  size = 5,
): number[] {
  const safePage = Math.min(Math.max(1, page), Math.max(1, pageCount));
  let start = Math.max(1, safePage - Math.floor(size / 2));
  const end = Math.min(Math.max(1, pageCount), start + size - 1);
  start = Math.max(1, end - size + 1);
  const pages: number[] = [];
  for (let p = start; p <= end; p += 1) pages.push(p);
  return pages;
}

export function removeFilesById(
  files: readonly FileItem[],
  ids: Iterable<string>,
): FileItem[] {
  const removed = new Set(Array.from(ids, String));
  return files.filter((item) => !removed.has(item.fileId));
}

export interface CapacityInfo {
  loggedIn: boolean;
  used: number | null;
  total: number | null;
  vipStatus: number | null;
  vipExpireTime: number | null;
}

export function parseCapacity(account: unknown): CapacityInfo {
  if (!isRecord(account))
    return {
      loggedIn: false,
      used: null,
      total: null,
      vipStatus: null,
      vipExpireTime: null,
    };
  const loggedIn = account.is_logged_in !== false;
  const assets = isRecord(account.assets) ? account.assets : null;
  const rights = isRecord(account.rights) ? account.rights : null;
  const space = rights && isRecord(rights.space) ? rights.space : null;
  let used: number | undefined;
  let total: number | undefined;
  if (assets) {
    used = toNumber(assets.usedSpaceSize);
    total = toNumber(assets.totalSpaceSize);
  } else if (space) {
    used = toNumber(space.used ?? space.usedSpace);
    total = toNumber(space.total ?? space.quota);
  }
  const vipStatus = assets ? toNumber(assets.vipStatus) : undefined;
  const vipExpireTime = assets ? toNumber(assets.vipExpireTime) : undefined;
  return {
    loggedIn,
    used: used !== undefined && used >= 0 ? used : null,
    total: total !== undefined && total > 0 ? total : null,
    vipStatus: vipStatus ?? null,
    vipExpireTime: vipExpireTime ?? null,
  };
}

export function vipLabel(
  status: number | null,
  expireTime: number | null,
): string {
  if (status !== 2) return "普通用户";
  if (!expireTime) return "会员已生效";
  const date = new Date(expireTime * 1000);
  if (Number.isNaN(date.getTime())) return "会员已生效";
  const month = String(date.getMonth() + 1).padStart(2, "0");
  const day = String(date.getDate()).padStart(2, "0");
  return `VIP (${date.getFullYear()}-${month}-${day})`;
}

export function formatBytes(bytes: number | string | null | undefined): string {
  const value = typeof bytes === "string" ? Number(bytes) : bytes;
  if (value === 0) return "0 B";
  if (
    value === null ||
    value === undefined ||
    !Number.isFinite(value) ||
    value < 0
  )
    return "--";
  const sizes = ["B", "KB", "MB", "GB", "TB", "PB"];
  const k = 1024;
  const index = Math.min(
    sizes.length - 1,
    Math.max(0, Math.floor(Math.log(value) / Math.log(k))),
  );
  return `${(value / Math.pow(k, index)).toFixed(2)} ${sizes[index] ?? "B"}`;
}

export function formatDate(ts: number | null | undefined): string {
  if (!ts) return "--";
  const date = new Date(ts * 1000);
  if (Number.isNaN(date.getTime())) return "--";
  return `${date.toLocaleDateString()} ${date.toLocaleTimeString([], {
    hour: "2-digit",
    minute: "2-digit",
  })}`;
}

export function splitDisplayName(
  fileName: string,
  resType: ResType,
): { stem: string; ext: string } {
  const dot = fileName.lastIndexOf(".");
  const split =
    resType !== 2 &&
    dot > 0 &&
    /^[a-z0-9]{1,8}$/i.test(fileName.slice(dot + 1));
  if (!split) return { stem: fileName, ext: "" };
  return { stem: fileName.slice(0, dot), ext: fileName.slice(dot) };
}

export function validateFileId(id: unknown): string | null {
  if (typeof id !== "string") return null;
  const trimmed = id.trim();
  if (!trimmed || trimmed.length > 256) return null;
  if (trimmed === "*" || trimmed === "[redacted]") return null;
  if (hasControlChars(trimmed, true)) return null;
  if (/[/\\?&#]/.test(trimmed)) return null;
  return trimmed;
}

export function normalizeIdList(ids: readonly string[]): string[] {
  const result: string[] = [];
  for (const raw of ids) {
    const id = validateFileId(raw);
    if (id && !result.includes(id)) result.push(id);
  }
  return result;
}

const FORBIDDEN_FOLDER_CHARS = '<>:"/|?*\\';
const RESERVED_NAMES =
  /^(?:CON|PRN|AUX|NUL|CONIN\$|CONOUT\$|COM[1-9¹²³]|LPT[1-9¹²³])$/i;

export function validateFolderName(raw: string): string | null {
  const name = raw.trim();
  if (!name) return "文件夹名称不能为空";
  if (Array.from(name).some((ch) => FORBIDDEN_FOLDER_CHARS.includes(ch)))
    return '文件夹名称不能包含字符: < > : " / \\ | ? *';
  if (hasControlChars(name)) return "文件夹名称不能包含控制字符";
  if (name.length > 255) return "文件夹名称过长";
  return null;
}

export function validateFileName(raw: string): string | null {
  const name = raw;
  const message =
    "名称应为 1–255 个字符，不能包含路径、Windows 禁用字符、保留名或以空格、点结尾";
  if (!name || !name.trim()) return message;
  if (name.length > 255) return message;
  if (name.endsWith(" ") || name.endsWith(".")) return message;
  if (/[/\\:*?"<>|]/.test(name)) return message;
  if (hasControlChars(name)) return message;
  const stem = (name.split(".")[0] ?? "").trimEnd().toUpperCase();
  if (RESERVED_NAMES.test(stem)) return message;
  return null;
}
