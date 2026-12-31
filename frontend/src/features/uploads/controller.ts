import { useSyncExternalStore } from "react";
import { sessionExpired, throwIfAborted } from "../../api/transport";
import { errorMessage, formatBytes } from "../transfers/format";
import {
  cancelUploadTask,
  fetchUploadStatus,
  finishBrowserFolderUpload,
  initBrowserFolderUpload,
  startNasFilesUpload,
  startNasFolderUpload,
  uploadBrowserFile,
  uploadBrowserFolderFile,
} from "./api";
import {
  batchProgress,
  isBrowserFileCancelledError,
  localizeUploadStageText,
  singleBrowserPollProgress,
  singleBrowserProgress,
  uploadBatchSummary,
  type BrowserFolderData,
  type UploadStatusView,
} from "./model";

export type UploadJobKind =
  "nas-files" | "browser-files" | "nas-folder" | "browser-folder";

export type UploadJobStatus =
  | "preparing"
  | "running"
  | "polling"
  | "completed"
  | "partial"
  | "failed"
  | "cancelled";

export interface UploadJob {
  id: string;
  kind: UploadJobKind;
  title: string;
  status: UploadJobStatus;
  percent: number;
  stageText: string;
  currentFile: string;
  currentFilePercent: number;
  uploadedBytes: number;
  totalBytes: number;
  finishedBytes: number;
  fileSize: number;
  totalFiles: number;
  finishedFiles: number;
  failedFiles: number;
  skippedFiles: number;
  serverUploadId: string;
  error: string;
  warnings: string[];
  startedAt: number;
  finishedAt: number;
}

interface JobControl {
  abort: AbortController;
  cancelled: boolean;
  local: boolean;
  poll: "file" | "folder" | null;
}

const TERMINAL_JOB_STATUSES = new Set<UploadJobStatus>([
  "completed",
  "partial",
  "failed",
  "cancelled",
]);

const POLL_INTERVAL_MS = 800;

let jobs: UploadJob[] = [];
const controls = new Map<string, JobControl>();
const listeners = new Set<() => void>();
let idSeq = 0;
let pollTimer: number | undefined;
let pollTicking = false;
let pollActiveController: AbortController | undefined;

function emit() {
  for (const listener of listeners) listener();
}

function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

function snapshot() {
  return jobs;
}

export function useUploadJobs(): UploadJob[] {
  return useSyncExternalStore(subscribe, snapshot, snapshot);
}

export function getUploadJobs(): UploadJob[] {
  return jobs;
}

export function isTerminalJobStatus(status: UploadJobStatus): boolean {
  return TERMINAL_JOB_STATUSES.has(status);
}

export function localizeJobStage(job: UploadJob): string {
  if (job.status === "failed" || job.status === "cancelled") {
    return localizeUploadStageText(job.stageText || job.error);
  }
  return job.stageText;
}

function createJob(
  kind: UploadJobKind,
  title: string,
  extra: Partial<UploadJob> = {},
): UploadJob {
  idSeq += 1;
  const job: UploadJob = {
    id: `local-${Date.now()}-${idSeq}`,
    kind,
    title,
    status: "running",
    percent: 0,
    stageText: "正在准备上传...",
    currentFile: "",
    currentFilePercent: 0,
    uploadedBytes: 0,
    totalBytes: 0,
    finishedBytes: 0,
    fileSize: 0,
    totalFiles: 0,
    finishedFiles: 0,
    failedFiles: 0,
    skippedFiles: 0,
    serverUploadId: "",
    error: "",
    warnings: [],
    startedAt: Date.now(),
    finishedAt: 0,
    ...extra,
  };
  jobs = [...jobs, job];
  emit();
  return job;
}

function findJob(id: string): UploadJob | undefined {
  return jobs.find((job) => job.id === id);
}

function updateJob(id: string, patch: Partial<UploadJob>) {
  let changed = false;
  const next = jobs.map((job) => {
    if (job.id !== id) return job;
    changed = true;
    return { ...job, ...patch };
  });
  if (!changed) return;
  jobs = next;
  emit();
}

