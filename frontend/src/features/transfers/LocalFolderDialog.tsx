import { useCallback, useEffect, useRef, useState } from "react";
import { Dialog, useNotify } from "../../shared/ui";
import {
  browseFs,
  fsBreadcrumbs,
  fsJoin,
  fsParent,
  mkdirFs,
  type FsBrowse,
} from "./fs";
import { errorMessage } from "./format";
import { Icon } from "./icons";
import styles from "./transfers.module.css";

export interface LocalFolderDialogProps {
  title: string;
  defaultDir?: string;
  initialBrowsePath?: string;
  onSelect: (path: string) => void;
  onClose: () => void;
}

export function LocalFolderDialog({
  title,
  defaultDir = "",
  initialBrowsePath = "",
  onSelect,
  onClose,
}: LocalFolderDialogProps) {
  const notify = useNotify();
  const [browsePath, setBrowsePath] = useState(initialBrowsePath);
  const [selected, setSelected] = useState(defaultDir || initialBrowsePath);
  const [data, setData] = useState<FsBrowse | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState("");
  const [reload, setReload] = useState(0);
  const [mkdirOpen, setMkdirOpen] = useState(false);
  const [mkdirName, setMkdirName] = useState("");
  const [mkdirError, setMkdirError] = useState("");
  const [mkdirBusy, setMkdirBusy] = useState(false);
  const requestSeq = useRef(0);

  useEffect(() => {
    const seq = ++requestSeq.current;
    const controller = new AbortController();
    setLoading(true);
    setError("");
    browseFs(browsePath, { signal: controller.signal })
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
    setSelected(path);
    setMkdirOpen(false);
    setMkdirError("");
  }, []);

  const crumbs = fsBreadcrumbs(browsePath);
  const folders = data?.folders ?? [];

  async function createFolder() {
    if (mkdirBusy) return;
    const name = mkdirName.trim();
    if (!name) {
      setMkdirError("请输入文件夹名称");
      return;
    }
    const base = browsePath || selected || defaultDir || "";
    if (!base) {
      setMkdirError(
        "请先选择一个存储卷或共享目录（如 /vol1/...）后再新建文件夹",
      );
      return;
    }
    setMkdirBusy(true);
    setMkdirError("");
    try {
      const created = await mkdirFs(fsJoin(base, name));
      notify("新建文件夹成功");
      setMkdirName("");
      setMkdirOpen(false);
      setSelected(created);
      setReload((n) => n + 1);
    } catch (cause) {
      setMkdirError(`新建失败: ${errorMessage(cause, "新建文件夹失败")}`);
    } finally {
      setMkdirBusy(false);
    }
  }

  function confirm() {
    const chosen = selected || browsePath || defaultDir || "";
    onSelect(chosen);
  }

  return (
    <Dialog title={title} onClose={onClose}>
      <div className={styles.dialogBody}>
        <nav aria-label="目录路径" className={styles.breadcrumbs}>
          {browsePath === "" ? (
            <span aria-current="page">🏠 全部共享文件夹与存储卷</span>
          ) : (
            <>
              <button
                type="button"
                className={styles.crumbLink}
                onClick={() => goTo("")}
              >
                🏠 根目录
              </button>
              {crumbs.map((crumb, index) => (
                <span key={crumb.path} className={styles.crumbGroup}>
                  <span aria-hidden="true">/</span>
                  {index === crumbs.length - 1 ? (
                    <span aria-current="page">{crumb.label}</span>
                  ) : (
                    <button
                      type="button"
                      className={styles.crumbLink}
                      onClick={() => goTo(crumb.path)}
                    >
                      {crumb.label}
                    </button>
                  )}
                </span>
              ))}
            </>
          )}
        </nav>
        <div className={styles.dialogRow}>
          <button
            type="button"
            className={styles.secondary}
            onClick={() => goTo("")}
          >
            🏠 全部共享文件夹与存储卷
          </button>
          {defaultDir ? (
            <button
              type="button"
              className={styles.secondary}
              onClick={() => goTo(defaultDir)}
            >
              📦 当前默认下载目录
            </button>
          ) : null}
        </div>
        <div className={styles.dialogRow}>
          <input
            type="text"
            readOnly
            aria-label="当前选定路径"
            className={styles.pathInput}
            value={selected || browsePath}
            placeholder="当前选定路径..."
          />
          <button
            type="button"
            className={styles.secondary}
            disabled={!browsePath || browsePath === "/"}
            onClick={() => goTo(fsParent(browsePath))}
          >
            ⬆️ 上一级
          </button>
          <button
            type="button"
            className={styles.secondary}
            onClick={() => {
              setMkdirOpen((value) => !value);
              setMkdirError("");
            }}
          >
            ➕ 新建子文件夹
          </button>
        </div>
        {mkdirOpen ? (
          <div className={styles.mkdirRow}>
            <input
              type="text"
              aria-label="新建文件夹名称"
              placeholder="输入新文件夹名称"
              value={mkdirName}
              onChange={(event) => setMkdirName(event.target.value)}
              onKeyDown={(event) => {
                if (event.key === "Enter") void createFolder();
              }}
            />
            <button
              type="button"
              className={styles.primary}
              disabled={mkdirBusy}
              onClick={() => void createFolder()}
            >
              {mkdirBusy ? "正在创建..." : "创建"}
            </button>
            {mkdirError ? (
              <p role="alert" className={styles.errorText}>
                {mkdirError}
              </p>
            ) : null}
          </div>
        ) : null}
        <div className={styles.folderList}>
          {loading ? (
            <p role="status">正在读取目录…</p>
          ) : error ? (
            <div role="alert" className={styles.errorBlock}>
              <p>读取目录失败：{error}</p>
              <button
                type="button"
                className={styles.secondary}
                onClick={() => setReload((n) => n + 1)}
              >
                重试
              </button>
            </div>
          ) : folders.length === 0 ? (
            <div className={styles.emptyBlock} role="status">
              <p>当前文件夹下没有更深层的子文件夹。</p>
              <p>可直接点击“确定选择该目录”保存到此处。</p>
            </div>
          ) : (
            <ul className={styles.folderItems}>
              {folders.map((folder) => {
                const cleanName = folder.name
                  .replace(/^💽\s*/, "")
                  .replace(/^🏠\s*/, "")
                  .replace(/^📁\s*/, "");
                const isSelected = selected === folder.path;
                return (
                  <li
                    key={folder.path}
                    className={
                      isSelected ? styles.folderItemSelected : styles.folderItem
                    }
                  >
                    <button
                      type="button"
                      className={styles.folderSelect}
                      aria-pressed={isSelected}
                      onClick={() => setSelected(folder.path)}
                      title={cleanName}
                    >
                      <Icon name="folder" />
                      <span>{cleanName}</span>
                    </button>
                    <button
                      type="button"
                      className={styles.secondary}
                      aria-label={`进入 ${cleanName}`}
                      onClick={() => goTo(folder.path)}
                    >
                      进入 ➔
                    </button>
                  </li>
                );
              })}
            </ul>
          )}
        </div>
        <footer className={styles.dialogFooter}>
          <span className={styles.footerHint}>
            选定: <code>{selected || browsePath || "--"}</code>
          </span>
          <button
            type="button"
            className={styles.primary}
            disabled={!(selected || browsePath || defaultDir)}
            onClick={confirm}
          >
            确定选择该目录
          </button>
        </footer>
      </div>
    </Dialog>
  );
}
