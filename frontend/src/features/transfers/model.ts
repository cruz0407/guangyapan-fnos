import { finiteNumber, formatBytes, recordOf, textValue } from "./format";

export interface TransferSummaryData {
  downloadSpeed: string;
  uploadSpeed: string;
  etaText: string;
  activeCount?: number;
}

export interface DownloadTask {
  taskId: string;
  fileName: string;
  status: string;
  percent: number;
  speed: string;
  downloaded: string;
  total: string;
  eta: string;
  path: string;
  error: string;
  seq: number;
  fileSize: number;
  startTime: number | null;
  finishTime: number | null;
}

export interface DownloadsSnapshot {
  summary: TransferSummaryData;
  downloads: DownloadTask[];
}

export const CONCURRENCY_MIN = 1;
export const CONCURRENCY_MAX = 16;
export const CONCURRENCY_DEFAULT = 3;
export const LIMIT_MAX_KBPS = 1048576;
export const BUFFER_KB_MIN = 64;
export const BUFFER_KB_MAX = 8192;
export const BUFFER_KB_DEFAULT = 512;
export const CONNECTIONS_MIN = 0;
export const CONNECTIONS_MAX = 16;
export const CONNECTIONS_DEFAULT = 0;

export interface TransferSettings {
  download_dir: string;
  max_concurrent_downloads: number;
  download_limit_kbps: number;
  upload_limit_kbps: number;
  download_buffer_kb: number;
  download_connections: number;
  download_diagnostics_enabled: boolean;
}

export function clampConcurrency(raw: string | number | undefined): number {
  let n = typeof raw === "number" ? raw : parseInt(String(raw ?? ""), 10);
  if (!Number.isFinite(n)) n = CONCURRENCY_DEFAULT;
  n = Math.trunc(n);
  if (n < CONCURRENCY_MIN) n = CONCURRENCY_MIN;
  if (n > CONCURRENCY_MAX) n = CONCURRENCY_MAX;
  return n;
}

export function normalizeDownloadBufferKb(value: unknown): number {
  let n = parseInt(String(value ?? ""), 10);
  if (!Number.isFinite(n)) n = BUFFER_KB_DEFAULT;
  if (n < BUFFER_KB_MIN) n = BUFFER_KB_MIN;
  if (n > BUFFER_KB_MAX) n = BUFFER_KB_MAX;
  return n;
}

export function parseDownloadBufferKbInput(raw: unknown): {
  ok: boolean;
  value: number;
  error: string;
} {
  const text = String(raw ?? "").trim();
  if (!/^\d+$/.test(text)) {
    return {
      ok: false,
      value: BUFFER_KB_DEFAULT,
      error: `下载缓冲上限必须为 ${BUFFER_KB_MIN}-${BUFFER_KB_MAX} 之间的整数 (KB)`,
    };
  }
  const n = parseInt(text, 10);
  if (n < BUFFER_KB_MIN || n > BUFFER_KB_MAX) {
    return {
      ok: false,
      value: n,
      error: `下载缓冲上限范围 ${BUFFER_KB_MIN}-${BUFFER_KB_MAX} KB，当前输入 ${n} KB`,
    };
  }
  return { ok: true, value: n, error: "" };
}

export function normalizeDownloadConnections(value: unknown): number {
  if (value === undefined || value === null || value === "") {
    return CONNECTIONS_DEFAULT;
  }
  let n = parseInt(String(value), 10);
  if (!Number.isFinite(n)) n = CONNECTIONS_DEFAULT;
  if (n < CONNECTIONS_MIN) n = CONNECTIONS_MIN;
  if (n > CONNECTIONS_MAX) n = CONNECTIONS_MAX;
  return n;
}

export function parseDownloadConnectionsInput(raw: unknown): {
  ok: boolean;
  value: number;
  error: string;
} {
  const text = String(raw ?? "").trim();
  if (text === "") {
    return { ok: true, value: CONNECTIONS_DEFAULT, error: "" };
  }
  if (!/^\d+$/.test(text)) {
    return {
      ok: false,
      value: CONNECTIONS_DEFAULT,
      error: `下载连接数必须为 ${CONNECTIONS_MIN}-${CONNECTIONS_MAX} 之间的整数（0 自动）`,
    };
  }
  const n = parseInt(text, 10);
  if (n < CONNECTIONS_MIN || n > CONNECTIONS_MAX) {
    return {
      ok: false,
      value: n,
      error: `下载连接数范围 ${CONNECTIONS_MIN}-${CONNECTIONS_MAX}，当前输入 ${n}`,
    };
  }
  return { ok: true, value: n, error: "" };
}