function finalizeJob(
  id: string,
  status: UploadJobStatus,
  patch: Partial<UploadJob> = {},
) {
  const control = controls.get(id);
  if (control) control.poll = null;
  updateJob(id, {
    status,
    finishedAt: Date.now(),
    ...patch,
  });
}

function ensurePollTimer() {
  if (pollTimer !== undefined) return;
  if (typeof window === "undefined") return;
  pollTimer = window.setTimeout(() => {
    pollTimer = undefined;
    void pollTick();
  }, POLL_INTERVAL_MS);
}

function schedulePollIfNeeded() {
  const hasPolling = jobs.some((job) => {
    if (isTerminalJobStatus(job.status)) return false;
    const control = controls.get(job.id);
    return Boolean(control?.poll && job.serverUploadId);
  });
  if (hasPolling) ensurePollTimer();
}

async function pollTick() {
  if (pollTicking) return;
  if (typeof document !== "undefined" && document.hidden) {
    schedulePollIfNeeded();
    return;
  }
  const targets = jobs.filter((job) => {
    if (isTerminalJobStatus(job.status)) return false;
    const control = controls.get(job.id);
    return Boolean(control?.poll && job.serverUploadId);
  });
  if (targets.length === 0) return;
  pollTicking = true;
  try {
    for (const job of targets) {
      const control = controls.get(job.id);
      if (!control?.poll || !job.serverUploadId) continue;
      const controller = new AbortController();
      pollActiveController = controller;
      const watchdog = window.setTimeout(() => controller.abort(), 35000);
      try {
        const view = await fetchUploadStatus(
          job.serverUploadId,
          control.poll,
          controller.signal,
        );
        throwIfAborted(controller.signal);
        applyStatusToJob(job.id, view);
      } catch {
        /* transient poll failure: next tick retries */
      } finally {
        window.clearTimeout(watchdog);
        if (pollActiveController === controller)
          pollActiveController = undefined;
      }
    }
  } finally {
    pollTicking = false;
    const stillPolling = jobs.some((job) => {
      if (isTerminalJobStatus(job.status)) return false;
      return Boolean(controls.get(job.id)?.poll);
    });
    if (stillPolling) ensurePollTimer();
  }
}

function applyStatusToJob(jobId: string, view: UploadStatusView) {
  const current = findJob(jobId);
  if (!current) return;
  const control = controls.get(jobId);
  const isFolder = view.taskType === "folder";
  const percent = isFolder ? view.overallPercent : view.percent;

  if (view.status === "completed") {
    finalizeJob(jobId, "completed", {
      percent: 100,
      stageText: view.isInstant
        ? "⚡ 极速秒传成功！"
        : isFolder
          ? view.stageText || "✅ 文件夹全部文件入库成功！"
          : "✅ 实体文件上传成功！",
      currentFile: view.currentFile,
      finishedFiles: view.finishedFiles,
      totalFiles: view.totalFiles,
      skippedFiles: view.skippedFiles,
      failedFiles: view.failedFiles,
      totalBytes: view.totalBytes,
      finishedBytes: view.finishedBytes,
      uploadedBytes: view.uploadedBytes,
      fileSize: view.fileSize,
      error: "",
    });
    return;
  }
  if (view.status === "partially_failed") {
    finalizeJob(jobId, "partial", {
      percent: 100,
      stageText: view.stageText || "⚠️ 文件夹上传完成（部分文件失败，已记录）",
      failedFiles: view.failedFiles,
      finishedFiles: view.finishedFiles,
      totalFiles: view.totalFiles,
      error: view.error,
    });
    return;
  }
  if (view.status === "failed" || view.status === "cancelled") {
    const cancelled = view.status === "cancelled";
    const raw =
      view.error ||
      view.stageText ||
      (cancelled ? "上传任务已取消" : "上传失败");
    finalizeJob(jobId, cancelled ? "cancelled" : "failed", {
      percent: 0,
      stageText: cancelled ? "⏹️ 上传已取消" : localizeUploadStageText(raw),
      error: cancelled ? "" : raw,
    });
    return;
  }
  if (control) control.poll = isFolder ? "folder" : "file";
  updateJob(jobId, {
    status:
      current.kind === "nas-folder" || current.kind === "browser-folder"
        ? "running"
        : "polling",
    percent: Math.max(
      current.percent,
      Math.max(0, Math.min(100, Math.round(percent))),
    ),
    stageText: view.stageText || current.stageText,
    currentFile: view.currentFile || current.currentFile,
    currentFilePercent: view.currentFilePercent,
    finishedFiles: view.finishedFiles,
    totalFiles: view.totalFiles || current.totalFiles,
    skippedFiles: view.skippedFiles,
    failedFiles: view.failedFiles,
    totalBytes: view.totalBytes || current.totalBytes,
    uploadedBytes: view.uploadedBytes || current.uploadedBytes,
  });
}

