import {
  formatBytes,
  formatDate,
  isRecord,
  validateFileName,
  type ResType,
} from "../files/model";

export interface OrganizeFile {
  fileId: string;
  fileName: string;
  resType: ResType;
}

export type OrganizeState =
  "submitted" | "pending" | "running" | "completed" | "failed" | "unknown";

export type OrganizeOp = "rename" | "copy" | "detail" | "copy-status";

export interface OrganizeFileInfo {
  fileId?: string;
  fileName?: string;
  fileSize?: number;
  bizId?: string | number;
  parentId?: string;
  depth?: number;
  mineType?: string;
  fileType?: string;
  resType?: number;
  ext?: string;
  fullParentIds?: string;
  ctime?: number;
  utime?: number;
}

export interface OrganizeSizeInfo {
  size?: number;
  subDirCount?: number;
  subFileCount?: number;
}

export interface OrganizeVideoInfo {
  resolution?: { width?: number; height?: number };
  resolutionName?: string;
  duration?: number;
  videoCodec?: string;
  audioCodec?: string;
  frameRate?: number;
  bitRate?: number;
  videoType?: string;
  defaultResolution?: string;
  source?: string;
}

export interface OrganizeRow {
  fileId: string;
  state: OrganizeState;
  name?: string;
  taskId?: string;
  parentId?: string;
  sourceFileId?: string;
  error?: string;
  code?: string;
  fileInfo?: OrganizeFileInfo;
  sizeInfo?: OrganizeSizeInfo;
  videoResource?: { info: OrganizeVideoInfo }[];
}

export const ORGANIZE_STATE_LABELS: Readonly<Record<OrganizeState, string>> = {
  submitted: "已提交",
  pending: "等待中",
  running: "复制中",
  completed: "已完成",
  failed: "失败",
  unknown: "结果未确认",
};

export class OrganizeProtocolError extends Error {
  constructor() {
    super("整理响应格式异常");
  }
}

const STATES: readonly OrganizeState[] = [
  "submitted",
  "pending",
  "running",
  "completed",
  "failed",
  "unknown",
];

function optionalString(value: unknown): string | undefined {
  return typeof value === "string" ? value : undefined;
}

function optionalNumber(value: unknown): number | undefined {
  if (typeof value === "number" && Number.isFinite(value)) return value;
  if (typeof value === "string" && value.trim()) {
    const parsed = Number(value);
    if (Number.isFinite(parsed)) return parsed;
  }
  return undefined;
}

function primitiveProject(
  raw: unknown,
  keys: readonly string[],
): Record<string, string | number | boolean> {
  const result: Record<string, string | number | boolean> = {};
  if (!isRecord(raw)) return result;
  for (const key of keys) {
    const value = raw[key];
    if (
      typeof value === "string" ||
      typeof value === "number" ||
      typeof value === "boolean"
    ) {
      result[key] = value;
    }
  }
  return result;
}

function projectFileInfo(raw: unknown): OrganizeFileInfo | undefined {
  if (!isRecord(raw)) return undefined;
  const base = primitiveProject(raw, [
    "fileId",
    "fileName",
    "bizId",
    "parentId",
    "mineType",
    "fileType",
    "ext",
    "fullParentIds",
  ]);
  const info: OrganizeFileInfo = {};
  if (typeof base.fileId === "string") info.fileId = base.fileId;
  if (typeof base.fileName === "string") info.fileName = base.fileName;
  if (typeof base.bizId === "string" || typeof base.bizId === "number")
    info.bizId = base.bizId;
  if (typeof base.parentId === "string") info.parentId = base.parentId;
  if (typeof base.mineType === "string") info.mineType = base.mineType;
  if (typeof base.fileType === "string") info.fileType = base.fileType;
  if (typeof base.ext === "string") info.ext = base.ext;
  if (typeof base.fullParentIds === "string")
    info.fullParentIds = base.fullParentIds;
  const fileSize = optionalNumber(raw.fileSize);
  if (fileSize !== undefined) info.fileSize = fileSize;
  const depth = optionalNumber(raw.depth);
  if (depth !== undefined) info.depth = depth;
  const resType = optionalNumber(raw.resType);
  if (resType !== undefined) info.resType = resType;
  const ctime = optionalNumber(raw.ctime);
  if (ctime !== undefined) info.ctime = ctime;
  const utime = optionalNumber(raw.utime);
  if (utime !== undefined) info.utime = utime;
  return info;
}