export function parseTransferSummary(payload: unknown): TransferSummaryData {
  const record = recordOf(payload);
  if (
    !record ||
    typeof record.downloadSpeed !== "string" ||
    typeof record.uploadSpeed !== "string" ||
    typeof record.etaText !== "string"
  ) {
    throw new Error("传输摘要格式异常");
  }
  const result: TransferSummaryData = {
    downloadSpeed: record.downloadSpeed,
    uploadSpeed: record.uploadSpeed,
    etaText: record.etaText,
  };
  if (typeof record.activeCount === "number") {
    result.activeCount = record.activeCount;
  }
  return result;
}

function parseDownloadTask(
  taskId: string,
  value: unknown,
): DownloadTask | null {
  const record = recordOf(value);
  if (!record) return null;
  const status = textValue(record.status, "pending");
  const startTime =
    typeof record.startTime === "number" && Number.isFinite(record.startTime)
      ? record.startTime
      : null;
  const finishTime =
    typeof record.finishTime === "number" && Number.isFinite(record.finishTime)
      ? record.finishTime
      : null;
  return {
    taskId: textValue(record.taskId, taskId) || taskId,
    fileName: textValue(record.fileName, "未命名文件") || "未命名文件",
    status,
    percent: Math.max(
      0,
      Math.min(100, Math.trunc(finiteNumber(record.percent, 0))),
    ),
    speed: textValue(record.speed, ""),
    downloaded: textValue(record.downloaded, "--") || "--",
    total: textValue(record.total, "--") || "--",
    eta: textValue(record.eta, "--") || "--",
    path: textValue(record.path, "") || textValue(record.targetDir, ""),
    error: textValue(record.error, ""),
    seq: finiteNumber(record.seq, 0),
    fileSize: Math.max(0, finiteNumber(record.fileSize, 0)),
    startTime,
    finishTime,
  };
}

export function parseDownloadsSnapshot(payload: unknown): DownloadsSnapshot {
  const record = recordOf(payload);
  if (!record) throw new Error("下载快照格式异常");
  const summary = parseTransferSummary(record);
  const rawDownloads =
    record.downloads === null ? {} : recordOf(record.downloads);
  if (!rawDownloads) throw new Error("下载快照缺少任务列表");
  const downloads: DownloadTask[] = [];
  for (const [key, value] of Object.entries(rawDownloads)) {
    const task = parseDownloadTask(key, value);
    if (task) downloads.push(task);
  }
  return { summary, downloads };
}

export function parseTransferSettings(payload: unknown): TransferSettings {
  const record = recordOf(payload);
  if (!record) throw new Error("设置格式异常");
  return {
    download_dir: textValue(record.download_dir, ""),
    max_concurrent_downloads: clampConcurrency(
      finiteNumber(record.max_concurrent_downloads, CONCURRENCY_DEFAULT),
    ),
    download_limit_kbps: Math.max(
      0,
      Math.min(
        LIMIT_MAX_KBPS,
        Math.trunc(finiteNumber(record.download_limit_kbps, 0)),
      ),
    ),
    upload_limit_kbps: Math.max(
      0,
      Math.min(
        LIMIT_MAX_KBPS,
        Math.trunc(finiteNumber(record.upload_limit_kbps, 0)),
      ),
    ),
    download_buffer_kb: normalizeDownloadBufferKb(record.download_buffer_kb),
    download_connections: normalizeDownloadConnections(
      record.download_connections,
    ),
    download_diagnostics_enabled: record.download_diagnostics_enabled === true,
  };
}

export function mergeTransferSettings(
  base: TransferSettings | null,
  patch: unknown,
): TransferSettings {
  const record = recordOf(patch) ?? {};
  const fallback: TransferSettings = base ?? {
    download_dir: "",
    max_concurrent_downloads: CONCURRENCY_DEFAULT,
    download_limit_kbps: 0,
    upload_limit_kbps: 0,
    download_buffer_kb: BUFFER_KB_DEFAULT,
    download_connections: CONNECTIONS_DEFAULT,
    download_diagnostics_enabled: false,
  };
  return parseTransferSettings({ ...fallback, ...record });
}

