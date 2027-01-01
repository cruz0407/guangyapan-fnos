import { useEffect, useRef, useState, type ChangeEvent } from "react";
import { Dialog, useNotify } from "../../shared/ui";
import { formatBytes } from "../transfers/format";
import { Icon } from "../transfers/icons";
import { LocalFolderDialog } from "../transfers/LocalFolderDialog";
import {
  isTerminalJobStatus,
  localizeJobStage,
  startBrowserFolderJob,
  startNasFolderJob,
  useUploadJobs,
} from "./controller";
import {
  collectBrowserFolder,
  nasFolderSelection,
  type BrowserFolderData,
} from "./model";

export interface FolderUploadDialogProps {
  targetParentId: string;
  targetLabel?: string;
  defaultDir?: string;
  onChooseTarget?: () => void;
  onClose: () => void;
  onOpenTransfers?: () => void;
}

export function FolderUploadDialog({
  targetParentId,
  targetLabel = "全部文件",
  defaultDir = "",
  onChooseTarget,
  onClose,
  onOpenTransfers,
}: FolderUploadDialogProps) {
  const notify = useNotify();
  const jobs = useUploadJobs();
  const [tab, setTab] = useState<"nas" | "browser">("nas");
  const [nasPath, setNasPath] = useState("");
  const [nasName, setNasName] = useState("");
  const [browserFolder, setBrowserFolder] = useState<BrowserFolderData | null>(
    null,
  );
  const [pickerOpen, setPickerOpen] = useState(false);
  const [jobId, setJobId] = useState<string | null>(null);
  const [localError, setLocalError] = useState("");
  const folderInputRef = useRef<HTMLInputElement>(null);
  const closeRef = useRef(onClose);
  closeRef.current = onClose;
  const notifiedRef = useRef<string | null>(null);

  const job = jobId ? jobs.find((item) => item.id === jobId) : undefined;
  const activeJob = job && !isTerminalJobStatus(job.status) ? job : undefined;

  useEffect(() => {
    if (!job) return;
    if (job.status === "completed" && notifiedRef.current !== job.id) {
      notifiedRef.current = job.id;
      notify(job.stageText || "文件夹上传完成");
      const timer = window.setTimeout(() => closeRef.current(), 1200);
      return () => window.clearTimeout(timer);
    }
  }, [job, notify]);

  function applyNasPath(raw: string) {
    const selection = nasFolderSelection(raw);
    setNasPath(selection?.path ?? "");
    setNasName(selection?.name ?? "");
    setLocalError("");
  }

  function handleFolderChange(event: ChangeEvent<HTMLInputElement>) {
    const picked = Array.from(event.target.files ?? []);
    const data = collectBrowserFolder(picked);
    if (!data) {
      setBrowserFolder(null);
      setLocalError("所选文件夹为空或仅包含被过滤的系统隐藏文件");
    } else {
      setBrowserFolder(data);
      setLocalError("");
    }
    event.target.value = "";
  }

  function submit() {
    setLocalError("");
    if (tab === "nas") {
      if (!nasPath) {
        setLocalError("请先选择 NAS 上的文件夹");
        return;
      }
      setJobId(startNasFolderJob(nasPath, targetParentId));
      return;
    }
    if (!browserFolder || browserFolder.files.length === 0) {
      setLocalError("请先选择本机文件夹");
      return;
    }
    setJobId(startBrowserFolderJob(browserFolder, targetParentId));
  }

  return (
    <>
      <Dialog
        title="上传文件夹到光鸭网盘"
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

          <div role="group" aria-label="文件夹上传来源" className="subtabs">
            <button
              type="button"
              aria-pressed={tab === "nas"}
              onClick={() => setTab("nas")}
            >
              🖥️ NAS 磁盘文件夹（推荐）
            </button>
            <button
              type="button"
              aria-pressed={tab === "browser"}
              onClick={() => setTab("browser")}
            >
              💻 本机电脑文件夹
            </button>
          </div>

          {tab === "nas" ? (
            <div className="legacy-info-block">
              {nasPath ? (
                <div className="legacy-item">
                  <div className="legacy-item-header">
                    <Icon name="folder" />
                    <div className="legacy-hint">
                      <strong title={nasName}>{nasName || "文件夹"}</strong>
                      <code title={nasPath}>{nasPath}</code>
                    </div>
                    <button
                      type="button"
                      className="btn-secondary btn-sm"
                      onClick={() => setPickerOpen(true)}
                    >
                      重新选择
                    </button>
                  </div>
                </div>
              ) : (
                <button
                  type="button"
                  className="dropzone"
                  onClick={() => setPickerOpen(true)}
                >
                  <span aria-hidden="true">🖥️</span>
                  <strong>点击从 NAS 存储中选择要上传的文件夹</strong>
                  <span className="legacy-hint">
                    NAS
                    后台递归遍历扫描目录树，智能秒传并同步入库，不占用个人电脑性能与网络
                  </span>
                </button>
              )}
              <div className="legacy-row">
                <input
                  type="text"
                  aria-label="NAS 文件夹路径"
                  placeholder="或直接输入/粘贴 NAS 文件夹绝对路径，如 /vol1/1000/MyProject"
                  value={nasPath}
                  onChange={(event) => applyNasPath(event.target.value)}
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
              <div className="dropzone">
                <span aria-hidden="true">📁</span>
                <button
                  type="button"
                  className="btn-secondary"
                  onClick={() => folderInputRef.current?.click()}
                >
                  {browserFolder
                    ? `已选择文件夹：${browserFolder.folderName}`
                    : "点击选择本机电脑上的文件夹"}
                </button>
                <span className="legacy-hint">
                  选择后自动提取完整子目录结构与文件清单流水线上传
                </span>
                <input
                  ref={(element) => {
                    folderInputRef.current = element;
                    if (element) element.setAttribute("webkitdirectory", "");
                  }}
                  className="sr-only"
                  type="file"
                  multiple
                  aria-label="选择本机文件夹"
                  onChange={handleFolderChange}
                />
              </div>
              {browserFolder ? (
                <div className="legacy-item">
                  <div className="legacy-item-header">
                    <Icon name="folder" />
                    <div className="legacy-hint">
                      <strong title={browserFolder.folderName}>
                        {browserFolder.folderName}
                      </strong>
                      <span>
                        文件数: <strong>{browserFolder.totalFiles}</strong> ·
                        总大小:{" "}
                        <strong>{formatBytes(browserFolder.totalBytes)}</strong>
                      </span>
                    </div>
                    <button
                      type="button"
                      className="btn-secondary btn-sm"
                      onClick={() => folderInputRef.current?.click()}
                    >
                      重新选择
                    </button>
                  </div>
                </div>
              ) : null}
              <div className="legacy-info-block">
                <strong>流水线传输与 NAS 空间即时释放：</strong>
                <span>
                  浏览器按目录树结构逐个流式传输至 NAS，NAS
                  在完成每个文件的特征哈希与网盘入库后立即彻底删除该临时暂存文件，杜绝暂存堆积占用
                  NAS 硬盘。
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
                aria-label="文件夹上传进度"
                aria-valuemin={0}
                aria-valuemax={100}
                aria-valuenow={job.percent}
              >
                <div style={{ width: `${job.percent}%` }} />
              </div>
              <div className="legacy-progress-header">
                <span>{job.currentFile || "--"}</span>
                <span>
                  {job.totalFiles > 0
                    ? `${job.finishedFiles}/${job.totalFiles} 文件`
                    : "--"}
                </span>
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
              开始上传文件夹
            </button>
          </footer>
        </div>
      </Dialog>
      {pickerOpen ? (
        <LocalFolderDialog
          title="选择 NAS 文件夹"
          defaultDir={defaultDir}
          initialBrowsePath={nasPath}
          onSelect={(path) => {
            applyNasPath(path);
            setPickerOpen(false);
          }}
          onClose={() => setPickerOpen(false)}
        />
      ) : null}
    </>
  );
}