function projectSizeInfo(raw: unknown): OrganizeSizeInfo | undefined {
  if (!isRecord(raw)) return undefined;
  const info: OrganizeSizeInfo = {};
  const size = optionalNumber(raw.size);
  if (size !== undefined) info.size = size;
  const subDirCount = optionalNumber(raw.subDirCount);
  if (subDirCount !== undefined) info.subDirCount = subDirCount;
  const subFileCount = optionalNumber(raw.subFileCount);
  if (subFileCount !== undefined) info.subFileCount = subFileCount;
  return info;
}

function projectVideos(
  raw: unknown,
): { info: OrganizeVideoInfo }[] | undefined {
  if (!Array.isArray(raw)) return undefined;
  const rows: { info: OrganizeVideoInfo }[] = [];
  for (const variant of raw.slice(0, 32)) {
    if (!isRecord(variant) || !isRecord(variant.info)) continue;
    const source = variant.info;
    const info: OrganizeVideoInfo = {};
    const primitive = primitiveProject(source, [
      "resolutionName",
      "videoCodec",
      "audioCodec",
      "videoType",
      "defaultResolution",
      "source",
    ]);
    if (typeof primitive.resolutionName === "string")
      info.resolutionName = primitive.resolutionName;
    if (typeof primitive.videoCodec === "string")
      info.videoCodec = primitive.videoCodec;
    if (typeof primitive.audioCodec === "string")
      info.audioCodec = primitive.audioCodec;
    if (typeof primitive.videoType === "string")
      info.videoType = primitive.videoType;
    if (typeof primitive.defaultResolution === "string")
      info.defaultResolution = primitive.defaultResolution;
    if (typeof primitive.source === "string") info.source = primitive.source;
    const duration = optionalNumber(source.duration);
    if (duration !== undefined) info.duration = duration;
    const frameRate = optionalNumber(source.frameRate);
    if (frameRate !== undefined) info.frameRate = frameRate;
    const bitRate = optionalNumber(source.bitRate);
    if (bitRate !== undefined) info.bitRate = bitRate;
    if (isRecord(source.resolution)) {
      const width = optionalNumber(source.resolution.width);
      const height = optionalNumber(source.resolution.height);
      info.resolution = {};
      if (width !== undefined) info.resolution.width = width;
      if (height !== undefined) info.resolution.height = height;
    }
    rows.push({ info });
  }
  return rows;
}

function parseRow(raw: unknown): OrganizeRow {
  if (!isRecord(raw)) throw new OrganizeProtocolError();
  const rawState = raw.state;
  if (
    typeof rawState !== "string" ||
    !STATES.includes(rawState as OrganizeState)
  )
    throw new OrganizeProtocolError();
  const state = rawState as OrganizeState;
  const fileId = optionalString(raw.fileId) ?? "";
  const row: OrganizeRow = { fileId, state };
  const name = optionalString(raw.name);
  if (name !== undefined) row.name = name;
  const taskId = optionalString(raw.taskId) ?? optionalString(raw.task_id);
  if (taskId) row.taskId = taskId;
  const parentId = optionalString(raw.parentId);
  if (parentId !== undefined) row.parentId = parentId;
  const sourceFileId = optionalString(raw.sourceFileId);
  if (sourceFileId) row.sourceFileId = sourceFileId;
  const error = optionalString(raw.error);
  if (error) row.error = error;
  const code = optionalString(raw.code);
  if (code) row.code = code;
  const fileInfo = projectFileInfo(raw.fileInfo);
  if (fileInfo) row.fileInfo = fileInfo;
  const sizeInfo = projectSizeInfo(raw.sizeInfo);
  if (sizeInfo) row.sizeInfo = sizeInfo;
  const videoResource = projectVideos(raw.videoResource);
  if (videoResource) row.videoResource = videoResource;
  if (!row.fileId && row.taskId) row.fileId = row.taskId;
  return row;
}