export type DownloadBadge = "active" | "success" | "warning" | "failed" | "dim";

export interface DownloadRowView {
  taskId: string;
  fileName: string;
  statusKey: string;
  badge: DownloadBadge;
  statusText: string;
  percent: number;
  sizeText: string;
  pathText: string;
  showSpeed: boolean;
  speedText: string;
  showEta: boolean;
  etaText: string;
  pausedNote: boolean;
  errorText: string;
  showMetaPlaceholder: boolean;
  canRetry: boolean;
  canPause: boolean;
  canResume: boolean;
  canCancel: boolean;
  canDelete: boolean;
}

export function isDownloadDone(status: string): boolean {
  return (
    status === "completed" || status === "failed" || status === "cancelled"
  );
}

export function isDownloadActive(status: string): boolean {
  return (
    status === "downloading" ||
    status === "pending" ||
    status === "getting_url" ||
    status === "paused"
  );
}

export function isDownloadRunning(status: string): boolean {
  return !isDownloadDone(status) && status !== "paused";
}

export function activeDownloads(tasks: DownloadTask[]): DownloadTask[] {
  const active = tasks.filter((task) => isDownloadActive(task.status));
  const rank = (task: DownloadTask) => {
    if (task.status === "downloading" || task.status === "getting_url")
      return 0;
    return task.status === "pending" ? 1 : 2;
  };
  return [...active].sort((a, b) => {
    const delta = rank(a) - rank(b);
    if (delta !== 0) return delta;
    return (a.seq || a.startTime || 0) - (b.seq || b.startTime || 0);
  });
}

export function doneDownloads(tasks: DownloadTask[]): DownloadTask[] {
  return tasks
    .filter((task) => isDownloadDone(task.status))
    .sort((a, b) => (b.seq || b.startTime || 0) - (a.seq || a.startTime || 0));
}

export function downloadRowView(
  task: DownloadTask,
  queuePos = "",
): DownloadRowView {
  const isDone = task.status === "completed";
  const isFailed = task.status === "failed";
  const isCancelled = task.status === "cancelled";
  const isPaused = task.status === "paused";
  const running = isDownloadRunning(task.status);

  let badge: DownloadBadge = "active";
  let statusKey = "downloading";
  let statusText = "下载中";
  if (isDone) {
    badge = "success";
    statusKey = "completed";
    statusText = "已完成";
  } else if (isFailed) {
    badge = "failed";
    statusKey = "failed";
    statusText = "下载失败";
  } else if (isCancelled) {
    badge = "failed";
    statusKey = "cancelled";
    statusText = "已取消";
  } else if (isPaused) {
    badge = "warning";
    statusKey = "paused";
    statusText = "已暂停";
  } else if (task.status === "getting_url") {
    badge = "active";
    statusKey = "getting";
    statusText = "获取直链中";
  } else if (task.status === "pending") {
    badge = "warning";
    statusKey = "pending";
    statusText = `排队中 (#${queuePos || 1})`;
  } else {
    statusKey = task.status === "downloading" ? "downloading" : "downloading";
    statusText = "下载中";
  }

  const percent = Math.max(0, Math.min(100, task.percent));
  const showSpeed =
    running &&
    Boolean(task.speed) &&
    task.speed !== "排队等待中" &&
    task.speed !== "已暂停";
  const showEta = task.status === "downloading";
  const errorText = isFailed && task.error ? task.error : "";
  const canPause =
    task.status === "downloading" ||
    task.status === "pending" ||
    task.status === "getting_url";
  const canResume = isPaused;
  const canRetry = isFailed || isCancelled;
  const canCancel = running || isPaused;
  const showMetaPlaceholder = !showSpeed && !showEta && !errorText && !isPaused;

  return {
    taskId: task.taskId,
    fileName: task.fileName,
    statusKey,
    badge,
    statusText,
    percent,
    sizeText: `${task.downloaded} / ${task.total}`,
    pathText: task.path,
    showSpeed,
    speedText: task.speed,
    showEta,
    etaText: `剩余: ${task.eta || "--"}`,
    pausedNote: isPaused,
    errorText,
    showMetaPlaceholder,
    canRetry,
    canPause,
    canResume,
    canCancel,
    canDelete: true,
  };
}

export interface FileDeleteDetail {
  requested?: boolean;
  status?: string;
  deletedTasks?: number;
  reason?: string | null;
}

