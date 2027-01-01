import {
  finiteNumber,
  formatBytes,
  recordOf,
  textValue,
} from "../transfers/format";

export interface UploadTaskError {
  file: string;
  error: string;
}

export interface UploadTask {
  id: string;
  taskType: "file" | "folder";
  name: string;
  fileName: string;
  source: string;
  status: string;
  percent: number;
  overallPercent: number;
  uploadedBytes: number;
  fileSize: number;
  totalBytes: number;
  finishedBytes: number;
  totalFiles: number;
  finishedFiles: number;
  skippedFiles: number;
  failedFiles: number;
  currentFile: string;
  currentFilePercent: number;
  speed: string;
  eta: string;
  stageText: string;
  isInstant: boolean;
  error: string;
  startTime: number;
  finishTime: number;
  errors: UploadTaskError[];
}

export const UPLOAD_ACTIVE_STATUSES = [
  "running",
  "pending",
  "scanning",
  "creating_tree",
  "uploading",
] as const;
export const UPLOAD_DONE_STATUSES = [
  "completed",
  "partially_failed",
  "failed",
  "cancelled",
] as const;

const TERMINAL_STATUSES = new Set([
  "completed",
  "partially_failed",
  "failed",
  "cancelled",
]);

export function isUploadTerminal(status: string): boolean {
  return TERMINAL_STATUSES.has(status);
}

function clampPercent(value: number): number {
  return Math.max(0, Math.min(100, Math.trunc(value)));
}

function parseTaskErrors(value: unknown): UploadTaskError[] {
  if (!Array.isArray(value)) return [];
  const errors: UploadTaskError[] = [];
  for (const item of value) {
    const record = recordOf(item);
    if (!record) continue;
    errors.push({
      file: textValue(record.file, ""),
      error: textValue(record.error, ""),
    });
  }
  return errors;
}

export function parseUploadTask(id: string, value: unknown): UploadTask {
  const record = recordOf(value);
  if (!record) throw new Error("上传任务格式异常");
  const taskType: "file" | "folder" =
    record.taskType === "folder" || record.type === "folder"
      ? "folder"
      : "file";
  const fileName = textValue(record.fileName, "");
  const rawName = textValue(record.name, "");
  const name =
    taskType === "folder"
      ? rawName || "未命名文件夹"
      : fileName || "未命名文件";
  const status = textValue(record.status, "");
  const errors = parseTaskErrors(record.errors);
  const percent = clampPercent(finiteNumber(record.percent, 0));
  const overallPercent = clampPercent(
    finiteNumber(record.overallPercent, percent),
  );
  return {
    id: textValue(record.id, id) || id,
    taskType,
    name,
    fileName: fileName || name,
    source: textValue(record.source, ""),
    status,
    percent,
    overallPercent,
    uploadedBytes: Math.max(0, finiteNumber(record.uploadedBytes, 0)),
    fileSize: Math.max(0, finiteNumber(record.fileSize, 0)),
    totalBytes: Math.max(0, finiteNumber(record.totalBytes, 0)),
    finishedBytes: Math.max(0, finiteNumber(record.finishedBytes, 0)),
    totalFiles: Math.max(0, finiteNumber(record.totalFiles, 0)),
    finishedFiles: Math.max(0, finiteNumber(record.finishedFiles, 0)),
    skippedFiles: Math.max(0, finiteNumber(record.skippedFiles, 0)),
    failedFiles: Math.max(0, finiteNumber(record.failedFiles, 0)),
    currentFile: textValue(record.currentFile, ""),
    currentFilePercent: clampPercent(
      finiteNumber(record.currentFilePercent, 0),
    ),
    speed: textValue(record.speed, ""),
    eta: textValue(record.eta, "--") || "--",
    stageText: textValue(record.stageText, ""),
    isInstant: record.isInstant === true,
    error: textValue(record.error, ""),
    startTime: Math.max(0, finiteNumber(record.startTime, 0)),
    finishTime: Math.max(0, finiteNumber(record.finishTime, 0)),
    errors,
  };
}

export function parseUploadTasks(payload: unknown): UploadTask[] {
  const record = recordOf(payload);
  if (!record) throw new Error("上传任务格式异常");
  const tasks: UploadTask[] = [];
  for (const [key, value] of Object.entries(record)) {
    if (recordOf(value)) tasks.push(parseUploadTask(key, value));
  }
  if (!tasks.length && Object.keys(record).length)
    throw new Error("上传任务格式异常");
  return tasks;
}

