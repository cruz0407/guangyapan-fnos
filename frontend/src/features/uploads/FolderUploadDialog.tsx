import { useEffect, useRef, useState, type ChangeEvent } from "react";
import { Dialog, useNotify } from "../../shared/ui";
import { formatBytes } from "../transfers/format";
import { FolderIcon } from "../files/icons";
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

  const header = (
    <div className="modal-header">
      <div className="modal-title">
        <span>
          <FolderIcon />
        </span>
        <span id="folderUploadModalTitle" role="heading" aria-level={2}>
          上传文件夹到光鸭网盘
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

  return (
    <>
      <Dialog
        header={header}
        labelledBy="folderUploadModalTitle"
        backdropId="folderUploadModal"
        onClose={onClose}
        modalStyle={{ width: "600px", maxWidth: "95vw" }}
        bodyStyle={{ padding: "18px 24px", gap: "14px" }}
        footerStyle={{
          padding: "14px 24px",
          display: "flex",
          justifyContent: "space-between",
          alignItems: "center",
        }}
        hideCancel
        footer={
          <>
            <button type="button" className="btn-secondary" onClick={onClose}>
              关闭
            </button>
            <div style={{ display: "flex", gap: "8px" }}>
              {activeJob && onOpenTransfers ? (
                <button
                  type="button"
                  className="btn-outline"
                  id="folderUploadBackgroundBtn"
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
                id="startFolderUploadBtn"
                disabled={Boolean(activeJob)}
                onClick={submit}
              >
                开始上传文件夹
              </button>
            </div>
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
                id="folderUploadTargetFolderText"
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
              id="tabFolderUploadNasBtn"
              aria-pressed={tab === "nas"}
              onClick={() => setTab("nas")}
              style={{ flex: 1, textAlign: "center" }}
            >
              🖥️ NAS 磁盘文件夹（推荐）
            </button>
            <button
              type="button"
              className={tab === "browser" ? "subtab-btn active" : "subtab-btn"}
              id="tabFolderUploadBrowserBtn"
              aria-pressed={tab === "browser"}
              onClick={() => setTab("browser")}
              style={{ flex: 1, textAlign: "center" }}
            >
              💻 本机电脑文件夹
            </button>
          </div>
        </div>

        <div
          id="folderUploadSectionNas"
          style={{
            display: tab === "nas" ? "flex" : "none",
            flexDirection: "column",
            gap: "8px",
          }}
        >
          <div
            id="folderUploadNasSelectedCard"
            style={{
              display: nasPath ? "block" : "none",
              padding: "10px 12px",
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
                gap: "10px",
              }}
            >
              <div
                style={{
                  display: "flex",
                  alignItems: "center",
                  gap: "10px",
                  minWidth: 0,
                  flex: 1,
                }}
              >
                <span style={{ fontSize: "26px", flexShrink: 0 }}>
                  <FolderIcon />
                </span>
                <div style={{ minWidth: 0, flex: 1 }}>
                  <div
                    id="folderUploadNasFolderName"
                    style={{
                      fontSize: "13.5px",
                      fontWeight: 600,
                      color: "var(--text-main)",
                      whiteSpace: "nowrap",
                      overflow: "hidden",
                      textOverflow: "ellipsis",
                    }}
                  >
                    {nasName || "--"}
                  </div>
                  <div
                    style={{
                      display: "flex",
                      gap: "12px",
                      fontSize: "11px",
                      color: "var(--text-muted)",
                      marginTop: "2px",
                    }}
                  >
                    <span
                      style={{
                        whiteSpace: "nowrap",
                        overflow: "hidden",
                        textOverflow: "ellipsis",
                        maxWidth: "280px",
                      }}
                      id="folderUploadNasFolderPath"
                      title={nasPath}
                    >
                      {nasPath || "/vol1/..."}
                    </span>
                  </div>
                </div>
              </div>
              <button
                type="button"
                className="btn-secondary btn-sm"
                onClick={() => setPickerOpen(true)}
                style={{
                  flexShrink: 0,
                  padding: "4px 10px",
                  fontSize: "12px",
                }}
              >
                重新选择
              </button>
            </div>
          </div>

          <div
            id="folderUploadNasEmptyCard"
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
              display: nasPath ? "none" : "block",
              padding: "18px 14px",
              border: "2px dashed var(--border)",
              borderRadius: "10px",
              background: "var(--bg-input)",
              cursor: "pointer",
              textAlign: "center",
              transition: "all 0.2s",
            }}
          >
            <div style={{ fontSize: "28px", marginBottom: "4px" }}>🖥️</div>
            <p
              style={{
                fontSize: "13px",
                fontWeight: 600,
                color: "var(--text-main)",
                margin: "0 0 2px 0",
              }}
            >
              点击从 NAS 存储中选择要上传的文件夹
            </p>
            <span style={{ fontSize: "11px", color: "var(--text-muted)" }}>
              NAS
              后台递归遍历扫描目录树，智能秒传并同步入库，不占用个人电脑性能与网络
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
              id="folderUploadNasManualPath"
              aria-label="NAS 文件夹路径"
              placeholder="或直接输入/粘贴 NAS 文件夹绝对路径，如 /vol1/1000/MyProject"
              value={nasPath}
              onChange={(event) => applyNasPath(event.target.value)}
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
          id="folderUploadSectionBrowser"
          style={{
            display: tab === "browser" ? "flex" : "none",
            flexDirection: "column",
            gap: "8px",
          }}
        >
          <div
            id="folderUploadBrowserDropzone"
            onClick={() => folderInputRef.current?.click()}
            style={{
              display: browserFolder ? "none" : "block",
              padding: "18px 14px",
              border: "2px dashed var(--border)",
              borderRadius: "10px",
              background: "var(--bg-input)",
              cursor: "pointer",
              textAlign: "center",
              transition: "all 0.2s",
            }}
          >
            <div style={{ fontSize: "28px", marginBottom: "4px" }}>
              <FolderIcon />
            </div>
            <p
              id="folderUploadBrowserNameText"
              style={{
                fontSize: "13px",
                fontWeight: 500,
                color: "var(--text-main)",
                margin: 0,
              }}
            >
              点击选择本机电脑上的文件夹
            </p>
            <span
              style={{
                fontSize: "11px",
                color: "var(--text-muted)",
                display: "block",
                marginTop: "2px",
              }}
            >
              选择后自动提取完整子目录结构与文件清单流水线上传
            </span>
            <input
              ref={(element) => {
                folderInputRef.current = element;
                if (element) {
                  element.setAttribute("webkitdirectory", "");
                  element.setAttribute("directory", "");
                }
              }}
              id="folderUploadBrowserInput"
              type="file"
              multiple
              aria-label="选择本机文件夹"
              onChange={handleFolderChange}
              style={{ display: "none" }}
            />
          </div>

          <div
            id="folderUploadBrowserSelectedCard"
            style={{
              display: browserFolder ? "block" : "none",
              padding: "10px 12px",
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
                gap: "10px",
              }}
            >
              <div
                style={{
                  display: "flex",
                  alignItems: "center",
                  gap: "10px",
                  minWidth: 0,
                  flex: 1,
                }}
              >
                <span style={{ fontSize: "26px", flexShrink: 0 }}>
                  <FolderIcon />
                </span>
                <div style={{ minWidth: 0, flex: 1 }}>
                  <div
                    id="folderUploadBrowserFolderName"
                    style={{
                      fontSize: "13.5px",
                      fontWeight: 600,
                      color: "var(--text-main)",
                      whiteSpace: "nowrap",
                      overflow: "hidden",
                      textOverflow: "ellipsis",
                    }}
                  >
                    {browserFolder?.folderName || "--"}
                  </div>
                  <div
                    style={{
                      display: "flex",
                      gap: "12px",
                      fontSize: "11px",
                      color: "var(--text-muted)",
                      marginTop: "2px",
                    }}
                  >
                    <span>
                      文件数:{" "}
                      <strong
                        id="folderUploadBrowserFileCount"
                        style={{ color: "var(--text-main)" }}
                      >
                        {browserFolder?.totalFiles ?? 0}
                      </strong>
                    </span>
                    <span>
                      总大小:{" "}
                      <strong
                        id="folderUploadBrowserTotalSize"
                        style={{ color: "var(--text-main)" }}
                      >
                        {browserFolder
                          ? formatBytes(browserFolder.totalBytes)
                          : "--"}
                      </strong>
                    </span>
                  </div>
                </div>
              </div>
              <button
                type="button"
                className="btn-secondary btn-sm"
                onClick={() => folderInputRef.current?.click()}
                style={{
                  flexShrink: 0,
                  padding: "4px 10px",
                  fontSize: "12px",
                }}
              >
                重新选择
              </button>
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
            <span style={{ fontSize: "14px", flexShrink: 0, marginTop: "1px" }}>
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
                流水线传输与 NAS 空间即时释放：
              </div>
              <div
                style={{
                  fontSize: "11px",
                  color: "var(--text-muted)",
                  marginTop: "2px",
                }}
              >
                浏览器按目录树结构逐个流式传输至 NAS，NAS
                在完成每个文件的特征哈希与网盘入库后
                <b>立即彻底删除该临时暂存文件</b>，杜绝暂存堆积占用 NAS 硬盘。
              </div>
            </div>
          </div>
        </div>

        {job ? (
          <div
            id="folderUploadProgressSection"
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
                id="folderUploadStatusLabel"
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
                id="folderUploadPctLabel"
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
              aria-label="文件夹上传进度"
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
                id="folderUploadProgressBar"
                style={{
                  width: `${job.percent}%`,
                  height: "100%",
                  background: "var(--primary)",
                  transition: "width 0.3s ease",
                }}
              />
            </div>
            <div
              style={{
                display: "flex",
                justifyContent: "space-between",
                alignItems: "center",
                fontSize: "11.5px",
                color: "var(--text-muted)",
                marginTop: "6px",
              }}
            >
              <span
                id="folderUploadCurrentFileLabel"
                style={{
                  whiteSpace: "nowrap",
                  overflow: "hidden",
                  textOverflow: "ellipsis",
                  maxWidth: "320px",
                }}
              >
                {job.currentFile || "--"}
              </span>
              <span
                id="folderUploadStatsLabel"
                style={{ fontFamily: "monospace", flexShrink: 0 }}
              >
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
