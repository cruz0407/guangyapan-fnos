import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { Dialog } from "../../shared/ui";
import { loadCloudFolders } from "./api";
import { errorMessage, pickDefaultDestination, type FolderNode } from "./model";
import styles from "./folderPicker.module.css";

interface FolderParent {
  parentId: string;
  fileName: string;
}

interface Props {
  initialId?: string;
  initialPath?: string;
  onClose: () => void;
  onConfirm: (id: string, path: string) => void;
}

function pathOf(id: string, parents: Record<string, FolderParent>) {
  if (!id) return "全部文件";
  const parts: string[] = [];
  const seen = new Set<string>();
  let current = id;
  let entry = parents[current];
  while (current && entry && !seen.has(current)) {
    seen.add(current);
    parts.unshift(entry.fileName);
    current = entry.parentId;
    entry = parents[current];
  }
  return parts.length > 0 ? `全部文件/${parts.join("/")}` : "全部文件";
}

export function FolderPicker({
  initialId,
  initialPath,
  onClose,
  onConfirm,
}: Props) {
  const [folders, setFolders] = useState<Record<string, FolderNode[]>>({});
  const [expanded, setExpanded] = useState<Set<string>>(() => new Set([""]));
  const [loading, setLoading] = useState<Set<string>>(() => new Set([""]));
  const [selectedId, setSelectedId] = useState(initialId ?? "");
  const [selectedPath, setSelectedPath] = useState(initialPath ?? "全部文件");
  const [defaultDest, setDefaultDest] = useState<{ id: string; path: string }>({
    id: "",
    path: "全部文件",
  });
  const [error, setError] = useState("");
  const [rootToken, setRootToken] = useState(0);

  const parentsRef = useRef<Record<string, FolderParent>>({});
  const loadingRef = useRef<Set<string>>(new Set());
  const mountedRef = useRef(true);
  const initialRef = useRef({ id: initialId, path: initialPath });

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const ensureChildren = useCallback(async (parentId: string) => {
    if (loadingRef.current.has(parentId)) return;
    loadingRef.current.add(parentId);
    setLoading(new Set(loadingRef.current));
    try {
      const children = await loadCloudFolders(parentId);
      if (!mountedRef.current) return;
      for (const child of children) {
        parentsRef.current[child.fileId] = {
          parentId,
          fileName: child.fileName,
        };
      }
      setFolders((prev) => ({ ...prev, [parentId]: children }));
      setError("");
    } catch (e) {
      if (mountedRef.current) {
        setError(`读取网盘目录失败: ${errorMessage(e)}`);
      }
    } finally {
      loadingRef.current.delete(parentId);
      if (mountedRef.current) setLoading(new Set(loadingRef.current));
    }
  }, []);

  useEffect(() => {
    let alive = true;
    setError("");
    loadingRef.current.add("");
    setLoading(new Set(loadingRef.current));
    void loadCloudFolders("")
      .then((root) => {
        if (!alive) return;
        for (const child of root) {
          parentsRef.current[child.fileId] = {
            parentId: "",
            fileName: child.fileName,
          };
        }
        const def = pickDefaultDestination(root);
        setFolders({ "": root });
        setDefaultDest(def);
        const initial = initialRef.current;
        let nextId: string;
        let nextPath: string;
        if (initial.id !== undefined) {
          nextId = initial.id;
          nextPath =
            initial.path ??
            (initial.id === ""
              ? "全部文件"
              : pathOf(initial.id, parentsRef.current));
        } else {
          nextId = def.id;
          nextPath = def.path;
        }
        setSelectedId(nextId);
        setSelectedPath(nextPath);
      })
      .catch((e) => {
        if (alive) setError(`读取网盘目录失败: ${errorMessage(e)}`);
      })
      .finally(() => {
        loadingRef.current.delete("");
        if (alive) setLoading(new Set(loadingRef.current));
      });
    return () => {
      alive = false;
    };
  }, [rootToken]);

  const toggle = useCallback(
    async (id: string) => {
      const willExpand = !expanded.has(id);
      setExpanded((prev) => {
        const next = new Set(prev);
        if (willExpand) next.add(id);
        else next.delete(id);
        return next;
      });
      if (willExpand && folders[id] === undefined) await ensureChildren(id);
    },
    [ensureChildren, expanded, folders],
  );

  const select = useCallback(
    async (id: string) => {
      setSelectedId(id);
      setSelectedPath(pathOf(id, parentsRef.current));
      if (id && !expanded.has(id)) {
        setExpanded((prev) => new Set(prev).add(id));
        if (folders[id] === undefined) await ensureChildren(id);
      }
    },
    [ensureChildren, expanded, folders],
  );

  const restoreDefault = useCallback(() => {
    setSelectedId(defaultDest.id);
    setSelectedPath(
      defaultDest.id ? defaultDest.path : pathOf("", parentsRef.current),
    );
  }, [defaultDest]);

  const isDefault = useMemo(
    () =>
      selectedPath.includes("云添加") ||
      (defaultDest.id !== "" && selectedId === defaultDest.id),
    [defaultDest.id, selectedId, selectedPath],
  );

  const renderChildren = (parentId: string, level: number): ReactNode => {
    const children = folders[parentId];
    if (children === undefined) return null;
    if (children.length === 0) {
      return (
        <p className={styles.status} style={{ margin: "var(--s2)" }}>
          此目录下没有子文件夹
        </p>
      );
    }
    return children.map((folder) => {
      const isExpanded = expanded.has(folder.fileId);
      const isSelected = selectedId === folder.fileId;
      const sub = folders[folder.fileId];
      return (
        <li key={folder.fileId} role="none">
          <div
            className={styles.treeRow}
            style={{ paddingInlineStart: `${level * 16}px` }}
            role="treeitem"
            aria-selected={isSelected}
            aria-expanded={isExpanded}
          >
            <button
              type="button"
              className={styles.toggle}
              aria-label={`${isExpanded ? "折叠" : "展开"} ${folder.fileName}`}
              onClick={() => void toggle(folder.fileId)}
            >
              {isExpanded ? "▾" : "▸"}
            </button>
            <button
              type="button"
              className={styles.node}
              aria-pressed={isSelected}
              title={folder.fileName}
              onClick={() => void select(folder.fileId)}
            >
              {folder.fileName}
            </button>
            {isSelected && <span aria-hidden="true">✓</span>}
          </div>
          {isExpanded && sub && (
            <ul className={styles.treeGroup} role="group">
              {renderChildren(folder.fileId, level + 1)}
            </ul>
          )}
        </li>
      );
    });
  };

  const rootExpanded = expanded.has("");
  const rootSelected = selectedId === "";
  const rootChildren = folders[""];

  return (
    <Dialog title="选择网盘目录" onClose={onClose}>
      <div className={styles.picker}>
        <div className={styles.location}>
          <span className={styles.locationLabel}>当前位置：</span>
          <span className={styles.locationPath} title={selectedPath}>
            {selectedPath}
          </span>
          {isDefault && <span className={styles.defaultBadge}>默认</span>}
        </div>

        <ul className={styles.tree} role="tree" aria-label="网盘目录树">
          <li role="none">
            <div
              className={styles.treeRow}
              role="treeitem"
              aria-selected={rootSelected}
              aria-expanded={rootExpanded}
            >
              <button
                type="button"
                className={styles.toggle}
                aria-label={`${rootExpanded ? "折叠" : "展开"} 全部文件`}
                onClick={() => void toggle("")}
              >
                {rootExpanded ? "▾" : "▸"}
              </button>
              <button
                type="button"
                className={styles.node}
                aria-pressed={rootSelected}
                onClick={() => void select("")}
              >
                全部文件
              </button>
              {rootSelected && <span aria-hidden="true">✓</span>}
            </div>
            {rootExpanded && rootChildren && (
              <ul className={styles.treeGroup} role="group">
                {rootChildren.length === 0 ? (
                  <p className={styles.status}>此目录下没有子文件夹</p>
                ) : (
                  renderChildren("", 1)
                )}
              </ul>
            )}
          </li>
        </ul>

        {loading.has("") && <p role="status">正在读取网盘目录…</p>}
        {error && (
          <div role="alert" className={styles.error}>
            <p>{error}</p>
            <button type="button" onClick={() => setRootToken((n) => n + 1)}>
              重试
            </button>
          </div>
        )}

        <div className={styles.footer}>
          <button
            type="button"
            onClick={restoreDefault}
            disabled={loading.has("")}
          >
            恢复默认
          </button>
          <button
            type="button"
            className="primary"
            disabled={loading.has("")}
            onClick={() => onConfirm(selectedId, selectedPath)}
          >
            确定选择
          </button>
        </div>
      </div>
    </Dialog>
  );
}

export default FolderPicker;
