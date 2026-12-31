/**
 * Cloud add (云添加) domain model: runtime decoders, task normalization and
 * pure state-reconciliation helpers shared by the page, dialog and tests.
 */

export const OPTIMISTIC_GRACE_MS = 20_000;
export const TORRENT_SIZE_LIMIT = 50 * 1024 * 1024;
export const VIDEO_EXTENSIONS = [
  "mp4",
  "mkv",
  "avi",
  "mov",
  "wmv",
  "flv",
  "webm",
  "ts",
  "m4v",
  "iso",
  "rmvb",
] as const;

function firstString(...values: unknown[]) {
  for (const value of values) {
    if (typeof value === "string") return value;
  }
  return "";
}

export function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

export function numberValue(
  value: unknown,
  fallback: number | null,
): number | null {
  if (typeof value === "number")
    return Number.isFinite(value) ? value : fallback;
  if (typeof value === "boolean") return value ? 1 : 0;
  if (typeof value === "string") {
    const text = value.trim().replace(/%$/, "").trim();
    if (!text) return fallback;
    const parsed = Number(text);
    return Number.isFinite(parsed) ? parsed : fallback;
  }
  return fallback;
}

export function formatBytes(bytes: number) {
  if (bytes === 0) return "0 B";
  if (!bytes || !Number.isFinite(bytes) || bytes < 0) return "--";
  const units = ["B", "KB", "MB", "GB", "TB", "PB"];
  const index = Math.min(
    units.length - 1,
    Math.floor(Math.log(bytes) / Math.log(1024)),
  );
  return `${(bytes / 1024 ** index).toFixed(2)} ${units[index]}`;
}

export function formatDate(timestamp: number) {
  if (!timestamp) return "--";
  const date = new Date(timestamp * 1000);
  return (
    date.toLocaleDateString() +
    " " +
    date.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" })
  );
}

export function errorMessage(error: unknown, fallback = "操作失败") {
  return error instanceof Error && error.message ? error.message : fallback;
}

/* ------------------------------------------------------------------ */
/* Resolve response (`POST /api/cloud-add/resolve`)                     */
/* ------------------------------------------------------------------ */

export interface ResolvedFile {
  fileIndex: number;
  fileName: string;
  fileSize: number;
  formattedSize: string;
  selected: boolean;
}

export interface ResolvedResource {
  type: "bt" | "url" | "generic";
  title: string;
  totalSize: number;
  formattedTotalSize: string;
  url: string;
  hasSubfiles: boolean;
  files: ResolvedFile[];
}

export function decodeResolved(payload: unknown): ResolvedResource {
  if (!isRecord(payload)) throw new Error("解析响应格式异常");
  const rawError = firstString(payload.error, payload.msg);
  if (payload.success !== true) throw new Error(rawError || "解析失败");
  const url = typeof payload.url === "string" ? payload.url.trim() : "";
  if (!url) throw new Error("解析响应缺少资源地址");
  if (!Array.isArray(payload.files)) throw new Error("解析响应格式异常");
  const files: ResolvedFile[] = payload.files.map((raw, index) => {
    if (!isRecord(raw)) throw new Error("解析响应格式异常");
    const name =
      typeof raw.fileName === "string" && raw.fileName.trim()
        ? raw.fileName
        : `file_${index}`;
    const parsedIndex = numberValue(raw.fileIndex, null);
    const size = Math.max(0, numberValue(raw.fileSize, 0) ?? 0);
    return {
      fileIndex:
        parsedIndex !== null && Number.isFinite(parsedIndex)
          ? Math.trunc(parsedIndex)
          : index,
      fileName: name,
      fileSize: size,
      formattedSize:
        typeof raw.formattedSize === "string" && raw.formattedSize
          ? raw.formattedSize
          : formatBytes(size),
      selected: raw.selected !== false,
    };
  });
  let type: ResolvedResource["type"] = "generic";
  if (payload.type === "bt") type = "bt";
  else if (payload.type === "url") type = "url";
  const totalSize = Math.max(
    0,
    numberValue(payload.totalSize, null) ??
      files.reduce((sum, file) => sum + file.fileSize, 0),
  );
  const title =
    typeof payload.title === "string" && payload.title.trim()
      ? payload.title
      : (files[0]?.fileName ?? "离线下载任务");
  const formattedTotalSize =
    typeof payload.formattedTotalSize === "string" && payload.formattedTotalSize
      ? payload.formattedTotalSize
      : formatBytes(totalSize);
  const hasSubfiles =
    typeof payload.hasSubfiles === "boolean"
      ? payload.hasSubfiles
      : files.length > 0;
  return {
    type,
    title,
    totalSize,
    formattedTotalSize,
    url,
    hasSubfiles,
    files,
  };
}