function startPolling(jobId: string, taskType: "file" | "folder") {
  const control = controls.get(jobId);
  if (!control) return;
  control.poll = taskType;
  ensurePollTimer();
}

export function startNasUploadJob(
  paths: string[],
  parentId: string,
  options: { customName?: string } = {},
): string {
  const clean = paths.map((path) => path.trim()).filter(Boolean);
  const title =
    clean.length === 1
      ? (clean[0] ?? "").split("/").filter(Boolean).pop() || "NAS 文件"
      : `${clean.length} 个 NAS 文件`;
  const job = createJob("nas-files", title, {
    percent: 5,
    stageText: "正在准备上传...",
    totalFiles: clean.length,
  });
  const control: JobControl = {
    abort: new AbortController(),
    cancelled: false,
    local: false,
    poll: null,
  };
  controls.set(job.id, control);
  void (async () => {
    if (clean.length === 0) {
      finalizeJob(job.id, "failed", {
        percent: 0,
        stageText: "请先选择 NAS 上的文件",
        error: "请先选择 NAS 上的文件",
      });
      return;
    }
    try {
      const result = await startNasFilesUpload(
        clean,
        parentId,
        options.customName,
        control.abort.signal,
      );
      if (result.warnings.length > 0) {
        if (result.count > 0) {
          const message = `已添加 ${result.count} 个上传任务，${result.warnings.length} 个未添加：${result.warnings[0] ?? ""}`;
          finalizeJob(job.id, "partial", {
            percent: 100,
            stageText: message,
            warnings: result.warnings,
            error: result.warnings.join("；"),
          });
          return;
        }
        throw new Error(result.warnings.join("；") || "发起上传失败");
      }
      if (clean.length === 1 && result.uploadId) {
        updateJob(job.id, {
          status: "polling",
          percent: 10,
          stageText: "已创建上传任务，正在等待云端处理...",
          serverUploadId: result.uploadId,
        });
        startPolling(job.id, "file");
        return;
      }
      if (result.count <= 0) throw new Error("发起上传失败");
      finalizeJob(job.id, "completed", {
        percent: 100,
        stageText: `✅ 已成功添加 ${result.count} 个上传任务！`,
      });
    } catch (error) {
      const message = errorMessage(error, "发起上传失败");
      finalizeJob(job.id, "failed", {
        percent: 0,
        stageText: localizeUploadStageText(message),
        error: message,
      });
    }
  })();
  return job.id;
}

function isAbortLike(error: unknown, control: JobControl): boolean {
  if (control.cancelled) return true;
  if (error instanceof DOMException && error.name === "AbortError") return true;
  if (error && typeof error === "object") {
    const name = (error as { name?: string }).name;
    if (name === "AbortError") return true;
    const payload = (error as { payload?: unknown }).payload;
    if (
      payload &&
      typeof payload === "object" &&
      (payload as { cancelled?: unknown }).cancelled === true
    )
      return true;
  }
  return false;
}

