import { useEffect, useRef, useState } from "react";
import { Dialog } from "../../shared/ui";
import { ConfirmDialog } from "../files/ConfirmDialog";
import {
  FolderTreePicker,
  type FolderSelection,
} from "../files/FolderTreePicker";
import {
  OrganizeUnconfirmedError,
  copyFiles,
  fetchCopyStatus,
  fetchFileDetails,
  renameFiles,
} from "./api";
import {
  ORGANIZE_STATE_LABELS,
  conflictsWithTarget,
  formatOrganizeDetail,
  pendingCopy,
  prepareRenameItems,
  type OrganizeFile,
  type OrganizeOp,
  type OrganizeRow,
  type OrganizeState,
} from "./model";

type Mode = "edit" | "sending" | "done" | "tracking" | "paused";

type ConfirmState =
  | {
      kind: "rename";
      count: number;
      items: { fileId: string; newName: string }[];
    }
  | { kind: "copy"; target: FolderSelection }
  | { kind: "stop" };

export interface OrganizeDialogProps {
  files: readonly OrganizeFile[];
  onClose: () => void;
  /** Called after mutations that change the directory listing. */
  onChanged: () => void;
}

const EDIT_HINT =
  "重命名只提交已修改的名称。复制和详情使用原文件，不保存名称修改。";

