import { useCallback, useEffect, useRef, useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { Dialog, useNotify } from "../../shared/ui";
import { classifyUploadTasks } from "../uploads/model";
import { fetchUploads } from "../uploads/api";
import type { UploadTask } from "../uploads/model";
import {
  publishDownloadsSummary,
  useDownloadsSummaryOwner,
} from "../../app/TransferSummary";
import { fetchDownloadSummary, postTransferActionRequest } from "./api";
import { errorMessage } from "./format";
import { Icon } from "./icons";
import {
  activeDownloads,
  clampConcurrency,
  CONCURRENCY_DEFAULT,
  defaultDeleteFileChecked,
  doneDownloads,
  downloadRowView,
  evaluateTransferAction,
  type DownloadTask,
  type DownloadsSnapshot,
  type TransferAction,
} from "./model";
import { transferPollGroup, useGroupedPolledQuery } from "./pollGroup";
import {
  ensureTransferSettings,
  saveDownloadPrefs,
  useTransferSettings,
} from "./settingsStore";

export interface TransferCounts {
  downloadsActive: number;
  downloadsDone: number;
  uploadsActive: number;
  uploadsDone: number;
}

interface DownloadsFeed extends DownloadsSnapshot {
  uploads: UploadTask[];
  uploadsError: string;
}

type DeleteTarget =
  { kind: "single"; task: DownloadTask } | { kind: "all"; count: number };

const DOWNLOADS_KEY = ["transfers", "downloads"] as const;

async function loadDownloads(
  previous: DownloadsFeed | undefined,
  signal: AbortSignal,
): Promise<DownloadsFeed> {
  const snapshot = await fetchDownloadSummary(signal);
  let uploads = previous?.uploads ?? [];
  let uploadsError = "";
  try {
    uploads = await fetchUploads(signal);
  } catch (cause) {
    if (signal.aborted) throw cause;
    uploadsError = errorMessage(cause, "加载上传任务失败");
  }
  return { ...snapshot, uploads, uploadsError };
}

function badgeClass(badge: string): string {
  switch (badge) {
    case "success":
      return "status-success";
    case "warning":
      return "status-warning";
    case "failed":
      return "status-failed";
    case "dim":
      return "status-dim";
    default:
      return "status-active";
  }
}

export function DownloadsSection({
  onCounts,
}: {
  onCounts?: (counts: TransferCounts) => void;
}) {
  const notify = useNotify();
  const client = useQueryClient();
  const settingsState = useTransferSettings();
  const settings = settingsState.settings;
  const [tab, setTab] = useState<"active" | "done">("active");
  const [concurrencyDraft, setConcurrencyDraft] = useState(() =>
    String(settings?.max_concurrent_downloads ?? CONCURRENCY_DEFAULT),
  );
  const [pendingKeys, setPendingKeys] = useState<ReadonlySet<string>>(
    () => new Set<string>(),
  );
  const pendingRef = useRef<Set<string>>(new Set());
  const [actionError, setActionError] = useState("");
  const [deleteTarget, setDeleteTarget] = useState<DeleteTarget | null>(null);
  const [deleteChecked, setDeleteChecked] = useState(false);
  const [deleteBusy, setDeleteBusy] = useState(false);
  const [deleteError, setDeleteError] = useState("");
  const deleteRef = useRef(false);

  useDownloadsSummaryOwner(true);

  const query = useGroupedPolledQuery(
    transferPollGroup,
    DOWNLOADS_KEY,
    loadDownloads,
    1500,
    0.2,
  );
  const { data, error, refresh } = query;

  useEffect(() => {
    if (data && !error) publishDownloadsSummary(data.summary);
  }, [data, error]);

  useEffect(() => {
    if (settingsState.status === "idle") {
      void ensureTransferSettings().catch(() => {});
    }
  }, [settingsState.status]);

  const storeConcurrent =
    settings?.max_concurrent_downloads ?? CONCURRENCY_DEFAULT;
  useEffect(() => {
    setConcurrencyDraft(String(storeConcurrent));
  }, [storeConcurrent]);

  const downloads = data?.downloads ?? [];
  const activeList = activeDownloads(downloads);
  const doneList = doneDownloads(downloads);

  useEffect(() => {
    if (!data) return;
    const uploads = classifyUploadTasks(data.uploads);
    onCounts?.({
      downloadsActive: activeList.length,
      downloadsDone: doneList.length,
      uploadsActive: uploads.active.length,
      uploadsDone: uploads.done.length,
    });
  }, [data, activeList.length, doneList.length, onCounts]);

  const syncPending = useCallback(() => {
    setPendingKeys(new Set(pendingRef.current));
  }, []);

  const optimisticUpdate = useCallback(
    (taskId: string, patch: Partial<DownloadTask>) => {
      client.setQueryData<DownloadsFeed>(DOWNLOADS_KEY, (previous) =>
        previous
          ? {
              ...previous,
              downloads: previous.downloads.map((task) =>
                task.taskId === taskId ? { ...task, ...patch } : task,
              ),
            }
          : previous,
      );
    },
    [client],
  );

  async function runRowAction(
    key: string,
    action: TransferAction,
    body: Record<string, unknown>,
    opts: { deleteFile?: boolean } = {},
  ): Promise<boolean> {
    if (pendingRef.current.has(key)) return false;
    pendingRef.current.add(key);
    syncPending();
    setActionError("");
    try {
      const payload = await postTransferActionRequest(action, body);
      const outcome = evaluateTransferAction(action, payload, opts);
      notify(outcome.message);
      if (outcome.ok) {
        if (action === "pause") {
          optimisticUpdate(String(body.taskId ?? ""), {
            status: "paused",
            speed: "已暂停",
            eta: "--",
          });
        } else if (action === "resume") {
          optimisticUpdate(String(body.taskId ?? ""), {
            status: "pending",
            speed: "排队等待中",
            eta: "--",
          });
        }
        return true;
      }
      setActionError(outcome.message);
      return false;
    } catch (cause) {
      const base = errorMessage(cause, "网络错误");
      let message = `操作失败或没有可处理的任务，请刷新后重试（${base}）`;
      if (action === "pause") message = `暂停失败：${base}`;
      if (action === "resume") message = `继续失败：${base}`;
      notify(message);
      setActionError(message);
      return false;
    } finally {
      pendingRef.current.delete(key);
      syncPending();
      refresh();
    }
  }

  async function commitConcurrency() {
    const next = clampConcurrency(concurrencyDraft);
    setConcurrencyDraft(String(next));
    if (next === storeConcurrent) return;
    if (pendingRef.current.has("concurrency")) return;
    pendingRef.current.add("concurrency");
    syncPending();
    setActionError("");
    try {
      await saveDownloadPrefs({ max_concurrent_downloads: next });
      notify(`已将同时下载任务上限设为 ${next} 个`);
    } catch (cause) {
      setConcurrencyDraft(String(storeConcurrent));
      const message = `保存并发设置失败：${errorMessage(cause, "保存失败")}`;
      notify(message);
      setActionError(message);
    } finally {
      pendingRef.current.delete("concurrency");
      syncPending();
      refresh();
    }
  }

  function openDelete(task: DownloadTask) {
    setDeleteTarget({ kind: "single", task });
    setDeleteChecked(defaultDeleteFileChecked(task.status));
    setDeleteError("");
  }

  function openClear() {
    if (doneList.length === 0) {
      notify("当前没有可清空的已完成/历史记录");
      return;
    }
    setDeleteTarget({ kind: "all", count: doneList.length });
    setDeleteChecked(false);
    setDeleteError("");
  }

  async function confirmDelete() {
    if (!deleteTarget || deleteRef.current) return;
    deleteRef.current = true;
    setDeleteBusy(true);
    setDeleteError("");
    const deleteFile = deleteChecked;
    const action: TransferAction =
      deleteTarget.kind === "single" ? "delete" : "clear-completed";
    const body: Record<string, unknown> =
      deleteTarget.kind === "single"
        ? { taskId: deleteTarget.task.taskId, deleteFile }
        : { deleteFile };
    try {
      const payload = await postTransferActionRequest(action, body);
      const outcome = evaluateTransferAction(action, payload, { deleteFile });
      notify(outcome.message);
      if (outcome.ok) {
        setDeleteTarget(null);
        setActionError("");
      } else {
        setDeleteError(outcome.message);
        setActionError(outcome.message);
      }
    } catch (cause) {
      const message = `删除失败：${errorMessage(cause, "网络错误")}`;
      setDeleteError(message);
      setActionError(message);
      notify(message);
    } finally {
      deleteRef.current = false;
      setDeleteBusy(false);
      refresh();
    }
  }

  async function copyPath(pathText: string) {
    if (!pathText) return;
    try {
      if (navigator.clipboard && navigator.clipboard.writeText) {
        await navigator.clipboard.writeText(pathText);
        notify("已复制保存路径");
        return;
      }
    } catch {
      /* fall through to execCommand fallback */
    }
    try {
      const textArea = document.createElement("textarea");
      textArea.value = pathText;
      textArea.style.position = "fixed";
      textArea.style.opacity = "0";
      textArea.setAttribute("readonly", "");
      document.body.appendChild(textArea);
      textArea.select();
      const ok = document.execCommand("copy");
      document.body.removeChild(textArea);
      notify(ok ? "已复制保存路径" : "复制失败，请手动选择路径复制");
    } catch {
      notify("复制失败，请手动选择路径复制");
    }
  }

  const displayList = tab === "active" ? activeList : doneList;
  const rowBusy = (taskId: string) =>
    Array.from(pendingKeys).some((key) => key.endsWith(`:${taskId}`));
  const cancelAllBusy = pendingKeys.has("cancel-all");

  let pendingIndex = 0;

  return (
    <div role="tabpanel" aria-label="下载任务">
      <div className="transfer-filters">
        <fieldset className="transfer-tabs" aria-label="下载任务筛选">
          <button
            type="button"
            className={
              tab === "active" ? "transfer-filter active" : "transfer-filter"
            }
            aria-pressed={tab === "active"}
            onClick={() => setTab("active")}
          >
            进行中 <span>{activeList.length}</span>
          </button>
          <button
            type="button"
            className={
              tab === "done" ? "transfer-filter active" : "transfer-filter"
            }
            aria-pressed={tab === "done"}
            onClick={() => setTab("done")}
          >
            历史记录 <span>{doneList.length}</span>
          </button>
        </fieldset>
        <div className="transfer-controls">
          <label className="transfer-concurrency">
            同时下载
            <input
              type="number"
              min={1}
              max={16}
              aria-label="同时下载任务上限"
              value={concurrencyDraft}
              onChange={(event) => setConcurrencyDraft(event.target.value)}
              onBlur={() => void commitConcurrency()}
              onKeyDown={(event) => {
                if (event.key === "Enter") event.currentTarget.blur();
              }}
            />
            个
          </label>
          {tab === "active" && activeList.length > 0 && !error ? (
            <button
              type="button"
              className="btn-secondary btn-sm"
              title="取消全部下载任务"
              disabled={cancelAllBusy}
              onClick={() => void runRowAction("cancel-all", "cancel-all", {})}
            >
              <Icon name="cancel" /> 全部取消
            </button>
          ) : null}
          {tab === "done" && doneList.length > 0 && !error ? (
            <button
              type="button"
              className="btn-secondary btn-sm"
              title="清空已完成、取消及失败的下载记录"
              onClick={openClear}
            >
              <Icon name="delete" /> 清空下载历史
            </button>
          ) : null}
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
          <p className="transfer-state__title">加载下载任务失败</p>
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
          <p className="transfer-state__title">正在加载下载任务…</p>
        </div>
      )}
      {!error && data && displayList.length === 0 && (
        <div role="status" className="transfer-state transfer-state--empty">
          <div className="transfer-state__icon">
            <Icon name={tab === "active" ? "download" : "history"} />
          </div>
          <p className="transfer-state__title">
            {tab === "active" ? "暂无正在进行的下载任务" : "暂无下载历史"}
          </p>
          <p className="transfer-state__desc">
            {tab === "active"
              ? "新的下载任务会显示在这里"
              : "已完成、失败或取消的下载任务会保留在这里"}
          </p>
        </div>
      )}
      {!error && data && displayList.length > 0 && (
        <ul id="transfersListContainer" className="task-list-container">
          {displayList.map((task) => {
            let queuePos = "";
            if (task.status === "pending") {
              pendingIndex += 1;
              queuePos = String(pendingIndex);
            }
            const view = downloadRowView(task, queuePos);
            const busy = rowBusy(task.taskId);
            return (
              <li
                key={task.taskId}
                className={`transfer-row transfer-row--${view.statusKey}`}
                data-status={view.statusKey}
              >
                <div className="transfer-row__main">
                  <span className="transfer-row__icon" aria-hidden="true">
                    <Icon name="file" size={20} />
                  </span>
                  <div className="transfer-row__body">
                    <span className="transfer-row__name" title={task.fileName}>
                      {task.fileName}
                    </span>
                    {view.pathText ? (
                      <span className="transfer-row__path">
                        <span>保存路径:</span>
                        <code title={view.pathText}>{view.pathText}</code>
                        <button
                          type="button"
                          className="btn-sm btn-icon transfer-action-btn transfer-path-copy"
                          title="复制保存路径"
                          aria-label="复制保存路径"
                          onClick={() => void copyPath(view.pathText)}
                        >
                          <Icon name="copy" />
                        </button>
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
                      {view.percent}%
                    </span>
                  </div>
                  <div
                    className="progress-bar-bg transfer-row__bar"
                    role="progressbar"
                    aria-label="下载进度"
                    aria-valuemin={0}
                    aria-valuemax={100}
                    aria-valuenow={view.percent}
                  >
                    <div
                      className={
                        view.statusKey === "completed"
                          ? "progress-bar-fill"
                          : "progress-bar-fill"
                      }
                      style={{ width: `${view.percent}%` }}
                    />
                  </div>
                  <span className="transfer-row__meta-item">
                    {view.sizeText}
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
                  {view.pausedNote ? <span>可点击「继续」断点续传</span> : null}
                  {view.errorText ? (
                    <span className="transfer-row__error transfer-row__meta-item">
                      原因: {view.errorText}
                    </span>
                  ) : null}
                  {view.showMetaPlaceholder ? <span>—</span> : null}
                </div>
                <div className="transfer-row__actions">
                  {view.canRetry ? (
                    <button
                      type="button"
                      className="btn-sm btn-icon transfer-action-btn"
                      title="重试下载"
                      aria-label={`重试下载 ${task.fileName}`}
                      disabled={busy}
                      onClick={() =>
                        void runRowAction(`retry:${task.taskId}`, "retry", {
                          taskId: task.taskId,
                        })
                      }
                    >
                      <Icon name="retry" />
                    </button>
                  ) : null}
                  {view.canPause ? (
                    <button
                      type="button"
                      className="btn-sm btn-icon transfer-action-btn"
                      title="暂停下载"
                      aria-label={`暂停下载 ${task.fileName}`}
                      disabled={busy}
                      onClick={() =>
                        void runRowAction(`pause:${task.taskId}`, "pause", {
                          taskId: task.taskId,
                        })
                      }
                    >
                      <Icon name="pause" />
                    </button>
                  ) : null}
                  {view.canResume ? (
                    <button
                      type="button"
                      className="btn-sm btn-icon transfer-action-btn"
                      title="继续下载"
                      aria-label={`继续下载 ${task.fileName}`}
                      disabled={busy}
                      onClick={() =>
                        void runRowAction(`resume:${task.taskId}`, "resume", {
                          taskId: task.taskId,
                        })
                      }
                    >
                      <Icon name="resume" />
                    </button>
                  ) : null}
                  {view.canCancel ? (
                    <button
                      type="button"
                      className="btn-sm btn-icon transfer-action-btn transfer-action-btn--delete"
                      title="取消下载"
                      aria-label={`取消下载 ${task.fileName}`}
                      disabled={busy}
                      onClick={() =>
                        void runRowAction(`cancel:${task.taskId}`, "cancel", {
                          taskId: task.taskId,
                          reportResult: true,
                        })
                      }
                    >
                      <Icon name="cancel" />
                    </button>
                  ) : null}
                  <button
                    type="button"
                    className="btn-sm btn-icon transfer-action-btn transfer-action-btn--delete"
                    title="删除任务"
                    aria-label={`删除任务 ${task.fileName}`}
                    disabled={busy}
                    onClick={() => openDelete(task)}
                  >
                    <Icon name="delete" />
                  </button>
                </div>
              </li>
            );
          })}
        </ul>
      )}

      {deleteTarget
        ? (() => {
            const batch = deleteTarget.kind !== "single";
            const header = (
              <div
                className="modal-header"
                style={{
                  borderBottom: "1px solid var(--border-subtle)",
                  paddingBottom: "12px",
                  marginBottom: "14px",
                }}
              >
                <div
                  style={{
                    display: "flex",
                    alignItems: "center",
                    gap: "8px",
                    fontWeight: 700,
                    fontSize: "15px",
                    color: "#ef4444",
                  }}
                >
                  <span>🗑️</span>
                  <span
                    id="deleteTransferModalTitle"
                    role="heading"
                    aria-level={2}
                  >
                    {batch ? "清空已完成与历史记录" : "删除下载任务"}
                  </span>
                </div>
                <button
                  type="button"
                  className="close-btn"
                  aria-label="关闭"
                  onClick={() => {
                    if (!deleteRef.current) setDeleteTarget(null);
                  }}
                >
                  &times;
                </button>
              </div>
            );
            return (
              <Dialog
                header={header}
                labelledBy="deleteTransferModalTitle"
                backdropId="deleteTransferModal"
                raw
                hideCancel
                modalStyle={{
                  width: "460px",
                  maxWidth: "95vw",
                  borderRadius: "14px",
                  padding: "22px",
                }}
                busy={deleteBusy}
                onClose={() => {
                  if (!deleteRef.current) setDeleteTarget(null);
                }}
                footerStyle={{
                  display: "flex",
                  justifyContent: "flex-end",
                  gap: "10px",
                  marginTop: "16px",
                  borderTop: "1px solid var(--border-subtle)",
                  paddingTop: "12px",
                }}
                footer={
                  <>
                    <button
                      type="button"
                      className="btn-secondary"
                      disabled={deleteBusy}
                      onClick={() => setDeleteTarget(null)}
                    >
                      取消
                    </button>
                    <button
                      type="button"
                      className="btn-danger"
                      id="confirmDeleteTransferBtn"
                      disabled={deleteBusy}
                      onClick={() => void confirmDelete()}
                      style={{
                        padding: "7px 18px",
                        borderRadius: "8px",
                        background: "#ef4444",
                        color: "white",
                        border: "none",
                        fontWeight: 600,
                        cursor: "pointer",
                      }}
                    >
                      {deleteBusy ? "正在删除..." : "确定删除"}
                    </button>
                  </>
                }
              >
                <div>
                  <div
                    style={{
                      fontSize: 14,
                      color: "var(--text)",
                      marginBottom: 8,
                      wordBreak: "break-all",
                    }}
                  >
                    <span id="deleteTransferPromptLabel">
                      {batch
                        ? "确定要清空全部已完成、已取消及失败的下载任务吗？"
                        : "确定要删除以下下载任务吗？"}
                    </span>
                    <br />
                    <strong
                      id="deleteTransferTaskName"
                      style={{
                        color: "var(--text)",
                        display: "inline-block",
                        marginTop: 6,
                      }}
                    >
                      {batch
                        ? `共 ${deleteTarget.count} 条下载任务记录`
                        : deleteTarget.task.fileName}
                    </strong>
                  </div>
                  {!batch && deleteTarget.task.path ? (
                    <div
                      id="deleteTransferPathWrap"
                      style={{
                        fontSize: 12,
                        color: "var(--text-muted)",
                        wordBreak: "break-all",
                        marginBottom: 12,
                        padding: "6px 10px",
                        background: "var(--bg-input)",
                        borderRadius: 6,
                        fontFamily: "monospace",
                      }}
                    >
                      NAS 路径:{" "}
                      <span id="deleteTransferFilePath">
                        {deleteTarget.task.path}
                      </span>
                    </div>
                  ) : null}
                  <div
                    style={{
                      display: "flex",
                      alignItems: "center",
                      gap: 8,
                      margin: "14px 0",
                      padding: "10px 12px",
                      background: "var(--bg-subtle)",
                      borderRadius: 8,
                      border: "1px solid var(--border)",
                    }}
                  >
                    <input
                      id="deleteTransferFileCheckbox"
                      disabled={deleteBusy}
                      type="checkbox"
                      checked={deleteChecked}
                      onChange={(event) =>
                        setDeleteChecked(event.target.checked)
                      }
                      style={{
                        cursor: "pointer",
                        width: 16,
                        height: 16,
                        accentColor: "#ef4444",
                      }}
                    />
                    <label
                      htmlFor="deleteTransferFileCheckbox"
                      style={{
                        fontSize: 13,
                        color: "var(--text)",
                        cursor: "pointer",
                        userSelect: "none",
                        fontWeight: 500,
                      }}
                    >
                      同时删除 NAS 硬盘上的对应文件（含未完成临时分片）
                    </label>
                  </div>
                  {deleteError ? (
                    <p role="alert" className="legacy-error">
                      {deleteError}
                    </p>
                  ) : null}
                </div>
              </Dialog>
            );
          })()
        : null}
    </div>
  );
}