export interface UploadStatusView {
  id: string;
  taskType: "file" | "folder";
  status: string;
  stageText: string;
  error: string;
  percent: number;
  overallPercent: number;
  currentFile: string;
  currentFilePercent: number;
  totalFiles: number;
  finishedFiles: number;
  skippedFiles: number;
  failedFiles: number;
  totalBytes: number;
  finishedBytes: number;
  uploadedBytes: number;
  fileSize: number;
  speed: string;
  eta: string;
  isInstant: boolean;
}

/** Parses `/api/upload/status` and `/api/upload/folder/status` payloads. */
export function parseUploadStatus(payload: unknown): UploadStatusView {
  const record = recordOf(payload);
  if (!record || typeof record.status !== "string") {
    throw new Error("上传状态格式异常");
  }
  const isFolder =
    record.type === "folder" ||
    record.taskType === "folder" ||
    record.overallPercent !== undefined ||
    record.totalFiles !== undefined;
  const percent = clampPercent(finiteNumber(record.percent, 0));
  return {
    id: textValue(record.id, ""),
    taskType: isFolder ? "folder" : "file",
    status: record.status,
    stageText: textValue(record.stageText, ""),
    error: textValue(record.error, ""),
    percent,
    overallPercent: clampPercent(finiteNumber(record.overallPercent, percent)),
    currentFile: textValue(record.currentFile, ""),
    currentFilePercent: clampPercent(
      finiteNumber(record.currentFilePercent, 0),
    ),
    totalFiles: Math.max(0, finiteNumber(record.totalFiles, 0)),
    finishedFiles: Math.max(0, finiteNumber(record.finishedFiles, 0)),
    skippedFiles: Math.max(0, finiteNumber(record.skippedFiles, 0)),
    failedFiles: Math.max(0, finiteNumber(record.failedFiles, 0)),
    totalBytes: Math.max(0, finiteNumber(record.totalBytes, 0)),
    finishedBytes: Math.max(0, finiteNumber(record.finishedBytes, 0)),
    uploadedBytes: Math.max(0, finiteNumber(record.uploadedBytes, 0)),
    fileSize: Math.max(0, finiteNumber(record.fileSize, 0)),
    speed: textValue(record.speed, ""),
    eta: textValue(record.eta, "--") || "--",
    isInstant: record.isInstant === true,
  };
}

export function classifyUploadTasks(tasks: UploadTask[]): {
  active: UploadTask[];
  done: UploadTask[];
} {
  const active = tasks
    .filter((task) =>
      (UPLOAD_ACTIVE_STATUSES as readonly string[]).includes(task.status),
    )
    .sort((a, b) => a.startTime - b.startTime);
  const done = tasks
    .filter((task) =>
      (UPLOAD_DONE_STATUSES as readonly string[]).includes(task.status),
    )
    .sort(
      (a, b) =>
        (b.finishTime || b.startTime || 0) - (a.finishTime || a.startTime || 0),
    );
  return { active, done };
}

export type UploadBadge = "active" | "success" | "warning" | "danger" | "dim";

export interface UploadRowView {
  id: string;
  taskId: string;
  taskType: "file" | "folder";
  title: string;
  sourceBadge: string;
  statusKey: string;
  badge: UploadBadge;
  statusText: string;
  isRunning: boolean;
  isFolder: boolean;
  pct: number;
  pctLabel: string;
  pctWidth: number;
  showSpeed: boolean;
  speedText: string;
  showEta: boolean;
  etaText: string;
  currentFile: string;
  infoText: string;
  stageText: string;
  canCancel: boolean;
  showMetaPlaceholder: boolean;
}