export function cleanCloudAddError(raw: unknown, fallbackLabel = "解析失败") {
  const label = fallbackLabel || "解析失败";
  let text = String(raw === undefined || raw === null ? "" : raw).trim();
  if (!text) return `${label}，请稍后重试`;
  const nested = text.match(/解析失败\s*[:：]\s*(.+)$/);
  if (nested?.[1]) {
    return (
      "解析失败：" +
      nested[1]
        .trim()
        .replace(/^(?:解析失败|解析资源失败|解析种子失败)\s*[:：]\s*/, "")
    );
  }
  text = text
    .replace(/^(?:解析失败|解析资源失败|解析种子失败)\s*[:：]\s*/, "")
    .replace(/^云端请求失败\s*[:：]\s*/, "")
    .trim();
  if (!text) return `${label}，请稍后重试`;
  return `${label}：${text}`;
}

export function validateTorrentFile(file: File): string {
  if (!file) return "请先选择 .torrent 种子文件";
  if (file.size > TORRENT_SIZE_LIMIT) return "种子文件大小超出上限 (50MB)";
  return "";
}

export function fileExtension(name: string) {
  const parts = name.toLowerCase().split(".");
  return parts.length > 1 ? (parts[parts.length - 1] ?? "") : "";
}

export function isVideoFile(name: string) {
  return (VIDEO_EXTENSIONS as readonly string[]).includes(fileExtension(name));
}

/* ------------------------------------------------------------------ */
/* Offline task list (`GET /api/cloud-add/tasks`)                       */
/* ------------------------------------------------------------------ */

export interface OfflineTask {
  taskId: string;
  fileName: string;
  status: number;
  errCode: number;
  errMsg: string;
  progress: number;
  totalSize: number;
  createTime?: number;
  fileId?: string;
  files?: unknown[];
  speed?: string;
  speedBytes?: unknown;
  _optimistic?: boolean;
  _optimisticAt?: number;
}

export interface OfflineTaskView {
  task: OfflineTask;
  taskId: string;
  fileName: string;
  status: number;
  errCode: number;
  errMsg: string;
  progress: number;
  totalSize: number;
  createTime: number;
  speed: string;
  isDone: boolean;
  isPartial: boolean;
  isPaused: boolean;
  isFailed: boolean;
  isRunning: boolean;
  isFinished: boolean;
}

function taskIdOf(raw: Record<string, unknown>) {
  for (const key of ["taskId", "task_id", "id"] as const) {
    const value = raw[key];
    if (typeof value === "string" || typeof value === "number") {
      const text = String(value).trim();
      if (text) return text;
    }
  }
  return "";
}

