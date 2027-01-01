import {
  Fragment,
  useEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent as ReactKeyboardEvent,
  type ReactNode,
} from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useAccount } from "../../app/SessionGate";
import { Dialog, useNotify } from "../../shared/ui";
import {
  createFolder,
  deleteFiles,
  getDownloadUrl,
  getFilePageSize,
  listFiles,
  moveFiles,
  saveFilePageSize,
} from "./api";
import {
  CATEGORY_LABELS,
  FILE_CATEGORIES,
  FILE_SEARCH_TYPE_LABELS,
  clampPageSize,
  filterFiles,
  formatBytes,
  formatDate,
  isVideoFile,
  paginate,
  pageWindow,
  splitDisplayName,
  type FileCategory,
  type FileItem,
  type FileListPage,
} from "./model";
import {
  useFileActions,
  type FileActionHandlers,
  type FileActionItem,
  type FileActionTarget,
} from "./actions";
import { ConfirmDialog } from "./ConfirmDialog";
import { CreateFolderDialog } from "./CreateFolderDialog";
import { FolderTreePicker, type FolderSelection } from "./FolderTreePicker";
import { TextPreviewDialog } from "./TextPreviewDialog";
import {
  FolderIcon,
  FolderPlusIcon,
  GridIcon,
  ListIcon,
  fileEmoji,
} from "./icons";
import { useFilesSearch } from "./useFilesSearch";
import { OrganizeDialog } from "../organize/OrganizeDialog";
import type { OrganizeFile } from "../organize/model";
import { ShareDialog } from "../share/ShareDialog";
import styles from "./files.module.css";

const PAGE_SIZE_PRESETS = ["10", "20", "50", "100", "200", "0"];
const EMPTY_FILES: FileItem[] = [];

interface Breadcrumb {
  id: string;
  name: string;
}

type ConfirmState =
  | { kind: "delete"; ids: string[]; singleName?: string }
  | { kind: "move"; ids: string[]; target: FolderSelection; label: string };

interface ActionDialogState {
  title: string;
  message: string;
  href: string;
  linkLabel: string;
}

interface MoveRequest {
  ids: string[];
  names: string[];
}

function errMessage(error: unknown): string {
  if (error instanceof Error && error.message) return error.message;
  return "未知错误";
}

function toActionItem(item: FileItem): FileActionItem {
  return {
    fileId: item.fileId,
    fileName: item.fileName,
    resType: item.resType,
    fileSize: item.fileSize,
  };
}

export interface FilesPageProps {
  actions?: FileActionHandlers;
}