export function uploadRowView(task: UploadTask): UploadRowView {
  const isFolder = task.taskType === "folder";
  const isDone = task.status === "completed";
  const isPartFailed = task.status === "partially_failed";
  const isFailed = task.status === "failed";
  const isCancelled = task.status === "cancelled";
  const isRunning = !isDone && !isPartFailed && !isFailed && !isCancelled;

  let badge: UploadBadge = "active";
  let statusText = "传输中";
  if (isDone) {
    badge = "success";
    statusText = "已完成";
  } else if (isPartFailed) {
    badge = "warning";
    statusText = "部分成功";
  } else if (isCancelled) {
    badge = "dim";
    statusText = "已取消";
  } else if (isFailed) {
    badge = "danger";
    statusText = "失败";
  } else if (task.status === "pending") {
    badge = "dim";
    statusText = "排队中";
  } else if (task.status === "scanning") {
    badge = "active";
    statusText = "扫描中";
  } else if (task.status === "creating_tree") {
    badge = "active";
    statusText = "创建目录中";
  }

  const statusKey = isDone
    ? "completed"
    : isPartFailed
      ? "partially_failed"
      : isFailed
        ? "failed"
        : isCancelled
          ? "cancelled"
          : task.status === "pending"
            ? "pending"
            : task.status === "scanning" || task.status === "creating_tree"
              ? task.status
              : "uploading";

  const rawPct = isFolder ? task.overallPercent : task.percent;
  let pct = rawPct;
  if (isDone) pct = 100;
  if (isFailed || isCancelled) pct = 0;
  const pctLabel = isFailed || isCancelled ? "—" : `${pct}%`;
  const pctWidth = Math.max(0, Math.min(100, Number(pct) || 0));

  const showSpeed = isRunning && Boolean(task.speed) && task.speed !== "0 KB/s";
  const showEta = isRunning && Boolean(task.eta) && task.eta !== "--";

  const stageText =
    isFailed || isCancelled
      ? localizeUploadStageText(task.stageText || task.error)
      : task.stageText;

  let infoText: string;
  if (isFolder) {
    infoText = `已同步: ${task.finishedFiles} / ${task.totalFiles} 文件 (${formatBytes(task.finishedBytes)} / ${formatBytes(task.totalBytes)})`;
    if (task.skippedFiles > 0) infoText += ` · 秒传跳过: ${task.skippedFiles}`;
    if (task.failedFiles > 0) infoText += ` · 失败: ${task.failedFiles}`;
  } else {
    infoText = `${formatBytes(task.uploadedBytes)} / ${formatBytes(task.fileSize)}`;
    if (stageText) infoText += ` · ${stageText}`;
  }

  return {
    id: task.id,
    taskId: task.id,
    taskType: task.taskType,
    title: isFolder
      ? task.name || "未命名文件夹"
      : task.fileName || "未命名文件",
    sourceBadge: isFolder
      ? task.source === "nas"
        ? "🖥️ NAS 磁盘"
        : "💻 本机电脑"
      : "文件",
    statusKey,
    badge,
    statusText,
    isRunning,
    isFolder,
    pct,
    pctLabel,
    pctWidth,
    showSpeed,
    speedText: task.speed,
    showEta,
    etaText: `剩余: ${task.eta}`,
    currentFile: isRunning && isFolder ? task.currentFile : "",
    infoText,
    stageText,
    canCancel: isRunning,
    showMetaPlaceholder: !showSpeed && !showEta,
  };
}

const STAGE_REPLACEMENTS: [RegExp, string][] = [
  [
    /Failed to get upload token[^\n]*/gi,
    "获取上传凭证失败，请检查网盘登录状态或稍后重试",
  ],
  [/Upload verification failed[^\n]*/gi, "云端文件校验未通过，请稍后重试"],
  [
    /uploaded file size does not match source/gi,
    "上传文件大小与源文件不一致，请重试",
  ],
  [/remote name conflict[^\n]*/gi, "目标目录已存在同名文件或目录"],
  [/physical transport not configured/gi, "当前环境不支持实体上传"],
  [
    /timed out polling upload completion[^\n]*/gi,
    "等待云端确认超时，请稍后重试",
  ],
  [
    /request rejected|token denied|verify failed/gi,
    "云端请求被拒绝，请稍后重试",
  ],
  [/HTTP \d+ Error calling cloud API/gi, "云服务暂时不可用，请稍后重试"],
  [/cloud request failed/gi, "云服务暂时不可用，请稍后重试"],
];

/** Mirrors the legacy `localizeUploadStageText` mapping. */
export function localizeUploadStageText(raw: unknown): string {
  let text = String(raw ?? "");
  for (const [pattern, replacement] of STAGE_REPLACEMENTS) {
    text = text.replace(pattern, replacement);
  }
  if (!/[\u4e00-\u9fff]/.test(text) && /[A-Za-z]/.test(text)) {
    return "上传失败，请稍后重试";
  }
  return text;
}