export function startBrowserFilesJob(files: File[], parentId: string): string {
  const list = [...files];
  const title =
    list.length === 1
      ? list[0]?.name || "本机文件"
      : `${list.length} 个本机文件`;
  const job = createJob("browser-files", title, {
    percent: 0,
    stageText: "正在准备上传...",
    totalFiles: list.length,
    totalBytes: list.reduce((sum, file) => sum + (file.size || 0), 0),
  });
  const control: JobControl = {
    abort: new AbortController(),
    cancelled: false,
    local: true,
    poll: null,
  };
  controls.set(job.id, control);
  void (async () => {
    if (list.length === 0) {
      finalizeJob(job.id, "failed", {
        percent: 0,
        stageText: "请先选择要上传的本机文件",
        error: "请先选择要上传的本机文件",
      });
      return;
    }
    try {
      if (list.length === 1) {
        const file = list[0];
        if (!file) return;
        updateJob(job.id, {
          percent: 5,
          stageText: "正在准备上传...",
          currentFile: file.name,
        });
        const result = await uploadBrowserFile(
          file,
          parentId,
          (loaded, total) => {
            updateJob(job.id, {
              percent: singleBrowserProgress(loaded, total),
              uploadedBytes: loaded,
              totalBytes: total || file.size,
              stageText: `正在传输文件至 NAS 暂存 (${formatBytes(loaded)} / ${formatBytes(total)})...`,
            });
          },
          control.abort.signal,
        );
        if (control.cancelled) {
          finalizeJob(job.id, "cancelled", {
            percent: 0,
            stageText: "⏹️ 上传已取消",
          });
          return;
        }
        if (result.uploadId) {
          control.local = false;
          updateJob(job.id, {
            status: "polling",
            percent: Math.max(50, singleBrowserPollProgress(0)),
            stageText: "文件已送达 NAS，正在云端校验入库...",
            serverUploadId: result.uploadId,
          });
          startPolling(job.id, "file");
          return;
        }
        finalizeJob(job.id, "completed", {
          percent: 100,
          stageText: "✅ 文件上传成功！",
        });
        return;
      }

      let successCount = 0;
      let failCount = 0;
      const failures: { name: string; message: string }[] = [];
      const total = list.length;
      for (let index = 0; index < total; index += 1) {
        if (control.cancelled) break;
        const file = list[index];
        if (!file) continue;
        updateJob(job.id, {
          percent: batchProgress(index, total, 0),
          currentFile: file.name,
          stageText: `正在传输文件 (${index + 1}/${total}): ${file.name} (${formatBytes(file.size)})...`,
        });
        try {
          await uploadBrowserFile(
            file,
            parentId,
            (loaded, totalBytes) => {
              updateJob(job.id, {
                percent: batchProgress(
                  index,
                  total,
                  totalBytes > 0 ? loaded / totalBytes : 0,
                ),
                uploadedBytes: loaded,
                stageText: `正在传输文件 (${index + 1}/${total}): ${file.name} (${formatBytes(loaded)} / ${formatBytes(totalBytes)})...`,
              });
            },
            control.abort.signal,
          );
          successCount += 1;
        } catch (error) {
          if (isAbortLike(error, control)) break;
          failCount += 1;
          failures.push({
            name: file.name,
            message: errorMessage(error, "上传失败"),
          });
        }
      }
      if (control.cancelled) {
        finalizeJob(job.id, "cancelled", {
          percent: 0,
          stageText: "⏹️ 上传已取消",
        });
        return;
      }
      const summary = uploadBatchSummary({ successCount, failCount, failures });
      finalizeJob(job.id, failCount > 0 ? "partial" : "completed", {
        percent: 100,
        stageText: summary,
        finishedFiles: successCount,
        failedFiles: failCount,
        error: failures.map((f) => `${f.name}: ${f.message}`).join("；"),
      });
    } catch (error) {
      if (isAbortLike(error, control)) {
        finalizeJob(job.id, "cancelled", {
          percent: 0,
          stageText: "⏹️ 上传已取消",
        });
        return;
      }
      const message = errorMessage(error, "上传失败");
      finalizeJob(job.id, "failed", {
        percent: 0,
        stageText: localizeUploadStageText(message),
        error: message,
      });
    }
  })();
  return job.id;
}

