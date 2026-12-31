import {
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
import { CapacityMeter } from "./CapacityMeter";
import { ConfirmDialog } from "./ConfirmDialog";
import { CreateFolderDialog } from "./CreateFolderDialog";
import { FolderTreePicker, type FolderSelection } from "./FolderTreePicker";
import { TextPreviewDialog } from "./TextPreviewDialog";
import {
  ActionIcon,
  FileIcon,
  FolderIcon,
  FolderPlusIcon,
  GridIcon,
  ListIcon,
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
  const tabRefs = useRef<Record<string, HTMLButtonElement | null>>({});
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
    event: ReactKeyboardEvent<HTMLButtonElement>,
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

  function emptyContent() {
    let title = "暂无相关文件";
    let sub = "点击左上角「上传」或「云添加」快速存储资源";
    let actionLabel = "";
    let action: (() => void) | null = null;
    if (search.active) {
      title = `未找到匹配「${search.keyword}」的文件`;
      sub = "已执行全盘搜索，可尝试更换关键词或切换文件类型筛选";
      actionLabel = "清除搜索并返回当前目录";
      action = clearSearch;
    } else if (category !== "all" && baseFiles.length > 0) {
      title = `当前目录下无「${CATEGORY_LABELS[category]}」文件`;
      sub = "当前分类仅对本目录生效（子文件夹内的文件需进入对应目录查看）";
      actionLabel = "显示当前目录所有文件";
      action = () => selectCategory("all");
    } else if (searchInput.trim()) {
      title = `未找到匹配「${searchInput.trim()}」的文件`;
      sub = "可尝试检查拼写或清除搜索过滤";
      actionLabel = "清除搜索过滤";
      action = clearSearch;
    }
    return (
      <div className={styles.empty}>
        <img src="/empty.png" alt="" className={styles.emptyImg} />
        <p className={styles.emptyTitle}>{title}</p>
        <p>{sub}</p>
        {action && actionLabel && (
          <button type="button" onClick={action}>
            {actionLabel}
          </button>
        )}
      </div>
    );
  }

  // ---- render helpers ----
  function renderRowActions(item: FileItem) {
    const isDir = item.resType === 2;
    const showFolderStrm = isDir && fileActions.strmEnabled === true;
    const showFileStrm =
      !isDir && isVideoFile(item.fileName) && fileActions.strmEnabled === true;
    return (
      <div className={styles.rowActions}>
        {showFolderStrm && (
          <button
            type="button"
            aria-label={`生成 STRM：${item.fileName}`}
            onClick={() =>
              handleStrmFolder({
                parentId: item.fileId,
                path: `${currentPath}/${item.fileName}`,
              })
            }
          >
            <ActionIcon name="strm" />
            <span>STRM</span>
          </button>
        )}
        {showFileStrm && (
          <button
            type="button"
            aria-label={`生成 STRM：${item.fileName}`}
            onClick={() => handleStrmItem(item)}
          >
            <ActionIcon name="strm" />
            <span>STRM</span>
          </button>
        )}
        {!isDir && (
          <button
            type="button"
            aria-label={`预览文本：${item.fileName}`}
            onClick={() => setPreview(item.fileId)}
          >
            <ActionIcon name="preview" />
            <span>预览</span>
          </button>
        )}
        <button
          type="button"
          aria-label={`整理与详情：${item.fileName}`}
          onClick={() => openOrganizer([item])}
        >
          <ActionIcon name="organize" />
          <span>整理与详情</span>
        </button>
        <button
          type="button"
          aria-label={`移动到网盘其它目录：${item.fileName}`}
          onClick={() => openMove([item.fileId], [item.fileName])}
        >
          <ActionIcon name="move" />
          <span>移动</span>
        </button>
        <button
          type="button"
          aria-label={`下载到NAS：${item.fileName}`}
          onClick={() => requestDownload([toActionItem(item)])}
        >
          <ActionIcon name="download" />
          <span>下载到NAS</span>
        </button>
        {!isDir && (
          <button
            type="button"
            aria-label={`获取直链：${item.fileName}`}
            onClick={() => void copyLink(item)}
          >
            <ActionIcon name="link" />
            <span>直链</span>
          </button>
        )}
        <button
          type="button"
          className={styles.danger}
          aria-label={`删除：${item.fileName}`}
          onClick={() =>
            setConfirm({
              kind: "delete",
              ids: [item.fileId],
              singleName: item.fileName,
            })
          }
        >
          <ActionIcon name="delete" />
          <span>删除</span>
        </button>
      </div>
    );
  }

  function renderFileName(item: FileItem) {
    const parts = splitDisplayName(item.fileName, item.resType);
    return (
      <span className={styles.fileNameText} title={item.fileName}>
        <bdi>{parts.stem}</bdi>
        {parts.ext && <span className={styles.ext}>{parts.ext}</span>}
      </span>
    );
  }

  function renderListView() {
    const loadingDir = dirQuery.isPending && !loggedOut;
    const rows: ReactNode[] = [];
    if (loadingDir) {
      rows.push(
        <tr key="loading">
          <td colSpan={5} className={styles.centerCell} role="status">
            正在加载目录文件...
          </td>
        </tr>,
      );
    } else if (search.unauthorized) {
      rows.push(
        <tr key="unauthorized">
          <td colSpan={5} className={styles.centerCell}>
            <div role="alert" className={styles.loginPrompt}>
              <p>⚠️ 当前未登录或登录状态已失效</p>
              <p>登录后即可全盘搜索网盘文件</p>
              <a href="/legacy/">立即登录（旧版入口）</a>{" "}
              <button type="button" onClick={clearSearch}>
                清除搜索并返回当前目录
              </button>
            </div>
          </td>
        </tr>,
      );
    } else if (search.active && search.loading && search.items.length === 0) {
      rows.push(
        <tr key="search-loading">
          <td colSpan={5} className={styles.centerCell} role="status">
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
          <td colSpan={5} className={styles.centerCell} role="alert">
            <p>搜索失败: {search.error}</p>
            <button
              type="button"
              onClick={() => void runSearch(true, search.keyword)}
            >
              重试
            </button>{" "}
            <button type="button" onClick={clearSearch}>
              清除搜索并返回当前目录
            </button>
          </td>
        </tr>,
      );
    } else if (pageFiles.length === 0) {
      rows.push(
        <tr key="empty">
          <td colSpan={5} className={styles.emptyCell}>
            {emptyContent()}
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
            className={checked ? styles.selectedRow : undefined}
          >
            <td className={styles.checkCol}>
              <input
                type="checkbox"
                aria-label={`选择 ${item.fileName}`}
                checked={checked}
                onChange={(event) =>
                  toggleOne(item.fileId, event.target.checked)
                }
              />
            </td>
            <td>
              <button
                type="button"
                className={styles.nameButton}
                aria-label={`${
                  isDir ? "打开文件夹" : "下载到 NAS"
                }：${item.fileName}`}
                onClick={() => {
                  if (isDir) navigateTo(item.fileId, item.fileName);
                  else requestDownload([toActionItem(item)]);
                }}
              >
                {isDir ? <FolderIcon /> : <FileIcon fileName={item.fileName} />}
                {renderFileName(item)}
                <span className={styles.meta}>
                  {isDir ? "文件夹" : formatBytes(item.fileSize)}
                </span>
              </button>
            </td>
            <td className={styles.sizeCol}>
              {isDir ? "--" : formatBytes(item.fileSize)}
            </td>
            <td className={styles.dateCol}>
              {formatDate(item.utime || item.ctime)}
            </td>
            <td className={styles.actionCol}>{renderRowActions(item)}</td>
          </tr>,
        );
      }
    }
    return (
      <div className={styles.tableContainer} ref={tableRef}>
        <table className={styles.table}>
          <thead>
            <tr>
              <th className={styles.checkCol}>
                <input
                  type="checkbox"
                  aria-label="全选当前页"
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
              <th className={styles.sizeCol}>大小</th>
              <th className={styles.dateCol}>修改时间</th>
              <th className={styles.actionColHeader}>操作</th>
            </tr>
          </thead>
          <tbody>{rows}</tbody>
        </table>
      </div>
    );
  }

  function renderGridView() {
    const loadingDir = dirQuery.isPending && !loggedOut;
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
        <div className={styles.gridContainer} ref={gridRef}>
          {renderListView()}
        </div>
      );
    }
    if (pageFiles.length === 0) {
      return (
        <div className={styles.gridContainer} ref={gridRef}>
          {emptyContent()}
        </div>
      );
    }
    return (
      <div className={styles.gridContainer} ref={gridRef}>
        {pageFiles.map((item) => {
          const isDir = item.resType === 2;
          const checked = selected.has(item.fileId);
          const parts = splitDisplayName(item.fileName, item.resType);
          return (
            <article
              key={item.fileId}
              className={`${styles.card} ${checked ? styles.cardSelected : ""}`}
            >
              <input
                type="checkbox"
                className={styles.cardCheck}
                aria-label={`选择 ${item.fileName}`}
                checked={checked}
                onChange={(event) =>
                  toggleOne(item.fileId, event.target.checked)
                }
              />
              <button
                type="button"
                className={styles.cardOpen}
                aria-label={`${
                  isDir ? "打开文件夹" : "下载到 NAS"
                }：${item.fileName}`}
                onClick={() => {
                  if (isDir) navigateTo(item.fileId, item.fileName);
                  else requestDownload([toActionItem(item)]);
                }}
              >
                <span className={styles.gridIcon} aria-hidden="true">
                  {isDir ? (
                    <FolderIcon />
                  ) : (
                    <FileIcon fileName={item.fileName} />
                  )}
                </span>
                <span className={styles.fileNameText} title={item.fileName}>
                  <bdi>{parts.stem}</bdi>
                  {parts.ext && <span className={styles.ext}>{parts.ext}</span>}
                </span>
              </button>
              <div className={styles.gridMeta}>
                {isDir ? "文件夹" : formatBytes(item.fileSize)}
              </div>
              {!isDir && (
                <button
                  type="button"
                  aria-label={`预览文本：${item.fileName}`}
                  onClick={() => setPreview(item.fileId)}
                >
                  预览文本
                </button>
              )}
              <button
                type="button"
                aria-label={`整理与详情：${item.fileName}`}
                onClick={() => openOrganizer([item])}
              >
                整理与详情
              </button>
            </article>
          );
        })}
      </div>
    );
  }

  function renderPagination() {
    const info = (() => {
      if (filtered.length === 0) return "共 0 项";
      if (pagination.all || pageSize <= 0)
        return `共 ${filtered.length} 项 (全部显示)`;
      return `显示第 ${pagination.startIdx} - ${pagination.endIdx} 项 / 共 ${filtered.length} 项`;
    })();
    const selectValue = PAGE_SIZE_PRESETS.includes(String(pageSize))
      ? String(pageSize)
      : "custom";
    return (
      <div className={styles.pagination} role="group" aria-label="分页">
        <div className={styles.paginationInfo}>
          <span>{info}</span>
          <label className={styles.pageSizeLabel}>
            每页显示:
            <select
              aria-label="每页显示条数"
              value={selectValue}
              onChange={(event) => {
                if (event.target.value === "custom") {
                  const input = document.getElementById(
                    "files-page-size-custom",
                  );
                  input?.focus();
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
          </label>
          <label className={styles.pageSizeLabel}>
            <input
              id="files-page-size-custom"
              type="number"
              aria-label="自定义每页显示条数"
              min={0}
              max={5000}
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
            条/页
          </label>
        </div>
        <div className={styles.paginationControls}>
          <button
            type="button"
            disabled={currentPage <= 1}
            onClick={() => goToPage(1)}
          >
            ⏮ 首页
          </button>
          <button
            type="button"
            disabled={currentPage <= 1}
            onClick={() => goToPage(currentPage - 1)}
          >
            ◀ 上一页
          </button>
          {pageWindow(currentPage, pageCount).map((p) => (
            <button
              key={p}
              type="button"
              className={p === currentPage ? styles.pageActive : ""}
              aria-current={p === currentPage ? "page" : undefined}
              onClick={() => goToPage(p)}
            >
              {p}
            </button>
          ))}
          <button
            type="button"
            disabled={currentPage >= pageCount}
            onClick={() => goToPage(currentPage + 1)}
          >
            下一页 ▶
          </button>
          <button
            type="button"
            disabled={currentPage >= pageCount}
            onClick={() => goToPage(pageCount)}
          >
            末页 ⏭
          </button>
          <label className={styles.pageJump}>
            跳至
            <input
              type="number"
              aria-label="跳转到指定页"
              min={1}
              max={pageCount}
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
            / <strong>{pageCount}</strong> 页
          </label>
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
          danger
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

  return (
    <section aria-labelledby="files-title" className={styles.page}>
      <div className={styles.headingRow}>
        <h1 id="files-title">文件</h1>
        <CapacityMeter account={account.data} />
      </div>

      {loggedOut ? (
        <div className={styles.loginPrompt} role="status">
          <p>当前未登录光鸭网盘账号</p>
          <p>登录后即可查看网盘文件并开始上传下载。</p>
          {fileActions.openLogin ? (
            <button type="button" onClick={fileActions.openLogin}>
              登录云账号
            </button>
          ) : (
            <a href="/legacy/">登录云账号（旧版入口）</a>
          )}
        </div>
      ) : (
        <>
          <div className={styles.toolbar}>
            <div
              className={`${styles.toolbarLeft} ${
                selected.size > 0 ? styles.toolbarSelected : ""
              }`}
            >
              <div
                className={styles.dropdown}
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
                  className="primary"
                  aria-haspopup="menu"
                  aria-expanded={uploadOpen}
                  onClick={() => setUploadOpen((open) => !open)}
                >
                  上传
                </button>
                {uploadOpen && (
                  <div
                    className={styles.menu}
                    role="menu"
                    aria-label="上传操作"
                  >
                    <button
                      type="button"
                      role="menuitem"
                      onClick={() => handleUpload("file")}
                    >
                      上传文件
                    </button>
                    <button
                      type="button"
                      role="menuitem"
                      onClick={() => handleUpload("folder")}
                    >
                      上传文件夹
                    </button>
                  </div>
                )}
              </div>
              <button
                type="button"
                className={styles.toolbarIconButton}
                onClick={() => setCreateOpen(true)}
              >
                <FolderPlusIcon />
                <span>新建文件夹</span>
              </button>
              <button type="button" onClick={handleCloudAdd}>
                云添加 (磁链/BT)
              </button>
              {fileActions.strmEnabled === true && (
                <button
                  type="button"
                  onClick={() => handleStrmFolder(currentTarget)}
                >
                  生成 STRM
                </button>
              )}
              <button
                type="button"
                className={selected.size > 0 ? "primary" : ""}
                onClick={requestBatchDownload}
              >
                {selected.size > 0 ? `批量下载 (${selected.size})` : "批量下载"}
              </button>
              {selected.size > 0 && (
                <button
                  type="button"
                  onClick={() => openOrganizer(selectedItems())}
                >
                  整理与详情
                </button>
              )}
              <button
                type="button"
                onClick={() => setShareState({ mode: "receive" })}
              >
                转存分享
              </button>
              {selected.size > 0 && (
                <button type="button" onClick={openShareCreate}>
                  创建分享
                </button>
              )}
              {selected.size > 0 && (
                <button type="button" onClick={openMoveSelected}>
                  批量移动 ({selected.size})
                </button>
              )}
              {selected.size > 0 && (
                <button
                  type="button"
                  className={styles.danger}
                  onClick={() =>
                    setConfirm({
                      kind: "delete",
                      ids: Array.from(selectedRef.current),
                    })
                  }
                >
                  批量删除 ({selected.size})
                </button>
              )}
            </div>
            <div className={styles.toolbarRight}>
              <input
                type="text"
                className={styles.searchInput}
                aria-label="搜索我的网盘全部文件"
                placeholder="搜索我的网盘全部文件..."
                value={searchInput}
                onChange={(event) => setSearchInput(event.target.value)}
              />
              <select
                aria-label="搜索文件类型"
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
                aria-pressed={viewMode === "list"}
                aria-label="列表视图"
                className={viewMode === "list" ? styles.viewActive : ""}
                onClick={() => setViewMode("list")}
              >
                <ListIcon />
              </button>
              <button
                type="button"
                aria-pressed={viewMode === "grid"}
                aria-label="缩略图视图"
                className={viewMode === "grid" ? styles.viewActive : ""}
                onClick={() => setViewMode("grid")}
              >
                <GridIcon />
              </button>
            </div>
          </div>

          <div
            className={styles.categoryBar}
            role="tablist"
            aria-label="文件分类筛选"
          >
            {FILE_CATEGORIES.map((entry, index) => {
              const active = entry.id === category;
              return (
                <button
                  key={entry.id}
                  ref={(el) => {
                    tabRefs.current[entry.id] = el;
                  }}
                  type="button"
                  role="tab"
                  aria-selected={active}
                  tabIndex={active ? 0 : -1}
                  className={`${styles.categoryTab} ${
                    active ? styles.categoryActive : ""
                  }`}
                  onClick={() => selectCategory(entry.id)}
                  onKeyDown={(event) => onCategoryKey(event, index)}
                >
                  {entry.label}
                </button>
              );
            })}
          </div>

          {settingsError && (
            <p role="alert" className={styles.alert}>
              {settingsError}
            </p>
          )}
          {actionError && (
            <p role="alert" className={styles.alert}>
              {actionError}
            </p>
          )}

          <div className={styles.breadcrumbs}>
            <nav aria-label="当前路径" className={styles.crumbNav}>
              {stack.map((crumb, index) => {
                const isLast = index === stack.length - 1;
                return (
                  <span key={`${crumb.id}-${index}`} className={styles.crumb}>
                    {isLast ? (
                      <span aria-current="page">{crumb.name}</span>
                    ) : (
                      <button
                        type="button"
                        className={styles.crumbLink}
                        onClick={() => goToCrumb(index)}
                      >
                        {crumb.name}
                      </button>
                    )}
                    {!isLast && (
                      <span aria-hidden="true" className={styles.crumbSep}>
                        {" / "}
                      </span>
                    )}
                  </span>
                );
              })}
            </nav>
            <div className={styles.stats} aria-live="polite">
              {selected.size > 0 && (
                <>
                  <span className={styles.selectedInfo}>
                    已选 {selected.size} 项
                  </span>
                  <button
                    type="button"
                    onClick={() =>
                      setPreview(Array.from(selectedRef.current, String))
                    }
                  >
                    预览文本
                  </button>
                  {selected.size < filtered.length && (
                    <button type="button" onClick={selectAllFiltered}>
                      全选全部 ({filtered.length}项)
                    </button>
                  )}
                  <button type="button" onClick={clearSelection}>
                    取消选择
                  </button>
                </>
              )}
              {selected.size === 0 && filtered.length > 0 && (
                <>
                  <button type="button" onClick={() => togglePageAll(true)}>
                    全选本页 ({pageFiles.length}项)
                  </button>
                  {filtered.length > pageFiles.length && (
                    <button type="button" onClick={selectAllFiltered}>
                      全选全部 ({filtered.length}项)
                    </button>
                  )}
                </>
              )}
              <span>
                {filtered.length !== baseFiles.length
                  ? `筛选 ${filtered.length} / 共 ${baseFiles.length} 项`
                  : `共 ${baseFiles.length} 项`}
              </span>
            </div>
          </div>

          {dirError && !loggedOut && (
            <div role="alert" className={styles.alert}>
              <span>
                {dirQuery.data
                  ? `加载文件失败：${dirError}`
                  : `加载目录文件失败：${dirError}`}
              </span>
              <button type="button" onClick={() => void dirQuery.refetch()}>
                重试
              </button>
            </div>
          )}

          {viewMode === "list" ? renderListView() : renderGridView()}

          {search.active && (
            <div
              className={styles.searchBar}
              role="region"
              aria-label="搜索结果"
            >
              <span role="status" aria-live="polite">
                {searchInfo}
              </span>
              <div className={styles.searchActions}>
                {search.error && search.items.length > 0 && (
                  <button
                    type="button"
                    onClick={() => void runSearch(true, search.keyword)}
                  >
                    重试
                  </button>
                )}
                <button
                  type="button"
                  disabled={search.loading}
                  hidden={search.loading || !search.hasMore}
                  onClick={loadMore}
                >
                  加载更多搜索结果
                </button>
              </div>
            </div>
          )}

          {!search.active && renderPagination()}
        </>
      )}

      {renderDialogs()}
    </section>
  );
}