export const IGNORED_ENTRIES = new Set([
  "@eaDir",
  ".DS_Store",
  "Thumbs.db",
  "desktop.ini",
  ".git",
  ".svn",
  ".hg",
  "__MACOSX",
  ".upload_tmp_",
  ".stversions",
  ".debris",
]);

export function isIgnoredPathPart(name: string): boolean {
  if (!name) return true;
  if (IGNORED_ENTRIES.has(name)) return true;
  if (name.startsWith("._") || name.startsWith(".upload_tmp_")) return true;
  return false;
}

export interface BrowserFolderFile {
  relPath: string;
  dir: string;
  name: string;
  size: number;
  fileObj: File;
}

export interface BrowserFolderData {
  folderName: string;
  totalFiles: number;
  totalBytes: number;
  directories: string[];
  files: BrowserFolderFile[];
}

export function collectBrowserFolder(
  input: readonly File[],
): BrowserFolderData | null {
  const validFiles: BrowserFolderFile[] = [];
  const dirSet = new Set<string>();
  let totalBytes = 0;
  let rootFolderName = "";

  for (const fileObj of input) {
    const relPath = (fileObj.webkitRelativePath || fileObj.name)
      .split("\\")
      .join("/");
    const parts = relPath.split("/").filter(Boolean);
    if (parts.length === 0) continue;
    if (!rootFolderName) rootFolderName = parts[0] ?? "";
    if (parts.some((part) => isIgnoredPathPart(part))) continue;
    const relParts = parts.slice(1);
    if (relParts.length === 0) continue;
    if (relParts.length > 1) {
      let accum = "";
      for (let i = 0; i < relParts.length - 1; i += 1) {
        accum = (accum + "/" + (relParts[i] ?? "")).replace(/^[/]/, "");
        dirSet.add(accum);
      }
    }
    const fileName = parts[parts.length - 1] ?? "";
    const dirRel = relParts.length > 1 ? relParts.slice(0, -1).join("/") : "";
    validFiles.push({
      relPath: relParts.join("/"),
      dir: dirRel,
      name: fileName,
      size: Math.max(0, fileObj.size || 0),
      fileObj,
    });
    totalBytes += Math.max(0, fileObj.size || 0);
  }

  if (validFiles.length === 0) return null;
  return {
    folderName: rootFolderName || "新建文件夹",
    totalFiles: validFiles.length,
    totalBytes,
    directories: Array.from(dirSet),
    files: validFiles,
  };
}

export function dedupeBrowserFiles(files: readonly File[]): File[] {
  const result: File[] = [];
  for (const candidate of files) {
    const exists = result.some(
      (existing) =>
        existing.name === candidate.name &&
        existing.size === candidate.size &&
        existing.lastModified === candidate.lastModified,
    );
    if (!exists) result.push(candidate);
  }
  return result;
}

export interface NasFileSelection {
  path: string;
  name: string;
  size: number;
}

/** Manual NAS path input: comma/newline/semicolon separated absolute paths. */
export function parseManualNasPaths(text: string): NasFileSelection[] {
  const normalized = (text || "")
    .replace(/\r/g, "")
    .replace(/\n/g, ",")
    .replace(/;/g, ",");
  return normalized
    .split(",")
    .map((part) => part.trim())
    .filter(Boolean)
    .map((path) => {
      const segments = path.split("/").filter(Boolean);
      return {
        path,
        name: segments[segments.length - 1] ?? "未知文件",
        size: 0,
      };
    });
}

export function normalizeNasFolderPath(raw: string): string {
  let value = (raw || "").trim();
  while (value.length > 0 && (value.endsWith("/") || value.endsWith("\\"))) {
    value = value.slice(0, -1);
  }
  return value;
}

export function nasFolderSelection(
  raw: string,
): { path: string; name: string } | null {
  const path = normalizeNasFolderPath(raw);
  if (!path) return null;
  const segments = path.split("/").filter(Boolean);
  return { path, name: segments[segments.length - 1] ?? "文件夹" };
}