export function OrganizeDialog({
  files,
  onClose,
  onChanged,
}: OrganizeDialogProps) {
  const invalidCount = files.length === 0 || files.length > 50;
  const [names, setNames] = useState(() => files.map((file) => file.fileName));
  const [rows, setRows] = useState<OrganizeRow[]>([]);
  const rowsRef = useRef<OrganizeRow[]>([]);
  const [mode, setMode] = useState<Mode>("edit");
  const [status, setStatus] = useState(
    invalidCount ? "请每次选择 1–50 项" : EDIT_HINT,
  );
  const [pickerOpen, setPickerOpen] = useState(false);
  const [confirm, setConfirm] = useState<ConfirmState | null>(null);

  const aliveRef = useRef(true);
  const controllerRef = useRef<AbortController | null>(null);
  const opRef = useRef<OrganizeOp | null>(null);
  const trackTokenRef = useRef(0);
  const trackTimerRef = useRef<number | null>(null);
  const trackWakeRef = useRef<(() => void) | null>(null);
  const trackAbortRef = useRef<AbortController | null>(null);

  function updateRows(next: OrganizeRow[]) {
    rowsRef.current = next;
    setRows(next);
  }

  function clearTrackTimer() {
    if (trackTimerRef.current !== null) {
      window.clearTimeout(trackTimerRef.current);
      trackTimerRef.current = null;
    }
    const wake = trackWakeRef.current;
    trackWakeRef.current = null;
    wake?.();
  }

  function abortTracking() {
    trackTokenRef.current += 1;
    clearTrackTimer();
    trackAbortRef.current?.abort();
    trackAbortRef.current = null;
  }

  useEffect(() => {
    aliveRef.current = true;
    return () => {
      aliveRef.current = false;
      controllerRef.current?.abort();
      abortTracking();
    };
  }, []);

  function waitRound(token: number): Promise<boolean> {
    return new Promise<boolean>((resolve) => {
      trackWakeRef.current = () => resolve(false);
      trackTimerRef.current = window.setTimeout(() => {
        trackTimerRef.current = null;
        trackWakeRef.current = null;
        resolve(token === trackTokenRef.current);
      }, 1100);
    });
  }

  function patchRow(
    taskId: string,
    patch: Partial<Pick<OrganizeRow, "state" | "error">>,
  ) {
    const next = rowsRef.current.map((row) =>
      row.taskId === taskId ? { ...row, ...patch } : row,
    );
    updateRows(next);
  }

  async function startTracking(initialRows?: OrganizeRow[]) {
    if (!aliveRef.current) return;
    if (initialRows) updateRows(initialRows);
    abortTracking();
    const token = trackTokenRef.current;
    setMode("tracking");
    setStatus("正在查询复制状态。停止查询不会取消云端任务。");
    for (let round = 0; round < 60; round += 1) {
      const ready = await waitRound(token);
      if (!ready || !aliveRef.current || token !== trackTokenRef.current)
        return;
      let unavailable = false;
      const pendingRows = rowsRef.current.filter(pendingCopy);
      for (const row of pendingRows) {
        if (!aliveRef.current || token !== trackTokenRef.current) return;
        if (!row.taskId) continue;
        const controller = new AbortController();
        trackAbortRef.current = controller;
        try {
          const call = await fetchCopyStatus(row.taskId, controller.signal);
          if (!aliveRef.current || token !== trackTokenRef.current) return;
          if (!call.ok) {
            patchRow(row.taskId, { error: call.error });
            unavailable = true;
            continue;
          }
          const result = call.results[0];
          const allowedStates: OrganizeState[] = [
            "pending",
            "running",
            "completed",
            "failed",
          ];
          const allowed =
            result &&
            allowedStates.includes(result.state) &&
            !(result.error && result.code !== "COPY_FAILED");
          if (!allowed) {
            patchRow(row.taskId, {
              error: result?.error || "暂时无法确认任务状态",
            });
            unavailable = true;
          } else {
            patchRow(row.taskId, {
              state: result.state,
              error: result.error,
            });
          }
        } catch (cause) {
          if (!aliveRef.current || token !== trackTokenRef.current) return;
          if (cause instanceof DOMException && cause.name === "AbortError")
            return;
          unavailable = true;
        } finally {
          if (trackAbortRef.current === controller)
            trackAbortRef.current = null;
        }
      }
      if (!aliveRef.current || token !== trackTokenRef.current) return;
      if (!rowsRef.current.some(pendingCopy)) {
        setMode("done");
        setStatus("复制查询结束，请核对各项结果及目标目录。");
        onChanged();
        return;
      }
      if (unavailable) break;
    }
    if (!aliveRef.current || token !== trackTokenRef.current) return;
    setMode("paused");
    setStatus("仍有未确认任务，云端可能继续执行。可继续查询，请勿重复提交。");
    onChanged();
  }

  async function sendOrganized(
    op: "rename" | "copy" | "detail",
    body: {
      items?: readonly { fileId: string; newName: string }[];
      fileIds?: readonly string[];
      targetParentId?: string;
    },
  ) {
    if (!aliveRef.current) return;
    const controller = new AbortController();
    controllerRef.current = controller;
    opRef.current = op;
    setMode("sending");
    setStatus("正在逐项请求云端，请稍候…");
    try {
      let call;
      if (op === "rename")
        call = await renameFiles(body.items ?? [], controller.signal);
      else if (op === "copy")
        call = await copyFiles(
          body.fileIds ?? [],
          body.targetParentId ?? "",
          controller.signal,
        );
      else call = await fetchFileDetails(body.fileIds ?? [], controller.signal);
      if (!aliveRef.current || controllerRef.current !== controller) return;
      if (controller.signal.aborted) {
        setStatus(
          op === "detail"
            ? "已停止读取详情。"
            : "已停止等待，云端仍可能执行。请先核对目录，勿重复提交。",
        );
        setMode("done");
        if (op !== "detail") onChanged();
        return;
      }
      if (!call.ok) {
        setMode("edit");
        setStatus(call.error);
        return;
      }
      updateRows(call.results);
      setStatus("请核对下方逐项结果。");
      setMode("done");
      if (op === "copy" && call.results.some((row) => row.taskId)) {
        void startTracking(call.results);
      } else if (op !== "detail") {
        onChanged();
      }
    } catch (cause) {
      if (!aliveRef.current) return;
      const stopped =
        controller.signal.aborted ||
        (cause instanceof DOMException && cause.name === "AbortError");
      if (stopped) {
        setStatus(
          op === "detail"
            ? "已停止读取详情。"
            : "已停止等待，云端仍可能执行。请先核对目录，勿重复提交。",
        );
        setMode("done");
        if (op !== "detail") onChanged();
      } else {
        setStatus(
          op === "detail"
            ? "详情读取失败，请稍后再试。"
            : cause instanceof OrganizeUnconfirmedError
              ? "未能确认结果。请先核对目录，勿重复提交。"
              : "未能确认结果。请先核对目录，勿重复提交。",
        );
        setMode("done");
        if (op !== "detail") onChanged();
      }
    } finally {
      if (controllerRef.current === controller) controllerRef.current = null;
    }
  }

  function handleClose() {
    if (mode === "sending") {
      if (opRef.current === "detail") {
        controllerRef.current?.abort();
      } else {
        setConfirm({ kind: "stop" });
      }
      return;
    }
    if (mode === "tracking") {
      abortTracking();
      setMode("paused");
      setStatus(
        "已停止本地查询，云端复制不会取消。可继续查询或记录任务 ID 后关闭。",
      );
      return;
    }
    onClose();
  }

  if (invalidCount) {
    return (
      <Dialog
        title="整理与详情"
        onClose={onClose}
        footer={
          <button type="button" className="btn-secondary" onClick={onClose}>
            关闭
          </button>
        }
      >
        <p role="alert">请每次选择 1–50 项</p>
      </Dialog>
    );
  }

  if (pickerOpen) {
    return (
      <FolderTreePicker
        title="选择复制目标目录"
        initialId=""
        initialPath="全部文件"
        onClose={() => setPickerOpen(false)}
        onSelect={(target) => {
          setPickerOpen(false);
          if (
            conflictsWithTarget(
              files.map((file) => file.fileId),
              target,
            )
          ) {
            setStatus("不能复制到自身或子目录");
            return;
          }
          setConfirm({ kind: "copy", target });
        }}
      />
    );
  }

  if (confirm) {
    const title =
      confirm.kind === "rename"
        ? "确认重命名"
        : confirm.kind === "copy"
          ? "确认复制"
          : "停止等待？";
    const message =
      confirm.kind === "rename"
        ? `确定重命名 ${confirm.count} 项？各项独立执行，失败不会撤销已完成项。`
        : confirm.kind === "copy"
          ? `确定将 ${files.length} 项复制到「${confirm.target.path}」？提交后不能撤销云端任务。`
          : "停止等待不会撤销已提交的操作，可能无法获得任务 ID。确定停止？";
    const confirmLabel =
      confirm.kind === "rename"
        ? "确认重命名"
        : confirm.kind === "copy"
          ? "确认复制"
          : "停止等待";
    return (
      <ConfirmDialog
        title={title}
        confirmLabel={confirmLabel}
        danger={confirm.kind === "stop"}
        onCancel={() => {
          if (confirm.kind === "rename") {
            setConfirm(null);
            setStatus("已取消，未提交重命名。");
            setMode("edit");
          } else if (confirm.kind === "copy") {
            setConfirm(null);
            setStatus("已取消，未提交复制。");
            setMode("edit");
          } else {
            setConfirm(null);
          }
        }}
        onConfirm={() => {
          const pending = confirm;
          setConfirm(null);
          if (pending.kind === "rename") {
            void sendOrganized("rename", { items: pending.items });
          } else if (pending.kind === "copy") {
            void sendOrganized("copy", {
              fileIds: files.map((file) => file.fileId),
              targetParentId: pending.target.id,
            });
          } else {
            controllerRef.current?.abort();
          }
        }}
      >
        <p>{message}</p>
      </ConfirmDialog>
    );
  }

  const hasPendingCopy = rows.some(pendingCopy);

  return (
    <Dialog
      modalId="fileOrganizer"
      labelledBy="organizeTitle"
      onClose={handleClose}
      raw
      hideCancel
      modalStyle={{ gap: "12px" }}
      header={
        <header>
          <strong id="organizeTitle" role="heading" aria-level={2}>
            整理与详情 · {files.length} 项
          </strong>
          <button
            type="button"
            className="btn-secondary"
            id="organizeClose"
            onClick={handleClose}
          >
            {mode === "tracking"
              ? "停止查询"
              : mode === "sending"
                ? "停止等待"
                : "关闭"}
          </button>
        </header>
      }
    >
      <div id="organizeStatus" role="status" aria-live="polite">
        {status}
      </div>
      <div id="organizeItems">
        {(mode === "edit" || mode === "sending") &&
          files.map((file, index) => (
            <section key={file.fileId}>
              <label>
                {file.fileName} · 新名称
                <input
                  id={`organizeName${index}`}
                  className="form-input"
                  aria-label={`新名称：${file.fileName}`}
                  type="text"
                  maxLength={255}
                  value={names[index] ?? ""}
                  disabled={mode === "sending"}
                  onChange={(event) => {
                    const value = event.target.value;
                    setNames((prev) =>
                      prev.map((name, i) => (i === index ? value : name)),
                    );
                  }}
                />
              </label>
            </section>
          ))}
        {rows.length > 0 &&
          rows.map((row) => {
            const file = files.find((f) => f.fileId === row.fileId);
            const title = `${file?.fileName ?? row.fileId}${
              row.name ? ` → ${row.name}` : ""
            }`;
            return (
              <section key={`${row.fileId}-${row.taskId ?? ""}`}>
                <strong>{title}</strong> ·{" "}
                {ORGANIZE_STATE_LABELS[row.state] || "未确认"}
                {row.taskId && <div>任务 ID：{row.taskId}</div>}
                {row.error && <div>{row.error}</div>}
                {formatOrganizeDetail(row).map((field, index) => (
                  <div key={`${field.label}-${index}`}>
                    {field.label}：{field.value}
                  </div>
                ))}
              </section>
            );
          })}
      </div>
      <footer>
        {mode === "edit" && (
          <>
            <button
              type="button"
              className="btn-secondary"
              id="organizeDetail"
              onClick={() =>
                void sendOrganized("detail", {
                  fileIds: files.map((file) => file.fileId),
                })
              }
            >
              查看详情
            </button>
            <button
              type="button"
              className="btn-secondary"
              id="organizeCopy"
              onClick={() => setPickerOpen(true)}
            >
              复制到…
            </button>
            <button
              type="button"
              className="btn-primary"
              id="organizeRename"
              onClick={() => {
                const prepared = prepareRenameItems(files, names);
                if (prepared.error || !prepared.items) {
                  setStatus(prepared.error ?? "请先修改名称");
                  return;
                }
                setConfirm({
                  kind: "rename",
                  count: prepared.items.length,
                  items: prepared.items,
                });
              }}
            >
              确认重命名
            </button>
          </>
        )}
        <button
          type="button"
          className="btn-primary"
          id="organizeResume"
          hidden={!(mode === "paused" && hasPendingCopy)}
          onClick={() => void startTracking()}
        >
          继续查询
        </button>
      </footer>
    </Dialog>
  );
}
