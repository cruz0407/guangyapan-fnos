import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Dialog } from "../../shared/ui";
import { errorMessage, formatBytes } from "./format";
import {
  browseFs,
  fsBreadcrumbs,
  fsParent,
  type FsBrowse,
  type FsFileSelection,
} from "./fs";
import { FolderIcon, fileEmoji } from "../files/icons";
import { Fragment, type ReactNode } from "react";

export interface LocalFileDialogProps {
  title: string;
  defaultDir?: string;
  initialSelection?: FsFileSelection[];
  onConfirm: (files: FsFileSelection[]) => void;
  onClose: () => void;
}

export function LocalFileDialog({
  title,
  defaultDir = "",
  initialSelection = [],
  onConfirm,
  onClose,
}: LocalFileDialogProps) {
  const [browsePath, setBrowsePath] = useState("");
  const [selected, setSelected] = useState<Map<string, FsFileSelection>>(
    () => new Map(initialSelection.map((item) => [item.path, { ...item }])),
  );
  const [data, setData] = useState<FsBrowse | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState("");
  const [reload, setReload] = useState(0);
  const requestSeq = useRef(0);

  useEffect(() => {
    const seq = ++requestSeq.current;
    const controller = new AbortController();
    setLoading(true);
    setError("");
    browseFs(browsePath, { includeFiles: true, signal: controller.signal })
      .then((result) => {
        if (seq !== requestSeq.current) return;
        setData(result);
        setLoading(false);
      })
      .catch((cause: unknown) => {
        if (controller.signal.aborted || seq !== requestSeq.current) return;
        setData(null);
        setError(errorMessage(cause, "读取目录失败"));
        setLoading(false);
      });
    return () => controller.abort();
  }, [browsePath, reload]);

  const goTo = useCallback((path: string) => {
    setBrowsePath(path);
  }, []);

  function toggleFile(file: { name: string; path: string; size: number }) {
    setSelected((previous) => {
      const next = new Map(previous);
      if (next.has(file.path)) next.delete(file.path);
      else
        next.set(file.path, {
          path: file.path,
          name: file.name,
          size: file.size,
        });
      return next;
    });
  }

  const files = data?.files ?? [];
  const folders = data?.folders ?? [];
  const currentAllSelected = useMemo(
    () => files.length > 0 && files.every((file) => selected.has(file.path)),
    [files, selected],
  );

  function toggleAllCurrent() {
    setSelected((previous) => {
      const next = new Map(previous);
      if (currentAllSelected) {
        for (const file of files) next.delete(file.path);
      } else {
        for (const file of files) {
          next.set(file.path, {
            path: file.path,
            name: file.name,
            size: file.size,
          });
        }
      }
      return next;
    });
  }

  const selectedList = Array.from(selected.values());
  const totalBytes = selectedList.reduce(
    (sum, item) => sum + (item.size || 0),
    0,
  );
  const count = selectedList.length;
  const footerText =
    count === 0
      ? "未选择任何文件"
      : count === 1
        ? `${selectedList[0]?.name ?? ""} (${formatBytes(selectedList[0]?.size ?? 0)})`
        : `已选 ${count} 个文件 (共 ${formatBytes(totalBytes)})`;
  const confirmLabel =
    count === 0
      ? "确定选择文件"
      : count === 1
        ? "确定选择此文件 (1 个)"
        : `确定选择 (${count} 个文件)`;

  const crumbs = fsBreadcrumbs(browsePath);

  const header = (
    <div className="modal-header">
      <div className="modal-title">
        <span>🖥️</span>
        <span id="nasFilePickerModalTitle" role="heading" aria-level={2}>
          {title}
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

  const folderIcon = (folder: (typeof folders)[number]) => {
    let icon: ReactNode = folder.isVolume ? "💽" : <FolderIcon />;
    let clean = (folder.name || "").trim();
    if (clean.startsWith("💽")) {
      icon = "💽";
      clean = clean.replace(/^💽\s*/, "");
    } else if (clean.startsWith("🏠")) {
      icon = "🏠";
      clean = clean.replace(/^🏠\s*/, "");
    } else if (clean.startsWith("📁")) {
      icon = <FolderIcon />;
      clean = clean.replace(/^📁\s*/, "");
    }
    return { icon, clean };
  };

  return (
    <Dialog
      header={header}
      labelledBy="nasFilePickerModalTitle"
      backdropId="nasFilePickerModal"
      onClose={onClose}
      modalStyle={{
        width: "700px",
        maxWidth: "95vw",
        height: "85vh",
        maxHeight: "520px",
      }}
      bodyStyle={{
        padding: "14px 20px",
        gap: "10px",
        display: "flex",
        flexDirection: "column",
        flex: 1,
        minHeight: 0,
        overflow: "hidden",
      }}
      footerStyle={{
        padding: "12px 20px",
        display: "flex",
        justifyContent: "space-between",
        alignItems: "center",
        flexShrink: 0,
      }}
      footer={
        <>
          <div
            style={{
              fontSize: "12px",
              color: "var(--text-dim)",
              overflow: "hidden",
              textOverflow: "ellipsis",
              whiteSpace: "nowrap",
              maxWidth: "420px",
            }}
          >
            选定文件:{" "}
            <span
              id="nasFilePickerFooterPath"
              style={{
                color: "var(--primary)",
                fontFamily: "monospace",
                fontWeight: 600,
              }}
              title={footerText}
            >
              {count === 0 ? "未选择任何文件" : footerText}
            </span>
          </div>
          <div style={{ display: "flex", gap: "8px" }}>
            <button type="button" className="btn-secondary" onClick={onClose}>
              取消
            </button>
            <button
              type="button"
              className="btn-primary"
              id="confirmNasFilePickerBtn"
              disabled={count === 0}
              onClick={() => onConfirm(selectedList)}
            >
              {confirmLabel}
            </button>
          </div>
        </>
      }
    >
      <div
        id="nasFilePickerBreadcrumbs"
        style={{
          display: "flex",
          alignItems: "center",
          gap: "4px",
          fontSize: "12.5px",
          overflowX: "auto",
          whiteSpace: "nowrap",
          padding: "2px 0",
          color: "var(--text-muted)",
          flexShrink: 0,
        }}
        aria-label="目录路径"
      >
        {browsePath === "" ? (
          <span
            className="crumb-item current"
            style={{ cursor: "pointer" }}
            onClick={() => goTo("")}
          >
            🏠 全部共享文件夹与存储卷
          </span>
        ) : (
          <>
            <span
              className="crumb-link"
              style={{ color: "var(--primary)", cursor: "pointer" }}
              onClick={() => goTo("")}
            >
              🏠 根目录
            </span>
            {crumbs.map((crumb, index) => (
              <Fragment key={crumb.path}>
                <span style={{ color: "var(--text-dim)", margin: "0 4px" }}>
                  /
                </span>
                {index === crumbs.length - 1 ? (
                  <span
                    className="crumb-item current"
                    style={{ fontWeight: 600, color: "var(--text)" }}
                  >
                    {crumb.label}
                  </span>
                ) : (
                  <span
                    className="crumb-link"
                    style={{ color: "var(--primary)", cursor: "pointer" }}
                    onClick={() => goTo(crumb.path)}
                  >
                    {crumb.label}
                  </span>
                )}
              </Fragment>
            ))}
          </>
        )}
      </div>

      <div
        style={{
          display: "flex",
          justifyContent: "space-between",
          alignItems: "center",
          gap: "8px",
          flexShrink: 0,
          paddingBottom: "2px",
          overflowX: "auto",
          whiteSpace: "nowrap",
        }}
      >
        <div style={{ display: "flex", gap: "8px", alignItems: "center" }}>
          <button
            type="button"
            className="btn-secondary btn-sm"
            onClick={() => goTo("")}
            style={{
              display: "inline-flex",
              alignItems: "center",
              gap: "5px",
              flexShrink: 0,
              height: "30px",
              fontSize: "12px",
              padding: "0 12px",
              borderRadius: "6px",
            }}
          >
            🏠 全部共享文件夹与存储卷
          </button>
          <button
            type="button"
            className="btn-secondary btn-sm"
            onClick={() => goTo(defaultDir)}
            style={{
              display: "inline-flex",
              alignItems: "center",
              gap: "5px",
              flexShrink: 0,
              height: "30px",
              fontSize: "12px",
              padding: "0 12px",
              borderRadius: "6px",
            }}
          >
            📦 默认下载目录
          </button>
        </div>
        <div style={{ display: "flex", gap: "6px", alignItems: "center" }}>
          <button
            type="button"
            className="btn-secondary btn-sm"
            id="nasFilePickerSelectAllBtn"
            disabled={files.length === 0}
            onClick={toggleAllCurrent}
            title="选择或取消选择当前目录下的全部文件"
            style={{
              display: "inline-flex",
              alignItems: "center",
              gap: "4px",
              height: "30px",
              fontSize: "12px",
              padding: "0 10px",
              borderRadius: "6px",
            }}
          >
            ☑️ 全选本目录
          </button>
          <button
            type="button"
            className="btn-secondary btn-sm"
            id="nasFilePickerClearBtn"
            disabled={count === 0}
            onClick={() => setSelected(new Map())}
            title="清空全部已选文件"
            style={{
              display: "inline-flex",
              alignItems: "center",
              gap: "4px",
              height: "30px",
              fontSize: "12px",
              padding: "0 8px",
              borderRadius: "6px",
            }}
          >
            清空
          </button>
        </div>
      </div>

      <div
        className="fs-browser-list"
        id="nasFilePickerList"
        style={{ flex: 1, minHeight: "100px", overflowY: "auto" }}
      >
        {loading ? (
          <div
            style={{
              textAlign: "center",
              color: "var(--text-muted)",
              padding: "30px",
            }}
          >
            读取目录与文件中...
          </div>
        ) : error ? (
          <div
            role="alert"
            style={{
              textAlign: "center",
              color: "#ef4444",
              padding: "24px",
            }}
          >
            <p>加载失败: {error}</p>
            <button
              type="button"
              className="btn-secondary btn-sm"
              onClick={() => setReload((n) => n + 1)}
            >
              重试
            </button>
          </div>
        ) : folders.length === 0 && files.length === 0 ? (
          <div
            style={{
              textAlign: "center",
              padding: "36px 16px",
              color: "var(--text-muted)",
            }}
          >
            <div style={{ fontSize: "32px", marginBottom: "6px" }}>
              <FolderIcon />
            </div>
            <div
              style={{
                fontSize: "14px",
                fontWeight: 600,
                color: "var(--text)",
              }}
            >
              此目录为空
            </div>
            <div
              style={{
                fontSize: "12.5px",
                color: "var(--text-dim)",
                marginTop: "4px",
              }}
            >
              未找到可上传的文件或子文件夹
            </div>
          </div>
        ) : (
          <>
            {folders.map((folder) => {
              const { icon, clean } = folderIcon(folder);
              return (
                <div
                  key={folder.path}
                  className="fs-folder-item"
                  style={{ cursor: "pointer" }}
                >
                  <div
                    className="fs-folder-left"
                    role="button"
                    tabIndex={0}
                    aria-label={`进入 ${clean}`}
                    style={{ flex: 1, minWidth: 0 }}
                    title={clean}
                    onClick={() => goTo(folder.path)}
                    onKeyDown={(event) => {
                      if (event.key === "Enter" || event.key === " ") {
                        event.preventDefault();
                        goTo(folder.path);
                      }
                    }}
                  >
                    <span style={{ fontSize: "16px", flexShrink: 0 }}>
                      {icon}
                    </span>
                    <span
                      style={{
                        whiteSpace: "nowrap",
                        overflow: "hidden",
                        textOverflow: "ellipsis",
                        fontWeight: 500,
                      }}
                      title={clean}
                    >
                      {clean}
                    </span>
                  </div>
                  <div
                    style={{
                      fontSize: "12px",
                      color: "var(--primary)",
                      flexShrink: 0,
                      paddingRight: "4px",
                    }}
                    onClick={() => goTo(folder.path)}
                  >
                    进入 ➔
                  </div>
                </div>
              );
            })}
            {files.map((file) => {
              const isSelected = selected.has(file.path);
              return (
                <label
                  key={file.path}
                  className={
                    isSelected ? "fs-folder-item selected" : "fs-folder-item"
                  }
                  style={{ cursor: "pointer" }}
                >
                  <div
                    className="fs-folder-left"
                    style={{
                      flex: 1,
                      minWidth: 0,
                      display: "flex",
                      alignItems: "center",
                      gap: "8px",
                    }}
                  >
                    <input
                      type="checkbox"
                      className="nas-picker-cb"
                      checked={isSelected}
                      onChange={() => toggleFile(file)}
                      style={{
                        pointerEvents: "none",
                        margin: 0,
                        cursor: "pointer",
                        accentColor: "var(--primary)",
                      }}
                    />
                    <span style={{ fontSize: "16px", flexShrink: 0 }}>
                      {fileEmoji(file.name)}
                    </span>
                    <span
                      style={{
                        whiteSpace: "nowrap",
                        overflow: "hidden",
                        textOverflow: "ellipsis",
                        fontWeight: isSelected ? 600 : 400,
                        color: "var(--text-main)",
                      }}
                      title={file.name}
                    >
                      {file.name}
                    </span>
                  </div>
                  <div
                    style={{
                      fontSize: "12px",
                      fontFamily: "monospace",
                      color: "var(--text-muted)",
                      flexShrink: 0,
                    }}
                  >
                    {formatBytes(file.size)}
                  </div>
                </label>
              );
            })}
          </>
        )}
      </div>
      <p className="sr-only" aria-live="polite">
        {browsePath ? `当前目录 ${browsePath}` : "全部共享文件夹与存储卷"}
        {`，上级：${fsParent(browsePath) || "根"}`}
      </p>
    </Dialog>
  );
}