export function startNasFolderJob(nasPath: string, parentId: string): string {
  const cleanPath = nasPath.trim();
  const segments = cleanPath.split("/").filter(Boolean);
  const title = segments[segments.length - 1] || "文件夹";
  const job = createJob("nas-folder", title, {
    percent: 5,
    stageText: "正在发起 NAS 文件夹扫描与建树...",
  });
  const control: JobControl = {
    abort: new AbortController(),
    cancelled: false,
    local: false,
    poll: null,
  };
  controls.set(job.id, control);
  void (async () => {
    if (!cleanPath) {
      finalizeJob(job.id, "failed", {
        percent: 0,
        stageText: "请先选择 NAS 上的文件夹",
        error: "请先选择 NAS 上的文件夹",
      });
      return;
    }
    try {
      const result = await startNasFolderUpload(
        cleanPath,
        parentId,
        control.abort.signal,
      );
      if (!result.uploadId) throw new Error("发起上传失败");
      updateJob(job.id, {
        status: "polling",
        percent: 10,
        stageText: "正在扫描目录...",
        serverUploadId: result.uploadId,
      });
      startPolling(job.id, "folder");
    } catch (error) {
      const message = errorMessage(error, "发起上传失败");
      finalizeJob(job.id, "failed", {
        percent: 0,
        stageText: `❌ ${localizeUploadStageText(message)}`,
        error: message,
      });
    }
  })();
  return job.id;
}

export function startBrowserFolderJob(
  data: BrowserFolderData,
  parentId: string,
): string {
  const job = createJob("browser-folder", data.folderName, {
    percent: 3,
    stageText: "正在同步网盘目录层级...",
    totalFiles: data.totalFiles,
    totalBytes: data.totalBytes,
  });
  const control: JobControl = {
    abort: new AbortController(),
    cancelled: false,
    local: true,
    poll: null,
  };
  controls.set(job.id, control);
  void (async () => {
    let uploadId = "";
    try {
      const init = await initBrowserFolderUpload(
        data,
        parentId,
        control.abort.signal,
      );
      uploadId = init.uploadId;
      const rootCloudId = init.dirMap[""] ?? parentId ?? "";
      const skipSet = new Set(init.skipList);
      const toUpload = data.files.filter((file) => !skipSet.has(file.relPath));
      updateJob(job.id, {
        status: "running",
        percent: Math.max(3, batchProgress(skipSet.size, data.totalFiles, 0)),
        stageText: "正在从本机浏览器流水线接收文件...",
        serverUploadId: uploadId,
        skippedFiles: skipSet.size,
        finishedFiles: skipSet.size,
        totalFiles: data.totalFiles,
      });
      startPolling(job.id, "folder");

      let cancelled = false;
      let failedCount = 0;
      const total = toUpload.length;
      for (let index = 0; index < total; index += 1) {
        if (control.cancelled) {
          cancelled = true;
          break;
        }
        const item = toUpload[index];
        if (!item) continue;
        updateJob(job.id, {
          currentFile: `正在传输 (${index + 1}/${total}): ${item.relPath}`,
          stageText: `正在传输文件 (${index + 1}/${total})...`,
        });
        const targetParentId = init.dirMap[item.dir] ?? rootCloudId;
        try {
          const result = await uploadBrowserFolderFile(
            uploadId,
            item.relPath,
            targetParentId,
            item.fileObj,
            (loaded, totalBytes) => {
              const fraction = totalBytes > 0 ? loaded / totalBytes : 0;
              const localPct = Math.max(
                5,
                Math.round(((index + fraction) / Math.max(1, total)) * 95),
              );
              const current = findJob(job.id);
              if (!current) return;
              updateJob(job.id, {
                percent: Math.max(current.percent, localPct),
                currentFilePercent:
                  totalBytes > 0 ? Math.round(fraction * 100) : 0,
              });
            },
            control.abort.signal,
          );
          if (result.cancelled) {
            cancelled = true;
            break;
          }
          if (!result.ok) failedCount += 1;
        } catch (error) {
          if (
            control.cancelled ||
            isAbortLike(error, control) ||
            isBrowserFileCancelledError(error)
          ) {
            cancelled = true;
            break;
          }
          failedCount += 1;
        }
      }
      if (control.cancelled) cancelled = true;

      // Always close the browser folder task so the server task stops running.
      try {
        await finishBrowserFolderUpload(uploadId);
      } catch {
        /* final status refresh below still reflects server state */
      }
      control.local = false;
      control.poll = null;
      try {
        const controller = new AbortController();
        const view = await fetchUploadStatus(
          uploadId,
          "folder",
          controller.signal,
        );
        applyStatusToJob(job.id, view);
        const after = findJob(job.id);
        if (after && !isTerminalJobStatus(after.status)) {
          // finish-browser already closed the task; never leave the modal
          // stuck polling a stale non-terminal snapshot.
          const controlAfter = controls.get(job.id);
          if (controlAfter) controlAfter.poll = null;
          if (cancelled) {
            finalizeJob(job.id, "cancelled", {
              percent: 0,
              stageText: "⏹️ 上传已取消",
            });
          } else if (failedCount > 0) {
            finalizeJob(job.id, "partial", {
              percent: 100,
              stageText: `⚠️ 文件夹上传完成（${failedCount} 个文件失败）`,
              failedFiles: failedCount,
            });
          } else {
            finalizeJob(job.id, "completed", {
              percent: 100,
              stageText: view.stageText || "✅ 文件夹全部文件入库成功！",
            });
          }
        }
      } catch {
        if (cancelled) {
          finalizeJob(job.id, "cancelled", {
            percent: 0,
            stageText: "⏹️ 上传已取消",
          });
        } else if (failedCount > 0) {
          finalizeJob(job.id, "partial", {
            percent: 100,
            stageText: `⚠️ 文件夹上传完成（${failedCount} 个文件失败）`,
            failedFiles: failedCount,
          });
        } else {
          finalizeJob(job.id, "failed", {
            percent: 0,
            stageText: "❌ 文件夹上传状态读取失败",
            error: "文件夹上传状态读取失败",
          });
        }
      }
    } catch (error) {
      if (uploadId) {
        try {
          await finishBrowserFolderUpload(uploadId);
        } catch {
          /* ignore */
        }
      }
      if (isAbortLike(error, control) || control.cancelled) {
        finalizeJob(job.id, "cancelled", {
          percent: 0,
          stageText: "⏹️ 上传已取消",
        });
        return;
      }
      const message = errorMessage(error, "本机文件夹上传出错");
      finalizeJob(job.id, "failed", {
        percent: 0,
        stageText: `❌ ${localizeUploadStageText(message)}`,
        error: message,
      });
    }
  })();
  return job.id;
}

