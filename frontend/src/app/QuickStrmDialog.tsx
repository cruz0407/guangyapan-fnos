import { useEffect, useId, useRef, useState } from "react";
import { Dialog, useNotify } from "../shared/ui";
import { startStrmSync } from "../features/strm/api";
import { errorMessage } from "../features/strm/model";
import { FolderIcon } from "../features/files/icons";

export type QuickStrmTarget =
  | { kind: "folder"; id: string; name: string; path: string }
  | {
      kind: "file";
      id: string;
      name: string;
      parentId: string;
      parentPath: string;
    };

export interface QuickStrmDialogProps {
  target: QuickStrmTarget;
  defaultOutputDir: string;
  onBrowse: (current: string) => Promise<string | null>;
  onClose: () => void;
  onStarted: (message: string) => void;
}

/**
 * One-click STRM generation dialog kept from the legacy files toolbar / row
 * actions. It sends the same `/api/strm/sync` overrides (`cloudParentId`,
 * `cloudFolderPath`, `singleFile`, `keepRootFolder`, `downloadSubtitles`) and
 * leaves directory naming to the existing Rust planner.
 */
export function QuickStrmDialog({
  target,
  defaultOutputDir,
  onBrowse,
  onClose,
  onStarted,
}: QuickStrmDialogProps) {
  const baseId = useId();
  const notify = useNotify();
  const [outputDir, setOutputDir] = useState(defaultOutputDir);
  const [keepFolder, setKeepFolder] = useState(target.kind === "folder");
  const [downloadSubtitles, setDownloadSubtitles] = useState(true);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const busyRef = useRef(false);

  useEffect(() => {
    if (!outputDir && defaultOutputDir) setOutputDir(defaultOutputDir);
  }, [defaultOutputDir, outputDir]);

  const isFolder = target.kind === "folder";
  const keepRowVisible = isFolder && target.id !== "";
  const displayName = isFolder ? target.path || target.name : target.name;

  async function browse() {
    try {
      const picked = await onBrowse(outputDir);
      if (typeof picked === "string" && picked) setOutputDir(picked);
    } catch (cause) {
      setError(`选择目录失败: ${errorMessage(cause, "请重试")}`);
    }
  }

  async function submit() {
    if (busyRef.current) return;
    const dir = outputDir.trim();
    if (!dir) {
      setError("请选择 NAS 本地 STRM 输出目录");
      return;
    }
    busyRef.current = true;
    setBusy(true);
    setError("");
    try {
      if (target.kind === "folder") {
        await startStrmSync({
          cloudParentId: target.id,
          cloudFolderPath: target.path,
          outputDir: dir,
          reason: `快捷生成 (${target.name})`,
          downloadSubtitles,
          keepRootFolder: keepRowVisible && keepFolder,
        });
      } else {
        await startStrmSync({
          cloudParentId: target.parentId,
          cloudFolderPath: target.parentPath || "全部文件",
          outputDir: dir,
          reason: `快捷生成 (${target.name})`,
          downloadSubtitles,
          keepRootFolder: false,
          singleFile: { fileId: target.id, fileName: target.name },
        });
      }
      notify(`🎬 已启动 "${target.name}" 的 STRM 生成任务`);
      onStarted(target.name);
    } catch (cause) {
      if (!busyRef.current) return;
      const message = errorMessage(cause, "请求生成 STRM 失败");
      setError(message);
      notify(`请求生成 STRM 失败: ${message}`);
    } finally {
      busyRef.current = false;
      setBusy(false);
    }
  }

  const header = (
    <div className="modal-header">
      <div className="modal-title">
        <span style={{ fontSize: "18px" }}>🎬</span>
        <span id="quickStrmModalTitle" role="heading" aria-level={2}>
          一键生成 STRM 流媒体映射
        </span>
      </div>
      <button
        type="button"
        className="close-btn"
        aria-label="关闭"
        onClick={() => {
          if (!busy) onClose();
        }}
      >
        &times;
      </button>
    </div>
  );

  return (
    <Dialog
      header={header}
      labelledBy="quickStrmModalTitle"
      modalStyle={{ width: "620px", maxWidth: "95vw" }}
      bodyStyle={{ padding: "20px 24px", gap: "16px" }}
      busy={busy}
      action={
        <button
          type="button"
          className="btn-primary"
          disabled={busy}
          onClick={() => void submit()}
        >
          {busy ? "正在启动…" : "⚡ 立即生成 STRM"}
        </button>
      }
      onClose={() => {
        if (!busy) onClose();
      }}
    >
      <div>
        <div
          style={{
            fontSize: "12px",
            color: "var(--text-muted)",
            marginBottom: "6px",
            fontWeight: 500,
          }}
        >
          网盘源目标：
        </div>
        <div
          style={{
            background: "var(--bg-input)",
            border: "1px solid var(--border-subtle)",
            borderRadius: "10px",
            padding: "12px 14px",
            display: "flex",
            alignItems: "center",
            gap: "10px",
          }}
        >
          <span
            id="quickStrmItemIcon"
            style={{ fontSize: "20px", flexShrink: 0 }}
          >
            {isFolder ? <FolderIcon /> : "🎬"}
          </span>
          <div
            id="quickStrmItemName"
            style={{
              fontWeight: 600,
              fontSize: "13.5px",
              lineHeight: 1.5,
              color: "var(--text-main)",
              wordBreak: "break-all",
              flex: 1,
            }}
            title={displayName}
          >
            {displayName}
          </div>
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
          NAS 本地 STRM 输出目录：
        </div>
        <div style={{ display: "flex", gap: "8px" }}>
          <input
            className="form-input"
            id={`${baseId}-out`}
            type="text"
            value={outputDir}
            onChange={(event) => {
              setOutputDir(event.target.value);
              setError("");
            }}
            aria-label="STRM 输出目录"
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
            onClick={() => void browse()}
            style={{
              height: "38px",
              padding: "0 16px",
              fontSize: "13px",
              flexShrink: 0,
            }}
          >
            <FolderIcon /> 浏览目录
          </button>
        </div>
        <div
          style={{
            fontSize: "12px",
            color: "var(--text-muted)",
            marginTop: "6px",
            lineHeight: 1.5,
          }}
        >
          💡 生成的 <code>.strm</code> 文件可直接被{" "}
          <b>飞牛影视 / Emby / Jellyfin / Infuse</b> 识别刮削并 302
          极速直连播放。
        </div>
      </div>
      <div
        style={{
          display: "flex",
          flexDirection: "column",
          gap: "8px",
          padding: "10px 14px",
          background: "var(--bg-subtle)",
          borderRadius: "8px",
          border: "1px solid var(--border-subtle)",
        }}
      >
        {keepRowVisible && (
          <label
            id="quickStrmKeepFolderRow"
            style={{
              display: "flex",
              alignItems: "center",
              gap: "8px",
              fontSize: "12.5px",
              color: "var(--text-main)",
              cursor: "pointer",
            }}
          >
            <input
              type="checkbox"
              id="quickStrmKeepFolderCb"
              checked={keepFolder}
              onChange={(event) => setKeepFolder(event.target.checked)}
              style={{
                width: "15px",
                height: "15px",
                accentColor: "var(--brand)",
              }}
            />
            <span>
              <span className="sr-only">保留根文件夹 </span>
              在输出目录下创建同名子文件夹（保持目录层级整洁）
            </span>
          </label>
        )}
        <label
          style={{
            display: "flex",
            alignItems: "center",
            gap: "8px",
            fontSize: "12.5px",
            color: "var(--text-main)",
            cursor: "pointer",
          }}
        >
          <input
            type="checkbox"
            id="quickStrmDlSubsCb"
            checked={downloadSubtitles}
            onChange={(event) => setDownloadSubtitles(event.target.checked)}
            style={{
              width: "15px",
              height: "15px",
              accentColor: "var(--brand)",
            }}
          />
          <span>
            <span className="sr-only">同时下载字幕文件 </span>
            同时下载同目录下的外挂字幕文件 (<code>.srt / .ass / .vtt</code>)
          </span>
        </label>
      </div>
      {error && (
        <p role="alert" className="legacy-error">
          {error}
        </p>
      )}
    </Dialog>
  );
}
