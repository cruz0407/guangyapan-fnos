import { useEffect, useMemo, useRef, useState } from "react";
import { Dialog, useNotify } from "../../shared/ui";
import { formatBytes, errorMessage } from "../transfers/format";
import { Icon } from "../transfers/icons";
import {
  transferPollGroup,
  useGroupedPolledQuery,
} from "../transfers/pollGroup";
import {
  ensureTransferSettings,
  useTransferSettings,
} from "../transfers/settingsStore";

import { cancelUploadTask, clearCompletedUploads, fetchUploads } from "./api";
import {
  cancelUploadJob,
  getUploadJobs,
  isTerminalJobStatus,
} from "./controller";
import { FolderUploadDialog } from "./FolderUploadDialog";
import {
  classifyUploadTasks,
  localizeUploadStageText,
  uploadRowView,
  type UploadTask,
} from "./model";
import { UploadDialog } from "./UploadDialog";

export interface UploadTarget {
  parentId: string;
  label: string;
}

export interface UploadsPanelProps {
  target?: UploadTarget;
  onChooseTarget?: () => void;
  onActiveCount?: (active: number) => void;
  onOpenTransfers?: () => void;
}

type CancelConfirm =
  { kind: "single"; task: UploadTask } | { kind: "all"; count: number };

const UPLOADS_KEY = ["transfers", "uploads", "list"] as const;

async function loadUploads(
  _previous: UploadTask[] | undefined,
  signal: AbortSignal,
): Promise<UploadTask[]> {
  return fetchUploads(signal);
}

function badgeClass(badge: string): string {
  switch (badge) {
    case "success":
      return "status-success";
    case "warning":
      return "status-warning";
    case "danger":
    case "failed":
      return "status-failed";
    case "dim":
      return "status-dim";
    default:
      return "status-active";
  }
}

