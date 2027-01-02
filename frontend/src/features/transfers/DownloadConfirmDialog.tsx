import { useEffect, useMemo, useRef, useState } from "react";
import { getSessionGeneration } from "../../api/transport";
import { Dialog, useNotify } from "../../shared/ui";
import { submitBatchDownloadTasks, submitDownloadTask } from "./api";
import { checkFile, browseFs } from "./fs";
import { errorMessage, formatBytes } from "./format";
import { Icon } from "./icons";
import { FolderIcon, fileEmoji } from "../files/icons";
import { LocalFolderDialog } from "./LocalFolderDialog";
import {
  batchSummary,
  clampConcurrency,
  diskSpaceStatus,
  isBatchOrFolder,
  normalizeDownloadItems,
  type DiskSpaceStatus,
  type DownloadItem,
} from "./model";
import {
  ensureTransferSettings,
  saveDownloadPrefs,
  useTransferSettings,
} from "./settingsStore";

export interface DownloadConfirmDialogProps {
  items: DownloadItem[];
  defaultDownloadDir: string;
  defaultConcurrent: number;
  onSubmitted?: (message: string) => void;
  onClose: () => void;
}

interface DuplicateState {
  item: DownloadItem;
  targetDir: string;
  suggestedName: string;
  /** Session generation captured when the precheck passed. */
  generation: number;
  prefPatch: PrefPatch | null;
}

interface PrefPatch {
  max_concurrent_downloads: number;
  download_dir?: string;
}