export default function FilesPage(props: FilesPageProps = {}) {
  const notify = useNotify();
  const queryClient = useQueryClient();
  const contextActions = useFileActions();
  const fileActions: FileActionHandlers = {
    ...contextActions,
    ...props.actions,
  };
  const account = useAccount();
  const loggedOut = account.data?.is_logged_in === false;

  const [stack, setStack] = useState<Breadcrumb[]>([
    { id: "", name: "全部文件" },
  ]);
  const parentId = stack[stack.length - 1]?.id ?? "";
  const currentPath = stack.map((crumb) => crumb.name).join("/");

  const [viewMode, setViewMode] = useState<"list" | "grid">("list");
  const [category, setCategory] = useState<FileCategory>("all");
  const [page, setPage] = useState(1);
  const [pageSize, setPageSize] = useState(20);
  const [customSize, setCustomSize] = useState("20");
  const [jump, setJump] = useState("1");
  const [settingsError, setSettingsError] = useState("");
  const [actionError, setActionError] = useState("");
  const [uploadOpen, setUploadOpen] = useState(false);
  const [expandedRows, setExpandedRows] = useState<Set<string>>(
    () => new Set(),
  );

  const [selected, setSelected] = useState<Set<string>>(() => new Set());
  const selectedRef = useRef(selected);
  const [createOpen, setCreateOpen] = useState(false);
  const [organizeFiles, setOrganizeFiles] = useState<OrganizeFile[] | null>(
    null,
  );
  const [shareState, setShareState] = useState<{
    mode: "create" | "receive";
    ids?: string[];
  } | null>(null);
  const [preview, setPreview] = useState<string | string[] | null>(null);
  const [movePicker, setMovePicker] = useState<MoveRequest | null>(null);
  const [confirm, setConfirm] = useState<ConfirmState | null>(null);
  const [moveBusy, setMoveBusy] = useState(false);
  const [actionDialog, setActionDialog] = useState<ActionDialogState | null>(
    null,
  );
  const [manualLink, setManualLink] = useState<string | null>(null);

  const aliveRef = useRef(true);
  const actionAbortRef = useRef<AbortController | null>(null);
  const tableRef = useRef<HTMLDivElement>(null);
  const gridRef = useRef<HTMLDivElement>(null);
  const tabRefs = useRef<Record<string, HTMLElement | null>>({});
  const uploadBtnRef = useRef<HTMLButtonElement>(null);
  const pageSizeSaveSeqRef = useRef(0);

  const dirKey = useMemo(() => ["files", "dir", parentId] as const, [parentId]);
  const dirQuery = useQuery({
    queryKey: dirKey,
    queryFn: ({ signal }) => listFiles(parentId, signal),
    enabled: !loggedOut,
    staleTime: 0,
  });
  const pageSizeQuery = useQuery({
    queryKey: ["files", "page-size"],
    queryFn: ({ signal }) => getFilePageSize(signal),
    enabled: !loggedOut,
    staleTime: 0,
  });

  const appliedPageSizeRef = useRef<number | null>(null);
  useEffect(() => {
    if (pageSizeQuery.data === undefined) return;
    const next = clampPageSize(pageSizeQuery.data);
    if (appliedPageSizeRef.current === next) return;
    appliedPageSizeRef.current = next;
    setPageSize(next);
    setCustomSize(String(next));
  }, [pageSizeQuery.data]);

  useEffect(() => {
    aliveRef.current = true;
    return () => {
      aliveRef.current = false;
      actionAbortRef.current?.abort();
      actionAbortRef.current = null;
    };
  }, []);

  const refreshDirectory = () => {
    void dirQuery.refetch();
  };

  const filesSearch = useFilesSearch({
    onCleared: refreshDirectory,
    onNotice: notify,
  });
  const {
    input: searchInput,
    setInput: setSearchInput,
    typeValue: searchType,
    setType: setSearchType,
    search,
    searchRef,
    runSearch,
    loadMore,
    clearSearch,
    resetSilently,
    updateItems,
  } = filesSearch;

  function updateSelected(next: Set<string>) {
    selectedRef.current = next;
    setSelected(next);
  }

  const baseFiles = useMemo(() => {
    if (search.unauthorized) return EMPTY_FILES;
    if (search.active) return search.items;
    return dirQuery.data?.list ?? EMPTY_FILES;
  }, [search.unauthorized, search.active, search.items, dirQuery.data]);

  const localQuery = search.active ? "" : searchInput.trim().toLowerCase();
  const filtered = useMemo(
    () => filterFiles(baseFiles, category, localQuery),
    [baseFiles, category, localQuery],
  );
  const pagination = useMemo(() => {
    if (search.active) {
      return {
        pageFiles: filtered,
        page: 1,
        pageCount: 1,
        startIdx: filtered.length ? 1 : 0,
        endIdx: filtered.length,
        all: true,
      };
    }
    return paginate(filtered, page, pageSize);
  }, [search.active, filtered, page, pageSize]);
  const pageFiles = pagination.pageFiles;
  const currentPage = pagination.page;
  const pageCount = pagination.pageCount;

  useEffect(() => {
    if (!search.active && pagination.page !== page) setPage(pagination.page);
  }, [search.active, pagination.page, page]);

  useEffect(() => {
    const exists = new Set(baseFiles.map((item) => item.fileId));
    let changed = false;
    const next = new Set<string>();
    for (const id of selectedRef.current) {
      if (exists.has(id)) next.add(id);
      else changed = true;
    }
    if (changed) updateSelected(next);
  }, [baseFiles]);

  useEffect(() => {
    setJump(String(currentPage));
  }, [currentPage]);

  function scrollTop() {
    if (tableRef.current) tableRef.current.scrollTop = 0;
    if (gridRef.current) gridRef.current.scrollTop = 0;
  }

  function navigateTo(id: string, name: string) {
    resetSilently();
    updateSelected(new Set());
    setPage(1);
    setActionError("");
    setStack((prev) => [...prev, { id, name }]);
  }

  function goToCrumb(index: number) {
    if (index >= stack.length - 1) return;
    resetSilently();
    updateSelected(new Set());
    setPage(1);
    setActionError("");
    setStack((prev) => prev.slice(0, index + 1));
  }

  function selectCategory(next: FileCategory) {
    setCategory(next);
    setPage(1);
  }

  function onCategoryKey(
    event: ReactKeyboardEvent<HTMLElement>,
    index: number,
  ) {
    let targetIndex = -1;
    if (event.key === "ArrowRight")
      targetIndex = (index + 1) % FILE_CATEGORIES.length;
    else if (event.key === "ArrowLeft")
      targetIndex =
        (index - 1 + FILE_CATEGORIES.length) % FILE_CATEGORIES.length;
    else if (event.key === "Home") targetIndex = 0;
    else if (event.key === "End") targetIndex = FILE_CATEGORIES.length - 1;
    if (targetIndex < 0) return;
    event.preventDefault();
    const target = FILE_CATEGORIES[targetIndex];
    if (!target) return;
    selectCategory(target.id);
    tabRefs.current[target.id]?.focus();
  }

  function toggleOne(id: string, checked: boolean) {
    const next = new Set(selectedRef.current);
    if (checked) next.add(id);
    else next.delete(id);
    updateSelected(next);
  }

  function togglePageAll(checked: boolean) {
    const next = new Set(selectedRef.current);
    for (const item of pageFiles) {
      if (checked) next.add(item.fileId);
      else next.delete(item.fileId);
    }
    updateSelected(next);
  }

  useEffect(() => {
    function selectPage(event: KeyboardEvent) {
      if (
        event.defaultPrevented ||
        event.isComposing ||
        event.altKey ||
        !(event.ctrlKey || event.metaKey) ||
        event.key.toLowerCase() !== "a" ||
        !pageFiles.length
      )
        return;
      if (
        document.querySelector('[aria-modal="true"]') ||
        document.activeElement?.closest(
          "input,textarea,select,[contenteditable]",
        )
      )
        return;
      event.preventDefault();
      togglePageAll(true);
    }
    window.addEventListener("keydown", selectPage);
    return () => window.removeEventListener("keydown", selectPage);
  }, [pageFiles]);

  function selectAllFiltered() {
    const next = new Set(selectedRef.current);
    for (const item of filtered) next.add(item.fileId);
    updateSelected(next);
  }

  function clearSelection() {
    updateSelected(new Set());
  }

  const currentTarget: FileActionTarget = {
    parentId,
    path: currentPath,
  };

  function handleUpload(kind: "file" | "folder") {
    setUploadOpen(false);
    if (fileActions.upload) {
      fileActions.upload(currentTarget, kind);
      return;
    }
    setActionDialog({
      title: kind === "file" ? "上传文件" : "上传文件夹",
      message: "上传任务由传输页面负责，请前往传输页面操作。",
      href: "#/transfers",
      linkLabel: "前往传输页面",
    });
  }

  function handleCloudAdd() {
    if (fileActions.cloudAdd) {
      fileActions.cloudAdd(currentTarget);
      return;
    }
    setActionDialog({
      title: "云添加",
      message: "云添加（磁链/BT）由云任务页面负责，请前往云添加页面操作。",
      href: "#/offline",
      linkLabel: "前往云添加页面",
    });
  }

  function handleStrmFolder(target: FileActionTarget) {
    if (fileActions.strmFolder) {
      fileActions.strmFolder(target);
      return;
    }
    setActionDialog({
      title: "生成 STRM",
      message: "STRM 生成由 STRM 影视库页面负责，请前往 STRM 页面操作。",
      href: "#/strm",
      linkLabel: "前往 STRM 页面",
    });
  }

  function handleStrmItem(item: FileItem) {
    const target = toActionItem(item);
    if (fileActions.strmItem) {
      fileActions.strmItem(target, {
        parentId: item.parentId || parentId,
        path: `${currentPath}/${item.fileName}`,
      });
      return;
    }
    setActionDialog({
      title: "生成 STRM",
      message: "STRM 生成由 STRM 影视库页面负责，请前往 STRM 页面操作。",
      href: "#/strm",
      linkLabel: "前往 STRM 页面",
    });
  }

  function requestDownload(items: FileActionItem[]) {
    if (items.length === 0) {
      notify("请先在列表中勾选要下载的文件或文件夹");
      return;
    }
    if (fileActions.download) {
      Promise.resolve(fileActions.download(items, currentTarget)).catch(
        (cause: unknown) => {
          const message = errMessage(cause);
          setActionError(`下载失败：${message}`);
          notify(`下载失败：${message}`);
        },
      );
      return;
    }
    setActionDialog({
      title: "下载到 NAS",
      message: "下载到 NAS 由传输页面负责，请前往传输页面操作。",
      href: "#/transfers",
      linkLabel: "前往传输页面",
    });
  }

  function selectedItems(): FileItem[] {
    const ids = selectedRef.current;
    return baseFiles.filter((item) => ids.has(item.fileId));
  }

  function requestBatchDownload() {
    requestDownload(selectedItems().map(toActionItem));
  }

  function openOrganizer(list: FileItem[]) {
    const files: OrganizeFile[] = list.map((item) => ({
      fileId: item.fileId,
      fileName: item.fileName,
      resType: item.resType,
    }));
    if (files.length === 0 || files.length > 50) {
      notify("请每次选择 1–50 项");
      return;
    }
    setOrganizeFiles(files);
  }

  function openShareCreate() {
    const ids = Array.from(selectedRef.current, String);
    if (ids.length === 0 || ids.length > 100) {
      notify("请选择 1 至 100 个文件或文件夹");
      return;
    }
    setShareState({ mode: "create", ids });
  }

  function openMove(ids: string[], names: string[]) {
    if (ids.length === 0) return;
    setMovePicker({ ids, names });
  }

  function openMoveSelected() {
    const items = selectedItems();
    openMove(
      items.map((item) => item.fileId),
      items.map((item) => item.fileName),
    );
  }

  function applyRemove(ids: readonly string[]) {
    const removed = new Set(ids);
    if (searchRef.current.active) {
      updateItems(
        searchRef.current.items.filter((item) => !removed.has(item.fileId)),
      );
    } else {
      const data = queryClient.getQueryData<FileListPage>(dirKey);
      if (data) {
        const newList = data.list.filter((item) => !removed.has(item.fileId));
        queryClient.setQueryData<FileListPage>(dirKey, {
          list: newList,
          total: Math.max(0, data.total - (data.list.length - newList.length)),
        });
      }
    }
    updateSelected(
      new Set(Array.from(selectedRef.current).filter((id) => !removed.has(id))),
    );
  }

  async function performDelete(ids: readonly string[]) {
    if (ids.length === 0) return;
    setConfirm(null);
    setActionError("");
    const dirData = queryClient.getQueryData<FileListPage>(dirKey);
    const snapshot = {
      dirData,
      searchItems: searchRef.current.items.slice(),
      selected: new Set(selectedRef.current),
      page,
    };
    applyRemove(ids);
    const controller = new AbortController();
    actionAbortRef.current?.abort();
    actionAbortRef.current = controller;
    try {
      await deleteFiles(ids, controller.signal);
      if (!aliveRef.current || controller.signal.aborted) return;
      notify(
        ids.length === 1 ? "已成功删除" : `已成功删除 ${ids.length} 个项目`,
      );
    } catch (cause) {
      if (!aliveRef.current || controller.signal.aborted) return;
      if (searchRef.current.active) updateItems(snapshot.searchItems);
      else if (snapshot.dirData)
        queryClient.setQueryData<FileListPage>(dirKey, snapshot.dirData);
      updateSelected(snapshot.selected);
      setPage(snapshot.page);
      const message = errMessage(cause);
      setActionError(`删除失败：${message}`);
      notify(`删除失败：${message}`);
    } finally {
      if (actionAbortRef.current === controller) actionAbortRef.current = null;
    }
  }

  async function performMove(ids: readonly string[], target: FolderSelection) {
    setConfirm(null);
    setMoveBusy(true);
    setActionError("");
    const controller = new AbortController();
    actionAbortRef.current?.abort();
    actionAbortRef.current = controller;
    try {
      await moveFiles(ids, target.id, controller.signal);
      if (!aliveRef.current || controller.signal.aborted) return;
      applyRemove(ids);
      notify(`已移动 ${ids.length} 个项目到「${target.path}」`);
    } catch (cause) {
      if (!aliveRef.current || controller.signal.aborted) return;
      const message = errMessage(cause);
      setActionError(`移动失败：${message}`);
      notify(`移动失败：${message}`);
    } finally {
      if (actionAbortRef.current === controller) actionAbortRef.current = null;
      if (aliveRef.current) setMoveBusy(false);
    }
  }

  async function submitCreateFolder(name: string) {
    const controller = new AbortController();
    actionAbortRef.current?.abort();
    actionAbortRef.current = controller;
    try {
      const result = await createFolder(name, parentId, controller.signal);
      if (!result.ok) return { ok: false, error: result.message };
      if (!aliveRef.current) return { ok: true };
      if (result.id) {
        const now = Math.floor(Date.now() / 1000);
        const item: FileItem = {
          fileId: result.id,
          fileName: name,
          resType: 2,
          fileSize: 0,
          parentId,
          utime: now,
          ctime: now,
        };
        if (searchRef.current.active) {
          if (
            !searchRef.current.items.some(
              (existing) => existing.fileId === item.fileId,
            )
          )
            updateItems([item, ...searchRef.current.items]);
        } else {
          const data = queryClient.getQueryData<FileListPage>(dirKey);
          if (data) {
            if (!data.list.some((existing) => existing.fileId === item.fileId))
              queryClient.setQueryData<FileListPage>(dirKey, {
                list: [item, ...data.list],
                total: data.total + 1,
              });
          } else {
            refreshDirectory();
          }
        }
      } else {
        refreshDirectory();
      }
      setCreateOpen(false);
      notify("文件夹创建成功");
      return { ok: true };
    } catch (cause) {
      if (!aliveRef.current) return { ok: false, error: "网络错误" };
      return { ok: false, error: `网络错误: ${errMessage(cause)}` };
    } finally {
      if (actionAbortRef.current === controller) actionAbortRef.current = null;
    }
  }

  async function copyLink(item: FileItem) {
    setActionError("");
    try {
      const url = await getDownloadUrl(item.fileId);
      if (!aliveRef.current) return;
      if (!url) {
        setActionError("获取直链失败：未返回可用地址");
        return;
      }
      let copied = false;
      try {
        if (navigator.clipboard?.writeText) {
          await navigator.clipboard.writeText(url);
          copied = true;
        }
      } catch {
        copied = false;
      }
      if (copied) notify("CDN 极速下载直链已复制！");
      else setManualLink(url);
    } catch (cause) {
      if (!aliveRef.current) return;
      setActionError(`获取直链失败：${errMessage(cause)}`);
    }
  }

  async function changePageSize(raw: string | number) {
    const next = clampPageSize(raw);
    const previous = pageSize;
    setCustomSize(String(next));
    if (next === previous) return;
    setPageSize(next);
    appliedPageSizeRef.current = next;
    setPage(1);
    setSettingsError("");
    const requestSeq = ++pageSizeSaveSeqRef.current;
    try {
      const saved = await saveFilePageSize(next);
      if (!aliveRef.current || requestSeq !== pageSizeSaveSeqRef.current)
        return;
      const applied = clampPageSize(saved);
      appliedPageSizeRef.current = applied;
      queryClient.setQueryData<number>(["files", "page-size"], applied);
      if (applied !== next) {
        setPageSize(applied);
        setCustomSize(String(applied));
      }
      notify(
        applied === 0 ? "已设为单页全部显示" : `已设置每页显示 ${applied} 项`,
      );
    } catch (cause) {
      if (!aliveRef.current || requestSeq !== pageSizeSaveSeqRef.current)
        return;
      const message = `保存每页显示条数失败：${errMessage(cause)}`;
      appliedPageSizeRef.current = previous;
      setPageSize(previous);
      setCustomSize(String(previous));
      queryClient.setQueryData<number>(["files", "page-size"], previous);
      setSettingsError(message);
      notify(message);
    }
  }

  function goToPage(raw: string | number) {
    const requested = typeof raw === "number" ? raw : parseInt(raw, 10);
    const clamped = Number.isFinite(requested)
      ? Math.min(Math.max(1, Math.floor(requested)), pageCount)
      : 1;
    setPage(clamped);
    scrollTop();
  }

  function onSearchTypeChange(value: string) {
    setSearchType(Number(value));
  }

  function handleOrganizerChanged() {
    if (searchRef.current.active) {
      updateSelected(new Set());
      void runSearch(true, searchRef.current.keyword);
    } else {
      refreshDirectory();
    }
  }

  const dirError = dirQuery.error ? errMessage(dirQuery.error) : "";
  const searchInfo = (() => {
    if (!search.active) return "";
    if (search.loading && search.items.length === 0)
      return `正在全盘搜索「${search.keyword}」...`;
    if (search.error) return `搜索失败: ${search.error}`;
    const typeLabel =
      search.types.length === 1
        ? (FILE_SEARCH_TYPE_LABELS[String(search.types[0])] ?? "")
        : "";
    const typeText = typeLabel ? ` · 类型：${typeLabel}` : "";
    const totalText = search.total === null ? "" : ` / 共 ${search.total} 项`;
    return `全盘搜索「${search.keyword}」：已加载 ${search.items.length} 项${totalText}${typeText}`;
  })();

  // ---- legacy render helpers ----
  function toggleRowMore(id: string) {
    setExpandedRows((current) => {
      const next = new Set(current);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  }

  function renderRowActions(item: FileItem) {
    const isDir = item.resType === 2;
    const showFolderStrm = isDir && fileActions.strmEnabled === true;
    const showFileStrm =
      !isDir && isVideoFile(item.fileName) && fileActions.strmEnabled === true;
    return (
      <td
        className={`col-actions ${styles.actionCol}`}
        style={{ textAlign: "right", width: 300, whiteSpace: "nowrap" }}
      >
        <button
          type="button"
          className="file-more"
          aria-expanded={expandedRows.has(item.fileId)}
          aria-label={`更多操作：${item.fileName}`}
          onClick={() => toggleRowMore(item.fileId)}
        >
          •••
        </button>
        <div className="actions-cell">
          {showFolderStrm && (
            <button
              type="button"
              className={`btn-secondary btn-sm row-strm-btn${
                showFileStrm ? " desktop-only-btn" : ""
              }`}
              title="将该文件夹递归生成为本地 STRM 影视库"
              aria-label={`生成 STRM：${item.fileName}`}
              onClick={() =>
                handleStrmFolder({
                  parentId: item.fileId,
                  path: `${currentPath}/${item.fileName}`,
                })
              }
            >
              🎬<span className="desktop-text"> STRM</span>
            </button>
          )}
          {showFileStrm && (
            <button
              type="button"
              className="btn-secondary btn-sm desktop-only-btn row-strm-btn"
              title="生成该视频的 .strm 流媒体文件"
              aria-label={`生成 STRM：${item.fileName}`}
              onClick={() => handleStrmItem(item)}
            >
              🎬<span className="desktop-text"> STRM</span>
            </button>
          )}
          {!isDir && (
            <button
              type="button"
              className="btn-secondary btn-sm preview-text"
              aria-label={`预览文本：${item.fileName}`}
              onClick={() => setPreview(item.fileId)}
            >
              预览
            </button>
          )}
          <button
            type="button"
            className="btn-secondary btn-sm"
            title="重命名、复制或查看详情"
            aria-label={`整理与详情：${item.fileName}`}
            onClick={() => openOrganizer([item])}
          >
            整理与详情
          </button>
          <button
            type="button"
            className="btn-secondary btn-sm"
            title="移动到网盘其它目录"
            aria-label={`移动到网盘其它目录：${item.fileName}`}
            onClick={() => openMove([item.fileId], [item.fileName])}
          >
            <svg viewBox="0 0 24 24" aria-hidden="true">
              <path d="M20 10V7H10L8 4H3v16h8m2-5h9m-4-4 4 4-4 4" />
            </svg>
          </button>
          <button
            type="button"
            className="btn-primary btn-sm"
            aria-label={`下载到NAS：${item.fileName}`}
            onClick={() => requestDownload([toActionItem(item)])}
          >
            <svg viewBox="0 0 24 24" aria-hidden="true">
              <path d="M12 3v12m-5-5 5 5 5-5M3 15v5h18v-5" />
            </svg>
            <span className="desktop-text"> 下载到NAS</span>
            <span className="mobile-text"> 下载</span>
          </button>
          {!isDir && (
            <button
              type="button"
              className="btn-secondary btn-sm desktop-only-btn"
              aria-label={`获取直链：${item.fileName}`}
              onClick={() => void copyLink(item)}
            >
              <svg viewBox="0 0 24 24" aria-hidden="true">
                <path d="M10 13a5 5 0 0 0 7 0l3-3a5 5 0 0 0-7-7l-2 2M14 11a5 5 0 0 0-7 0l-3 3a5 5 0 0 0 7 7l2-2" />
              </svg>
              直链
            </button>
          )}
          <button
            type="button"
            className="btn-danger btn-sm"
            title="删除"
            aria-label={`删除：${item.fileName}`}
            onClick={() =>
              setConfirm({
                kind: "delete",
                ids: [item.fileId],
                singleName: item.fileName,
              })
            }
          >
            <svg viewBox="0 0 24 24" aria-hidden="true">
              <path d="M3 6h18M9 6V3h6v3M5 6l1 15h12l1-15M10 10v7m4-7v7" />
            </svg>
          </button>
        </div>
      </td>
    );
  }

  function renderFileName(item: FileItem) {
    const parts = splitDisplayName(item.fileName, item.resType);
    return (
      <span className="file-name-text" title={item.fileName}>
        <bdi className="file-stem">{parts.stem}</bdi>
        {parts.ext && <span className="file-extension">{parts.ext}</span>}
      </span>
    );
  }

  function renderEmptyState() {
    let title = "暂无相关文件";
    let sub = "点击左上角「+ 上传」或「云添加」快速存储资源";
    let actionLabel = "";
    let action: (() => void) | null = null;
    if (search.active) {
      title = `未找到匹配「${search.keyword}」的文件`;
      sub = "已执行全盘搜索，可尝试更换关键词或切换文件类型筛选";
      actionLabel = "✕ 清除搜索并返回当前目录";
      action = clearSearch;
    } else if (category !== "all" && baseFiles.length > 0) {
      title = `当前目录下无「${CATEGORY_LABELS[category]}」文件`;
      sub = "当前分类仅对本目录生效（子文件夹内的文件需进入对应目录查看）";
      actionLabel = "👀 显示当前目录所有文件";
      action = () => selectCategory("all");
    } else if (searchInput.trim()) {
      title = `未找到匹配「${searchInput.trim()}」的文件`;
      sub = "可尝试检查拼写或清除搜索过滤";
      actionLabel = "✕ 清除搜索过滤";
      action = clearSearch;
    }
    return (
      <div className="empty-container">
        <img src="/empty.png" className="empty-duck-img" alt="暂无文件" />
        <div className="empty-title">{title}</div>
        <div className="empty-sub">{sub}</div>
        {action && actionLabel && (
          <button
            type="button"
            className="btn-secondary btn-sm"
            style={{ marginTop: 12, cursor: "pointer" }}
            onClick={action}
          >
            {actionLabel}
          </button>
        )}
      </div>
    );
  }

  function renderListView() {
    const loadingDir = dirQuery.isPending && !loggedOut;
    const rows: ReactNode[] = [];
    if (loadingDir) {
      rows.push(
        <tr key="loading">
          <td
            colSpan={5}
            style={{
              textAlign: "center",
              color: "var(--text-muted)",
              padding: 50,
            }}
            role="status"
          >
            正在加载目录文件...
          </td>
        </tr>,
      );
    } else if (search.unauthorized) {
      rows.push(
        <tr key="unauthorized">
          <td colSpan={5} style={{ textAlign: "center", padding: 50 }}>
            <div role="alert">
              <div style={{ fontSize: 15, fontWeight: 600, marginBottom: 8 }}>
                ⚠️ 当前未登录或登录状态已失效
              </div>
              <div
                style={{
                  color: "var(--text-muted)",
                  fontSize: 13,
                  marginBottom: 16,
                }}
              >
                登录后即可全盘搜索网盘文件
              </div>
              <button
                type="button"
                className="btn-primary"
                onClick={fileActions.openLogin}
                disabled={!fileActions.openLogin}
              >
                📱 立即登录
              </button>{" "}
              <button
                type="button"
                className="btn-secondary btn-sm"
                onClick={clearSearch}
              >
                清除搜索并返回当前目录
              </button>
            </div>
          </td>
        </tr>,
      );
    } else if (dirQuery.error && !dirQuery.data && !search.active) {
      rows.push(
        <tr key="error">
          <td colSpan={5} style={{ padding: 0, border: "none" }}>
            <div className="empty-container" role="alert">
              <div style={{ fontSize: 34 }}>⚠️</div>
              <div className="empty-title">加载目录文件失败</div>
              <div className="empty-sub">{dirError}</div>
              <button
                type="button"
                className="btn-secondary btn-sm"
                style={{ marginTop: 12 }}
                onClick={() => void dirQuery.refetch()}
              >
                重试
              </button>
            </div>
          </td>
        </tr>,
      );
    } else if (search.active && search.loading && search.items.length === 0) {
      rows.push(
        <tr key="search-loading">
          <td
            colSpan={5}
            style={{
              textAlign: "center",
              color: "var(--text-muted)",
              padding: 50,
            }}
            role="status"
          >
            正在全盘搜索「{search.keyword}」...
          </td>
        </tr>,
      );
    } else if (
      search.active &&
      search.error &&
      search.items.length === 0 &&
      !search.loading
    ) {
      rows.push(
        <tr key="search-error">
          <td colSpan={5} style={{ padding: 0, border: "none" }}>
            <div className="empty-container" role="alert">
              <div style={{ fontSize: 34 }}>⚠️</div>
              <div className="empty-title">搜索失败</div>
              <div className="empty-sub">{search.error}</div>
              <div style={{ marginTop: 12, display: "flex", gap: 8 }}>
                <button
                  type="button"
                  className="btn-secondary btn-sm"
                  onClick={() => void runSearch(true, search.keyword)}
                >
                  重试
                </button>
                <button
                  type="button"
                  className="btn-secondary btn-sm"
                  onClick={clearSearch}
                >
                  ✕ 清除搜索并返回当前目录
                </button>
              </div>
            </div>
          </td>
        </tr>,
      );
    } else if (pageFiles.length === 0) {
      rows.push(
        <tr key="empty">
          <td colSpan={5} style={{ padding: 0, border: "none" }}>
            {renderEmptyState()}
          </td>
        </tr>,
      );
    } else {
      for (const item of pageFiles) {
        const isDir = item.resType === 2;
        const checked = selected.has(item.fileId);
        rows.push(
          <tr
            key={item.fileId}
            style={{ background: checked ? "var(--bg-active)" : undefined }}
          >
            <td
              style={{ cursor: "pointer" }}
              onClick={(event) => {
                if ((event.target as HTMLElement).tagName !== "INPUT")
                  toggleOne(item.fileId, !checked);
              }}
            >
              <input
                type="checkbox"
                className="table-file-cb"
                aria-label={`选择 ${item.fileName}`}
                checked={checked}
                style={{
                  width: 15,
                  height: 15,
                  accentColor: "var(--action)",
                  cursor: "pointer",
                }}
                onChange={(event) =>
                  toggleOne(item.fileId, event.target.checked)
                }
              />
            </td>
            <td>
              <button
                type="button"
                className="file-name-cell"
                aria-label={`${isDir ? "打开文件夹" : "下载到 NAS"}：${item.fileName}`}
                onClick={() => {
                  if (isDir) navigateTo(item.fileId, item.fileName);
                  else requestDownload([toActionItem(item)]);
                }}
              >
                <span className="file-icon">
                  {isDir ? <FolderIcon /> : fileEmoji(item.fileName)}
                </span>
                {renderFileName(item)}
                <span className="file-meta">
                  {isDir ? "文件夹" : formatBytes(item.fileSize)}
                </span>
              </button>
            </td>
            <td className="col-size">
              {isDir ? "--" : formatBytes(item.fileSize)}
            </td>
            <td className="col-time">{formatDate(item.utime || item.ctime)}</td>
            {renderRowActions(item)}
          </tr>,
        );
      }
    }
    return (
      <div className="table-container" id="fileTableContainer" ref={tableRef}>
        <table>
          <thead>
            <tr>
              <th style={{ width: 40 }}>
                <input
                  type="checkbox"
                  id="tableSelectAllCb"
                  aria-label="全选当前页"
                  style={{
                    width: 15,
                    height: 15,
                    accentColor: "var(--action)",
                    cursor: "pointer",
                  }}
                  checked={
                    pageFiles.length > 0 &&
                    pageFiles.every((item) => selected.has(item.fileId))
                  }
                  ref={(el) => {
                    if (el) {
                      const some = pageFiles.some((item) =>
                        selected.has(item.fileId),
                      );
                      const all =
                        pageFiles.length > 0 &&
                        pageFiles.every((item) => selected.has(item.fileId));
                      el.indeterminate = some && !all;
                    }
                  }}
                  onChange={(event) => togglePageAll(event.target.checked)}
                />
              </th>
              <th>名称</th>
              <th style={{ width: 130 }} className="col-size">
                大小
              </th>
              <th style={{ width: 170 }} className="col-time">
                修改时间
              </th>
              <th
                style={{
                  width: 260,
                  textAlign: "right",
                  paddingRight: 20,
                }}
                className="col-actions"
              >
                操作
              </th>
            </tr>
          </thead>
          <tbody id="fileTableBody">{rows}</tbody>
        </table>
      </div>
    );
  }

  function renderGridView() {
    const loadingDir = dirQuery.isPending && !loggedOut;
    const gridStyle = {
      display: "grid",
      flex: 1,
      overflowY: "auto" as const,
      padding: 18,
      gap: 16,
      gridTemplateColumns: "repeat(auto-fill, minmax(130px, 1fr))",
    };
    if (
      loadingDir ||
      search.unauthorized ||
      (search.active && search.loading && search.items.length === 0) ||
      (search.active &&
        search.error &&
        search.items.length === 0 &&
        !search.loading)
    ) {
      return (
        <div id="fileGridContainer" style={gridStyle} ref={gridRef}>
          {renderListView()}
        </div>
      );
    }
    if (pageFiles.length === 0) {
      return (
        <div id="fileGridContainer" style={gridStyle} ref={gridRef}>
          {renderEmptyState()}
        </div>
      );
    }
    return (
      <div
        id="fileGridContainer"
        style={gridStyle}
        ref={gridRef}
        data-testid="file-grid"
      >
        {pageFiles.map((item) => {
          const isDir = item.resType === 2;
          const checked = selected.has(item.fileId);
          return (
            <div
              key={item.fileId}
              className="file-grid-card"
              style={{
                background: checked ? "var(--bg-active)" : "var(--bg-card)",
                border: `1px solid ${checked ? "var(--brand)" : "var(--border)"}`,
                borderRadius: "var(--radius-md)",
                padding: 14,
                display: "flex",
                flexDirection: "column",
                alignItems: "center",
                justifyContent: "center",
                cursor: "pointer",
                textAlign: "center",
                transition: "all 0.2s",
                position: "relative",
              }}
              onClick={() => {
                if (isDir) navigateTo(item.fileId, item.fileName);
                else requestDownload([toActionItem(item)]);
              }}
            >
              <input
                type="checkbox"
                className="table-file-cb"
                aria-label={`选择 ${item.fileName}`}
                checked={checked}
                style={{
                  position: "absolute",
                  top: 10,
                  left: 10,
                  width: 16,
                  height: 16,
                  accentColor: "var(--action)",
                  cursor: "pointer",
                }}
                onClick={(event) => event.stopPropagation()}
                onChange={(event) =>
                  toggleOne(item.fileId, event.target.checked)
                }
              />
              <button
                type="button"
                className="file-open"
                aria-label={`${isDir ? "打开文件夹" : "下载到 NAS"}：${item.fileName}`}
                onClick={(event) => {
                  event.stopPropagation();
                  if (isDir) navigateTo(item.fileId, item.fileName);
                  else requestDownload([toActionItem(item)]);
                }}
              >
                <span className="grid-icon" aria-hidden="true">
                  {isDir ? <FolderIcon /> : fileEmoji(item.fileName)}
                </span>
                {renderFileName(item)}
              </button>
              <div className="grid-meta">
                {isDir ? "文件夹" : formatBytes(item.fileSize)}
              </div>
              {!isDir && (
                <button
                  type="button"
                  className="btn-secondary btn-sm preview-text"
                  aria-label={`预览文本：${item.fileName}`}
                  onClick={(event) => {
                    event.stopPropagation();
                    setPreview(item.fileId);
                  }}
                >
                  预览文本
                </button>
              )}
              <button
                type="button"
                className="btn-secondary btn-sm"
                style={{ marginTop: 6, minHeight: 44 }}
                aria-label={`整理与详情：${item.fileName}`}
                onClick={(event) => {
                  event.stopPropagation();
                  openOrganizer([item]);
                }}
              >
                整理与详情
              </button>
            </div>
          );
        })}
      </div>
    );
  }

  function renderBreadcrumbStats() {
    const totalRaw = baseFiles.length;
    const visibleCount = filtered.length;
    const pageCount = pageFiles.length;
    const selCount = selected.size;
    const sep = (
      <span style={{ margin: "0 6px", color: "var(--border)" }}>|</span>
    );
    return (
      <>
        {selCount > 0 ? (
          <>
            <span style={{ color: "var(--brand)", fontWeight: 600 }}>
              已选 {selCount} 项
            </span>{" "}
            <button
              type="button"
              className="btn-secondary btn-sm preview-text"
              onClick={() =>
                setPreview(Array.from(selectedRef.current, String))
              }
            >
              预览文本
            </button>
            {selCount < visibleCount && (
              <>
                {sep}
                <a
                  href="#select-all"
                  style={{
                    color: "var(--brand)",
                    textDecoration: "none",
                    fontWeight: 500,
                  }}
                  onClick={(event) => {
                    event.preventDefault();
                    selectAllFiltered();
                  }}
                >
                  全选全部 ({visibleCount}项)
                </a>
              </>
            )}
            {sep}
            <a
              href="#clear-selection"
              style={{
                color: "var(--text-secondary)",
                textDecoration: "none",
              }}
              onClick={(event) => {
                event.preventDefault();
                clearSelection();
              }}
            >
              取消选择
            </a>
            {sep}
          </>
        ) : visibleCount > 0 ? (
          <>
            <a
              href="#select-page"
              style={{
                color: "var(--brand)",
                textDecoration: "none",
                fontWeight: 500,
              }}
              onClick={(event) => {
                event.preventDefault();
                togglePageAll(true);
              }}
            >
              全选本页 ({pageCount}项)
            </a>
            {visibleCount > pageCount && (
              <>
                {sep}
                <a
                  href="#select-all"
                  style={{
                    color: "var(--brand)",
                    textDecoration: "none",
                    fontWeight: 500,
                  }}
                  onClick={(event) => {
                    event.preventDefault();
                    selectAllFiltered();
                  }}
                >
                  全选全部 ({visibleCount}项)
                </a>
              </>
            )}
            {sep}
          </>
        ) : null}
        {visibleCount !== totalRaw
          ? `筛选 ${visibleCount} / 共 ${totalRaw} 项`
          : `共 ${totalRaw} 项`}
      </>
    );
  }

  function renderPagination() {
    const info = (() => {
      if (filtered.length === 0) return "共 0 项";
      if (pagination.all || pageSize <= 0)
        return `共 ${filtered.length} 项 (全部显示)`;
      return `显示第 ${pagination.startIdx} - ${pagination.endIdx} 项 / 共 ${filtered.length} 项`;
    })();
    const presetValue = PAGE_SIZE_PRESETS.includes(String(pageSize))
      ? String(pageSize)
      : "custom";
    return (
      <div
        className="file-pagination-bar"
        id="filePaginationBar"
        role="group"
        aria-label="分页"
      >
        <div
          style={{
            display: "flex",
            alignItems: "center",
            gap: 12,
            flexWrap: "wrap",
          }}
        >
          <span
            id="filePaginationInfo"
            style={{ color: "var(--text-secondary)", fontWeight: 500 }}
          >
            {info}
          </span>
          <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
            <span style={{ color: "var(--text-muted)", fontSize: 12 }}>
              每页显示:
            </span>
            <select
              id="filePageSizeSelect"
              aria-label="每页显示条数"
              className="form-input"
              style={{
                height: 30,
                width: "auto",
                minWidth: 96,
                padding: "0 8px",
                fontSize: 12,
                fontWeight: 500,
              }}
              value={presetValue}
              onChange={(event) => {
                if (event.target.value === "custom") {
                  document.getElementById("filePageSizeCustomInput")?.focus();
                  return;
                }
                void changePageSize(event.target.value);
              }}
            >
              {PAGE_SIZE_PRESETS.map((preset) => (
                <option key={preset} value={preset}>
                  {preset === "0" ? "全部显示" : `${preset} 条/页`}
                </option>
              ))}
              <option value="custom">自定义...</option>
            </select>
            <div
              id="filePageSizeCustomWrap"
              style={{ display: "flex", alignItems: "center", gap: 4 }}
              title="可直接输入任意每页显示条数 (1~5000，输入 0 为全部显示)"
            >
              <input
                id="filePageSizeCustomInput"
                type="number"
                aria-label="自定义每页显示条数"
                className="form-input"
                min={0}
                max={5000}
                style={{
                  width: 62,
                  height: 30,
                  padding: "0 6px",
                  textAlign: "center",
                  fontSize: 12,
                  fontWeight: 600,
                  color: "var(--brand)",
                }}
                value={customSize}
                onChange={(event) => setCustomSize(event.target.value)}
                onBlur={() => void changePageSize(customSize)}
                onKeyDown={(event) => {
                  if (event.key === "Enter") {
                    event.preventDefault();
                    void changePageSize(customSize);
                  }
                }}
              />
              <span style={{ fontSize: 12, color: "var(--text-muted)" }}>
                条/页
              </span>
            </div>
          </div>
        </div>
        <div
          id="filePaginationControls"
          style={{
            display: "flex",
            alignItems: "center",
            gap: 6,
            flexWrap: "wrap",
          }}
        >
          <button
            type="button"
            className="page-btn"
            id="btnFirstPage"
            title="第一页"
            disabled={currentPage <= 1}
            onClick={() => goToPage(1)}
          >
            ⏮ 首页
          </button>
          <button
            type="button"
            className="page-btn"
            id="btnPrevPage"
            title="上一页"
            disabled={currentPage <= 1}
            onClick={() => goToPage(currentPage - 1)}
          >
            ◀ 上一页
          </button>
          <div
            id="filePageNumbersContainer"
            style={{ display: "inline-flex", alignItems: "center", gap: 4 }}
          >
            {pageWindow(currentPage, pageCount).map((p) => (
              <button
                key={p}
                type="button"
                className={`page-btn${p === currentPage ? " active" : ""}`}
                aria-current={p === currentPage ? "page" : undefined}
                onClick={() => goToPage(p)}
              >
                {p}
              </button>
            ))}
          </div>
          <button
            type="button"
            className="page-btn"
            id="btnNextPage"
            title="下一页"
            disabled={currentPage >= pageCount}
            onClick={() => goToPage(currentPage + 1)}
          >
            下一页 ▶
          </button>
          <button
            type="button"
            className="page-btn"
            id="btnLastPage"
            title="最后一页"
            disabled={currentPage >= pageCount}
            onClick={() => goToPage(pageCount)}
          >
            末页 ⏭
          </button>
          <div
            style={{
              display: "inline-flex",
              alignItems: "center",
              gap: 4,
              marginLeft: 4,
              fontSize: 12,
              color: "var(--text-muted)",
            }}
          >
            <span>跳至</span>
            <input
              id="filePageJumpInput"
              type="number"
              aria-label="跳转到指定页"
              className="form-input"
              min={1}
              max={pageCount}
              style={{
                width: 52,
                height: 30,
                padding: "0 4px",
                textAlign: "center",
                fontSize: 12,
                fontWeight: 600,
              }}
              value={jump}
              onChange={(event) => setJump(event.target.value)}
              onBlur={() => goToPage(jump)}
              onKeyDown={(event) => {
                if (event.key === "Enter") {
                  event.preventDefault();
                  goToPage(jump);
                }
              }}
            />
            <span>
              /{" "}
              <strong
                id="fileTotalPagesText"
                style={{ color: "var(--text-main)" }}
              >
                {pageCount}
              </strong>{" "}
              页
            </span>
          </div>
        </div>
      </div>
    );
  }

  function renderDialogs() {
    const nodes: ReactNode[] = [];
    if (createOpen) {
      nodes.push(
        <CreateFolderDialog
          key="create-folder"
          parentPath={currentPath}
          onSubmit={submitCreateFolder}
          onClose={() => setCreateOpen(false)}
        />,
      );
    }
    if (organizeFiles) {
      nodes.push(
        <OrganizeDialog
          key="organize"
          files={organizeFiles}
          onClose={() => setOrganizeFiles(null)}
          onChanged={handleOrganizerChanged}
        />,
      );
    }
    if (shareState) {
      nodes.push(
        <ShareDialog
          key="share"
          mode={shareState.mode}
          selectedIds={shareState.ids}
          defaultTarget={{ id: parentId, path: currentPath }}
          onClose={() => setShareState(null)}
          onSaved={(targetId) => {
            if (
              targetId === parentId &&
              !searchRef.current.keyword &&
              !searchInput.trim()
            )
              refreshDirectory();
          }}
        />,
      );
    }
    if (preview !== null) {
      nodes.push(
        <TextPreviewDialog
          key="preview"
          selection={preview}
          onClose={() => setPreview(null)}
        />,
      );
    }
    if (manualLink !== null) {
      nodes.push(
        <Dialog
          key="manual-link"
          title="下载直链"
          onClose={() => setManualLink(null)}
        >
          <p>自动复制失败，请手动复制：</p>
          <input
            type="text"
            readOnly
            aria-label="下载直链"
            value={manualLink}
            onFocus={(event) => event.currentTarget.select()}
          />
        </Dialog>,
      );
    }
    if (actionDialog) {
      nodes.push(
        <Dialog
          key="action-dialog"
          title={actionDialog.title}
          onClose={() => setActionDialog(null)}
        >
          <p>{actionDialog.message}</p>
          <a href={actionDialog.href}>{actionDialog.linkLabel}</a>
        </Dialog>,
      );
    }
    if (movePicker) {
      nodes.push(
        <FolderTreePicker
          key="move-picker"
          title="选择目标目录"
          initialId={parentId}
          initialPath={currentPath}
          onClose={() => setMovePicker(null)}
          onSelect={(target) => {
            const request = movePicker;
            setMovePicker(null);
            if (target.id === parentId) {
              const message = "目标目录就是当前所在目录，无需移动";
              setActionError(message);
              notify(message);
              return;
            }
            if (
              request.ids.some(
                (id) => id === target.id || target.ancestors.includes(id),
              )
            ) {
              const message = "不能把文件夹移动到它自己或子目录里面";
              setActionError(message);
              notify(message);
              return;
            }
            const label =
              request.names.length === 1
                ? `「${request.names[0] ?? ""}」`
                : `选中的 ${request.names.length} 个项目`;
            setConfirm({
              kind: "move",
              ids: request.ids,
              target,
              label,
            });
          }}
        />,
      );
    }
    if (confirm) {
      const isMove = confirm.kind === "move";
      const title = isMove ? "确认移动" : "确认删除";
      let children: string;
      let confirmLabel: string;
      if (isMove) {
        children = `确定将 ${confirm.label} 移动到「${confirm.target.path}」吗？`;
        confirmLabel = "确认移动";
      } else if (confirm.singleName) {
        children = `确定要删除 "${confirm.singleName}" 吗？`;
        confirmLabel = "删除";
      } else {
        children = `确定要批量删除已选中的 ${confirm.ids.length} 个项目吗？`;
        confirmLabel = `批量删除 (${confirm.ids.length})`;
      }
      nodes.push(
        <ConfirmDialog
          key="confirm"
          title={title}
          confirmLabel={confirmLabel}
          danger={confirm.kind === "delete"}
          busy={isMove && moveBusy}
          onCancel={() => {
            if (!moveBusy) setConfirm(null);
          }}
          onConfirm={() => {
            if (confirm.kind === "delete") void performDelete(confirm.ids);
            else void performMove(confirm.ids, confirm.target);
          }}
        >
          <p>{children}</p>
        </ConfirmDialog>,
      );
    }
    return nodes;
  }

  const statsInfo = renderBreadcrumbStats();

  return (
    <div className="official-card">
      <h1 className="sr-only">文件</h1>
      {loggedOut ? (
        <div className="empty-container" role="status">
          <div style={{ fontSize: 34 }}>⚠️</div>
          <div className="empty-title">当前未登录光鸭网盘账号</div>
          <div className="empty-sub">
            登录后即可查看网盘文件并开始疾速上传下载
          </div>
          <div style={{ marginTop: 12 }}>
            {fileActions.openLogin ? (
              <button
                type="button"
                className="btn-primary"
                onClick={fileActions.openLogin}
              >
                📱 立即扫码登录
              </button>
            ) : (
              <span>请从账号菜单登录</span>
            )}
          </div>
        </div>
      ) : (
        <>
          <div className="file-toolbar">
            <div className="toolbar-left">
              <div
                className="dropdown-wrap"
                style={{ position: "relative", display: "inline-block" }}
                onKeyDown={(event) => {
                  if (event.key === "Escape") {
                    setUploadOpen(false);
                    uploadBtnRef.current?.focus();
                  }
                }}
              >
                <button
                  ref={uploadBtnRef}
                  type="button"
                  className="btn-primary"
                  id="uploadDropdownBtn"
                  aria-haspopup="menu"
                  aria-expanded={uploadOpen}
                  style={{
                    display: "inline-flex",
                    alignItems: "center",
                    gap: 6,
                  }}
                  onClick={() => setUploadOpen((open) => !open)}
                >
                  <svg
                    width="16"
                    height="16"
                    viewBox="0 0 24 24"
                    fill="none"
                    stroke="currentColor"
                    strokeWidth="2.5"
                    strokeLinecap="round"
                    strokeLinejoin="round"
                    aria-hidden="true"
                  >
                    <path d="M12 5v14M5 12h14" />
                  </svg>
                  <span>上传</span>
                  <svg
                    width="12"
                    height="12"
                    viewBox="0 0 24 24"
                    fill="none"
                    stroke="currentColor"
                    strokeWidth="2.5"
                    strokeLinecap="round"
                    strokeLinejoin="round"
                    style={{ marginLeft: 2 }}
                    aria-hidden="true"
                  >
                    <polyline points="6 9 12 15 18 9" />
                  </svg>
                </button>
                {uploadOpen && (
                  <div
                    className="dropdown-menu"
                    id="uploadDropdownMenu"
                    role="menu"
                    aria-label="上传操作"
                    style={{
                      position: "absolute",
                      top: "calc(100% + 4px)",
                      left: 0,
                      minWidth: 156,
                      background: "var(--bg-card)",
                      border: "1px solid var(--border)",
                      borderRadius: 8,
                      boxShadow: "0 8px 24px rgba(0,0,0,0.18)",
                      zIndex: 100,
                      overflow: "hidden",
                      padding: "4px 0",
                    }}
                  >
                    <button
                      type="button"
                      className="dropdown-item"
                      role="menuitem"
                      onClick={() => handleUpload("file")}
                    >
                      <span style={{ fontSize: 15 }}>📄</span>
                      <span>上传文件</span>
                    </button>
                    <button
                      type="button"
                      className="dropdown-item"
                      role="menuitem"
                      onClick={() => handleUpload("folder")}
                    >
                      <span style={{ fontSize: 15 }}>
                        <FolderIcon />
                      </span>
                      <span>上传文件夹</span>
                    </button>
                  </div>
                )}
              </div>
              <button
                type="button"
                className="btn-secondary"
                onClick={() => setCreateOpen(true)}
              >
                <FolderPlusIcon />
                <span>新建文件夹</span>
              </button>
              <button
                type="button"
                className="btn-secondary"
                style={{
                  color: "var(--brand)",
                  borderColor: "var(--brand-alpha-25)",
                }}
                onClick={handleCloudAdd}
              >
                <svg
                  width="16"
                  height="16"
                  viewBox="0 0 24 24"
                  fill="none"
                  stroke="currentColor"
                  strokeWidth="2"
                  strokeLinecap="round"
                  strokeLinejoin="round"
                  aria-hidden="true"
                >
                  <polygon points="13 2 3 14 12 14 11 22 21 10 12 10 13 2" />
                </svg>
                <span>
                  云添加<span className="desktop-text"> (磁链/BT)</span>
                </span>
              </button>
              <button
                type="button"
                className="btn-secondary"
                id="toolbarQuickStrmBtn"
                style={{
                  display:
                    fileActions.strmEnabled === true ? undefined : "none",
                }}
                title="将当前网盘目录一键生成为本地 STRM 影视库文件"
                onClick={() => handleStrmFolder(currentTarget)}
              >
                <svg
                  width="16"
                  height="16"
                  viewBox="0 0 24 24"
                  fill="none"
                  stroke="currentColor"
                  strokeWidth="2"
                  strokeLinecap="round"
                  strokeLinejoin="round"
                  style={{ color: "var(--brand)" }}
                  aria-hidden="true"
                >
                  <rect x="2" y="3" width="20" height="18" rx="3" />
                  <polygon
                    points="10 9.5 16 12.5 10 15.5 10 9.5"
                    fill="currentColor"
                  />
                </svg>
                <span>生成 STRM</span>
              </button>
              <button
                type="button"
                className={selected.size > 0 ? "btn-primary" : "btn-secondary"}
                id="batchDownloadBtn"
                title="勾选多个文件或文件夹后一键批量下载到 NAS"
                onClick={requestBatchDownload}
              >
                <svg
                  width="16"
                  height="16"
                  viewBox="0 0 24 24"
                  fill="none"
                  stroke="currentColor"
                  strokeWidth="2"
                  strokeLinecap="round"
                  strokeLinejoin="round"
                  style={{
                    color: selected.size > 0 ? "currentColor" : "var(--brand)",
                  }}
                  id="batchDownloadBtnIcon"
                  aria-hidden="true"
                >
                  <path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4" />
                  <polyline points="7 10 12 15 17 10" />
                  <line x1="12" y1="15" x2="12" y2="3" />
                </svg>
                <span id="batchDownloadBtnText">
                  {selected.size > 0
                    ? `批量下载 (${selected.size})`
                    : "批量下载"}
                </span>
              </button>
              <button
                type="button"
                className="btn-secondary"
                id="batchOrganizeBtn"
                title="批量重命名、复制或查看详情"
                style={{
                  display: selected.size > 0 ? "inline-flex" : "none",
                }}
                onClick={() => openOrganizer(selectedItems())}
              >
                整理与详情
              </button>
              <button
                type="button"
                className="btn-secondary"
                onClick={() => setShareState({ mode: "receive" })}
              >
                转存分享
              </button>
              <button
                type="button"
                className="btn-secondary"
                id="createShareBtn"
                hidden={selected.size === 0}
                style={{
                  display: selected.size > 0 ? "inline-flex" : "none",
                }}
                onClick={openShareCreate}
              >
                创建分享
              </button>
              <button
                type="button"
                className="btn-secondary"
                id="batchMoveBtn"
                title="批量移动所选文件或文件夹"
                style={{
                  display: selected.size > 0 ? "inline-flex" : "none",
                }}
                onClick={openMoveSelected}
              >
                <span>
                  📦 批量移动 (
                  <span id="batchMoveCountText">{selected.size}</span>)
                </span>
              </button>
              <button
                type="button"
                className="btn-danger"
                id="batchDeleteBtn"
                title="批量删除所选文件或文件夹"
                style={{
                  display: selected.size > 0 ? "inline-flex" : "none",
                }}
                onClick={() =>
                  setConfirm({
                    kind: "delete",
                    ids: Array.from(selectedRef.current),
                  })
                }
              >
                <span>
                  🗑️ 批量删除 (
                  <span id="batchDeleteCountText">{selected.size}</span>)
                </span>
              </button>
            </div>

            <div className="toolbar-right">
              <div className="search-box">
                <svg
                  width="14"
                  height="14"
                  viewBox="0 0 24 24"
                  fill="none"
                  stroke="currentColor"
                  strokeWidth="2.5"
                  strokeLinecap="round"
                  strokeLinejoin="round"
                  style={{ color: "var(--text-muted)" }}
                  aria-hidden="true"
                >
                  <circle cx="11" cy="11" r="8" />
                  <line x1="21" y1="21" x2="16.65" y2="16.65" />
                </svg>
                <input
                  type="text"
                  id="fileSearchInput"
                  aria-label="搜索我的网盘全部文件"
                  placeholder="搜索我的网盘全部文件..."
                  value={searchInput}
                  onChange={(event) => setSearchInput(event.target.value)}
                />
              </div>
              <select
                id="fileSearchTypeSelect"
                className="form-input"
                title="按文件类型筛选服务端搜索结果"
                aria-label="搜索文件类型"
                style={{
                  height: 34,
                  width: "auto",
                  minWidth: 104,
                  padding: "0 8px",
                  fontSize: 12,
                  fontWeight: 500,
                  background: "var(--bg-card)",
                  border: "1px solid var(--border)",
                  color: "var(--text-main)",
                  cursor: "pointer",
                }}
                value={searchType === 0 ? "" : String(searchType)}
                onChange={(event) => onSearchTypeChange(event.target.value)}
              >
                <option value="">全部类型</option>
                <option value="1">图片</option>
                <option value="2">视频</option>
                <option value="3">音频</option>
                <option value="4">文档</option>
                <option value="5">压缩包</option>
                <option value="6">字幕</option>
                <option value="7">字体</option>
                <option value="8">安装包</option>
                <option value="9">种子</option>
                <option value="10">代码</option>
                <option value="11">其他</option>
              </select>
              <button
                type="button"
                className={`btn-icon${viewMode === "list" ? " active" : ""}`}
                id="viewModeListBtn"
                aria-pressed={viewMode === "list"}
                aria-label="列表视图"
                title="列表视图"
                onClick={() => setViewMode("list")}
              >
                <ListIcon />
              </button>
              <button
                type="button"
                className={`btn-icon${viewMode === "grid" ? " active" : ""}`}
                id="viewModeGridBtn"
                aria-pressed={viewMode === "grid"}
                aria-label="缩略图视图"
                title="缩略图视图"
                onClick={() => setViewMode("grid")}
              >
                <GridIcon />
              </button>
            </div>
          </div>

          <div className="cat-bar" id="categoryBar">
            <div
              className="cat-tabs"
              id="categoryTabsNav"
              role="tablist"
              aria-label="文件分类筛选"
            >
              {FILE_CATEGORIES.map((entry, index) => {
                const activeEntry = entry.id === category;
                return (
                  <div
                    key={entry.id}
                    ref={(el) => {
                      tabRefs.current[entry.id] = el;
                    }}
                    className={`cat-tab-item${activeEntry ? " active" : ""}`}
                    role="tab"
                    tabIndex={activeEntry ? 0 : -1}
                    aria-selected={activeEntry}
                    data-cat={entry.id}
                    onClick={() => selectCategory(entry.id)}
                    onKeyDown={(event) => onCategoryKey(event, index)}
                  >
                    {entry.label}
                  </div>
                );
              })}
            </div>
          </div>

          <div className="file-breadcrumbs" id="breadcrumbs">
            <div
              style={{
                display: "flex",
                alignItems: "center",
                gap: 4,
                flexWrap: "wrap",
              }}
            >
              {stack.map((crumb, index) => {
                const isLast = index === stack.length - 1;
                return (
                  <Fragment key={`${crumb.id}-${index}`}>
                    {isLast ? (
                      <span className="crumb-item current" aria-current="page">
                        {crumb.name}
                      </span>
                    ) : (
                      <button
                        type="button"
                        className="crumb-item"
                        style={{
                          background: "none",
                          border: 0,
                          padding: 0,
                          font: "inherit",
                          color: "inherit",
                        }}
                        onClick={() => goToCrumb(index)}
                      >
                        {crumb.name}
                      </button>
                    )}
                    {!isLast && (
                      <span className="crumb-sep" aria-hidden="true">
                        {" / "}
                      </span>
                    )}
                  </Fragment>
                );
              })}
            </div>
            <span
              id="fileListStatsText"
              aria-live="polite"
              style={{
                marginLeft: "auto",
                fontSize: 12,
                color: "var(--text-muted)",
                fontWeight: 500,
                whiteSpace: "nowrap",
              }}
            >
              {statsInfo}
            </span>
          </div>

          {settingsError && (
            <div
              role="alert"
              style={{
                margin: "8px 16px 0",
                padding: "8px 12px",
                borderRadius: 8,
                border: "1px solid rgba(248,113,113,.45)",
                background: "rgba(248,113,113,.12)",
                color: "#b91c1c",
                fontSize: 12.5,
              }}
            >
              {settingsError}
            </div>
          )}
          {actionError && (
            <div
              role="alert"
              style={{
                margin: "8px 16px 0",
                padding: "8px 12px",
                borderRadius: 8,
                border: "1px solid rgba(248,113,113,.45)",
                background: "rgba(248,113,113,.12)",
                color: "#b91c1c",
                fontSize: 12.5,
              }}
            >
              {actionError}
            </div>
          )}
          {dirError && !loggedOut && dirQuery.data && (
            <div
              role="alert"
              style={{
                margin: "8px 16px 0",
                padding: "8px 12px",
                borderRadius: 8,
                border: "1px solid rgba(248,113,113,.45)",
                background: "rgba(248,113,113,.12)",
                color: "#b91c1c",
                fontSize: 12.5,
                display: "flex",
                alignItems: "center",
                justifyContent: "space-between",
                gap: 10,
                flexWrap: "wrap",
              }}
            >
              <span>{`加载文件失败：${dirError}`}</span>
              <button
                type="button"
                className="btn-secondary btn-sm"
                onClick={() => void dirQuery.refetch()}
              >
                重试
              </button>
            </div>
          )}

          {viewMode === "list" ? renderListView() : renderGridView()}

          {search.active && (
            <div
              id="fileSearchLoadMoreBar"
              style={{
                display: "flex",
                alignItems: "center",
                justifyContent: "space-between",
                gap: 12,
                padding: "10px 16px",
                borderTop: "1px solid var(--border-subtle)",
                background: "var(--bg-subtle)",
                flexWrap: "wrap",
              }}
              role="region"
              aria-label="搜索结果"
            >
              <span
                id="fileSearchResultInfo"
                role="status"
                aria-live="polite"
                style={{
                  fontSize: 12,
                  color: "var(--text-secondary)",
                  fontWeight: 500,
                }}
              >
                {searchInfo}
              </span>
              <div style={{ display: "flex", gap: 8 }}>
                {search.error && search.items.length > 0 && (
                  <button
                    type="button"
                    className="btn-secondary btn-sm"
                    onClick={() => void runSearch(true, search.keyword)}
                  >
                    重试
                  </button>
                )}
                <button
                  type="button"
                  className="btn-secondary btn-sm"
                  id="fileSearchLoadMoreBtn"
                  style={{
                    display:
                      search.loading || !search.hasMore
                        ? "none"
                        : "inline-flex",
                  }}
                  disabled={search.loading}
                  onClick={loadMore}
                >
                  加载更多搜索结果
                </button>
              </div>
            </div>
          )}

          {!search.active &&
            viewMode === "list" &&
            !(dirQuery.error && !dirQuery.data) &&
            renderPagination()}
        </>
      )}

      {renderDialogs()}
    </div>
  );
}