export function UploadsPanel({
  target,
  onChooseTarget,
  onActiveCount,
  onOpenTransfers,
}: UploadsPanelProps = {}) {
  const notify = useNotify();
  const settingsState = useTransferSettings();
  const settings = settingsState.settings;
  const stagingDir = settings?.download_dir ?? "--";
  const defaultDir = settings?.download_dir ?? "";
  const targetParentId = target?.parentId ?? "";
  const targetLabel = target?.label ?? "全部文件";

  const [tab, setTab] = useState<"active" | "done">("active");
  const [uploadOpen, setUploadOpen] = useState(false);
  const [folderOpen, setFolderOpen] = useState(false);
  const [pendingKeys, setPendingKeys] = useState<ReadonlySet<string>>(
    () => new Set<string>(),
  );
  const pendingRef = useRef<Set<string>>(new Set());
  const [actionError, setActionError] = useState("");
  const [confirm, setConfirm] = useState<CancelConfirm | null>(null);
  const [confirmBusy, setConfirmBusy] = useState(false);
  const [confirmError, setConfirmError] = useState("");
  const confirmRef = useRef(false);

  const query = useGroupedPolledQuery(
    transferPollGroup,
    UPLOADS_KEY,
    loadUploads,
    1500,
    0.2,
  );
  const { data, error, refresh } = query;

  useEffect(() => {
    if (settingsState.status === "idle") {
      void ensureTransferSettings().catch(() => {});
    }
  }, [settingsState.status]);

  const tasks = useMemo(() => data ?? [], [data]);
  const { active, done } = useMemo(() => classifyUploadTasks(tasks), [tasks]);

  useEffect(() => {
    if (data) onActiveCount?.(active.length);
  }, [data, active.length, onActiveCount]);

  const syncPending = () => setPendingKeys(new Set(pendingRef.current));

  function openCancel(task: UploadTask) {
    setConfirm({ kind: "single", task });
    setConfirmError("");
  }

  function openCancelAll() {
    if (active.length === 0) return;
    setConfirm({ kind: "all", count: active.length });
    setConfirmError("");
  }

  async function confirmCancel() {
    if (!confirm || confirmRef.current) return;
    confirmRef.current = true;
    setConfirmBusy(true);
    setConfirmError("");
    try {
      if (confirm.kind === "single") {
        const ok = await cancelUploadTask(confirm.task.id);
        if (ok) {
          notify("已发起取消上传请求");
          setConfirm(null);
        } else {
          const message = "取消失败：任务已结束或不存在，请刷新后重试";
          setConfirmError(message);
          setActionError(message);
          notify(message);
        }
      } else {
        let failCount = 0;
        for (const task of active) {
          try {
            const ok = await cancelUploadTask(task.id);
            if (!ok) failCount += 1;
          } catch {
            failCount += 1;
          }
        }
        for (const job of getUploadJobs()) {
          if (isTerminalJobStatus(job.status)) continue;
          try {
            await cancelUploadJob(job.id);
          } catch {
            /* local pipeline cancellation is best effort */
          }
        }
        const message = `已请求取消全部上传任务${
          failCount > 0 ? `（${failCount} 个取消失败）` : ""
        }`;
        notify(message);
        if (failCount > 0) setActionError(message);
        setConfirm(null);
      }
    } catch (cause) {
      const message = `取消失败：${errorMessage(cause, "网络错误")}`;
      setConfirmError(message);
      setActionError(message);
      notify(message);
    } finally {
      confirmRef.current = false;
      setConfirmBusy(false);
      refresh();
    }
  }

  async function clearHistory() {
    if (pendingRef.current.has("clear")) return;
    pendingRef.current.add("clear");
    syncPending();
    setActionError("");
    try {
      const cleared = await clearCompletedUploads();
      notify(`已清空 ${cleared} 条已完成记录`);
    } catch (cause) {
      const message = `清空上传记录失败：${errorMessage(cause, "网络错误")}`;
      setActionError(message);
      notify(message);
    } finally {
      pendingRef.current.delete("clear");
      syncPending();
      refresh();
    }
  }

  const displayList = tab === "active" ? active : done;
  const clearBusy = pendingKeys.has("clear");
  const rowBusy = (taskId: string) =>
    Array.from(pendingKeys).some((key) => key.endsWith(`:${taskId}`));

  return (
    <div role="tabpanel" aria-label="上传任务">
      <div className="transfer-filters">
        <fieldset aria-label="上传任务筛选" className="transfer-tabs">
          <button
            type="button"
            aria-pressed={tab === "active"}
            className={
              tab === "active" ? "transfer-filter active" : "transfer-filter"
            }
            onClick={() => setTab("active")}
          >
            进行中 <span>{active.length}</span>
          </button>
          <button
            type="button"
            aria-pressed={tab === "done"}
            className={
              tab === "done" ? "transfer-filter active" : "transfer-filter"
            }
            onClick={() => setTab("done")}
          >
            历史记录 <span>{done.length}</span>
          </button>
        </fieldset>
        <div className="transfer-controls">
          {tab === "active" && active.length > 0 && !error ? (
            <button
              type="button"
              className="btn-secondary btn-sm"
              title="取消全部上传任务"
              onClick={openCancelAll}
            >
              <Icon name="cancel" /> 全部取消
            </button>
          ) : null}
          {tab === "done" && done.length > 0 && !error ? (
            <button
              type="button"
              className="btn-secondary btn-sm"
              title="清空已完成、取消及失败的上传记录"
              disabled={clearBusy}
              onClick={() => void clearHistory()}
            >
              <Icon name="delete" /> 清空上传历史
            </button>
          ) : null}
          <div className="transfer-upload-actions">
            <button
              type="button"
              className="btn-primary btn-sm"
              onClick={() => setUploadOpen(true)}
            >
              <Icon name="upload" /> 上传文件
            </button>
            <button
              type="button"
              className="btn-secondary btn-sm"
              onClick={() => setFolderOpen(true)}
            >
              <Icon name="folder" /> 上传文件夹
            </button>
          </div>
        </div>
      </div>

      {actionError ? (
        <p role="alert" className="legacy-alert">
          {actionError}
        </p>
      ) : null}

      <div
        className="transfer-list-head"
        aria-hidden="true"
        hidden={!!error || !data || displayList.length === 0}
      >
        <span>文件与路径</span>
        <span>状态与进度</span>
        <span>速度与剩余</span>
        <span>操作</span>
      </div>

      {error && (
        <div role="alert" className="transfer-state transfer-state--error">
          <div className="transfer-state__icon">
            <Icon name="error" />
          </div>
          <p className="transfer-state__title">加载上传任务失败</p>
          <p className="transfer-state__desc">{error.message}</p>
          <button
            type="button"
            className="btn-secondary btn-sm"
            onClick={() => refresh()}
          >
            重试
          </button>
        </div>
      )}
      {!error && !data && (
        <div role="status" className="transfer-state transfer-state--loading">
          <div className="transfer-state__icon">
            <Icon name="loading" />
          </div>
          <p className="transfer-state__title">正在加载上传任务…</p>
        </div>
      )}
      {!error && data && displayList.length === 0 && (
        <div role="status" className="transfer-state transfer-state--empty">
          <div className="transfer-state__icon">
            <Icon name={tab === "active" ? "upload" : "history"} />
          </div>
          <p className="transfer-state__title">
            {tab === "active" ? "暂无正在进行的上传任务" : "暂无上传历史"}
          </p>
          <p className="transfer-state__desc">
            {tab === "active"
              ? "新的上传任务会显示在这里"
              : "已完成、失败或取消的上传任务会保留在这里"}
          </p>
        </div>
      )}
      {!error && data && displayList.length > 0 && (
        <ul id="uploadTransfersListContainer" className="task-list-container">
          {displayList.map((task) => {
            const view = uploadRowView(task);
            const busy = rowBusy(task.id);
            return (
              <li
                key={task.id}
                className={`transfer-row transfer-row--${view.statusKey}`}
                data-status={view.statusKey}
              >
                <div className="transfer-row__main">
                  <span className="transfer-row__icon" aria-hidden="true">
                    <Icon name={view.isFolder ? "folder" : "file"} size={20} />
                  </span>
                  <div className="transfer-row__body">
                    <span className="transfer-row__name" title={view.title}>
                      {view.title}
                    </span>
                    <span className="transfer-row__source">
                      {view.sourceBadge}
                    </span>
                    {view.currentFile ? (
                      <span
                        className="transfer-row__meta-item transfer-row__meta-item--wide"
                        title={`当前文件: ${view.currentFile}`}
                      >
                        当前文件: {view.currentFile}
                      </span>
                    ) : null}
                  </div>
                </div>
                <div className="transfer-row__progress">
                  <div className="transfer-row__top">
                    <span
                      className={`status-badge transfer-row__badge ${badgeClass(view.badge)}`}
                    >
                      {view.statusText}
                    </span>
                    <span className="transfer-row__pct" aria-hidden="true">
                      {view.pctLabel}
                    </span>
                  </div>
                  <div
                    className="progress-bar-bg transfer-row__bar"
                    role="progressbar"
                    aria-label="上传进度"
                    aria-valuemin={0}
                    aria-valuemax={100}
                    aria-valuenow={view.pctWidth}
                  >
                    <div
                      className="progress-bar-fill"
                      style={{ width: `${view.pctWidth}%` }}
                    />
                  </div>
                  <span className="transfer-row__meta-item">
                    {view.isFolder ? (
                      <>
                        已同步:{" "}
                        <strong>
                          {task.finishedFiles} / {task.totalFiles}
                        </strong>{" "}
                        文件 ({formatBytes(task.finishedBytes)} /{" "}
                        {formatBytes(task.totalBytes)})
                        {task.skippedFiles > 0
                          ? ` · 秒传跳过: ${task.skippedFiles}`
                          : ""}
                        {task.failedFiles > 0 ? (
                          <span className="transfer-row__error">
                            {" "}
                            · 失败: {task.failedFiles}
                          </span>
                        ) : null}
                      </>
                    ) : (
                      <>
                        {formatBytes(task.uploadedBytes)} /{" "}
                        {formatBytes(task.fileSize)}
                        {view.stageText ? ` · ${view.stageText}` : ""}
                      </>
                    )}
                  </span>
                </div>
                <div className="transfer-row__meta">
                  {view.showSpeed ? (
                    <span>
                      <span>速度: </span>
                      <strong>{view.speedText}</strong>
                    </span>
                  ) : null}
                  {view.showEta ? <span>{view.etaText}</span> : null}
                  {view.showMetaPlaceholder ? <span>—</span> : null}
                </div>
                <div className="transfer-row__actions">
                  {view.canCancel ? (
                    <button
                      type="button"
                      className="btn-sm btn-icon transfer-action-btn transfer-action-btn--cancel"
                      title="取消上传"
                      aria-label={`取消上传 ${view.title}`}
                      disabled={busy}
                      onClick={() => openCancel(task)}
                    >
                      <Icon name="cancel" />
                    </button>
                  ) : null}
                </div>
              </li>
            );
          })}
        </ul>
      )}

      {confirm ? (
        <Dialog
          title={
            confirm.kind === "single" ? "取消上传任务？" : "取消全部上传任务？"
          }
          busy={confirmBusy}
          width="460px"
          action={
            <button
              type="button"
              className="btn-danger"
              disabled={confirmBusy}
              onClick={() => void confirmCancel()}
            >
              {confirmBusy ? "正在取消..." : "确定取消"}
            </button>
          }
          onClose={() => {
            if (!confirmRef.current) setConfirm(null);
          }}
        >
          <div className="legacy-stack">
            <p>
              {confirm.kind === "single"
                ? `确定要取消上传任务「${
                    confirm.task.taskType === "folder"
                      ? confirm.task.name
                      : confirm.task.fileName
                  }」吗？`
                : `确定要取消全部 ${confirm.count} 个正在进行的上传任务吗？`}
            </p>
            {confirmError ? (
              <p role="alert" className="legacy-error">
                {confirmError}
              </p>
            ) : null}
          </div>
        </Dialog>
      ) : null}

      {uploadOpen ? (
        <UploadDialog
          targetParentId={targetParentId}
          targetLabel={targetLabel}
          stagingDir={stagingDir}
          defaultDir={defaultDir}
          onChooseTarget={onChooseTarget}
          onClose={() => setUploadOpen(false)}
          onOpenTransfers={onOpenTransfers}
        />
      ) : null}
      {folderOpen ? (
        <FolderUploadDialog
          targetParentId={targetParentId}
          targetLabel={targetLabel}
          defaultDir={defaultDir}
          onChooseTarget={onChooseTarget}
          onClose={() => setFolderOpen(false)}
          onOpenTransfers={onOpenTransfers}
        />
      ) : null}
    </div>
  );
}

export default function UploadsPage() {
  return (
    <section aria-labelledby="uploads-title">
      <h1 id="uploads-title">网盘上传</h1>
      <UploadsPanel />
    </section>
  );
}

export { localizeUploadStageText };