export interface TransferDeleteResult {
  success?: boolean;
  deleted?: boolean;
  cleared?: number;
  cancelled?: number;
  filesDeleted?: number;
  fileDeleted?: boolean;
  fileDeleteStatus?: string;
  fileDeleteReason?: string;
  reason?: string;
  error?: string;
  fileDelete?: FileDeleteDetail;
}

function deleteReason(
  d: TransferDeleteResult | null,
  detail: FileDeleteDetail,
) {
  return (
    d?.fileDeleteReason ||
    d?.reason ||
    detail.reason ||
    (typeof d?.error === "string" ? d.error : "")
  );
}

function deletedFileCount(
  d: TransferDeleteResult | null,
  detail: FileDeleteDetail,
) {
  if (Number.isInteger(d?.filesDeleted)) return d?.filesDeleted ?? 0;
  if (Number.isInteger(detail.deletedTasks)) return detail.deletedTasks ?? 0;
  return 0;
}

/** Mirrors the legacy `fileDeleteOutcomeNote` wording exactly. */
export function fileDeleteOutcomeNote(
  d: TransferDeleteResult | null,
  requested: boolean,
): string {
  if (!requested) return "";
  const detail: FileDeleteDetail =
    d && typeof d.fileDelete === "object" && d.fileDelete ? d.fileDelete : {};
  const status = d?.fileDeleteStatus || detail.status || "";
  const reason = deleteReason(d, detail);
  const files = deletedFileCount(d, detail);
  if (status === "deleted")
    return `及 NAS 本地文件${files > 1 ? `（${files} 个）` : ""}`;
  if (status === "cleaned") return "，本地临时文件已清理";
  if (status === "partial")
    return `，部分本地文件未删除${reason ? `（原因：${reason}）` : ""}`;
  if (status === "none") return `，${reason || "未发现可删除的本地文件"}`;
  if (status === "skipped")
    return `，本地文件未删除${reason ? `（原因：${reason}）` : ""}`;
  if (status === "failed")
    return `，本地文件删除失败${reason ? `（原因：${reason}）` : ""}`;
  if (d?.fileDeleted === true) return "及 NAS 本地文件";
  if (files > 0) return `，实际删除 ${files} 个本地文件`;
  return `，本地文件未删除${reason ? `（原因：${reason}）` : ""}`;
}

/** Clear-completed wording; never claims a disk deletion when none happened. */
export function clearCompletedMessage(
  d: TransferDeleteResult | null,
  deleteFile: boolean,
): string {
  const files = Number.isInteger(d?.filesDeleted) ? (d?.filesDeleted ?? 0) : 0;
  const detail: FileDeleteDetail =
    d && typeof d.fileDelete === "object" && d.fileDelete ? d.fileDelete : {};
  const status = d?.fileDeleteStatus || detail.status || "";
  const reason = deleteReason(d, detail);
  const needNote =
    deleteFile &&
    (files === 0 ||
      status === "partial" ||
      status === "failed" ||
      status === "skipped" ||
      status === "none");
  const note = needNote
    ? reason || (files === 0 ? "未发现可删除的本地文件" : "")
    : "";
  const cleared = Number.isInteger(d?.cleared) ? (d?.cleared ?? 0) : 0;
  return (
    `已清空 ${cleared} 条历史记录` +
    (deleteFile
      ? `，实际删除 ${files} 个本地文件${note ? `（${note}）` : ""}`
      : "")
  );
}

export type TransferAction =
  | "cancel"
  | "retry"
  | "pause"
  | "resume"
  | "cancel-all"
  | "delete"
  | "clear-completed";

export interface ActionOutcome {
  ok: boolean;
  message: string;
}

const GENERIC_FAILURE = "操作失败或没有可处理的任务，请刷新后重试";