export interface OrganizeResponse {
  results: OrganizeRow[];
  success: boolean;
}

export function parseOrganizeResponse(payload: unknown): OrganizeResponse {
  if (
    !isRecord(payload) ||
    !Array.isArray(payload.results) ||
    payload.results.length === 0
  )
    throw new OrganizeProtocolError();
  const results = payload.results.map(parseRow);
  const success =
    typeof payload.success === "boolean"
      ? payload.success
      : results.every((row) => !row.error);
  return { results, success };
}

export function pendingCopy(row: OrganizeRow): boolean {
  return Boolean(
    row.taskId && row.state !== "completed" && row.state !== "failed",
  );
}

export interface RenameInput {
  items?: { fileId: string; newName: string }[];
  error?: string;
}

export function prepareRenameItems(
  files: readonly OrganizeFile[],
  names: readonly string[],
): RenameInput {
  const items: { fileId: string; newName: string }[] = [];
  for (let index = 0; index < files.length; index += 1) {
    const file = files[index];
    const name = names[index];
    if (!file) continue;
    if (name === undefined || name === file.fileName) continue;
    const invalid = validateFileName(name);
    if (invalid) return { error: invalid };
    items.push({ fileId: file.fileId, newName: name });
  }
  if (items.length === 0) return { error: "请先修改名称" };
  return { items };
}

export function conflictsWithTarget(
  fileIds: readonly string[],
  target: { id: string; ancestors: readonly string[] },
): boolean {
  if (!target.id) return false;
  const ids = new Set(fileIds.map(String));
  return [target.id, ...target.ancestors].some((value) => ids.has(value));
}

export interface DetailField {
  label: string;
  value: string;
}

function stringifyDetail(value: unknown): string | null {
  if (value === null || value === undefined || value === "") return null;
  if (
    typeof value === "string" ||
    typeof value === "number" ||
    typeof value === "boolean"
  )
    return String(value);
  return null;
}

export function formatOrganizeDetail(row: OrganizeRow): DetailField[] {
  const fields: DetailField[] = [];
  const push = (label: string, value: unknown) => {
    const text = stringifyDetail(value);
    if (text !== null) fields.push({ label, value: text });
  };
  const info = row.fileInfo;
  if (!info) return fields;
  push("名称", info.fileName);
  push("文件 ID", info.fileId);
  let typeLabel: string | undefined;
  if (info.resType === 2) typeLabel = "文件夹";
  else if (info.resType === 1) typeLabel = "文件";
  push("类型", typeLabel);
  const size = info.resType === 2 ? row.sizeInfo?.size : info.fileSize;
  push(
    "大小",
    size === null || size === undefined
      ? "未提供"
      : `${formatBytes(size)}（${size} 字节）`,
  );
  push("子目录数", row.sizeInfo?.subDirCount);
  push("子文件数", row.sizeInfo?.subFileCount);
  push("创建时间", info.ctime ? formatDate(info.ctime) : undefined);
  push("更新时间", info.utime ? formatDate(info.utime) : undefined);
  push("父目录 ID", info.parentId === "" ? "根目录" : info.parentId);
  push("层级", info.depth);
  push("父目录链", info.fullParentIds);
  push("扩展名", info.ext);
  push("媒体类型", info.mineType);
  push("文件分类", info.fileType);
  push("业务 ID", info.bizId);
  for (const variant of row.videoResource ?? []) {
    const video = variant.info;
    push(
      "分辨率",
      video.resolution?.width && video.resolution?.height
        ? `${video.resolution.width} × ${video.resolution.height}`
        : video.resolutionName,
    );
    push("时长（秒）", video.duration);
    push("视频编码", video.videoCodec);
    push("音频编码", video.audioCodec);
    push("帧率", video.frameRate);
    push("比特率（bit/s）", video.bitRate);
  }
  return fields;
}
