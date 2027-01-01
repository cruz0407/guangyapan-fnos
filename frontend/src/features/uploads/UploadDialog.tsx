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
        hideCancel
        onClose={() => {
          onClose();
        }}
      >
        <div className="legacy-stack">
          <div className="legacy-item-header">
            <div>
              <span className="legacy-hint">保存到网盘目录：</span>
              <strong>{targetLabel}</strong>
            </div>
            {onChooseTarget ? (
              <button
                type="button"
                className="btn-secondary btn-sm"
                onClick={onChooseTarget}
              >
                <Icon name="folder" /> 更改目录
              </button>
            ) : null}
          </div>

          <div role="group" aria-label="上传来源" className="subtabs">
            <button
              type="button"
              aria-pressed={tab === "nas"}
              onClick={() => setTab("nas")}
            >
              🖥️ NAS 磁盘文件（推荐）
            </button>
            <button
              type="button"
              aria-pressed={tab === "browser"}
              onClick={() => setTab("browser")}
            >
              💻 本机电脑文件
            </button>
          </div>

          {tab === "nas" ? (
            <div className="legacy-info-block">
              {nasFiles.length > 0 ? (
                <div className="legacy-item">
                  <div className="legacy-item-header">
                    <strong>
                      已选择 {nasFiles.length} 个 NAS 文件
                      {nasTotalBytes > 0
                        ? ` (共 ${formatBytes(nasTotalBytes)})`
                        : ""}
                    </strong>
                    <div className="legacy-row">
                      <button
                        type="button"
                        className="btn-secondary btn-sm"
                        onClick={() => setPickerOpen(true)}
                      >
                        重新选择 / 增选
                      </button>
                      <button
                        type="button"
                        className="btn-secondary btn-sm"
                        onClick={() => {
                          setNasFiles([]);
                          setManualPath("");
                        }}
                      >
                        清空
                      </button>
                    </div>
                  </div>
                  <ul className="legacy-list">
                    {nasFiles.map((file) => (
                      <li key={file.path}>
                        <Icon name="file" />
                        <div className="legacy-hint">
                          <span title={file.name}>{file.name}</span>
                          <code title={file.path}>{file.path}</code>
                        </div>
                        <span className="legacy-meta">
                          {file.size ? formatBytes(file.size) : "--"}
                        </span>
                        <button
                          type="button"
                          className="btn-sm btn-icon transfer-action-btn"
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
                  className="dropzone"
                  onClick={() => setPickerOpen(true)}
                >
                  <span aria-hidden="true">🖥️</span>
                  <strong>点击从 NAS 存储中浏览选择文件</strong>
                  <span className="legacy-hint">
                    支持批量多选文件，直接利用 NAS
                    高速本地磁盘读取与网络直传，无需经过个人电脑中转
                  </span>
                </button>
              )}
              <div className="legacy-row">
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
                  className="btn-secondary btn-sm"
                  onClick={() => setPickerOpen(true)}
                >
                  <Icon name="folder" /> 浏览 NAS
                </button>
              </div>
            </div>
          ) : (
            <div className="legacy-info-block">
              <div
                className="dropzone"
                onDragOver={(event) => event.preventDefault()}
                onDrop={handleDrop}
              >
                <span aria-hidden="true">📤</span>
                <button
                  type="button"
                  className="btn-secondary"
                  onClick={() => fileInputRef.current?.click()}
                >
                  {browserFiles.length === 0
                    ? "点击选择或拖拽多个本机电脑文件到此处"
                    : `已选 ${browserFiles.length} 个文件，可继续点击或拖拽追加`}
                </button>
                <span className="legacy-hint">
                  支持按住 Ctrl/Shift 键多选文件批量上传
                </span>
                <input
                  ref={fileInputRef}
                  className="sr-only"
                  type="file"
                  multiple
                  aria-label="选择本机文件"
                  onChange={handleFileChange}
                />
              </div>
              {browserFiles.length > 0 ? (
                <div className="legacy-item">
                  <div className="legacy-item-header">
                    <strong>
                      已选择 {browserFiles.length} 个本机文件 (共{" "}
                      {formatBytes(browserTotalBytes)})
                    </strong>
                    <div className="legacy-row">
                      <button
                        type="button"
                        className="btn-secondary btn-sm"
                        onClick={() => fileInputRef.current?.click()}
                      >
                        重新选择 / 增选
                      </button>
                      <button
                        type="button"
                        className="btn-secondary btn-sm"
                        onClick={() => setBrowserFiles([])}
                      >
                        清空
                      </button>
                    </div>
                  </div>
                  <ul className="legacy-list">
                    {browserFiles.map((file, index) => (
                      <li key={`${file.name}-${file.size}-${index}`}>
                        <Icon name="file" />
                        <div className="legacy-hint">
                          <span title={file.name}>{file.name}</span>
                        </div>
                        <span className="legacy-meta">
                          {formatBytes(file.size)}
                        </span>
                        <button
                          type="button"
                          className="btn-sm btn-icon transfer-action-btn"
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
              <div className="legacy-info-block">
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
            <div className="legacy-progress-panel">
              <div className="legacy-progress-header">
                <span
                  role={job.status === "failed" ? "alert" : "status"}
                  className={job.status === "failed" ? "legacy-error" : ""}
                >
                  {localizeJobStage(job)}
                </span>
                <strong>{job.percent}%</strong>
              </div>
              <div
                className="progress-bar-bg"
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
            <p role="alert" className="legacy-error">
              {localError}
            </p>
          ) : null}

          <footer className="modal-footer">
            <button type="button" className="btn-secondary" onClick={onClose}>
              关闭
            </button>
            {activeJob && onOpenTransfers ? (
              <button
                type="button"
                className="btn-outline"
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
              className="btn-primary"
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
