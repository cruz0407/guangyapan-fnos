import {
  useEffect,
  useRef,
  useState,
  type ChangeEvent,
  type DragEvent,
} from "react";
import { Dialog, useNotify } from "../../shared/ui";
import { formatBytes } from "../transfers/format";
import type { FsFileSelection } from "../transfers/fs";
import { Icon } from "../transfers/icons";
import { LocalFileDialog } from "../transfers/LocalFileDialog";
import styles from "./uploads.module.css";
import {
  isTerminalJobStatus,
  localizeJobStage,
  startBrowserFilesJob,
  startNasUploadJob,
  useUploadJobs,
} from "./controller";
import { dedupeBrowserFiles, parseManualNasPaths } from "./model";

export interface UploadDialogProps {
  targetParentId: string;
  targetLabel?: string;
  stagingDir?: string;
  defaultDir?: string;
  onChooseTarget?: () => void;
  onClose: () => void;
  onOpenTransfers?: () => void;
}

export function UploadDialog({
  targetParentId,
  targetLabel = "全部文件",
  stagingDir = "--",
  defaultDir = "",
  onChooseTarget,
  onClose,
  onOpenTransfers,
}: UploadDialogProps) {
  const notify = useNotify();
  const jobs = useUploadJobs();
  const [tab, setTab] = useState<"nas" | "browser">("nas");
  const [nasFiles, setNasFiles] = useState<FsFileSelection[]>([]);
  const [manualPath, setManualPath] = useState("");
  const [browserFiles, setBrowserFiles] = useState<File[]>([]);
  const [pickerOpen, setPickerOpen] = useState(false);
  const [jobId, setJobId] = useState<string | null>(null);
  const [localError, setLocalError] = useState("");
  const fileInputRef = useRef<HTMLInputElement>(null);
  const closeRef = useRef(onClose);
  closeRef.current = onClose;
  const notifiedRef = useRef<string | null>(null);

  const job = jobId ? jobs.find((item) => item.id === jobId) : undefined;
  const activeJob = job && !isTerminalJobStatus(job.status) ? job : undefined;

  useEffect(() => {
    if (!job) return;
    if (job.status === "completed" && notifiedRef.current !== job.id) {
      notifiedRef.current = job.id;
      notify(job.stageText || "上传成功");
      const timer = window.setTimeout(() => closeRef.current(), 1200);
      return () => window.clearTimeout(timer);
    }
  }, [job, notify]);

  function handleFileChange(event: ChangeEvent<HTMLInputElement>) {
    const picked = Array.from(event.target.files ?? []);
    if (picked.length > 0) {
      setBrowserFiles((previous) =>
        dedupeBrowserFiles([...previous, ...picked]),
      );
      setLocalError("");
    }
    event.target.value = "";
  }

  function handleDrop(event: DragEvent<HTMLDivElement>) {
    event.preventDefault();
    const dropped = Array.from(event.dataTransfer?.files ?? []);
    if (dropped.length > 0) {
      setBrowserFiles((previous) =>
        dedupeBrowserFiles([...previous, ...dropped]),
      );
      setLocalError("");
    }
  }

  function submit() {
    setLocalError("");
    if (tab === "nas") {
      if (nasFiles.length === 0) {
        setLocalError("请先选择 NAS 上的文件");
        return;
      }
      const id = startNasUploadJob(
        nasFiles.map((file) => file.path),
        targetParentId,
        nasFiles.length === 1 ? { customName: nasFiles[0]?.name } : {},
      );
      setJobId(id);
      return;
    }
    if (browserFiles.length === 0) {
      setLocalError("请先选择要上传的本机文件");
      return;
    }
    setJobId(startBrowserFilesJob(browserFiles, targetParentId));
  }

  const nasTotalBytes = nasFiles.reduce(
    (sum, file) => sum + (file.size || 0),
    0,
  );
  const browserTotalBytes = browserFiles.reduce(
    (sum, file) => sum + (file.size || 0),
    0,
  );

  return (
    <>
      <Dialog
        title="上传文件到光鸭网盘"
        onClose={() => {
          onClose();
        }}
      >
        <div className={styles.dialogBody}>
          <div className={styles.targetRow}>
            <div>
              <span className={styles.fieldHint}>保存到网盘目录：</span>
              <strong>{targetLabel}</strong>
            </div>
            {onChooseTarget ? (
              <button
                type="button"
                className={styles.secondary}
                onClick={onChooseTarget}
              >
                <Icon name="folder" /> 更改目录
              </button>
            ) : null}
          </div>

          <div role="group" aria-label="上传来源" className={styles.tabs}>
            <button
              type="button"
              aria-pressed={tab === "nas"}
              className={tab === "nas" ? styles.tabOn : styles.tabOff}
              onClick={() => setTab("nas")}
            >
              🖥️ NAS 磁盘文件（推荐）
            </button>
            <button
              type="button"
              aria-pressed={tab === "browser"}
              className={tab === "browser" ? styles.tabOn : styles.tabOff}
              onClick={() => setTab("browser")}
            >
              💻 本机电脑文件
            </button>
          </div>

          {tab === "nas" ? (
            <div className={styles.section}>
              {nasFiles.length > 0 ? (
                <div className={styles.selectedCard}>
                  <div className={styles.selectedHead}>
                    <strong>
                      已选择 {nasFiles.length} 个 NAS 文件
                      {nasTotalBytes > 0
                        ? ` (共 ${formatBytes(nasTotalBytes)})`
                        : ""}
                    </strong>
                    <div className={styles.rowGap}>
                      <button
                        type="button"
                        className={styles.secondary}
                        onClick={() => setPickerOpen(true)}
                      >
                        重新选择 / 增选
                      </button>
                      <button
                        type="button"
                        className={styles.secondary}
                        onClick={() => {
                          setNasFiles([]);
                          setManualPath("");
                        }}
                      >
                        清空
                      </button>
                    </div>
                  </div>
                  <ul className={styles.selectedList}>
                    {nasFiles.map((file) => (
                      <li key={file.path}>
                        <Icon name="file" />
                        <div className={styles.selectedInfo}>
                          <span className={styles.ellipsis} title={file.name}>
                            {file.name}
                          </span>
                          <code className={styles.ellipsis} title={file.path}>
                            {file.path}
                          </code>
                        </div>
                        <span className={styles.fileSize}>
                          {file.size ? formatBytes(file.size) : "--"}
                        </span>
                        <button
                          type="button"
                          className={styles.iconButton}
                          title="移除此文件"
                          aria-label={`移除 ${file.name}`}
                          onClick={() =>
                            setNasFiles((previous) =>
                              previous.filter(
                                (item) => item.path !== file.path,
                              ),
                            )
                          }
                        >
                          ×
                        </button>
                      </li>
                    ))}
                  </ul>
                </div>
              ) : (
                <button
                  type="button"
                  className={styles.dropzone}
                  onClick={() => setPickerOpen(true)}
                >
                  <span aria-hidden="true">🖥️</span>
                  <strong>点击从 NAS 存储中浏览选择文件</strong>
                  <span className={styles.fieldHint}>
                    支持批量多选文件，直接利用 NAS
                    高速本地磁盘读取与网络直传，无需经过个人电脑中转
                  </span>
                </button>
              )}
              <div className={styles.rowGap}>
                <input
                  type="text"
                  aria-label="NAS 文件路径"
                  placeholder="或输入 NAS 绝对路径 (支持逗号分隔多个，如 /path/a.mkv, /path/b.mkv)"
                  value={manualPath}
                  onChange={(event) => {
                    const value = event.target.value;
                    setManualPath(value);
                    setNasFiles(parseManualNasPaths(value));
                  }}
                />
                <button
                  type="button"
                  className={styles.secondary}
                  onClick={() => setPickerOpen(true)}
                >
                  <Icon name="folder" /> 浏览 NAS
                </button>
              </div>
            </div>
          ) : (
            <div className={styles.section}>
              <div
                className={styles.dropzone}
                onDragOver={(event) => event.preventDefault()}
                onDrop={handleDrop}
              >
                <span aria-hidden="true">📤</span>
                <button
                  type="button"
                  className={styles.dropzoneButton}
                  onClick={() => fileInputRef.current?.click()}
                >
                  {browserFiles.length === 0
                    ? "点击选择或拖拽多个本机电脑文件到此处"
                    : `已选 ${browserFiles.length} 个文件，可继续点击或拖拽追加`}
                </button>
                <span className={styles.fieldHint}>
                  支持按住 Ctrl/Shift 键多选文件批量上传
                </span>
                <input
                  ref={fileInputRef}
                  className={styles.srOnly}
                  type="file"
                  multiple
                  aria-label="选择本机文件"
                  onChange={handleFileChange}
                />
              </div>
              {browserFiles.length > 0 ? (
                <div className={styles.selectedCard}>
                  <div className={styles.selectedHead}>
                    <strong>
                      已选择 {browserFiles.length} 个本机文件 (共{" "}
                      {formatBytes(browserTotalBytes)})
                    </strong>
                    <div className={styles.rowGap}>
                      <button
                        type="button"
                        className={styles.secondary}
                        onClick={() => fileInputRef.current?.click()}
                      >
                        重新选择 / 增选
                      </button>
                      <button
                        type="button"
                        className={styles.secondary}
                        onClick={() => setBrowserFiles([])}
                      >
                        清空
                      </button>
                    </div>
                  </div>
                  <ul className={styles.selectedList}>
                    {browserFiles.map((file, index) => (
                      <li key={`${file.name}-${file.size}-${index}`}>
                        <Icon name="file" />
                        <div className={styles.selectedInfo}>
                          <span className={styles.ellipsis} title={file.name}>
                            {file.name}
                          </span>
                        </div>
                        <span className={styles.fileSize}>
                          {formatBytes(file.size)}
                        </span>
                        <button
                          type="button"
                          className={styles.iconButton}
                          title="移除此文件"
                          aria-label={`移除 ${file.name}`}
                          onClick={() =>
                            setBrowserFiles((previous) =>
                              previous.filter((_, i) => i !== index),
                            )
                          }
                        >
                          ×
                        </button>
                      </li>
                    ))}
                  </ul>
                </div>
              ) : null}
              <div className={styles.noteCard}>
                <strong>NAS 中转暂存目录：{stagingDir}</strong>
                <span>
                  本机文件将高速传输至 NAS
                  暂存并推入后台上传任务，云端入库完成后 NAS
                  暂存文件将自动彻底清理。
                </span>
              </div>
            </div>
          )}

          {job ? (
            <div className={styles.progressSection}>
              <div className={styles.progressHead}>
                <span
                  role={job.status === "failed" ? "alert" : "status"}
                  className={job.status === "failed" ? styles.errorText : ""}
                >
                  {localizeJobStage(job)}
                </span>
                <strong>{job.percent}%</strong>
              </div>
              <div
                className={styles.progressBar}
                role="progressbar"
                aria-label="上传进度"
                aria-valuemin={0}
                aria-valuemax={100}
                aria-valuenow={job.percent}
              >
                <div style={{ width: `${job.percent}%` }} />
              </div>
            </div>
          ) : null}

          {localError ? (
            <p role="alert" className={styles.errorText}>
              {localError}
            </p>
          ) : null}

          <footer className={styles.dialogFooter}>
            {activeJob && onOpenTransfers ? (
              <button
                type="button"
                className={styles.secondary}
                onClick={() => {
                  onClose();
                  onOpenTransfers();
                }}
              >
                后台运行 (在传输中查看)
              </button>
            ) : null}
            <button
              type="button"
              className={styles.primary}
              disabled={Boolean(activeJob)}
              onClick={submit}
            >
              开始上传
            </button>
          </footer>
        </div>
      </Dialog>
      {pickerOpen ? (
        <LocalFileDialog
          title="选择 NAS 上的文件"
          defaultDir={defaultDir}
          initialSelection={nasFiles}
          onConfirm={(files) => {
            setNasFiles(files);
            setManualPath(files.map((file) => file.path).join(", "));
            setPickerOpen(false);
            setLocalError("");
          }}
          onClose={() => setPickerOpen(false)}
        />
      ) : null}
    </>
  );
}