export function DownloadConfirmDialog({
  items: rawItems,
  defaultDownloadDir,
  defaultConcurrent,
  onSubmitted,
  onClose,
}: DownloadConfirmDialogProps) {
  const notify = useNotify();
  const items = useMemo(() => normalizeDownloadItems(rawItems), [rawItems]);
  const settingsState = useTransferSettings();
  const settings = settingsState.settings;
  const storeDir = settings?.download_dir ?? "";
  const storeConcurrent =
    settings?.max_concurrent_downloads ?? defaultConcurrent;

  const [targetDir, setTargetDir] = useState(
    () => storeDir || defaultDownloadDir,
  );
  const [concurrencyDraft, setConcurrencyDraft] = useState(() =>
    String(settings?.max_concurrent_downloads ?? defaultConcurrent),
  );
  const [conflictPolicy, setConflictPolicy] = useState("skip");
  const [setDefault, setSetDefault] = useState(false);
  const [space, setSpace] = useState<DiskSpaceStatus | null>(null);
  const [folderOpen, setFolderOpen] = useState(false);
  const [duplicate, setDuplicate] = useState<DuplicateState | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const busyRef = useRef(false);
  const aliveRef = useRef(true);
  const actionRef = useRef<AbortController | null>(null);
  const targetTouched = useRef(false);
  const spaceSeq = useRef(0);

  useEffect(() => {
    aliveRef.current = true;
    return () => {
      aliveRef.current = false;
      actionRef.current?.abort();
      actionRef.current = null;
    };
  }, []);

  useEffect(() => {
    if (settingsState.status === "idle") {
      void ensureTransferSettings().catch(() => {});
    }
  }, [settingsState.status]);

  useEffect(() => {
    if (!targetTouched.current && storeDir) setTargetDir(storeDir);
  }, [storeDir]);

  useEffect(() => {
    setConcurrencyDraft(String(storeConcurrent));
  }, [storeConcurrent]);

  const batch = isBatchOrFolder(items);
  const summary = useMemo(() => batchSummary(items), [items]);

  useEffect(() => {
    const target = targetDir.trim();
    if (!target) {
      setSpace(null);
      return;
    }
    const seq = ++spaceSeq.current;
    const controller = new AbortController();
    browseFs(target, { signal: controller.signal })
      .then((data) => {
        if (seq !== spaceSeq.current) return;
        setSpace(
          diskSpaceStatus(data.totalBytes, data.freeBytes, summary.totalBytes),
        );
      })
      .catch(() => {
        if (seq !== spaceSeq.current) return;
        setSpace(null);
      });
    return () => controller.abort();
  }, [targetDir, summary.totalBytes]);

  function guardClose() {
    if (busyRef.current) return;
    onClose();
  }

  function finishSuccess(message: string) {
    notify(message);
    onSubmitted?.(message);
    onClose();
  }

  function actionStillValid(controller: AbortController, generation: number) {
    return (
      aliveRef.current &&
      !controller.signal.aborted &&
      getSessionGeneration() === generation
    );
  }

  function reportInvalidAction(
    controller: AbortController,
    generation: number,
  ) {
    if (!aliveRef.current || controller.signal.aborted) return;
    if (getSessionGeneration() !== generation) {
      setError("登录状态已变化，请重新确认身份后再试");
    }
  }

  function startAction(): {
    controller: AbortController;
    generation: number;
  } | null {
    if (busyRef.current) return null;
    busyRef.current = true;
    setBusy(true);
    setError("");
    actionRef.current?.abort();
    const controller = new AbortController();
    actionRef.current = controller;
    return { controller, generation: getSessionGeneration() };
  }

  function endAction(controller: AbortController) {
    if (actionRef.current === controller) actionRef.current = null;
    busyRef.current = false;
    if (aliveRef.current) setBusy(false);
  }

  async function applyPrefs(
    patch: PrefPatch,
    controller: AbortController,
    generation: number,
  ): Promise<boolean> {
    try {
      await saveDownloadPrefs(patch, controller.signal);
    } catch (cause) {
      if (!actionStillValid(controller, generation)) {
        reportInvalidAction(controller, generation);
        return false;
      }
      setError(`保存下载设置失败：${errorMessage(cause, "保存失败")}`);
      return false;
    }
    if (!actionStillValid(controller, generation)) {
      reportInvalidAction(controller, generation);
      return false;
    }
    return true;
  }

  async function submitSingle(
    item: DownloadItem,
    fileName: string,
    target: string,
    controller: AbortController,
    generation: number,
  ) {
    try {
      await submitDownloadTask(
        { ...item, fileName },
        target,
        controller.signal,
      );
    } catch (cause) {
      if (!actionStillValid(controller, generation)) {
        reportInvalidAction(controller, generation);
        return;
      }
      setError(`启动下载失败：${errorMessage(cause, "启动下载失败")}`);
      return;
    }
    if (!actionStillValid(controller, generation)) {
      reportInvalidAction(controller, generation);
      return;
    }
    finishSuccess("已成功添加到本地 NAS 下载队列");
  }

  async function submitPrimary() {
    const action = startAction();
    if (!action) return;
    const { controller, generation } = action;
    try {
      const target = targetDir.trim() || storeDir || defaultDownloadDir;
      const concurrency = clampConcurrency(concurrencyDraft);
      if (items.length === 0) {
        setError("没有可下载的文件或文件夹");
        return;
      }
      const prefPatch: PrefPatch | null =
        setDefault || concurrency !== storeConcurrent
          ? {
              max_concurrent_downloads: concurrency,
              ...(setDefault && target ? { download_dir: target } : {}),
            }
          : null;
      if (!batch) {
        const single = items[0];
        if (!single) return;
        // Precheck first: a denied/expired/aborted precheck must never be
        // followed by any settings or download write request.
        let exists = false;
        let suggestedName = single.fileName;
        try {
          const check = await checkFile(
            target,
            single.fileName,
            controller.signal,
          );
          if (!actionStillValid(controller, generation)) {
            reportInvalidAction(controller, generation);
            return;
          }
          exists = check.exists;
          suggestedName = check.suggestedName || single.fileName;
        } catch (cause) {
          if (!actionStillValid(controller, generation)) {
            reportInvalidAction(controller, generation);
            return;
          }
          setError(
            `检查目标文件失败：${errorMessage(cause, "检查目标文件失败")}`,
          );
          return;
        }
        if (exists) {
          setDuplicate({
            item: single,
            targetDir: target,
            suggestedName,
            generation,
            prefPatch,
          });
          return;
        }
        if (prefPatch) {
          const ok = await applyPrefs(prefPatch, controller, generation);
          if (!ok) return;
        }
        await submitSingle(
          single,
          single.fileName,
          target,
          controller,
          generation,
        );
        return;
      }
      if (prefPatch) {
        const ok = await applyPrefs(prefPatch, controller, generation);
        if (!ok) return;
      }
      try {
        const result = await submitBatchDownloadTasks(
          items,
          target,
          conflictPolicy,
          controller.signal,
        );
        if (!actionStillValid(controller, generation)) {
          reportInvalidAction(controller, generation);
          return;
        }
        const skipMsg =
          result.skippedCount > 0
            ? `（已跳过 ${result.skippedCount} 个同名文件）`
            : "";
        const expandMsg = result.expandingFolders
          ? "，深层子目录正在后台持续加入队列"
          : "";
        finishSuccess(
          `🚀 已加入 ${result.queuedCount} 个下载任务到队列${skipMsg}${expandMsg}！`,
        );
      } catch (cause) {
        if (!actionStillValid(controller, generation)) {
          reportInvalidAction(controller, generation);
          return;
        }
        setError(
          `批量下载提交失败：${errorMessage(cause, "批量下载提交失败")}`,
        );
      }
    } catch (cause) {
      if (aliveRef.current && !controller.signal.aborted)
        setError(errorMessage(cause, "下载失败"));
    } finally {
      endAction(controller);
    }
  }

  async function resolveDuplicate(mode: "rename" | "overwrite") {
    if (!duplicate || busyRef.current) return;
    const duplicateSnapshot = duplicate;
    const action = startAction();
    if (!action) return;
    const { controller } = action;
    try {
      if (getSessionGeneration() !== duplicateSnapshot.generation) {
        setError("登录状态已变化，请重新确认身份后再试");
        return;
      }
      const fileName =
        mode === "rename"
          ? duplicateSnapshot.suggestedName
          : duplicateSnapshot.item.fileName;
      if (duplicateSnapshot.prefPatch) {
        const ok = await applyPrefs(
          duplicateSnapshot.prefPatch,
          controller,
          duplicateSnapshot.generation,
        );
        if (!ok) return;
      }
      await submitSingle(
        duplicateSnapshot.item,
        fileName,
        duplicateSnapshot.targetDir,
        controller,
        duplicateSnapshot.generation,
      );
    } finally {
      endAction(controller);
    }
  }

  if (duplicate) {
    const dupHeader = (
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
            color: "#f59e0b",
          }}
        >
          <span>⚠️</span>
          <span id="duplicateFileModalTitle" role="heading" aria-level={2}>
            目标文件已存在
          </span>
        </div>
        <button
          type="button"
          className="close-btn"
          aria-label="关闭"
          onClick={guardClose}
        >
          &times;
        </button>
      </div>
    );
    return (
      <Dialog
        header={dupHeader}
        labelledBy="duplicateFileModalTitle"
        onClose={guardClose}
        modalStyle={{
          width: "480px",
          maxWidth: "95vw",
          borderRadius: "14px",
          padding: "22px",
        }}
        raw
        hideCancel
        busy={busy}
      >
        <div>
          <div
            style={{
              fontSize: "13.5px",
              color: "var(--text)",
              marginBottom: "10px",
            }}
          >
            目标 NAS 目录中已存在同名文件：
          </div>
          <div
            id="duplicateFileNameDisplay"
            style={{
              fontWeight: 600,
              fontSize: "14px",
              wordBreak: "break-all",
              padding: "10px 12px",
              background: "var(--bg-subtle)",
              borderRadius: "8px",
              border: "1px solid var(--border)",
              marginBottom: "12px",
              color: "var(--text)",
            }}
          >
            {duplicate.item.fileName}
          </div>
          <div
            style={{
              fontSize: "13px",
              color: "var(--text-dim)",
              marginBottom: "18px",
            }}
          >
            请选择处理方式：
          </div>
        </div>
        <div
          style={{
            display: "flex",
            flexDirection: "column",
            gap: "10px",
          }}
        >
          <button
            type="button"
            className="btn-primary"
            disabled={busy}
            onClick={() => void resolveDuplicate("rename")}
            style={{
              padding: "9px 16px",
              borderRadius: "8px",
              fontWeight: 500,
              textAlign: "left",
              display: "flex",
              justifyContent: "space-between",
              alignItems: "center",
            }}
          >
            <span>📄 保留两份（自动重命名）</span>
            <span
              id="duplicateSuggestedNameBadge"
              style={{ fontSize: "11.5px", opacity: 0.85 }}
            >
              新文件名: {duplicate.suggestedName}
            </span>
          </button>
          <button
            type="button"
            className="btn-secondary duplicate-overwrite"
            disabled={busy}
            onClick={() => void resolveDuplicate("overwrite")}
            style={{
              padding: "9px 16px",
              borderRadius: "8px",
              fontWeight: 500,
              textAlign: "left",
              display: "flex",
              justifyContent: "space-between",
              alignItems: "center",
              borderColor: "#f59e0b",
              color: "var(--text)",
            }}
          >
            <span>⚠️ 覆盖原文件</span>
            <span style={{ fontSize: "11.5px", color: "var(--text-dim)" }}>
              原文件将被替换
            </span>
          </button>
          <button
            type="button"
            className="btn-secondary"
            disabled={busy}
            onClick={guardClose}
            style={{
              padding: "8px 16px",
              borderRadius: "8px",
              fontWeight: 500,
              textAlign: "center",
              marginTop: "4px",
            }}
          >
            取消下载
          </button>
          {error ? (
            <p role="alert" className="legacy-error">
              {error}
            </p>
          ) : null}
        </div>
      </Dialog>
    );
  }

  const title = batch
    ? `批量下载到 NAS (共 ${items.length} 项)`
    : items[0]?.resType === 2
      ? "下载整个文件夹到 NAS"
      : "下载文件到 NAS";
  const submitLabel =
    items.length > 1
      ? `⚡ 立即批量下载 (${items.length} 项)`
      : items[0]?.resType === 2
        ? "立即下载文件夹到 NAS"
        : "立即下载到 NAS";
  const single = items.length === 1 ? items[0] : undefined;
  const itemIcon = batch
    ? "📦"
    : single?.resType === 2
      ? ""
      : fileEmoji(single?.fileName ?? "");
  const itemName = single
    ? single.resType === 2
      ? `${single.fileName} （文件夹 · 将自动递归下载内部所有文件）`
      : single.fileSize
        ? `${single.fileName} (${formatBytes(single.fileSize)})`
        : single.fileName
    : summary.text;

  const header = (
    <div className="modal-header">
      <div className="modal-title">
        <span style={{ fontSize: "18px" }}>⬇️</span>
        <span id="dlConfirmModalTitle" role="heading" aria-level={2}>
          {title}
        </span>
      </div>
      <button
        type="button"
        className="close-btn"
        aria-label="关闭"
        onClick={guardClose}
      >
        &times;
      </button>
    </div>
  );

  return (
    <>
      <Dialog
        header={header}
        labelledBy="dlConfirmModalTitle"
        onClose={guardClose}
        busy={busy}
        modalStyle={{ width: "620px", maxWidth: "95vw" }}
        bodyStyle={{ padding: "20px 24px", gap: "14px" }}
        footerStyle={{ padding: "14px 24px" }}
        action={
          <button
            type="button"
            className="btn-primary"
            disabled={busy || space?.insufficient === true}
            onClick={() => void submitPrimary()}
          >
            {busy ? "正在提交..." : submitLabel}
          </button>
        }
      >
        <div>
          <div
            style={{
              fontSize: "12px",
              color: "var(--text-muted)",
              marginBottom: "6px",
              fontWeight: 500,
            }}
            id="dlConfirmTargetLabel"
          >
            下载目标：
          </div>
          <div
            style={{
              background: "var(--bg-input)",
              border: "1px solid var(--border-subtle)",
              borderRadius: "10px",
              padding: "12px 14px",
              display: "flex",
              flexDirection: "column",
              gap: "8px",
            }}
          >
            <div
              style={{
                display: "flex",
                alignItems: "center",
                gap: "10px",
              }}
            >
              <span
                style={{ fontSize: "20px", flexShrink: 0 }}
                id="dlConfirmItemIcon"
              >
                {single?.resType === 2 ? <FolderIcon /> : itemIcon}
              </span>
              <div
                style={{
                  fontWeight: 600,
                  fontSize: "13px",
                  lineHeight: 1.5,
                  color: "var(--text-main)",
                  wordBreak: "break-all",
                  flex: 1,
                }}
                id="dlConfirmFileName"
              >
                {itemName}
              </div>
            </div>
            {items.length > 1 ? (
              <div
                id="dlConfirmBatchList"
                style={{
                  display: "flex",
                  maxHeight: "135px",
                  overflowY: "auto",
                  borderTop: "1px solid var(--border-subtle)",
                  paddingTop: "8px",
                  fontSize: "12px",
                  color: "var(--text-secondary)",
                  flexDirection: "column",
                  gap: "4px",
                }}
              >
                {items.map((item, index) => (
                  <div
                    key={`${item.fileId}-${index}`}
                    style={{
                      display: "flex",
                      justifyContent: "space-between",
                      alignItems: "center",
                      gap: "8px",
                      padding: "2px 4px",
                    }}
                  >
                    <span
                      style={{
                        whiteSpace: "nowrap",
                        overflow: "hidden",
                        textOverflow: "ellipsis",
                        flex: 1,
                      }}
                      title={item.fileName}
                    >
                      {index + 1}.{" "}
                      {item.resType === 2 ? (
                        <FolderIcon />
                      ) : (
                        fileEmoji(item.fileName)
                      )}{" "}
                      {item.fileName}
                    </span>
                    <span
                      style={{
                        color: "var(--text-muted)",
                        flexShrink: 0,
                        fontFamily: "monospace",
                      }}
                    >
                      {item.resType === 2
                        ? "文件夹"
                        : formatBytes(item.fileSize)}
                    </span>
                  </div>
                ))}
              </div>
            ) : null}
          </div>
        </div>

        <div>
          <div
            style={{
              fontSize: "12px",
              color: "var(--text-muted)",
              marginBottom: "6px",
              fontWeight: 500,
            }}
          >
            选择 NAS 保存目录：
          </div>
          <div style={{ display: "flex", gap: "8px" }}>
            <input
              type="text"
              id="dl-confirm-target"
              aria-label="NAS 保存目录"
              readOnly
              value={targetDir}
              onClick={() => setFolderOpen(true)}
              style={{
                flex: 1,
                height: "38px",
                fontSize: "13px",
                fontFamily: "monospace",
                background: "var(--bg-input)",
                border: "1px solid var(--border)",
                borderRadius: "var(--radius-sm)",
                padding: "0 12px",
                color: "var(--text-main)",
              }}
            />
            <button
              type="button"
              className="btn-secondary"
              onClick={() => setFolderOpen(true)}
              style={{
                height: "38px",
                padding: "0 16px",
                fontSize: "13px",
                flexShrink: 0,
              }}
            >
              <Icon name="folder" /> 浏览目录
            </button>
          </div>
          {space && space.totalBytes > 0 ? (
            <div
              id="dlTargetDiskSpace"
              role={space.insufficient ? "alert" : undefined}
              style={{
                display: "flex",
                fontSize: "12px",
                marginTop: "6px",
                padding: "6px 10px",
                borderRadius: "6px",
                justifyContent: "space-between",
                alignItems: "center",
                background: space.insufficient ? "#fee2e2" : "var(--bg-subtle)",
                color: space.insufficient ? "#b91c1c" : "var(--text-secondary)",
                border: space.insufficient
                  ? "1px solid rgba(185, 28, 28, 0.25)"
                  : "1px solid var(--border-subtle)",
              }}
            >
              {space.insufficient ? (
                <span>
                  ⚠️ <strong style={{ color: "#b91c1c" }}>空间不足</strong>：
                  预估需 {formatBytes(space.pendingBytes)}，目标盘剩余{" "}
                  {formatBytes(space.freeBytes)}
                </span>
              ) : (
                <>
                  <span>💾 NAS 目标磁盘容量：</span>
                  <span
                    style={{
                      fontWeight: 600,
                      color: "var(--text-main)",
                    }}
                  >
                    剩余可用 {formatBytes(space.freeBytes)}{" "}
                    <span
                      style={{
                        fontWeight: 400,
                        color: "var(--text-muted)",
                      }}
                    >
                      (总容量 {formatBytes(space.totalBytes)})
                    </span>
                  </span>
                </>
              )}
            </div>
          ) : null}
          <div
            style={{
              fontSize: "12px",
              color: "var(--text-muted)",
              marginTop: "6px",
              lineHeight: 1.5,
            }}
          >
            💡 提示：可自由下载至 NAS
            任意存储卷或共享文件夹（选择文件夹下载时将自动保持内部子目录结构）。
          </div>
        </div>

        <div
          style={{
            display: "grid",
            gridTemplateColumns: "1fr 1fr",
            gap: "10px",
          }}
        >
          {batch ? (
            <div
              id="dlConfirmConflictBox"
              style={{
                display: "flex",
                flexDirection: "column",
                gap: "5px",
                padding: "10px 12px",
                background: "var(--bg-subtle)",
                borderRadius: "8px",
                border: "1px solid var(--border-subtle)",
              }}
            >
              <label
                style={{
                  fontSize: "12px",
                  color: "var(--text-secondary)",
                  fontWeight: 600,
                }}
              >
                同名文件处理策略：
              </label>
              <select
                id="dl-confirm-conflict"
                aria-label="同名文件处理策略"
                className="form-input"
                value={conflictPolicy}
                onChange={(event) => setConflictPolicy(event.target.value)}
                style={{
                  height: "32px",
                  fontSize: "12.5px",
                  padding: "0 8px",
                }}
              >
                <option value="skip">跳过已存在同名文件 (推荐)</option>
                <option value="overwrite">覆盖原文件</option>
                <option value="rename">自动重命名保留两份</option>
              </select>
            </div>
          ) : null}
          <div
            id="dlConfirmConcurrencyBox"
            style={{
              display: "flex",
              flexDirection: "column",
              gap: "5px",
              padding: "10px 12px",
              background: "var(--bg-subtle)",
              borderRadius: "8px",
              border: "1px solid var(--border-subtle)",
              gridColumn: batch ? "span 1" : "span 2",
            }}
          >
            <div
              style={{
                display: "flex",
                alignItems: "center",
                justifyContent: "space-between",
              }}
            >
              <div>
                <div
                  style={{
                    fontSize: "12.5px",
                    color: "var(--text-main)",
                    fontWeight: 600,
                  }}
                >
                  ⚡ 同时下载任务上限
                </div>
                <div
                  style={{
                    fontSize: "11px",
                    color: "var(--text-muted)",
                  }}
                >
                  超出限制的任务将自动排队依次下载
                </div>
              </div>
              <div
                style={{
                  display: "flex",
                  alignItems: "center",
                  gap: "6px",
                }}
              >
                <input
                  id="dl-confirm-concurrent"
                  type="number"
                  aria-label="同时下载任务上限"
                  min={1}
                  max={16}
                  value={concurrencyDraft}
                  onChange={(event) => setConcurrencyDraft(event.target.value)}
                  className="form-input"
                  style={{
                    width: "64px",
                    height: "32px",
                    textAlign: "center",
                    fontWeight: 700,
                    color: "var(--brand)",
                    padding: "0 6px",
                  }}
                />
                <span
                  style={{
                    fontSize: "12px",
                    color: "var(--text-secondary)",
                  }}
                >
                  个
                </span>
              </div>
            </div>
          </div>
        </div>

        <div
          style={{
            display: "flex",
            alignItems: "center",
            gap: "8px",
            padding: "10px 14px",
            background: "var(--bg-subtle)",
            borderRadius: "8px",
            border: "1px solid var(--border-subtle)",
          }}
        >
          <input
            type="checkbox"
            id="dlConfirmSetDefaultCb"
            checked={setDefault}
            onChange={(event) => setSetDefault(event.target.checked)}
            style={{
              cursor: "pointer",
              width: "16px",
              height: "16px",
              accentColor: "var(--brand)",
            }}
          />
          <label
            htmlFor="dlConfirmSetDefaultCb"
            style={{
              fontSize: "12.5px",
              color: "var(--text-main)",
              cursor: "pointer",
              userSelect: "none",
            }}
          >
            将该目录设为以后的默认下载路径
          </label>
        </div>

        {error ? (
          <p role="alert" className="legacy-error">
            {error}
          </p>
        ) : null}
      </Dialog>
      {folderOpen ? (
        <LocalFolderDialog
          title="选择 NAS 目录 / 文件夹"
          defaultDir={storeDir || defaultDownloadDir}
          onSelect={(path) => {
            targetTouched.current = true;
            setTargetDir(path);
            setFolderOpen(false);
          }}
          onClose={() => setFolderOpen(false)}
        />
      ) : null}
    </>
  );
}
