import {
  Fragment,
  useCallback,
  useEffect,
  useRef,
  useState,
  type KeyboardEvent,
} from "react";
import { Dialog } from "../../shared/ui";
import { listFiles, createFolder } from "./api";
import type { FileItem } from "./model";
import { FolderIcon } from "./icons";
import { CreateFolderDialog } from "./CreateFolderDialog";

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
  confirmLabel = "确定",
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

  async function submitCreate(
    name: string,
  ): Promise<{ ok: boolean; error?: string }> {
    try {
      const result = await createFolder(name, selectedId);
      if (!result.ok) {
        return { ok: false, error: result.message || "创建失败" };
      }
      setCreating(false);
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
      return { ok: true };
    } catch (cause) {
      return {
        ok: false,
        error: cause instanceof Error ? cause.message : "创建失败",
      };
    }
  }

  function renderChildren(parentId: string, level: number) {
    const list = children[parentId] ?? [];
    return list.map((folder) => {
      const isExpanded = expanded.has(folder.fileId);
      const isSelected = selectedId === folder.fileId;
      const hasLoadedChildren = children[folder.fileId] !== undefined;
      const sub = children[folder.fileId] ?? [];
      const loading = loadingIds.has(folder.fileId);
      const hasChildren =
        sub.length > 0 || loading || !hasLoadedChildren || folder.fileId === "";
      const showArrow = !hasLoadedChildren || sub.length > 0 || loading;
      return (
        <Fragment key={folder.fileId}>
          <div
            role="treeitem"
            tabIndex={0}
            aria-selected={isSelected}
            aria-pressed={isSelected}
            aria-expanded={isExpanded}
            aria-label={folder.fileName}
            data-folder-id={folder.fileId}
            className={`cloud-tree-node${isSelected ? " selected" : ""}`}
            style={{ paddingLeft: 10 + level * 22 }}
            onClick={() => select(folder.fileId)}
            onKeyDown={(event) => onNodeKeyDown(event, folder.fileId)}
          >
            <div
              className="cloud-tree-arrow"
              onClick={(event) => {
                event.stopPropagation();
                toggle(folder.fileId);
              }}
            >
              {showArrow ? (isExpanded ? "▼" : "▶") : hasChildren ? "▶" : ""}
            </div>
            <span className="cloud-tree-icon">
              <FolderIcon />
            </span>
            <span className="cloud-tree-name" title={folder.fileName}>
              {folder.fileName}
            </span>
            {isSelected && <span className="cloud-tree-check">✓</span>}
          </div>
          {isExpanded &&
            (sub.length > 0 || loading
              ? renderChildren(folder.fileId, level + 1)
              : null)}
        </Fragment>
      );
    });
  }

  const rootExpanded = expanded.has("");
  const rootSelected = selectedId === "";

  const header = (
    <div
      className="modal-header"
      style={{
        borderBottom: "1px solid var(--border-subtle)",
        padding: "0 0 10px 0",
        marginBottom: "10px",
        flexShrink: 0,
      }}
    >
      <div
        style={{
          display: "flex",
          alignItems: "center",
          gap: "8px",
          fontWeight: 700,
          fontSize: "16px",
        }}
      >
        <span style={{ fontSize: "18px" }}>☁️</span>
        <span id="cloudFolderPickerModalTitle" role="heading" aria-level={2}>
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

  const isDefault =
    selectedPath.includes("云添加") ||
    (preferred.id !== "" &&
      (selectedId === preferred.id || selectedPath === preferred.path));

  return (
    <>
      <Dialog
        header={header}
        labelledBy="cloudFolderPickerModalTitle"
        backdropId="cloudFolderPickerModal"
        onClose={onClose}
        modalStyle={{
          width: "560px",
          maxWidth: "95vw",
          height: "85vh",
          maxHeight: "520px",
          borderRadius: "14px",
          padding: "16px 20px",
          display: "flex",
          flexDirection: "column",
        }}
        raw
        hideCancel
      >
        <div
          style={{
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            gap: "10px",
            marginBottom: "10px",
            flexShrink: 0,
          }}
        >
          <div
            style={{
              display: "flex",
              alignItems: "center",
              gap: "8px",
              flex: 1,
              minWidth: 0,
              background: "var(--bg-subtle)",
              border: "1px solid var(--border)",
              borderRadius: "8px",
              padding: "6px 10px",
              fontSize: "12.5px",
            }}
          >
            <span style={{ color: "var(--text-dim)", flexShrink: 0 }}>
              当前位置：
            </span>
            <span
              id="cloudTreeCurrentPath"
              style={{
                color: "var(--text)",
                fontWeight: 500,
                whiteSpace: "nowrap",
                overflow: "hidden",
                textOverflow: "ellipsis",
                flex: 1,
              }}
            >
              {selectedPath || ROOT_NAME}
            </span>
            <span
              id="cloudTreeDefaultBadge"
              className="cloud-tree-tag-default"
              style={{ display: isDefault ? "inline-block" : "none" }}
            >
              默认
            </span>
            <span className="sr-only">当前选择：</span>
          </div>
          <button
            type="button"
            className="btn-secondary btn-sm"
            onClick={() => {
              setSelectedId(preferred.id);
              setSelectedPath(preferred.path);
            }}
            style={{
              padding: "6px 12px",
              fontSize: "12px",
              flexShrink: 0,
              borderRadius: "6px",
            }}
          >
            恢复默认
          </button>
        </div>

        <div
          id="cloudFolderTreeContainer"
          className="cloud-tree-container"
          style={{ flex: 1, minHeight: "120px", overflowY: "auto" }}
          aria-busy={loadingRoot}
        >
          {error && (
            <div role="alert" style={{ color: "#ef4444", padding: "12px" }}>
              <span>{error}</span>
              <button
                type="button"
                className="btn-secondary btn-sm"
                onClick={() => void loadChildren(selectedId, true)}
              >
                重试
              </button>
            </div>
          )}
          {loadingRoot && rootChildren.length === 0 && !error ? (
            <div
              style={{
                textAlign: "center",
                padding: "35px",
                color: "var(--text-muted)",
                fontSize: "13px",
              }}
            >
              正在读取网盘目录...
            </div>
          ) : (
            <>
              <div
                role="treeitem"
                tabIndex={0}
                aria-selected={rootSelected}
                aria-pressed={rootSelected}
                aria-expanded={rootExpanded}
                aria-label={ROOT_NAME}
                data-folder-id=""
                className={`cloud-tree-node${rootSelected ? " selected" : ""}`}
                style={{ paddingLeft: "10px" }}
                onClick={() => select("")}
                onKeyDown={(event) => onNodeKeyDown(event, "")}
              >
                <div
                  className="cloud-tree-arrow"
                  onClick={(event) => {
                    event.stopPropagation();
                    toggle("");
                  }}
                >
                  {rootExpanded ? "▼" : "▶"}
                </div>
                <span className="cloud-tree-icon">
                  <FolderIcon />
                </span>
                <span className="cloud-tree-name">{ROOT_NAME}</span>
                {rootSelected && <span className="cloud-tree-check">✓</span>}
              </div>
              {rootExpanded && renderChildren("", 1)}
            </>
          )}
        </div>

        <div
          style={{
            display: "flex",
            justifyContent: "space-between",
            alignItems: "center",
            marginTop: "12px",
            borderTop: "1px solid var(--border-subtle)",
            paddingTop: "12px",
            flexShrink: 0,
          }}
        >
          {allowCreate && (
            <button
              type="button"
              className="btn-secondary btn-sm"
              onClick={() => setCreating(true)}
              style={{
                display: "flex",
                alignItems: "center",
                gap: "6px",
                padding: "7px 12px",
                fontSize: "12.5px",
                borderRadius: "6px",
              }}
            >
              <span style={{ fontSize: "14px" }}>
                <FolderIcon />
              </span>
              <span>新建文件夹</span>
            </button>
          )}
          <div style={{ display: "flex", gap: "8px" }}>
            <button
              type="button"
              className="btn-secondary btn-sm"
              onClick={onClose}
              style={{
                padding: "7px 16px",
                fontSize: "12.5px",
                borderRadius: "6px",
              }}
            >
              取消
            </button>
            <button
              type="button"
              className="btn-primary btn-sm"
              disabled={loadingRoot && !selectedId}
              onClick={() =>
                onSelect({
                  id: selectedId,
                  path: selectedPath,
                  ancestors: ancestorsOf(selectedId),
                })
              }
              style={{
                padding: "7px 20px",
                fontSize: "12.5px",
                borderRadius: "6px",
                fontWeight: 600,
              }}
            >
              {confirmLabel}
            </button>
          </div>
        </div>
      </Dialog>
      {creating && (
        <CreateFolderDialog
          parentPath={selectedPath || ROOT_NAME}
          onSubmit={submitCreate}
          onClose={() => setCreating(false)}
        />
      )}
    </>
  );
}