export function normalizeOfflineTask(raw: unknown): OfflineTask | null {
  if (!isRecord(raw)) return null;
  const taskId = taskIdOf(raw);
  if (!taskId) return null;
  const errCode = numberValue(raw.errCode ?? raw.errorCode, 0) ?? 0;
  const rawStatus = numberValue(raw.status, null);
  let status: number;
  if (rawStatus !== null) status = rawStatus;
  else if (errCode !== 0) status = 3;
  else if (raw.fileId) status = 2;
  else status = 0;
  let progress = numberValue(raw.progress, 0) ?? 0;
  progress = Math.max(0, Math.min(100, progress));
  if (status === 2) progress = 100;
  let totalSize = numberValue(raw.totalSize, null);
  if (totalSize === null) totalSize = numberValue(raw.fileSize, null);
  if ((totalSize === null || totalSize <= 0) && Array.isArray(raw.files)) {
    let sum = 0;
    for (const file of raw.files) {
      if (isRecord(file)) sum += numberValue(file.size, 0) ?? 0;
    }
    if (sum > 0) totalSize = sum;
  }
  const createTime =
    numberValue(raw.createTime, null) ?? numberValue(raw.ctime, null);
  const fileName = firstString(raw.fileName, raw.name).trim() || "未命名任务";
  const errMsg = firstString(raw.errMsg) || firstString(raw.errorMessage);
  const fileIdValue = raw.fileId;
  const fileId =
    typeof fileIdValue === "string" || typeof fileIdValue === "number"
      ? String(fileIdValue).trim() || undefined
      : undefined;
  const task: OfflineTask = {
    taskId,
    fileName,
    status,
    errCode,
    errMsg,
    progress,
    totalSize: totalSize !== null && totalSize > 0 ? totalSize : 0,
  };
  if (createTime !== null) task.createTime = createTime;
  if (fileId) task.fileId = fileId;
  if (Array.isArray(raw.files)) task.files = raw.files;
  if (typeof raw.speed === "string") task.speed = raw.speed;
  if (raw.speedBytes !== undefined) task.speedBytes = raw.speedBytes;
  if (raw._optimistic === true) {
    task._optimistic = true;
    if (typeof raw._optimisticAt === "number")
      task._optimisticAt = raw._optimisticAt;
  }
  return task;
}

export interface TaskListPage {
  tasks: OfflineTask[];
  skipped: number;
  statusCounts?: unknown;
}

export function decodeTaskList(payload: unknown): TaskListPage {
  let list: unknown[];
  if (Array.isArray(payload)) {
    list = payload;
  } else if (isRecord(payload)) {
    if (Array.isArray(payload.list)) list = payload.list;
    else if (Array.isArray(payload.tasks)) list = payload.tasks;
    else if (Array.isArray(payload.items)) list = payload.items;
    else if (payload.statusCounts !== undefined || payload.total !== undefined)
      list = [];
    else throw new Error("云端任务列表响应格式无效");
  } else {
    throw new Error("云端任务列表响应格式无效");
  }
  const tasks: OfflineTask[] = [];
  let skipped = 0;
  for (const item of list) {
    const task = normalizeOfflineTask(item);
    if (task) tasks.push(task);
    else skipped += 1;
  }
  return {
    tasks,
    skipped,
    ...(isRecord(payload) && payload.statusCounts !== undefined
      ? { statusCounts: payload.statusCounts }
      : {}),
  };
}

export function offlineTaskView(task: OfflineTask): OfflineTaskView {
  const status = task.status;
  const errCode = task.errCode || 0;
  const isDone = status === 2;
  const isPartial = status === 5;
  const isPaused = status === 4;
  const isFailed = !isDone && !isPartial && (status === 3 || errCode !== 0);
  const progress = isDone
    ? 100
    : Math.max(0, Math.min(100, task.progress || 0));
  let speed = "";
  if (typeof task.speed === "string" && task.speed.trim()) {
    speed = task.speed.trim();
  } else {
    const speedBytes = numberValue(task.speedBytes, null);
    const numericSpeed = typeof task.speed === "number" ? task.speed : null;
    const rate = speedBytes ?? numericSpeed;
    if (rate !== null && rate > 0) speed = `${formatBytes(rate)}/s`;
  }
  return {
    task,
    taskId: task.taskId,
    fileName: task.fileName || "未命名任务",
    status,
    errCode,
    errMsg: task.errMsg || "",
    progress,
    totalSize: task.totalSize || 0,
    createTime: task.createTime || 0,
    speed,
    isDone,
    isPartial,
    isPaused,
    isFailed,
    isRunning: !isDone && !isPartial && !isFailed && !isPaused,
    isFinished: isDone || isPartial || isFailed,
  };
}

export type TaskFilter = "all" | "running" | "done" | "failed";

export function matchesTaskFilter(
  task: OfflineTask,
  filter: TaskFilter,
): boolean {
  const view = offlineTaskView(task);
  if (filter === "running") return !view.isFinished;
  if (filter === "done") return view.isDone || view.isPartial;
  if (filter === "failed") return view.isFailed;
  return true;
}