/** Evaluates a business payload (HTTP success was already guaranteed). */
export function evaluateTransferAction(
  action: TransferAction,
  payload: unknown,
  opts: { deleteFile?: boolean } = {},
): ActionOutcome {
  const d = recordOf(payload) as TransferDeleteResult | null;
  const deleteFile = opts.deleteFile === true;
  switch (action) {
    case "cancel": {
      if (d?.success === true && d.cancelled === 1) {
        return { ok: true, message: "任务已取消" };
      }
      if (d?.success === true) {
        return {
          ok: false,
          message: "取消失败：任务已结束或不存在，请刷新后重试",
        };
      }
      return { ok: false, message: GENERIC_FAILURE };
    }
    case "retry": {
      if (d?.success === true) {
        return { ok: true, message: "已重新加入下载队列" };
      }
      return {
        ok: false,
        message:
          d?.success === false
            ? "重试失败：任务不存在或不可重试，请刷新后重试"
            : GENERIC_FAILURE,
      };
    }
    case "cancel-all": {
      // Legacy transferAction requires an explicit success===true ack.
      if (
        d?.success === true &&
        Number.isInteger(d?.cancelled) &&
        (d?.cancelled ?? 0) > 0
      ) {
        return { ok: true, message: `已取消 ${d?.cancelled} 个任务` };
      }
      if (d?.success === true) {
        return { ok: false, message: "没有可取消的任务，请刷新后重试" };
      }
      return { ok: false, message: GENERIC_FAILURE };
    }
    case "delete": {
      if (d?.success === true && d.deleted === true) {
        return {
          ok: true,
          message: `已删除下载任务${fileDeleteOutcomeNote(d, deleteFile)}`,
        };
      }
      if (d?.success === true) {
        return {
          ok: false,
          message: "删除失败：任务不存在或已被移除，请刷新后重试",
        };
      }
      return { ok: false, message: GENERIC_FAILURE };
    }
    case "clear-completed": {
      if (
        d?.success === true &&
        Number.isInteger(d?.cleared) &&
        (d?.cleared ?? 0) > 0
      ) {
        return { ok: true, message: clearCompletedMessage(d, deleteFile) };
      }
      if (d?.success === true) {
        return {
          ok: false,
          message: "清空失败：没有可清空的已完成记录，请刷新后重试",
        };
      }
      return { ok: false, message: GENERIC_FAILURE };
    }
    case "pause":
      return d?.success === true
        ? { ok: true, message: "任务已暂停" }
        : { ok: false, message: "无法暂停该任务" };
    case "resume":
      return d?.success === true
        ? { ok: true, message: "已继续下载任务" }
        : { ok: false, message: "无法继续该任务" };
  }
}

/** Checkbox default: completed rows are unchecked; unfinished rows are checked. */
export function defaultDeleteFileChecked(status: string): boolean {
  return status !== "completed";
}

export interface DownloadItem {
  fileId: string;
  fileName: string;
  resType: 1 | 2;
  fileSize: number;
}

export function normalizeDownloadItems(items: DownloadItem[]): DownloadItem[] {
  const result: DownloadItem[] = [];
  for (const item of items) {
    const fileId = String(item.fileId ?? "").trim();
    const fileName = String(item.fileName ?? "").trim();
    if (!fileId || !fileName) continue;
    result.push({
      fileId,
      fileName,
      resType: item.resType === 2 ? 2 : 1,
      fileSize: Math.max(0, finiteNumber(item.fileSize, 0)),
    });
  }
  return result;
}

export function isBatchOrFolder(items: DownloadItem[]): boolean {
  return items.length > 1 || (items.length === 1 && items[0]?.resType === 2);
}

export function batchSummary(items: DownloadItem[]): {
  fileCount: number;
  dirCount: number;
  totalBytes: number;
  text: string;
} {
  const fileCount = items.filter((item) => item.resType !== 2).length;
  const dirCount = items.filter((item) => item.resType === 2).length;
  const totalBytes = items.reduce(
    (sum, item) => sum + (item.resType === 2 ? 0 : item.fileSize),
    0,
  );
  const parts: string[] = [];
  if (fileCount > 0) parts.push(`${fileCount} 个文件`);
  if (dirCount > 0) parts.push(`${dirCount} 个文件夹`);
  const sizeSuffix = totalBytes > 0 ? ` · 约 ${formatBytes(totalBytes)}` : "";
  return {
    fileCount,
    dirCount,
    totalBytes,
    text: `已选择 ${parts.join("、")}${sizeSuffix}`,
  };
}

export interface DiskSpaceStatus {
  totalBytes: number;
  freeBytes: number;
  pendingBytes: number;
  insufficient: boolean;
}

export function diskSpaceStatus(
  totalBytes: number,
  freeBytes: number,
  pendingBytes: number,
): DiskSpaceStatus {
  const insufficient =
    totalBytes > 0 && pendingBytes > 0 && freeBytes < pendingBytes;
  return { totalBytes, freeBytes, pendingBytes, insufficient };
}
