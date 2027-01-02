import { useCallback, useEffect, useRef, useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { usePolledQuery } from "../../shared/usePolledQuery";
import { Dialog, useNotify } from "../../shared/ui";
import { publishCloudActive } from "../../app/shellBadges";
import {
  clearFinishedCloudTasks,
  deleteCloudTask,
  listCloudTasks,
  pauseCloudTask,
  retryCloudTask,
} from "./api";
import {
  errorMessage,
  expireOptimisticTasks,
  formatBytes,
  formatDate,
  matchesTaskFilter,
  offlineTaskView,
  pauseUnsupportedReason,
  reconcileTasks,
  taskCounts,
  type OfflineTask,
  type TaskCollection,
  type TaskFilter,
} from "./model";
import { CloudAddDialog, type CloudAddSubmission } from "./CloudAddDialog";

const KEY = ["cloud", "tasks"] as const;
const POLL_MS = 5000;
const JITTER = 0.2;

const FILTERS: readonly {
  id: TaskFilter;
  label: string;
  count: "all" | "run" | "done" | "fail";
}[] = [
  { id: "all", label: "全部", count: "all" },
  { id: "running", label: "进行中", count: "run" },
  { id: "done", label: "已完成", count: "done" },
  { id: "failed", label: "失败", count: "fail" },
];

interface Props {
  /** Cross-domain download hand-off, wired by the integrator to feature B. */
  onDownloadToNas?: (fileId: string, fileName: string) => void;
}

function TaskItem({
  task,
  busy,
  onPause,
  onRetry,
  onDelete,
  onDownload,
}: {
  task: OfflineTask;
  busy: boolean;
  onPause: (task: OfflineTask) => void;
  onRetry: (task: OfflineTask) => void;
  onDelete: (task: OfflineTask) => void;
  onDownload?: (fileId: string, fileName: string) => void;
}) {
  const view = offlineTaskView(task);
  let badgeClass = "status-active";
  let badgeText = `下载中 ${view.progress}%`;
  if (view.isDone) {
    badgeClass = "status-success";
    badgeText = "已完成";
  } else if (view.isPartial) {
    badgeClass = "status-warning";
    badgeText = `部分完成 ${view.progress}%`;
  } else if (view.isPaused) {
    badgeClass = "status-warning";
    badgeText = `已暂停 ${view.progress}%`;
  } else if (view.isFailed) {
    badgeClass = "status-failed";
    badgeText = "任务失败";
  }
  const subCount = Array.isArray(view.task.files) ? view.task.files.length : 0;
  const canDownload =
    (view.isDone || view.isPartial) && Boolean(view.task.fileId);
  return (
    <div className="task-card">
      <div className="task-card-header">
        <div className="task-title" title={view.fileName}>
          <span style={{ marginRight: 6 }}>⚡</span>
          <span>{view.fileName}</span>
        </div>
        <div
          style={{
            display: "flex",
            gap: 8,
            alignItems: "center",
            flexWrap: "wrap",
          }}
        >
          <span className={`status-badge ${badgeClass}`}>{badgeText}</span>
          {view.isRunning && (
            <button
              type="button"
              className="btn-secondary btn-sm"
              aria-label={`暂停 ${view.fileName}`}
              disabled={busy}
              onClick={() => onPause(task)}
            >
              ⏸️ 暂停
            </button>
          )}
          {(view.isFailed || view.isPaused) && (
            <button
              type="button"
              className="btn-secondary btn-sm"
              aria-label={`继续 ${view.fileName}`}
              disabled={busy}
              onClick={() => onRetry(task)}
            >
              ▶️ 继续
            </button>
          )}
          {canDownload && onDownload && view.task.fileId && (
            <button
              type="button"
              className="btn-primary btn-sm"
              aria-label={`下载到 NAS ${view.fileName}`}
              disabled={busy}
              onClick={() => onDownload(view.task.fileId ?? "", view.fileName)}
            >
              ⬇️<span className="desktop-text"> 下载到NAS</span>
              <span className="mobile-text"> 下载</span>
            </button>
          )}
          <button
            type="button"
            className="btn-outline btn-sm"
            aria-label={`删除 ${view.fileName}`}
            disabled={busy}
            onClick={() => onDelete(task)}
          >
            🗑️ 删除
          </button>
        </div>
      </div>

      <div
        className="progress-bar-bg"
        role="progressbar"
        aria-label={`${view.fileName} 进度`}
        aria-valuemin={0}
        aria-valuemax={100}
        aria-valuenow={Math.round(view.progress)}
      >
        <div
          className={`progress-bar-fill${
            view.isDone || view.isPartial ? " success" : ""
          }`}
          style={{ width: `${view.isDone ? 100 : view.progress}%` }}
        />
      </div>

      <div className="task-details">
        <div className="task-details-left">
          <span>
            文件大小:{" "}
            {view.totalSize > 0 ? formatBytes(view.totalSize) : "未知大小"}
          </span>
          {view.speed && <span>速度: {view.speed}</span>}
          {subCount > 1 && <span>子文件: {subCount} 个</span>}
          <span>创建时间: {formatDate(view.createTime)}</span>
          {view.isFailed && view.errMsg && (
            <span style={{ color: "#f87171" }}>错误: {view.errMsg}</span>
          )}
        </div>
        <div>
          <span style={{ color: "var(--text-dim)", fontSize: 11.5 }}>
            任务ID: {view.taskId}
          </span>
        </div>
      </div>
    </div>
  );
}

export default function CloudPage({ onDownloadToNas }: Props = {}) {
  const client = useQueryClient();
  const notify = useNotify();

  const load = useCallback(
    async (
      previous: TaskCollection | undefined,
      signal: AbortSignal,
    ): Promise<TaskCollection> => {
      try {
        const page = await listCloudTasks(signal);
        return reconcileTasks(previous?.tasks, page, Date.now());
      } catch (e) {
        // A failed poll must not keep a fake 0% optimistic card forever.
        const { tasks, expired } = expireOptimisticTasks(
          previous?.tasks ?? [],
          Date.now(),
        );
        if (expired > 0) {
          client.setQueryData<TaskCollection | undefined>(KEY, (old) =>
            old ? { ...old, tasks, expiredOptimistic: expired } : old,
          );
        }
        throw e;
      }
    },
    [client],
  );

  const { data, error, refetch } = usePolledQuery(KEY, load, POLL_MS, JITTER);

  const [filter, setFilter] = useState<TaskFilter>("all");
  const [dialogOpen, setDialogOpen] = useState(false);
  const [deleteTarget, setDeleteTarget] = useState<OfflineTask | null>(null);
  const [deleteFile, setDeleteFile] = useState(false);
  const [deleteError, setDeleteError] = useState("");
  const [clearOpen, setClearOpen] = useState(false);
  const [clearError, setClearError] = useState("");
  const [actionBusy, setActionBusy] = useState("");
  const [actionError, setActionError] = useState("");

  const busyRef = useRef(false);
  const mountedRef = useRef(true);
  const abortRef = useRef<AbortController | null>(null);
  const expiredNoticeRef = useRef(0);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      abortRef.current?.abort();
    };
  }, []);

  useEffect(() => {
    if (!data?.expiredOptimistic) return;
    const now = Date.now();
    if (now - expiredNoticeRef.current > 60_000) {
      expiredNoticeRef.current = now;
      notify(
        "提交的云任务暂未在云端任务列表出现，已移除临时卡片，请点全部刷新确认",
      );
    }
  }, [data?.expiredOptimistic, notify]);

  const readTasks = useCallback(
    () => client.getQueryData<TaskCollection | undefined>(KEY)?.tasks ?? [],
    [client],
  );

  const setTasks = useCallback(
    (updater: (tasks: OfflineTask[]) => OfflineTask[]) => {
      client.setQueryData<TaskCollection | undefined>(KEY, (old) => ({
        ...(old ?? { skipped: 0 }),
        tasks: updater(old?.tasks ?? []),
      }));
    },
    [client],
  );

  const replaceTask = useCallback(
    (taskId: string, replacement: OfflineTask) => {
      setTasks((tasks) =>
        tasks.map((task) => (task.taskId === taskId ? replacement : task)),
      );
    },
    [setTasks],
  );

  const beginAction = useCallback((action: string) => {
    if (busyRef.current) return false;
    busyRef.current = true;
    setActionBusy(action);
    setActionError("");
    return true;
  }, []);

  const endAction = useCallback(() => {
    busyRef.current = false;
    if (mountedRef.current) setActionBusy("");
  }, []);

  const refresh = useCallback(async () => {
    if (busyRef.current) return;
    busyRef.current = true;
    setActionBusy("refresh");
    setActionError("");
    try {
      const result = await refetch();
      if (mountedRef.current && (result.data?.skipped ?? 0) > 0) {
        notify(`有 ${result.data?.skipped} 条云任务缺少任务ID，已跳过`);
      }
    } finally {
      busyRef.current = false;
      if (mountedRef.current) setActionBusy("");
    }
  }, [notify, refetch]);

  const pauseTask = useCallback(
    async (task: OfflineTask) => {
      if (!beginAction(`pause:${task.taskId}`)) return;
      const previous = { ...task };
      replaceTask(task.taskId, { ...task, status: 4 });
      const controller = new AbortController();
      abortRef.current = controller;
      try {
        const ack = await pauseCloudTask(task.taskId, controller.signal);
        if (!mountedRef.current) return;
        if (ack.unsupported) {
          replaceTask(task.taskId, previous);
          setActionError("该任务当前状态不支持客户端主动暂停");
        } else {
          notify("已发送暂停请求");
        }
      } catch (e) {
        if (!mountedRef.current || controller.signal.aborted) return;
        replaceTask(task.taskId, previous);
        const unsupported = pauseUnsupportedReason(e);
        if (unsupported) setActionError(unsupported);
        else setActionError(`暂停任务失败: ${errorMessage(e)}`);
      } finally {
        abortRef.current = null;
        endAction();
      }
    },
    [beginAction, endAction, notify, replaceTask],
  );

  const retryTask = useCallback(
    async (task: OfflineTask) => {
      if (!beginAction(`retry:${task.taskId}`)) return;
      const previous = { ...task };
      replaceTask(task.taskId, {
        ...task,
        status: 1,
        errCode: 0,
        errMsg: "",
      });
      const controller = new AbortController();
      abortRef.current = controller;
      try {
        await retryCloudTask(task.taskId, controller.signal);
        if (!mountedRef.current) return;
        notify("已恢复下载任务");
      } catch (e) {
        if (!mountedRef.current || controller.signal.aborted) return;
        replaceTask(task.taskId, previous);
        setActionError(`继续/重试任务失败: ${errorMessage(e)}`);
      } finally {
        abortRef.current = null;
        endAction();
      }
    },
    [beginAction, endAction, notify, replaceTask],
  );

  const confirmDelete = useCallback(async () => {
    const target = deleteTarget;
    if (!target) return;
    if (!beginAction(`delete:${target.taskId}`)) return;
    setDeleteError("");
    const snapshot = readTasks();
    setTasks((tasks) => tasks.filter((task) => task.taskId !== target.taskId));
    const controller = new AbortController();
    abortRef.current = controller;
    try {
      await deleteCloudTask(target.taskId, deleteFile, controller.signal);
      if (!mountedRef.current) return;
      setDeleteTarget(null);
      notify("已成功删除离线任务" + (deleteFile ? "及网盘文件" : ""));
    } catch (e) {
      if (!mountedRef.current || controller.signal.aborted) return;
      setTasks(() => snapshot);
      setDeleteError(`删除失败: ${errorMessage(e)}`);
    } finally {
      abortRef.current = null;
      endAction();
    }
  }, [
    beginAction,
    deleteFile,
    deleteTarget,
    endAction,
    notify,
    readTasks,
    setTasks,
  ]);

  const tasks = data?.tasks ?? [];
  const counts = taskCounts(tasks);
  const filtered = tasks.filter((task) => matchesTaskFilter(task, filter));
  useEffect(() => {
    publishCloudActive(counts.run);
  }, [counts.run]);

  const promptClearFinished = useCallback(() => {
    const finished = tasks.filter((task) => offlineTaskView(task).isFinished);
    if (finished.length === 0) {
      notify("没有可清理的已完成/失败记录");
      return;
    }
    setClearError("");
    setClearOpen(true);
  }, [notify, tasks]);

  const confirmClearFinished = useCallback(async () => {
    if (!beginAction("clear")) return;
    setClearError("");
    const snapshot = readTasks();
    const finishedIds = new Set(
      snapshot
        .filter((task) => offlineTaskView(task).isFinished)
        .map((task) => task.taskId),
    );
    setTasks((current) =>
      current.filter((task) => !finishedIds.has(task.taskId)),
    );
    const controller = new AbortController();
    abortRef.current = controller;
    try {
      const reply = await clearFinishedCloudTasks(controller.signal);
      if (!mountedRef.current) return;
      setClearOpen(false);
      notify(
        `已清理 ${reply.cleared} 条任务记录` +
          (reply.failed > 0 ? `（${reply.failed} 条失败）` : ""),
      );
      if (reply.failed > 0) void refetch();
    } catch (e) {
      if (!mountedRef.current || controller.signal.aborted) return;
      setTasks(() => snapshot);
      setClearError(`清理失败: ${errorMessage(e)}`);
    } finally {
      abortRef.current = null;
      endAction();
    }
  }, [beginAction, endAction, notify, readTasks, refetch, setTasks]);

  const onSubmitted = useCallback(
    (submission: CloudAddSubmission) => {
      const { reply, resource, newName, destinationPath } = submission;
      const taskName =
        (
          newName ||
          reply.fileName ||
          reply.wrapFolderName ||
          resource.title ||
          "离线任务"
        ).trim() || "离线任务";
      const optimistic: OfflineTask = {
        taskId: reply.taskId,
        fileName: taskName,
        status: 0,
        errCode: 0,
        errMsg: "",
        progress: 0,
        totalSize: resource.totalSize || 0,
        createTime: Math.floor(Date.now() / 1000),
        _optimistic: true,
        _optimisticAt: Date.now(),
      };
      setTasks((current) => [
        optimistic,
        ...current.filter((task) => task.taskId !== optimistic.taskId),
      ]);
      setDialogOpen(false);
      setFilter("all");
      notify(
        reply.wrapFolderName
          ? `离线任务添加成功！已放入文件夹「${reply.wrapFolderName}」`
          : `离线任务添加成功！保存至: ${destinationPath}`,
      );
    },
    [notify, setTasks],
  );

  return (
    <div className="official-card">
      <h1 className="sr-only">云添加任务</h1>
      <div className="subtabs">
        <div className="subtabs-left" role="group" aria-label="云任务状态筛选">
          {FILTERS.map((item) => (
            <button
              key={item.id}
              type="button"
              id={`tabOffline${
                item.id === "all"
                  ? "All"
                  : item.id === "running"
                    ? "Running"
                    : item.id === "done"
                      ? "Done"
                      : "Failed"
              }`}
              className={`subtab-btn${filter === item.id ? " active" : ""}`}
              aria-pressed={filter === item.id}
              onClick={() => setFilter(item.id)}
            >
              {item.label} (
              <span
                id={`countOffline${
                  item.id === "all"
                    ? "All"
                    : item.id === "running"
                      ? "Running"
                      : item.id === "done"
                        ? "Done"
                        : "Failed"
                }`}
              >
                {counts[item.count]}
              </span>
              )
            </button>
          ))}
        </div>
        <div style={{ display: "flex", gap: 10 }}>
          <button
            type="button"
            className="btn-primary btn-sm"
            onClick={() => setDialogOpen(true)}
          >
            ⚡ 新建云添加
          </button>
          <button
            type="button"
            className="btn-outline btn-sm"
            disabled={actionBusy !== ""}
            onClick={promptClearFinished}
          >
            🧹 清理记录
          </button>
          <button
            type="button"
            className="btn-outline btn-sm"
            disabled={actionBusy !== ""}
            onClick={() => void refresh()}
          >
            🔄 全部刷新
          </button>
        </div>
      </div>

      {actionError && (
        <div
          role="alert"
          style={{
            margin: "8px 14px 0",
            padding: "8px 12px",
            borderRadius: 8,
            border: "1px solid rgba(248,113,113,.45)",
            background: "rgba(248,113,113,.12)",
            color: "#b91c1c",
            fontSize: 12.5,
          }}
        >
          {actionError}
        </div>
      )}

      {error && (
        <div
          id="offlineLoadError"
          role="alert"
          className="legacy-alert load-failure"
        >
          <span id="offlineLoadErrorText">
            加载云端任务失败: {errorMessage(error)}
          </span>
          <button
            type="button"
            className="btn-secondary btn-sm"
            id="offlineLoadRetryBtn"
            disabled={actionBusy !== ""}
            onClick={() => void refresh()}
          >
            🔄 重试
          </button>
        </div>
      )}

      <div className="task-list-container" id="offlineListContainer">
        {!data && !error && (
          <div
            style={{
              textAlign: "center",
              color: "var(--text-muted)",
              padding: 40,
            }}
            role="status"
          >
            正在加载云端离线任务...
          </div>
        )}
        {data && filtered.length === 0 && (
          <div
            style={{
              textAlign: "center",
              color: "var(--text-muted)",
              padding: 50,
            }}
          >
            暂无该状态下的离线任务
          </div>
        )}
        {filtered.map((task) => (
          <TaskItem
            key={task.taskId}
            task={task}
            busy={actionBusy !== ""}
            onPause={(target) => void pauseTask(target)}
            onRetry={(target) => void retryTask(target)}
            onDelete={(target) => {
              setDeleteError("");
              setDeleteFile(false);
              setDeleteTarget(target);
            }}
            onDownload={onDownloadToNas}
          />
        ))}
      </div>

      {dialogOpen && (
        <CloudAddDialog
          onClose={() => setDialogOpen(false)}
          onSubmitted={onSubmitted}
        />
      )}

      {deleteTarget &&
        (() => {
          const busy = actionBusy !== "";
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
                  id="deleteCloudTaskModalTitle"
                  role="heading"
                  aria-level={2}
                >
                  删除离线任务
                </span>
              </div>
              <button
                type="button"
                className="close-btn"
                aria-label="关闭"
                onClick={() => {
                  if (actionBusy !== "") return;
                  setDeleteTarget(null);
                  setDeleteError("");
                }}
              >
                &times;
              </button>
            </div>
          );
          return (
            <Dialog
              header={header}
              labelledBy="deleteCloudTaskModalTitle"
              backdropId="deleteCloudTaskModal"
              raw
              hideCancel
              modalStyle={{
                width: "440px",
                maxWidth: "95vw",
                borderRadius: "14px",
                padding: "22px",
              }}
              busy={busy}
              onClose={() => {
                if (busyRef.current) return;
                setDeleteTarget(null);
                setDeleteError("");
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
                    disabled={busy}
                    onClick={() => {
                      setDeleteTarget(null);
                      setDeleteError("");
                    }}
                  >
                    取消
                  </button>
                  <button
                    type="button"
                    className="btn-danger"
                    id="confirmDeleteCloudTaskBtn"
                    disabled={busy}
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
                    {actionBusy === `delete:${deleteTarget.taskId}`
                      ? "正在删除..."
                      : "确定删除"}
                  </button>
                </>
              }
            >
              <div>
                <div
                  style={{
                    fontSize: 14,
                    color: "var(--text)",
                    marginBottom: 12,
                    wordBreak: "break-all",
                  }}
                >
                  确定要从光鸭网盘中删除离线任务：
                  <br />
                  <strong
                    id="deleteCloudTaskName"
                    style={{
                      color: "var(--text)",
                      display: "inline-block",
                      marginTop: 6,
                    }}
                  >
                    {deleteTarget.fileName || deleteTarget.taskId}
                  </strong>
                </div>
                <div
                  style={{
                    display: "flex",
                    alignItems: "center",
                    gap: 8,
                    margin: "16px 0",
                    padding: "10px 12px",
                    background: "var(--bg-subtle)",
                    borderRadius: 8,
                    border: "1px solid var(--border)",
                  }}
                >
                  <input
                    type="checkbox"
                    id="deleteCloudFileCheckbox"
                    style={{ cursor: "pointer", width: 16, height: 16 }}
                    checked={deleteFile}
                    disabled={busy}
                    onChange={(event) => setDeleteFile(event.target.checked)}
                  />
                  <label
                    htmlFor="deleteCloudFileCheckbox"
                    style={{
                      fontSize: 13,
                      color: "var(--text)",
                      cursor: "pointer",
                      userSelect: "none",
                    }}
                  >
                    同时删除网盘已下载的对应文件
                  </label>
                </div>
                {deleteError && (
                  <p role="alert" style={{ color: "#b91c1c", fontSize: 12.5 }}>
                    {deleteError}
                  </p>
                )}
              </div>
            </Dialog>
          );
        })()}

      {clearOpen && (
        <Dialog
          title="清理已完成/失败的任务记录？"
          busy={actionBusy === "clear"}
          onClose={() => {
            if (busyRef.current) return;
            setClearOpen(false);
            setClearError("");
          }}
          footer={
            <>
              <button
                type="button"
                className="btn-secondary"
                disabled={actionBusy === "clear"}
                onClick={() => {
                  setClearOpen(false);
                  setClearError("");
                }}
              >
                取消
              </button>
              <button
                type="button"
                className="btn-danger"
                disabled={actionBusy === "clear"}
                onClick={() => void confirmClearFinished()}
              >
                {actionBusy === "clear" ? "正在清理..." : "确认清理"}
              </button>
            </>
          }
        >
          <p>
            确定清理已完成、失败或部分完成的云添加任务记录吗？只删除任务记录，不会删除网盘中的文件。
          </p>
          {clearError && (
            <p role="alert" style={{ color: "#b91c1c", fontSize: 12.5 }}>
              {clearError}
            </p>
          )}
        </Dialog>
      )}
    </div>
  );
}