export interface TaskCounts {
  all: number;
  run: number;
  done: number;
  fail: number;
}

export function taskCounts(tasks: readonly OfflineTask[]): TaskCounts {
  let done = 0;
  let fail = 0;
  let run = 0;
  for (const task of tasks) {
    const view = offlineTaskView(task);
    if (view.isDone || view.isPartial) done += 1;
    else if (view.isFailed) fail += 1;
    else run += 1;
  }
  return { all: tasks.length, run, done, fail };
}

export interface TaskCollection {
  tasks: OfflineTask[];
  skipped: number;
  expiredOptimistic?: number;
  statusCounts?: unknown;
}

/**
 * Merge a successful poll with the previous collection: server tasks replace
 * matching ids, optimistic cards are carried for at most 20 s (then reported
 * as expired so the UI can explain their disappearance).
 */
export function reconcileTasks(
  previous: readonly OfflineTask[] | undefined,
  page: TaskListPage,
  now: number,
): TaskCollection {
  const incoming = page.tasks;
  const incomingIds = new Set(incoming.map((task) => task.taskId));
  const carried: OfflineTask[] = [];
  let expiredOptimistic = 0;
  for (const task of previous ?? []) {
    if (!task._optimistic) continue;
    if (incomingIds.has(task.taskId)) continue;
    if (now - (task._optimisticAt ?? 0) < OPTIMISTIC_GRACE_MS) {
      carried.push(task);
    } else {
      expiredOptimistic += 1;
    }
  }
  const result: TaskCollection = {
    tasks: [...incoming, ...carried],
    skipped: page.skipped,
  };
  if (expiredOptimistic > 0) result.expiredOptimistic = expiredOptimistic;
  if (page.statusCounts !== undefined) result.statusCounts = page.statusCounts;
  return result;
}

export function expireOptimisticTasks(
  tasks: readonly OfflineTask[],
  now: number,
): { tasks: OfflineTask[]; expired: number } {
  const kept: OfflineTask[] = [];
  let expired = 0;
  for (const task of tasks) {
    if (
      task._optimistic &&
      now - (task._optimisticAt ?? 0) >= OPTIMISTIC_GRACE_MS
    ) {
      expired += 1;
    } else {
      kept.push(task);
    }
  }
  return { tasks: kept, expired };
}

/* ------------------------------------------------------------------ */
/* Submit + control replies                                             */
/* ------------------------------------------------------------------ */

export interface SubmitPayload {
  url: string;
  parentId: string;
  fileIndexes: number[] | null;
  newName?: string;
  wrapFolderName?: string;
}

export function prepareSubmission(
  resource: ResolvedResource,
  options: {
    parentId: string;
    newName: string;
    selected: Iterable<number>;
    wrapFolder: boolean;
  },
): { ok: true; payload: SubmitPayload } | { ok: false; error: string } {
  const requiresSelection =
    resource.files.length > 0 && resource.hasSubfiles !== false;
  const unique = [
    ...new Set(
      [...options.selected].filter(
        (value) => Number.isFinite(value) && value >= 0,
      ),
    ),
  ];
  if (requiresSelection && unique.length === 0) {
    return { ok: false, error: "请至少勾选一个要下载的文件！" };
  }
  const newName = options.newName.trim();
  const payload: SubmitPayload = {
    url: resource.url,
    parentId: options.parentId || "",
    fileIndexes: requiresSelection ? unique : null,
  };
  if (newName) payload.newName = newName;
  if (options.wrapFolder) {
    const wrapName = (newName || resource.title).trim();
    if (wrapName) payload.wrapFolderName = wrapName;
  }
  return { ok: true, payload };
}

export function submissionKey(payload: SubmitPayload) {
  return [
    payload.url,
    payload.parentId,
    payload.fileIndexes ? payload.fileIndexes.join(",") : "",
    payload.newName ?? "",
    payload.wrapFolderName ?? "",
  ].join("\n");
}

export interface SubmitReply {
  taskId: string;
  fileName?: string;
  wrapFolderName?: string;
  msg?: string;
}