/** Browser single-file modal progress: XHR stage occupies 0-50%. */
export function singleBrowserProgress(loaded: number, total: number): number {
  if (total <= 0) return 0;
  const pct = Math.floor((loaded / total) * 100);
  return Math.min(50, Math.floor(pct * 0.5));
}

/** Browser single-file server-side poll occupies 50-99%. */
export function singleBrowserPollProgress(rawPercent: number): number {
  return Math.min(99, 50 + Math.floor(Math.max(0, rawPercent) * 0.5));
}

/** Overall percent for sequential multi-file upload (`index` 0-based). */
export function batchProgress(
  index: number,
  total: number,
  fileFraction = 0,
): number {
  if (total <= 0) return 0;
  const clamped = Math.max(0, Math.min(1, fileFraction));
  return Math.max(
    0,
    Math.min(100, Math.floor(((index + clamped) / total) * 100)),
  );
}

export interface UploadBatchCounts {
  successCount: number;
  failCount: number;
  failures: { name: string; message: string }[];
}

export function uploadBatchSummary(counts: UploadBatchCounts): string {
  if (counts.failCount === 0) {
    return `✅ 全部 ${counts.successCount} 个文件已送达 NAS，正在后台入库！`;
  }
  return `⚠️ 传输完成: 成功 ${counts.successCount} 个，失败 ${counts.failCount} 个`;
}

export interface UploadStartResponse {
  status: string;
  count: number;
  uploadId: string;
  uploadIds: string[];
  warnings: string[];
}

export function parseUploadStartResponse(
  payload: unknown,
): UploadStartResponse {
  const record = recordOf(payload);
  if (!record) throw new Error("上传响应格式异常");
  const uploadIds = Array.isArray(record.uploadIds)
    ? record.uploadIds.filter((id): id is string => typeof id === "string")
    : [];
  const uploadId = textValue(record.uploadId, "");
  return {
    status: textValue(record.status, ""),
    count: Math.max(
      0,
      finiteNumber(record.count, uploadIds.length || (uploadId ? 1 : 0)),
    ),
    uploadId,
    uploadIds: uploadIds.length > 0 ? uploadIds : uploadId ? [uploadId] : [],
    warnings: Array.isArray(record.warnings)
      ? record.warnings.filter((w): w is string => typeof w === "string")
      : [],
  };
}

export interface BrowserFolderInitResponse {
  uploadId: string;
  dirMap: Record<string, string>;
  skipList: string[];
}

export function parseBrowserFolderInit(
  payload: unknown,
): BrowserFolderInitResponse {
  const record = recordOf(payload);
  if (!record) throw new Error("文件夹上传初始化响应异常");
  const uploadId = textValue(record.uploadId, "");
  if (!uploadId) throw new Error("文件夹上传初始化未返回任务编号");
  const dirMap: Record<string, string> = {};
  const rawMap = recordOf(record.dirMap);
  if (rawMap) {
    for (const [key, value] of Object.entries(rawMap)) {
      if (typeof value === "string") dirMap[key] = value;
    }
  }
  const skipList = Array.isArray(record.skipList)
    ? record.skipList.filter((item): item is string => typeof item === "string")
    : [];
  return { uploadId, dirMap, skipList };
}

export interface BrowserFolderFinishResponse {
  ok: boolean;
  status: string;
}

export function parseBrowserFolderFinish(
  payload: unknown,
): BrowserFolderFinishResponse {
  const record = recordOf(payload);
  if (!record) throw new Error("文件夹上传完成响应异常");
  return {
    ok: record.ok === true,
    status: textValue(record.status, ""),
  };
}

export interface BrowserFileUploadResult {
  ok: boolean;
  cancelled: boolean;
  fileName: string;
  relPath: string;
}

export function parseBrowserFileUploadResult(
  payload: unknown,
): BrowserFileUploadResult {
  const record = recordOf(payload);
  if (!record) throw new Error("文件上传响应格式异常");
  return {
    ok: record.ok === true,
    cancelled: record.cancelled === true,
    fileName: textValue(record.fileName, ""),
    relPath: textValue(record.relPath, ""),
  };
}

export function isBrowserFileCancelledError(error: unknown): boolean {
  if (!error || typeof error !== "object") return false;
  if ((error as { name?: string }).name === "AbortError") return true;
  const payload = (error as { payload?: unknown }).payload;
  const record = recordOf(payload);
  return record?.cancelled === true;
}