export async function cancelUploadJob(jobId: string): Promise<void> {
  const job = findJob(jobId);
  if (!job || isTerminalJobStatus(job.status)) return;
  const control = controls.get(jobId);
  const local = control?.local === true;
  if (control) {
    control.cancelled = true;
    control.poll = null;
    control.abort.abort();
  }
  if (job.serverUploadId) {
    try {
      await cancelUploadTask(job.serverUploadId);
    } catch {
      /* local state still reflects the cancellation attempt */
    }
  }
  if (!local) {
    finalizeJob(jobId, "cancelled", {
      percent: 0,
      stageText: "⏹️ 上传已取消",
    });
  }
}

export function clearFinishedUploadJobs() {
  const removed = jobs.filter((job) => isTerminalJobStatus(job.status));
  for (const job of removed) controls.delete(job.id);
  jobs = jobs.filter((job) => !isTerminalJobStatus(job.status));
  emit();
}

/** Aborts any in-flight local upload pipeline and forgets local jobs. */
export function resetUploadJobs() {
  if (pollTimer !== undefined) {
    window.clearTimeout(pollTimer);
    pollTimer = undefined;
  }
  pollActiveController?.abort();
  pollActiveController = undefined;
  for (const control of controls.values()) {
    control.cancelled = true;
    control.abort.abort();
  }
  controls.clear();
  jobs = [];
  emit();
}

if (typeof window !== "undefined") {
  window.addEventListener(sessionExpired, () => resetUploadJobs());
}
