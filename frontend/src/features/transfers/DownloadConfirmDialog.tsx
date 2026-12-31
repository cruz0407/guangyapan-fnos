import { useEffect, useMemo, useRef, useState } from "react";
import { Dialog, useNotify } from "../../shared/ui";
import { submitBatchDownloadTasks, submitDownloadTask } from "./api";
import { checkFile, browseFs } from "./fs";
import { errorMessage, formatBytes } from "./format";
import { Icon } from "./icons";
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
import styles from "./transfers.module.css";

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
  const targetTouched = useRef(false);
  const spaceSeq = useRef(0);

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

  async function submitSingle(
    item: DownloadItem,
    fileName: string,
    target: string,
  ) {
    try {
      await submitDownloadTask({ ...item, fileName }, target);
      finishSuccess("已成功添加到本地 NAS 下载队列");
    } catch (cause) {
      setError(`启动下载失败：${errorMessage(cause, "启动下载失败")}`);
      busyRef.current = false;
      setBusy(false);
    }
  }

  async function submitPrimary() {
    if (busyRef.current) return;
    busyRef.current = true;
    setBusy(true);
    setError("");
    try {
      const target = targetDir.trim() || storeDir || defaultDownloadDir;
      const concurrency = clampConcurrency(concurrencyDraft);
      if (setDefault || concurrency !== storeConcurrent) {
        const patch: {
          max_concurrent_downloads: number;
          download_dir?: string;
        } = { max_concurrent_downloads: concurrency };
        if (setDefault && target) patch.download_dir = target;
        try {
          await saveDownloadPrefs(patch);
        } catch (cause) {
          setError(`保存下载设置失败：${errorMessage(cause, "保存失败")}`);
          busyRef.current = false;
          setBusy(false);
          return;
        }
      }
      if (items.length === 0) {
        setError("没有可下载的文件或文件夹");
        busyRef.current = false;
        setBusy(false);
        return;
      }
      if (!batch) {
        const single = items[0];
        if (!single) return;
        let duplicateHit: { suggestedName: string } | null = null;
        try {
          const check = await checkFile(target, single.fileName);
          if (check.exists) {
            duplicateHit = {
              suggestedName: check.suggestedName || single.fileName,
            };
          }
        } catch {
          /* legacy ignored check failures and continued with the download */
        }
        if (duplicateHit) {
          setDuplicate({
            item: single,
            targetDir: target,
            suggestedName: duplicateHit.suggestedName,
          });
          busyRef.current = false;
          setBusy(false);
          return;
        }
        await submitSingle(single, single.fileName, target);
        return;
      }
      try {
        const result = await submitBatchDownloadTasks(
          items,
          target,
          conflictPolicy,
        );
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
        setError(
          `批量下载提交失败：${errorMessage(cause, "批量下载提交失败")}`,
        );
        busyRef.current = false;
        setBusy(false);
      }
    } catch (cause) {
      setError(errorMessage(cause, "下载失败"));
      busyRef.current = false;
      setBusy(false);
    }
  }

  async function resolveDuplicate(mode: "rename" | "overwrite") {
    if (!duplicate || busyRef.current) return;
    busyRef.current = true;
    setBusy(true);
    setError("");
    const fileName =
      mode === "rename" ? duplicate.suggestedName : duplicate.item.fileName;
    await submitSingle(duplicate.item, fileName, duplicate.targetDir);
  }

  if (duplicate) {
    return (
      <Dialog title="目标文件已存在" onClose={guardClose}>
        <div className={styles.dialogBody}>
          <p>目标 NAS 目录中已存在同名文件：</p>
          <p className={styles.duplicateName}>{duplicate.item.fileName}</p>
          <p>请选择处理方式：</p>
          {error ? (
            <p role="alert" className={styles.errorText}>
              {error}
            </p>
          ) : null}
          <div className={styles.duplicateActions}>
            <button
              type="button"
              className={styles.primary}
              disabled={busy}
              onClick={() => void resolveDuplicate("rename")}
            >
              📄 保留两份（自动重命名）
              <span className={styles.duplicateHint}>
                新文件名: {duplicate.suggestedName}
              </span>
            </button>
            <button
              type="button"
              className={styles.warning}
              disabled={busy}
              onClick={() => void resolveDuplicate("overwrite")}
            >
              ⚠️ 覆盖原文件
              <span className={styles.duplicateHint}>原文件将被替换</span>
            </button>
            <button
              type="button"
              className={styles.secondary}
              disabled={busy}
              onClick={guardClose}
            >
              取消下载
            </button>
          </div>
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

  return (
    <>
      <Dialog title={title} onClose={guardClose}>
        <div className={styles.dialogBody}>
          <div className={styles.targetCard}>
            <Icon
              name={items[0]?.resType === 2 ? "folder" : "file"}
              size={20}
            />
            <div>
              <strong>
                {items.length === 1
                  ? items[0]?.resType === 2
                    ? `${items[0]?.fileName}（文件夹 · 将自动递归下载内部所有文件）`
                    : `${items[0]?.fileName}${items[0]?.fileSize ? ` (${formatBytes(items[0].fileSize)})` : ""}`
                  : summary.text}
              </strong>
              {items.length > 1 ? (
                <ul className={styles.batchList}>
                  {items.map((item, index) => (
                    <li key={`${item.fileId}-${index}`}>
                      <span title={item.fileName}>
                        {index + 1}. {item.fileName}
                      </span>
                      <span className={styles.fileSize}>
                        {item.resType === 2
                          ? "文件夹"
                          : formatBytes(item.fileSize)}
                      </span>
                    </li>
                  ))}
                </ul>
              ) : null}
            </div>
          </div>

          <div className={styles.fieldGroup}>
            <label htmlFor="dl-confirm-target">选择 NAS 保存目录：</label>
            <div className={styles.dialogRow}>
              <input
                id="dl-confirm-target"
                type="text"
                readOnly
                className={styles.pathInput}
                value={targetDir}
                onClick={() => setFolderOpen(true)}
              />
              <button
                type="button"
                className={styles.secondary}
                onClick={() => setFolderOpen(true)}
              >
                <Icon name="folder" /> 浏览目录
              </button>
            </div>
            {space && space.totalBytes > 0 ? (
              space.insufficient ? (
                <p role="alert" className={styles.errorText}>
                  ⚠️ 空间不足：预估需 {formatBytes(space.pendingBytes)}
                  ，目标盘剩余 {formatBytes(space.freeBytes)}
                </p>
              ) : (
                <p className={styles.footerHint}>
                  💾 NAS 目标磁盘容量：剩余可用 {formatBytes(space.freeBytes)}{" "}
                  (总容量 {formatBytes(space.totalBytes)})
                </p>
              )
            ) : null}
            <p className={styles.footerHint}>
              💡 提示：可自由下载至 NAS
              任意存储卷或共享文件夹（选择文件夹下载时将自动保持内部子目录结构）。
            </p>
          </div>

          <div className={styles.formGrid}>
            {batch ? (
              <div className={styles.fieldGroup}>
                <label htmlFor="dl-confirm-conflict">同名文件处理策略：</label>
                <select
                  id="dl-confirm-conflict"
                  value={conflictPolicy}
                  onChange={(event) => setConflictPolicy(event.target.value)}
                >
                  <option value="skip">跳过已存在同名文件 (推荐)</option>
                  <option value="overwrite">覆盖原文件</option>
                  <option value="rename">自动重命名保留两份</option>
                </select>
              </div>
            ) : null}
            <div className={styles.fieldGroup}>
              <label htmlFor="dl-confirm-concurrent">⚡ 同时下载任务上限</label>
              <input
                id="dl-confirm-concurrent"
                type="number"
                min={1}
                max={16}
                value={concurrencyDraft}
                onChange={(event) => setConcurrencyDraft(event.target.value)}
              />
              <span className={styles.footerHint}>
                超出限制的任务将自动排队依次下载
              </span>
            </div>
          </div>

          <label className={styles.checkboxRow}>
            <input
              type="checkbox"
              checked={setDefault}
              onChange={(event) => setSetDefault(event.target.checked)}
            />
            <span>将该目录设为以后的默认下载路径</span>
          </label>

          {error ? (
            <p role="alert" className={styles.errorText}>
              {error}
            </p>
          ) : null}

          <footer className={styles.dialogFooter}>
            <button
              type="button"
              className={styles.primary}
              disabled={busy || space?.insufficient === true}
              onClick={() => void submitPrimary()}
            >
              {busy ? "正在提交..." : submitLabel}
            </button>
          </footer>
        </div>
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
