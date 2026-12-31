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
import { Icon } from "./icons";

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

  return (
    <Dialog title={title} onClose={onClose}>
      <div className="legacy-stack">
        <nav aria-label="目录路径" className="legacy-row">
          {browsePath === "" ? (
            <span aria-current="page">🏠 全部共享文件夹与存储卷</span>
          ) : (
            <>
              <button type="button" onClick={() => goTo("")}>
                🏠 根目录
              </button>
              {crumbs.map((crumb, index) => (
                <span key={crumb.path} className="legacy-row">
                  <span aria-hidden="true">/</span>
                  {index === crumbs.length - 1 ? (
                    <span aria-current="page">{crumb.label}</span>
                  ) : (
                    <button type="button" onClick={() => goTo(crumb.path)}>
                      {crumb.label}
                    </button>
                  )}
                </span>
              ))}
            </>
          )}
        </nav>
        <div className="legacy-row">
          <button
            type="button"
            className="btn-secondary btn-sm"
            onClick={() => goTo("")}
          >
            🏠 全部共享文件夹与存储卷
          </button>
          {defaultDir ? (
            <button
              type="button"
              className="btn-secondary btn-sm"
              onClick={() => goTo(defaultDir)}
            >
              📦 默认下载目录
            </button>
          ) : null}
          <button
            type="button"
            className="btn-secondary btn-sm"
            disabled={files.length === 0}
            onClick={toggleAllCurrent}
          >
            ☑️ 全选本目录
          </button>
          <button
            type="button"
            className="btn-secondary btn-sm"
            disabled={count === 0}
            onClick={() => setSelected(new Map())}
          >
            清空
          </button>
        </div>
        <div className="fs-browser-list">
          {loading ? (
            <p role="status">正在读取目录与文件…</p>
          ) : error ? (
            <div role="alert" className="legacy-alert">
              <p>读取目录失败：{error}</p>
              <button
                type="button"
                className="btn-secondary btn-sm"
                onClick={() => setReload((n) => n + 1)}
              >
                重试
              </button>
            </div>
          ) : folders.length === 0 && files.length === 0 ? (
            <div className="transfer-state" role="status">
              <p>此目录为空</p>
              <p>未找到可上传的文件或子文件夹</p>
            </div>
          ) : (
            <ul>
              {folders.map((folder) => (
                <li key={folder.path} className="fs-folder-item">
                  <button
                    type="button"
                    className="fs-folder-left"
                    aria-label={`进入 ${folder.name}`}
                    onClick={() => goTo(folder.path)}
                  >
                    <Icon name="folder" />
                    <span>{folder.name}</span>
                  </button>
                  <span className="legacy-hint">进入 ➔</span>
                </li>
              ))}
              {files.map((file) => (
                <li key={file.path}>
                  <label>
                    <input
                      type="checkbox"
                      checked={selected.has(file.path)}
                      onChange={() => toggleFile(file)}
                    />
                    <Icon name="file" />
                    <span className="legacy-item-title" title={file.name}>
                      {file.name}
                    </span>
                    <span className="legacy-meta">
                      {formatBytes(file.size)}
                    </span>
                  </label>
                </li>
              ))}
            </ul>
          )}
        </div>
        <footer className="modal-footer">
          <span className="legacy-hint" title={footerText}>
            选定文件: <code>{footerText}</code>
          </span>
          <button
            type="button"
            className="btn-primary btn-sm"
            disabled={count === 0}
            onClick={() => onConfirm(selectedList)}
          >
            {confirmLabel}
          </button>
        </footer>
        <p className="styles.srOnly" aria-live="polite">
          {browsePath ? `当前目录 ${browsePath}` : "全部共享文件夹与存储卷"}
          {`，上级：${fsParent(browsePath) || "根"}`}
        </p>
      </div>
    </Dialog>
  );
}