export function decodeSubmitReply(payload: unknown): SubmitReply {
  if (!isRecord(payload)) throw new Error("提交响应格式异常");
  const data = isRecord(payload.data) ? payload.data : null;
  const rawId = data?.taskId ?? data?.task_id ?? data?.id;
  let taskId = "";
  if (typeof rawId === "string") taskId = rawId.trim();
  else if (typeof rawId === "number" && Number.isFinite(rawId))
    taskId = String(rawId);
  const msg = typeof payload.msg === "string" ? payload.msg : undefined;
  if (!taskId) {
    throw new Error(`添加离线任务失败: ${msg || "云端未返回任务ID"}`);
  }
  const reply: SubmitReply = { taskId };
  if (typeof data?.fileName === "string" && data.fileName.trim())
    reply.fileName = data.fileName;
  if (typeof payload.wrapFolderName === "string" && payload.wrapFolderName)
    reply.wrapFolderName = payload.wrapFolderName;
  if (msg) reply.msg = msg;
  return reply;
}

export function decodeControlAck(payload: unknown): { unsupported: boolean } {
  if (!isRecord(payload)) throw new Error("响应格式异常");
  const unsupported =
    payload.code === 128 ||
    (typeof payload.error === "string" && payload.error.includes("128"));
  return { unsupported };
}

export function pauseUnsupportedReason(error: unknown) {
  const payload =
    typeof error === "object" && error !== null && "payload" in error
      ? (error as { payload?: unknown }).payload
      : undefined;
  if (
    (isRecord(payload) &&
      (payload.code === 128 ||
        (typeof payload.error === "string" &&
          payload.error.includes("128")))) ||
    (error instanceof Error && error.message.includes("128"))
  ) {
    return "该任务当前状态不支持客户端主动暂停";
  }
  return "";
}

export interface ClearFinishedReply {
  cleared: number;
  failed: number;
}

export function decodeClearFinishedReply(payload: unknown): ClearFinishedReply {
  if (!isRecord(payload)) throw new Error("清理响应格式异常");
  const cleared = numberValue(payload.cleared, 0) ?? 0;
  const failed = numberValue(payload.failed, 0) ?? 0;
  return {
    cleared: Math.max(0, cleared),
    failed: Math.max(0, failed),
  };
}

/* ------------------------------------------------------------------ */
/* Destination folders + user quota (`/api/files`, `/api/user`)         */
/* ------------------------------------------------------------------ */

export interface FolderNode {
  fileId: string;
  fileName: string;
}

export function decodeFolderList(payload: unknown): FolderNode[] {
  if (!isRecord(payload) || !Array.isArray(payload.list)) {
    throw new Error("目录列表响应格式异常");
  }
  const folders: FolderNode[] = [];
  for (const item of payload.list) {
    if (!isRecord(item)) continue;
    if (item.resType !== 2) continue;
    const rawId = item.fileId;
    const fileId =
      typeof rawId === "string" || typeof rawId === "number"
        ? String(rawId).trim()
        : "";
    const fileName =
      typeof item.fileName === "string" ? item.fileName.trim() : "";
    if (!fileId || !fileName || fileName === "保险箱") continue;
    folders.push({ fileId, fileName });
  }
  return folders;
}

export function pickDefaultDestination(folders: readonly FolderNode[]): {
  id: string;
  path: string;
} {
  const cloudFolder = folders.find((folder) =>
    folder.fileName.includes("云添加"),
  );
  if (cloudFolder) {
    return {
      id: cloudFolder.fileId,
      path: `全部文件/${cloudFolder.fileName}`,
    };
  }
  return { id: "", path: "全部文件" };
}

export function quotaTextFromUser(payload: unknown): string {
  if (!isRecord(payload) || !isRecord(payload.assets)) return "--";
  const total = numberValue(payload.assets.totalSpaceSize, null);
  const used = numberValue(payload.assets.usedSpaceSize, null);
  if (total === null || used === null || total < 0 || used < 0) return "--";
  const free = total - used;
  return free >= 0 ? formatBytes(free) : "--";
}
