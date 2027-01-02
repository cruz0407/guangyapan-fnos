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
import { FolderIcon, fileEmoji } from "../files/icons";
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

  const header = (
    <div className="modal-header">
      <div className="modal-title">
        <span>⬆️</span>
        <span id="uploadModalTitle" role="heading" aria-level={2}>
          上传文件到光鸭网盘
        </span>
      </div>
      <button
        type="button"
        className="close-btn"
        aria-label="关闭"
        onClick={onClose}
      >
        &times;
      </button>
    </div>
  );

  const removeBtnStyle = {
    background: "none",
    border: "none",
    color: "var(--text-muted)",
    cursor: "pointer",
    fontSize: "16px",
    padding: "0 4px",
    lineHeight: 1,
    height: "auto",
    display: "inline-block",
    fontWeight: 400,
    borderRadius: 0,
    boxShadow: "none",
  } as const;

  const smallBtnStyle = {
    padding: "3px 8px",
    fontSize: "11.5px",
  } as const;

  return (
    <>
      <Dialog
        header={header}
        labelledBy="uploadModalTitle"
        backdropId="uploadModal"
        onClose={onClose}
        modalStyle={{ width: "580px", maxWidth: "95vw" }}
        bodyStyle={{ padding: "18px 24px", gap: "14px" }}
        footerStyle={{ padding: "14px 24px" }}
        hideCancel
        footer={
          <>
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
              id="startUploadBtn"
              disabled={Boolean(activeJob)}
              onClick={submit}
            >
              开始上传
            </button>
          </>
        }
      >
        <div
          style={{
            background: "var(--bg-subtle)",
            border: "1px solid var(--border)",
            borderRadius: "10px",
            padding: "10px 14px",
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            gap: "10px",
          }}
        >
          <div
            style={{
              display: "flex",
              alignItems: "center",
              gap: "8px",
              minWidth: 0,
              flex: 1,
            }}
          >
            <span style={{ fontSize: "20px", flexShrink: 0 }}>
              <FolderIcon />
            </span>
            <div style={{ minWidth: 0, flex: 1 }}>
              <div
                style={{
                  fontSize: "11px",
                  color: "var(--text-muted)",
                  lineHeight: 1.2,
                }}
              >
                保存到网盘目录：
              </div>
              <div
                id="uploadTargetFolderText"
                style={{
                  fontSize: "13px",
                  fontWeight: 600,
                  color: "var(--primary)",
                  whiteSpace: "nowrap",
                  overflow: "hidden",
                  textOverflow: "ellipsis",
                  marginTop: "2px",
                }}
              >
                {targetLabel}
              </div>
            </div>
          </div>
          <button
            type="button"
            className="btn-secondary btn-sm"
            onClick={onChooseTarget}
            style={{
              flexShrink: 0,
              padding: "5px 12px",
              fontSize: "12px",
              display: "flex",
              alignItems: "center",
              gap: "4px",
              borderRadius: "6px",
            }}
          >
            <span>
              <FolderIcon />
            </span>
            <span>更改目录</span>
          </button>
        </div>

        <div className="subtabs" style={{ margin: 0, padding: 0 }}>
          <div className="subtabs-left" style={{ width: "100%" }}>
            <button
              type="button"
              className={tab === "nas" ? "subtab-btn active" : "subtab-btn"}
              id="tabUploadNasBtn"
              aria-pressed={tab === "nas"}
              onClick={() => setTab("nas")}
              style={{ flex: 1, textAlign: "center" }}
            >
              🖥️ NAS 磁盘文件（推荐）
            </button>
            <button
              type="button"
              className={tab === "browser" ? "subtab-btn active" : "subtab-btn"}
              id="tabUploadBrowserBtn"
              aria-pressed={tab === "browser"}
              onClick={() => setTab("browser")}
              style={{ flex: 1, textAlign: "center" }}
            >
              💻 本机电脑文件
            </button>
          </div>
        </div>

        <div
          id="uploadSectionNas"
          style={{
            display: tab === "nas" ? "flex" : "none",
            flexDirection: "column",
            gap: "8px",
          }}
        >
          <div
            id="uploadNasSelectedCard"
            style={{
              display: nasFiles.length > 0 ? "block" : "none",
              padding: "12px 14px",
              background: "var(--bg-card)",
              border: "1px solid var(--primary)",
              borderRadius: "10px",
            }}
          >
            <div
              style={{
                display: "flex",
                alignItems: "center",
                justifyContent: "space-between",
                marginBottom: "8px",
                gap: "10px",
              }}
            >
              <div
                style={{
                  fontSize: "12.5px",
                  fontWeight: 600,
                  color: "var(--primary)",
                }}
                id="uploadNasSelectedSummary"
              >
                已选择 {nasFiles.length} 个 NAS 文件
                {nasTotalBytes > 0 ? ` (共 ${formatBytes(nasTotalBytes)})` : ""}
              </div>
              <div style={{ display: "flex", gap: "6px", flexShrink: 0 }}>
                <button
                  type="button"
                  className="btn-secondary btn-sm"
                  onClick={() => setPickerOpen(true)}
                  style={smallBtnStyle}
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
                  style={smallBtnStyle}
                >
                  清空
                </button>
              </div>
            </div>
            <div
              id="uploadNasFileList"
              style={{
                maxHeight: "140px",
                overflowY: "auto",
                display: "flex",
                flexDirection: "column",
                gap: "6px",
                paddingRight: "4px",
              }}
            >
              {nasFiles.map((file) => (
                <div
                  key={file.path}
                  style={{
                    display: "flex",
                    alignItems: "center",
                    justifyContent: "space-between",
                    padding: "6px 10px",
                    background: "var(--bg-subtle)",
                    border: "1px solid var(--border-subtle)",
                    borderRadius: "6px",
                    fontSize: "12px",
                    gap: "8px",
                  }}
                >
                  <div
                    style={{
                      display: "flex",
                      alignItems: "center",
                      gap: "8px",
                      minWidth: 0,
                      flex: 1,
                    }}
                  >
                    <span style={{ fontSize: "15px", flexShrink: 0 }}>
                      {fileEmoji(file.name)}
                    </span>
                    <div style={{ minWidth: 0, flex: 1 }}>
                      <div
                        style={{
                          whiteSpace: "nowrap",
                          overflow: "hidden",
                          textOverflow: "ellipsis",
                          color: "var(--text-main)",
                          fontWeight: 500,
                        }}
                        title={file.name}
                      >
                        {file.name}
                      </div>
                      <div
                        style={{
                          whiteSpace: "nowrap",
                          overflow: "hidden",
                          textOverflow: "ellipsis",
                          color: "var(--text-muted)",
                          fontSize: "10.5px",
                          fontFamily: "monospace",
                        }}
                        title={file.path}
                      >
                        {file.path}
                      </div>
                    </div>
                  </div>
                  <div
                    style={{
                      display: "flex",
                      alignItems: "center",
                      gap: "8px",
                      flexShrink: 0,
                    }}
                  >
                    <span
                      style={{
                        fontSize: "11px",
                        fontFamily: "monospace",
                        color: "var(--text-muted)",
                      }}
                    >
                      {file.size ? formatBytes(file.size) : "--"}
                    </span>
                    <button
                      type="button"
                      aria-label={`移除 ${file.name}`}
                      title="移除此文件"
                      onClick={() =>
                        setNasFiles((previous) =>
                          previous.filter((item) => item.path !== file.path),
                        )
                      }
                      style={removeBtnStyle}
                    >
                      &times;
                    </button>
                  </div>
                </div>
              ))}
            </div>
          </div>

          <div
            id="uploadNasEmptyCard"
            role="button"
            tabIndex={0}
            onClick={() => setPickerOpen(true)}
            onKeyDown={(event) => {
              if (event.key === "Enter" || event.key === " ") {
                event.preventDefault();
                setPickerOpen(true);
              }
            }}
            style={{
              display: nasFiles.length === 0 ? "block" : "none",
              padding: "16px 14px",
              border: "2px dashed var(--border)",
              borderRadius: "10px",
              background: "var(--bg-input)",
              cursor: "pointer",
              textAlign: "center",
              transition: "all 0.2s",
            }}
          >
            <div style={{ fontSize: "26px", marginBottom: "4px" }}>🖥️</div>
            <p
              style={{
                fontSize: "13px",
                fontWeight: 600,
                color: "var(--text-main)",
                margin: "0 0 2px 0",
              }}
            >
              点击从 NAS 存储中浏览选择文件
            </p>
            <span style={{ fontSize: "11px", color: "var(--text-muted)" }}>
              支持批量多选文件，直接利用 NAS
              高速本地磁盘读取与网络直传，无需经过个人电脑中转
            </span>
          </div>

          <div
            style={{
              display: "flex",
              gap: "6px",
              alignItems: "center",
              marginTop: "2px",
            }}
          >
            <input
              type="text"
              id="uploadNasManualPath"
              aria-label="NAS 文件路径"
              placeholder="或输入 NAS 绝对路径 (支持逗号分隔多个，如 /path/to/data/movie1.mkv, /path/to/data/movie2.mkv)"
              value={manualPath}
              onChange={(event) => {
                const value = event.target.value;
                setManualPath(value);
                setNasFiles(parseManualNasPaths(value));
              }}
              style={{
                flex: 1,
                height: "32px",
                fontSize: "12px",
                fontFamily: "monospace",
                padding: "0 10px",
                background: "var(--bg-input)",
                border: "1px solid var(--border)",
                borderRadius: "6px",
                color: "var(--text-main)",
              }}
            />
            <button
              type="button"
              className="btn-secondary btn-sm"
              onClick={() => setPickerOpen(true)}
              style={{
                height: "32px",
                padding: "0 10px",
                fontSize: "12px",
                flexShrink: 0,
              }}
            >
              <FolderIcon /> 浏览 NAS
            </button>
          </div>
        </div>

        <div
          id="uploadSectionBrowser"
          style={{
            display: tab === "browser" ? "flex" : "none",
            flexDirection: "column",
            gap: "8px",
          }}
        >
          <div
            className="dropzone"
            id="uploadBrowserDropzone"
            onClick={() => fileInputRef.current?.click()}
            onDragOver={(event) => event.preventDefault()}
            onDrop={handleDrop}
            style={{
              padding: "18px 14px",
              border: "2px dashed var(--border)",
              borderRadius: "10px",
              background: "var(--bg-input)",
              cursor: "pointer",
              textAlign: "center",
              transition: "all 0.2s",
            }}
          >
            <div style={{ fontSize: "26px", marginBottom: "4px" }}>📤</div>
            <p
              id="uploadFileNameText"
              style={{
                fontSize: "13px",
                fontWeight: 500,
                color: "var(--text-main)",
                margin: 0,
              }}
            >
              {browserFiles.length === 0
                ? "点击选择或拖拽多个本机电脑文件到此处"
                : `已选 ${browserFiles.length} 个文件，可继续点击或拖拽追加`}
            </p>
            <span
              style={{
                fontSize: "11px",
                color: "var(--text-muted)",
                display: "block",
                marginTop: "2px",
              }}
            >
              支持按住 Ctrl/Shift 键多选文件批量上传
            </span>
            <input
              ref={fileInputRef}
              id="uploadFileInput"
              type="file"
              multiple
              aria-label="选择本机文件"
              onChange={handleFileChange}
              style={{ display: "none" }}
            />
          </div>

          <div
            id="uploadBrowserSelectedCard"
            style={{
              display: browserFiles.length > 0 ? "block" : "none",
              padding: "12px 14px",
              background: "var(--bg-card)",
              border: "1px solid var(--primary)",
              borderRadius: "10px",
            }}
          >
            <div
              style={{
                display: "flex",
                alignItems: "center",
                justifyContent: "space-between",
                marginBottom: "8px",
                gap: "10px",
              }}
            >
              <div
                style={{
                  fontSize: "12.5px",
                  fontWeight: 600,
                  color: "var(--primary)",
                }}
                id="uploadBrowserSelectedSummary"
              >
                已选择 {browserFiles.length} 个本机文件 (共{" "}
                {formatBytes(browserTotalBytes)})
              </div>
              <div style={{ display: "flex", gap: "6px", flexShrink: 0 }}>
                <button
                  type="button"
                  className="btn-secondary btn-sm"
                  onClick={() => fileInputRef.current?.click()}
                  style={smallBtnStyle}
                >
                  重新选择 / 增选
                </button>
                <button
                  type="button"
                  className="btn-secondary btn-sm"
                  onClick={() => setBrowserFiles([])}
                  style={smallBtnStyle}
                >
                  清空
                </button>
              </div>
            </div>
            <div
              id="uploadBrowserFileList"
              style={{
                maxHeight: "140px",
                overflowY: "auto",
                display: "flex",
                flexDirection: "column",
                gap: "6px",
                paddingRight: "4px",
              }}
            >
              {browserFiles.map((file, index) => (
                <div
                  key={`${file.name}-${file.size}-${index}`}
                  style={{
                    display: "flex",
                    alignItems: "center",
                    justifyContent: "space-between",
                    padding: "6px 10px",
                    background: "var(--bg-subtle)",
                    border: "1px solid var(--border-subtle)",
                    borderRadius: "6px",
                    fontSize: "12px",
                    gap: "8px",
                  }}
                >
                  <div
                    style={{
                      display: "flex",
                      alignItems: "center",
                      gap: "8px",
                      minWidth: 0,
                      flex: 1,
                    }}
                  >
                    <span style={{ fontSize: "15px", flexShrink: 0 }}>
                      {fileEmoji(file.name)}
                    </span>
                    <span
                      style={{
                        whiteSpace: "nowrap",
                        overflow: "hidden",
                        textOverflow: "ellipsis",
                        color: "var(--text-main)",
                        fontWeight: 500,
                      }}
                      title={file.name}
                    >
                      {file.name}
                    </span>
                  </div>
                  <div
                    style={{
                      display: "flex",
                      alignItems: "center",
                      gap: "8px",
                      flexShrink: 0,
                    }}
                  >
                    <span
                      style={{
                        fontSize: "11px",
                        fontFamily: "monospace",
                        color: "var(--text-muted)",
                      }}
                    >
                      {formatBytes(file.size)}
                    </span>
                    <button
                      type="button"
                      aria-label={`移除 ${file.name}`}
                      title="移除此文件"
                      onClick={() =>
                        setBrowserFiles((previous) =>
                          previous.filter((_, i) => i !== index),
                        )
                      }
                      style={removeBtnStyle}
                    >
                      &times;
                    </button>
                  </div>
                </div>
              ))}
            </div>
          </div>

          <div
            style={{
              background: "var(--bg-subtle)",
              border: "1px solid var(--border-subtle)",
              borderRadius: "8px",
              padding: "8px 12px",
              display: "flex",
              alignItems: "flex-start",
              gap: "8px",
            }}
          >
            <span
              style={{
                fontSize: "14px",
                flexShrink: 0,
                marginTop: "1px",
              }}
            >
              💾
            </span>
            <div style={{ flex: 1, minWidth: 0, lineHeight: 1.45 }}>
              <div
                style={{
                  fontSize: "11.5px",
                  color: "var(--text-secondary)",
                  fontWeight: 600,
                }}
              >
                NAS 中转暂存目录：
              </div>
              <div
                id="uploadNasStagingPathDisplay"
                style={{
                  fontSize: "11.5px",
                  fontFamily: "monospace",
                  color: "var(--primary)",
                  wordBreak: "break-all",
                  margin: "2px 0",
                }}
              >
                {stagingDir}
              </div>
              <div style={{ fontSize: "11px", color: "var(--text-muted)" }}>
                说明：本机文件将高速传输至 NAS 暂存并推入后台上传任务，
                <b>云端入库完成后 NAS 暂存文件将自动彻底清理</b>。
              </div>
            </div>
          </div>
        </div>

        {job ? (
          <div
            id="uploadProgressSection"
            style={{ display: "block", paddingTop: "4px" }}
          >
            <div
              className="task-details"
              style={{
                marginBottom: "6px",
                display: "flex",
                justifyContent: "space-between",
                alignItems: "center",
              }}
            >
              <span
                id="uploadStatusLabel"
                role={job.status === "failed" ? "alert" : "status"}
                style={{
                  fontSize: "12.5px",
                  color: "var(--text)",
                  fontWeight: 500,
                }}
              >
                {localizeJobStage(job)}
              </span>
              <span
                id="uploadPctLabel"
                style={{
                  fontSize: "12.5px",
                  fontWeight: 700,
                  color: "var(--primary)",
                }}
              >
                {job.percent}%
              </span>
            </div>
            <div
              className="progress-bar-bg"
              role="progressbar"
              aria-label="上传进度"
              aria-valuemin={0}
              aria-valuemax={100}
              aria-valuenow={job.percent}
              style={{
                height: "8px",
                background: "var(--bg-subtle)",
                borderRadius: "4px",
                overflow: "hidden",
              }}
            >
              <div
                className="progress-bar-fill"
                id="uploadProgressBar"
                style={{
                  width: `${job.percent}%`,
                  height: "100%",
                  background: "var(--primary)",
                  transition: "width 0.3s ease",
                }}
              />
            </div>
          </div>
        ) : null}

        {localError ? (
          <p role="alert" className="legacy-error">
            {localError}
          </p>
        ) : null}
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
