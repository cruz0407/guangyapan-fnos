import { useEffect, useId, useRef, useState } from "react";
import { Dialog, useNotify } from "../shared/ui";
import { startStrmSync } from "../features/strm/api";
import { errorMessage } from "../features/strm/model";
import styles from "./shell.module.css";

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

  return (
    <Dialog
      title="一键生成 STRM 流媒体映射"
      onClose={() => {
        if (!busy) onClose();
      }}
    >
      <div className={styles.quickStrm}>
        <p className={styles.quickStrmTarget} title={displayName}>
          {isFolder ? "📁 " : "🎬 "}
          {displayName}
        </p>
        <div className={styles.quickStrmRow}>
          <label htmlFor={`${baseId}-out`}>STRM 输出目录（NAS 本地路径）</label>
          <div className={styles.quickStrmInputRow}>
            <input
              id={`${baseId}-out`}
              type="text"
              value={outputDir}
              onChange={(event) => {
                setOutputDir(event.target.value);
                setError("");
              }}
              placeholder="/vol1/1000/光鸭网盘/STRM影视库"
              aria-label="STRM 输出目录"
            />
            <button type="button" onClick={() => void browse()}>
              浏览目录
            </button>
          </div>
        </div>
        {keepRowVisible && (
          <label className={styles.quickStrmCheck}>
            <input
              type="checkbox"
              checked={keepFolder}
              onChange={(event) => setKeepFolder(event.target.checked)}
            />
            保留根文件夹（在输出目录下保留该网盘文件夹名称）
          </label>
        )}
        <label className={styles.quickStrmCheck}>
          <input
            type="checkbox"
            checked={downloadSubtitles}
            onChange={(event) => setDownloadSubtitles(event.target.checked)}
          />
          同时下载字幕文件（.srt / .ass / .vtt）
        </label>
        {error && (
          <p role="alert" className={styles.quickStrmError}>
            {error}
          </p>
        )}
        <div className={styles.quickStrmActions}>
          <button
            type="button"
            className="primary"
            disabled={busy}
            onClick={() => void submit()}
          >
            {busy ? "正在启动…" : "确认生成"}
          </button>
        </div>
      </div>
    </Dialog>
  );
}
