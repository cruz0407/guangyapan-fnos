import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent,
} from "react";
import { Dialog } from "../../shared/ui";
import { listFiles, createFolder } from "./api";
import { validateFolderName, type FileItem } from "./model";
import { FolderIcon } from "./icons";

export interface FolderSelection {
  id: string;
  path: string;
  /** The selected folder plus every ancestor ID, used for self/descendant checks. */
  ancestors: string[];
}

export interface FolderTreePickerProps {
  title?: string;
  initialId?: string;
  initialPath?: string;
  allowCreate?: boolean;
  confirmLabel?: string;
  defaultDestination?: (folders: readonly FileItem[]) => {
    id: string;
    path: string;
  };
  onSelect: (selection: FolderSelection) => void;
  onClose: () => void;
}

interface ParentInfo {
  parentId: string;
  fileName: string;
}

const ROOT_NAME = "全部文件";

export function FolderTreePicker({
  title = "保存到网盘目录",
  initialId: suppliedId,
  initialPath,
  confirmLabel = "确定选择该目录",
  defaultDestination,
  allowCreate = true,
  onSelect,
  onClose,
}: FolderTreePickerProps) {
  const initialId = suppliedId ?? "";
  const [children, setChildren] = useState<Record<string, FileItem[]>>({});
  const childrenRef = useRef<Record<string, FileItem[]>>({});
  const parentsRef = useRef<Map<string, ParentInfo>>(new Map());
  const controllersRef = useRef<Map<string, AbortController>>(new Map());
  const [expanded, setExpanded] = useState<Set<string>>(() => new Set([""]));
  const [selectedId, setSelectedId] = useState(initialId);
  const [selectedPath, setSelectedPath] = useState(initialPath ?? ROOT_NAME);
  const [loadingRoot, setLoadingRoot] = useState(true);
  const [loadingIds, setLoadingIds] = useState<Set<string>>(new Set());
  const [error, setError] = useState("");
  const [creating, setCreating] = useState(false);
  const [createName, setCreateName] = useState("");
  const [createError, setCreateError] = useState("");
  const [createBusy, setCreateBusy] = useState(false);

  const computePath = useCallback(
    (id: string, fallback?: string): string => {
      if (!id) return ROOT_NAME;
      const parts: string[] = [];
      const visited = new Set<string>();
      let current = id;
      while (current && !visited.has(current)) {
        visited.add(current);
        const info = parentsRef.current.get(current);
        if (!info) break;
        parts.unshift(info.fileName);
        current = info.parentId;
      }
      if (parts.length > 0) return `${ROOT_NAME}/${parts.join("/")}`;
      if (fallback) return fallback;
      if (id === initialId && initialPath) return initialPath;
      return `${ROOT_NAME}/${id}`;
    },
    [initialId, initialPath],
  );

  const ancestorsOf = useCallback((id: string): string[] => {
    if (!id) return [];
    const result: string[] = [];
    const visited = new Set<string>();
    let current = id;
    while (current && !visited.has(current)) {
      visited.add(current);
      result.push(current);
      const info = parentsRef.current.get(current);
      if (!info) break;
      current = info.parentId;
    }
    return result;
  }, []);

  const loadChildren = useCallback(async (parentId: string, force = false) => {
    if (!force && childrenRef.current[parentId] !== undefined)
      return childrenRef.current[parentId] ?? [];
    const previous = controllersRef.current.get(parentId);
    if (previous) previous.abort();
    const controller = new AbortController();
    controllersRef.current.set(parentId, controller);
    setLoadingIds((prev) => new Set(prev).add(parentId));
    if (parentId === "") setLoadingRoot(true);
    setError("");
    try {
      const page = await listFiles(parentId, controller.signal);
      if (controller.signal.aborted) return [];
      const folders = page.list.filter(
        (item) => item.resType === 2 && item.fileName !== "保险箱",
      );
      for (const folder of folders) {
        parentsRef.current.set(folder.fileId, {
          parentId,
          fileName: folder.fileName,
        });
      }
      const next = { ...childrenRef.current, [parentId]: folders };
      childrenRef.current = next;
      setChildren(next);
      return folders;
    } catch (cause) {
      if (controller.signal.aborted) return [];
      if (cause instanceof DOMException && cause.name === "AbortError")
        return [];
      setError(
        `读取网盘目录失败：${
          cause instanceof Error ? cause.message : "未知错误"
        }`,
      );
      return [];
    } finally {
      if (controllersRef.current.get(parentId) === controller) {
        controllersRef.current.delete(parentId);
        setLoadingIds((prev) => {
          const next = new Set(prev);
          next.delete(parentId);
          return next;
        });
        if (parentId === "") setLoadingRoot(false);
      }
    }
  }, []);

  useEffect(() => {
    const controllers = controllersRef.current;
    void loadChildren("", true);
    return () => {
      for (const controller of controllers.values()) controller.abort();
      controllers.clear();
    };
  }, [loadChildren]);

  useEffect(() => {
    setSelectedId(initialId);
    setSelectedPath(initialPath ?? computePath(initialId));
  }, [initialId, initialPath, computePath]);

  function toggle(id: string) {
    const willExpand = !expanded.has(id);
    setExpanded((prev) => {
      const next = new Set(prev);
      if (willExpand) next.add(id);
      else next.delete(id);
      return next;
    });
    if (willExpand && childrenRef.current[id] === undefined) {
      void loadChildren(id);
    }
  }

  function select(id: string) {
    setSelectedId(id);
    setSelectedPath(computePath(id));
    if (id && !expanded.has(id)) {
      setExpanded((prev) => new Set(prev).add(id));
      if (childrenRef.current[id] === undefined) void loadChildren(id);
    }
  }

  function onNodeKeyDown(event: KeyboardEvent<HTMLDivElement>, id: string) {
    if (event.key === "Enter" || event.key === " ") {
      event.preventDefault();
      select(id);
    } else if (event.key === "ArrowRight") {
      event.preventDefault();
      if (!expanded.has(id)) toggle(id);
    } else if (event.key === "ArrowLeft") {
      event.preventDefault();
      if (expanded.has(id)) {
        toggle(id);
      } else {
        const parent = parentsRef.current.get(id)?.parentId;
        if (parent !== undefined) select(parent);
      }
    }
  }

  const rootChildren = children[""] ?? [];
  const preferred = defaultDestination?.(rootChildren) ?? {
    id: "",
    path: ROOT_NAME,
  };
  useEffect(() => {
    if (suppliedId === undefined && defaultDestination && !loadingRoot) {
      setSelectedId(preferred.id);
      setSelectedPath(preferred.path);
    }
  }, [
    suppliedId,
    defaultDestination,
    loadingRoot,
    preferred.id,
    preferred.path,
  ]);

  const folderCount = useMemo(
    () =>
      Object.values(children).reduce((total, list) => total + list.length, 0),
    [children],
  );

  async function submitCreate() {
    if (createBusy) return;
    const validation = validateFolderName(createName);
    if (validation) {
      setCreateError(validation);
      return;
    }
    const name = createName.trim();
    setCreateBusy(true);
    setCreateError("");
    try {
      const result = await createFolder(name, selectedId);
      if (!result.ok) {
        setCreateError(result.message || "创建失败");
        return;
      }
      setCreating(false);
      setCreateName("");
      const loaded = await loadChildren(selectedId, true);
      setExpanded((prev) => new Set(prev).add(selectedId));
      const created =
        (result.id
          ? loaded.find((item) => item.fileId === result.id)
          : undefined) ?? loaded.find((item) => item.fileName === name);
      if (created) {
        parentsRef.current.set(created.fileId, {
          parentId: selectedId,
          fileName: created.fileName,
        });
        setSelectedId(created.fileId);
        setSelectedPath(computePath(created.fileId));
      }
    } catch (cause) {
      setCreateError(cause instanceof Error ? cause.message : "创建失败");
    } finally {
      setCreateBusy(false);
    }
  }

  function renderChildren(parentId: string, level: number) {
    const list = children[parentId] ?? [];
    return list.map((folder) => {
      const isExpanded = expanded.has(folder.fileId);
      const isSelected = selectedId === folder.fileId;
      const sub = children[folder.fileId];
      const loading = loadingIds.has(folder.fileId);
      return (
        <li key={folder.fileId} role="none">
          <div
            role="treeitem"
            tabIndex={0}
            aria-selected={isSelected}
            aria-expanded={isExpanded}
            aria-label={folder.fileName}
            data-folder-id={folder.fileId}
            className={`legacy-tree-row${isSelected ? " legacy-selected" : ""}`}
            style={{ paddingLeft: 10 + level * 22 }}
            onClick={() => select(folder.fileId)}
            onKeyDown={(event) => onNodeKeyDown(event, folder.fileId)}
          >
            <span
              aria-hidden="true"
              onClick={(event) => {
                event.stopPropagation();
                toggle(folder.fileId);
              }}
            >
              {isExpanded ? "▼" : "▶"}
            </span>
            <span>
              <FolderIcon />
            </span>
            <span className="legacy-item-title" title={folder.fileName}>
              {folder.fileName}
            </span>
            {isSelected && (
              <span className="legacy-checkbox" aria-hidden="true">
                ✓
              </span>
            )}
          </div>
          {isExpanded && (
            <ul role="group" className="legacy-tree">
              {loading && sub === undefined && (
                <li className="legacy-hint" role="status">
                  正在读取子目录…
                </li>
              )}
              {renderChildren(folder.fileId, level + 1)}
            </ul>
          )}
        </li>
      );
    });
  }

  const rootExpanded = expanded.has("");
  const rootSelected = selectedId === "";

  return (
    <Dialog
      title={title}
      busy={createBusy}
      width="520px"
      action={
        <button
          type="button"
          className="btn-primary"
          disabled={createBusy || (loadingRoot && !selectedId)}
          onClick={() =>
            onSelect({
              id: selectedId,
              path: selectedPath,
              ancestors: ancestorsOf(selectedId),
            })
          }
        >
          {confirmLabel}
        </button>
      }
      onClose={() => {
        if (!createBusy) onClose();
      }}
    >
      <div className="legacy-stack" aria-busy={loadingRoot}>
        <p className="legacy-row" aria-live="polite">
          当前选择：
          <strong>{selectedPath}</strong>
          {defaultDestination && preferred.id === selectedId && (
            <span className="legacy-badge">默认</span>
          )}
        </p>
        {error && (
          <div role="alert" className="legacy-error">
            <span>{error}</span>
            <button
              type="button"
              onClick={() => void loadChildren(selectedId, true)}
            >
              重试
            </button>
          </div>
        )}
        {loadingRoot && <p role="status">正在读取网盘目录…</p>}
        <ul role="tree" aria-label={title} className="legacy-tree">
          <li role="none">
            <div
              role="treeitem"
              tabIndex={0}
              aria-selected={rootSelected}
              aria-expanded={rootExpanded}
              aria-label={ROOT_NAME}
              data-folder-id=""
              className={`legacy-tree-row${rootSelected ? " legacy-selected" : ""}`}
              style={{ paddingLeft: 10 }}
              onClick={() => select("")}
              onKeyDown={(event) => onNodeKeyDown(event, "")}
            >
              <span
                aria-hidden="true"
                onClick={(event) => {
                  event.stopPropagation();
                  toggle("");
                }}
              >
                {rootExpanded ? "▼" : "▶"}
              </span>
              <span>
                <FolderIcon />
              </span>
              <span className="legacy-item-title">{ROOT_NAME}</span>
              {rootSelected && (
                <span className="legacy-checkbox" aria-hidden="true">
                  ✓
                </span>
              )}
            </div>
            {rootExpanded && (
              <ul role="group" className="legacy-tree">
                {renderChildren("", 1)}
                {loadingRoot && rootChildren.length === 0 && !error && (
                  <li className="legacy-hint" role="status">
                    正在读取网盘目录…
                  </li>
                )}
                {!loadingRoot &&
                  rootChildren.length === 0 &&
                  !error &&
                  folderCount === 0 && (
                    <li className="legacy-hint">暂无子文件夹</li>
                  )}
              </ul>
            )}
          </li>
        </ul>

        <div className="legacy-row">
          <button
            type="button"
            className="btn-secondary btn-sm"
            onClick={() => {
              setSelectedId(preferred.id);
              setSelectedPath(preferred.path);
            }}
          >
            恢复默认
          </button>
          {allowCreate && !creating && (
            <button
              type="button"
              className="btn-secondary btn-sm"
              onClick={() => setCreating(true)}
            >
              新建文件夹
            </button>
          )}
        </div>
        {creating && (
          <div className="legacy-row" role="group" aria-label="新建子文件夹">
            <label>
              新建文件夹名称
              <input
                aria-label="新建文件夹名称"
                type="text"
                maxLength={255}
                value={createName}
                disabled={createBusy}
                onChange={(event) => setCreateName(event.target.value)}
                onKeyDown={(event) => {
                  if (event.key === "Enter") {
                    event.preventDefault();
                    void submitCreate();
                  }
                }}
              />
            </label>
            {createError && <p role="alert">{createError}</p>}
            <button
              type="button"
              className="primary"
              disabled={createBusy}
              onClick={() => void submitCreate()}
            >
              {createBusy ? "创建中…" : "创建"}
            </button>
            <button
              type="button"
              disabled={createBusy}
              onClick={() => {
                setCreating(false);
                setCreateError("");
                setCreateName("");
              }}
            >
              取消新建
            </button>
          </div>
        )}
      </div>
    </Dialog>
  );
}
