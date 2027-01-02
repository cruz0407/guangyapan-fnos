import {
  useCallback,
  useEffect,
  useRef,
  useState,
  type CSSProperties,
  type ChangeEvent,
  type DragEvent,
} from "react";
import { Dialog } from "../../shared/ui";
import { FolderIcon } from "../files/icons";
import {
  cleanCloudAddError,
  errorMessage,
  formatBytes,
  isVideoFile,
  pickDefaultDestination,
  prepareSubmission,
  quotaTextFromUser,
  submissionKey,
  validateTorrentFile,
  type ResolvedFile,
  type ResolvedResource,
  type SubmitReply,
} from "./model";
import { useAccount } from "../../app/SessionGate";
import {
  loadCloudFolders,
  resolveCloudTorrent,
  resolveCloudUrl,
  submitCloudAdd,
} from "./api";
import { FolderPicker } from "./FolderPicker";

export interface CloudAddSubmission {
  reply: SubmitReply;
  resource: ResolvedResource;
  newName: string;
  destinationPath: string;
}

interface Props {
  onClose: () => void;
  onSubmitted: (submission: CloudAddSubmission) => void;
  /** Optional destination preset supplied by the integrator (files view). */
  initialDestination?: { id: string; path: string };
}

type SourceTab = "magnet" | "torrent";

/** Legacy `assets/web/index.html` extension derivation for the file table. */
function legacyExt(name: string) {
  return (name || "").split(".").pop()?.toLowerCase() ?? "";
}

const LEGACY_TEXT_EXTS = ["txt", "nfo", "md", "srt", "ass", "log", "sub"];

const MODAL_STYLE: CSSProperties = {
  width: "660px",
  maxWidth: "95vw",
  borderRadius: "16px",
  padding: "22px",
};

const HEADER_STYLE: CSSProperties = {
  paddingBottom: "12px",
  marginBottom: "12px",
  borderBottom: "1px solid var(--border-subtle)",
};

const FIELD_ROW: CSSProperties = {
  display: "flex",
  alignItems: "center",
};

export function CloudAddDialog({
  onClose,
  onSubmitted,
  initialDestination,
}: Props) {
  const [tab, setTab] = useState<SourceTab>("magnet");
  const titleInput = useRef<HTMLInputElement>(null);
  const [magnet, setMagnet] = useState("");
  const [torrent, setTorrent] = useState<File | null>(null);
  const [resolving, setResolving] = useState(false);
  const [resolveError, setResolveError] = useState("");
  const [resolved, setResolved] = useState<ResolvedResource | null>(null);
  const [selected, setSelected] = useState<Set<number>>(() => new Set());
  const [title, setTitle] = useState("");
  const [titleFocused, setTitleFocused] = useState(false);
  const [wrapFolder, setWrapFolder] = useState(false);
  const [submitting, setSubmitting] = useState(false);
  const [submitError, setSubmitError] = useState("");
  const [parentId, setParentId] = useState(initialDestination?.id ?? "");
  const [parentPath, setParentPath] = useState(
    initialDestination?.path || "全部文件",
  );
  const quota = quotaTextFromUser(useAccount().data);
  const [pickerOpen, setPickerOpen] = useState(false);

  const mountedRef = useRef(true);
  const resolvingRef = useRef(false);
  const submittingRef = useRef(false);
  const inFlightRef = useRef<Set<string>>(new Set());
  const resolveAbortRef = useRef<AbortController | null>(null);
  const submitAbortRef = useRef<AbortController | null>(null);
  const torrentInputRef = useRef<HTMLInputElement>(null);
  const selectAllRef = useRef<HTMLInputElement>(null);
  const videoFilterRef = useRef<HTMLInputElement>(null);
  const otherFilterRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      resolveAbortRef.current?.abort();
      submitAbortRef.current?.abort();
    };
  }, []);

  useEffect(() => {
    const controller = new AbortController();
    void (async () => {
      // At the cloud root (no folder id) both the legacy entry and the files
      // toolbar prefer the discovered "来自：云添加" destination folder.
      if (!initialDestination?.id) {
        try {
          const folders = await loadCloudFolders("", controller.signal);
          if (controller.signal.aborted || !mountedRef.current) return;
          const dest = pickDefaultDestination(folders);
          if (dest.id) {
            setParentId(dest.id);
            setParentPath(dest.path);
          }
        } catch {
          /* default to 全部文件 */
        }
      }
    })();
    return () => controller.abort();
    // initialDestination is a mount-time preset; later prop changes are ignored.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const close = useCallback(() => {
    if (submittingRef.current) return;
    resolveAbortRef.current?.abort();
    onClose();
  }, [onClose]);

  const runResolve = useCallback(
    async (
      load: (signal: AbortSignal) => Promise<ResolvedResource>,
      label: string,
    ) => {
      if (resolvingRef.current) return;
      resolvingRef.current = true;
      setResolving(true);
      setResolveError("");
      setSubmitError("");
      setResolved(null);
      setSelected(new Set());
      const controller = new AbortController();
      resolveAbortRef.current = controller;
      try {
        const resource = await load(controller.signal);
        if (controller.signal.aborted || !mountedRef.current) return;
        setResolved(resource);
        setTitle(resource.title);
        setSelected(
          new Set(
            resource.files
              .filter((file) => file.selected)
              .map((file) => file.fileIndex),
          ),
        );
        setWrapFolder(false);
      } catch (e) {
        if (controller.signal.aborted || !mountedRef.current) return;
        setResolved(null);
        setSelected(new Set());
        setResolveError(cleanCloudAddError(errorMessage(e, ""), label));
      } finally {
        resolvingRef.current = false;
        resolveAbortRef.current = null;
        if (mountedRef.current) setResolving(false);
      }
    },
    [],
  );

  const onResolve = useCallback(() => {
    if (tab === "magnet") {
      const url = magnet.trim();
      if (!url) {
        setResolveError("请输入磁力链接或下载网址");
        return;
      }
      void runResolve((signal) => resolveCloudUrl(url, signal), "解析失败");
      return;
    }
    if (!torrent) {
      setResolveError("请先选择 .torrent 种子文件");
      return;
    }
    const invalid = validateTorrentFile(torrent);
    if (invalid) {
      setResolveError(invalid);
      return;
    }
    void runResolve(
      (signal) => resolveCloudTorrent(torrent, signal),
      "解析种子失败",
    );
  }, [magnet, runResolve, tab, torrent]);

  const onTorrentChange = useCallback(
    (event: ChangeEvent<HTMLInputElement>) => {
      const file = event.target.files?.[0] ?? null;
      setTorrent(file);
      setResolveError("");
    },
    [],
  );

  const onTorrentDrop = useCallback((event: DragEvent<HTMLDivElement>) => {
    event.preventDefault();
    const file = event.dataTransfer?.files?.[0] ?? null;
    if (file) {
      setTorrent(file);
      setResolveError("");
    }
  }, []);

  const files = resolved?.files ?? [];
  const selectedCount = files.filter((file) =>
    selected.has(file.fileIndex),
  ).length;
  const videoFiles = files.filter((file) => isVideoFile(file.fileName));
  const otherFiles = files.filter((file) => !isVideoFile(file.fileName));
  const checkedIn = (group: typeof files) =>
    group.filter((file) => selected.has(file.fileIndex)).length;
  const videoChecked = checkedIn(videoFiles);
  const otherChecked = checkedIn(otherFiles);

  useEffect(() => {
    if (selectAllRef.current) {
      selectAllRef.current.indeterminate =
        files.length > 0 && selectedCount > 0 && selectedCount < files.length;
    }
    if (videoFilterRef.current) {
      videoFilterRef.current.indeterminate =
        videoFiles.length > 0 &&
        videoChecked > 0 &&
        videoChecked < videoFiles.length;
    }
    if (otherFilterRef.current) {
      otherFilterRef.current.indeterminate =
        otherFiles.length > 0 &&
        otherChecked > 0 &&
        otherChecked < otherFiles.length;
    }
  }, [
    files.length,
    selectedCount,
    videoFiles.length,
    videoChecked,
    otherFiles.length,
    otherChecked,
  ]);

  const toggleFile = useCallback((fileIndex: number) => {
    setSelected((prev) => {
      const next = new Set(prev);
      if (next.has(fileIndex)) next.delete(fileIndex);
      else next.add(fileIndex);
      return next;
    });
  }, []);

  const toggleSelectAll = useCallback(
    (checked: boolean) => {
      setSelected(
        checked ? new Set(files.map((file) => file.fileIndex)) : new Set(),
      );
    },
    [files],
  );

  const toggleGroup = useCallback((group: typeof files, checked: boolean) => {
    setSelected((prev) => {
      const next = new Set(prev);
      for (const file of group) {
        if (checked) next.add(file.fileIndex);
        else next.delete(file.fileIndex);
      }
      return next;
    });
  }, []);

  const showWrap =
    resolved !== null && (files.length === 0 || selectedCount === 1);
  const effectiveWrap = showWrap && wrapFolder;
  const requiresSelection = files.length > 0 && resolved?.hasSubfiles !== false;
  const needsSelection = requiresSelection && selectedCount === 0;

  const onSubmit = useCallback(async () => {
    if (!resolved) return;
    const prepared = prepareSubmission(resolved, {
      parentId,
      newName: title,
      selected,
      wrapFolder: effectiveWrap,
    });
    if (!prepared.ok) {
      setSubmitError(prepared.error);
      return;
    }
    const key = submissionKey(prepared.payload);
    if (submittingRef.current || inFlightRef.current.has(key)) return;
    submittingRef.current = true;
    inFlightRef.current.add(key);
    setSubmitting(true);
    setSubmitError("");
    const controller = new AbortController();
    submitAbortRef.current = controller;
    try {
      const reply = await submitCloudAdd(prepared.payload, controller.signal);
      if (controller.signal.aborted || !mountedRef.current) return;
      onSubmitted({
        reply,
        resource: resolved,
        newName: title.trim(),
        destinationPath: parentPath,
      });
    } catch (e) {
      if (!controller.signal.aborted && mountedRef.current) {
        setSubmitError(`提交失败: ${errorMessage(e)}`);
      }
    } finally {
      inFlightRef.current.delete(key);
      submittingRef.current = false;
      submitAbortRef.current = null;
      if (mountedRef.current) setSubmitting(false);
    }
  }, [
    effectiveWrap,
    onSubmitted,
    parentId,
    parentPath,
    resolved,
    selected,
    title,
  ]);

  const backToStep1 = useCallback(() => {
    if (submittingRef.current) return;
    setResolved(null);
    setSelected(new Set());
    setSubmitError("");
    setWrapFolder(false);
  }, []);

  const submitLabel = needsSelection ? "请至少勾选 1 项" : "立即添加";
  const titleInputStyle: CSSProperties = {
    fontWeight: 600,
    fontSize: "13.5px",
    border: `1px solid ${titleFocused ? "#ff6600" : "transparent"}`,
    background: titleFocused ? "var(--bg-subtle)" : "transparent",
    padding: "2px 6px",
    borderRadius: "5px",
    color: "var(--text)",
    width: "100%",
    whiteSpace: "nowrap",
    overflow: "hidden",
    textOverflow: "ellipsis",
    outline: "none",
    transition: "all 0.15s",
  };

  const header = (
    <div className="modal-header" style={HEADER_STYLE}>
      <div
        style={{
          ...FIELD_ROW,
          gap: "8px",
          fontWeight: 700,
          fontSize: "16px",
        }}
      >
        <svg
          width="22"
          height="22"
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          strokeWidth="2.2"
          strokeLinecap="round"
          strokeLinejoin="round"
          style={{ color: "#ff6600" }}
          aria-hidden="true"
        >
          <path d="M17.5 19H9a7 7 0 1 1 6.71-9h1.79a4.5 4.5 0 1 1 0 9Z" />
          <polyline points="12 13 12 9 10 11" />
        </svg>
        <span id="cloudAddModalTitle" role="heading" aria-level={2}>
          云添加任务解析
        </span>
      </div>
      <button
        type="button"
        className="close-btn"
        aria-label="关闭"
        onClick={close}
      >
        &times;
      </button>
    </div>
  );

  const renderFileIcon = (file: ResolvedFile, ext: string) => {
    if (isVideoFile(file.fileName)) {
      return (
        <span
          aria-hidden="true"
          style={{
            width: "22px",
            height: "22px",
            borderRadius: "5px",
            background: "#6366f1",
            color: "#fff",
            display: "inline-flex",
            alignItems: "center",
            justifyContent: "center",
            fontSize: "10px",
            flexShrink: 0,
          }}
        >
          ▶
        </span>
      );
    }
    if (LEGACY_TEXT_EXTS.includes(ext)) {
      return (
        <span
          aria-hidden="true"
          style={{
            width: "22px",
            height: "22px",
            borderRadius: "5px",
            background: "#93c5fd",
            color: "#1e3a8a",
            display: "inline-flex",
            alignItems: "center",
            justifyContent: "center",
            fontSize: "11px",
            flexShrink: 0,
          }}
        >
          ≡
        </span>
      );
    }
    return (
      <span
        aria-hidden="true"
        style={{
          width: "22px",
          height: "22px",
          borderRadius: "5px",
          background: "#e2e8f0",
          color: "#64748b",
          display: "inline-flex",
          alignItems: "center",
          justifyContent: "center",
          fontSize: "11px",
          flexShrink: 0,
        }}
      >
        ?
      </span>
    );
  };

  return (
    <>
      <Dialog
        header={header}
        labelledBy="cloudAddModalTitle"
        backdropId="cloudAddModal"
        onClose={close}
        modalStyle={MODAL_STYLE}
        raw
        hideCancel
      >
        <div
          id="cloudAddStep1"
          style={{ display: resolved ? "none" : "block" }}
        >
          <div className="subtabs" style={{ marginBottom: "16px", padding: 0 }}>
            <div className="subtabs-left" style={{ width: "100%" }}>
              <button
                type="button"
                className={
                  tab === "magnet" ? "subtab-btn active" : "subtab-btn"
                }
                id="tabMagnetBtn"
                aria-pressed={tab === "magnet"}
                onClick={() => {
                  setTab("magnet");
                  setResolveError("");
                }}
                style={{ flex: 1, textAlign: "center" }}
              >
                磁力 / HTTP 链接
              </button>
              <button
                type="button"
                className={
                  tab === "torrent" ? "subtab-btn active" : "subtab-btn"
                }
                id="tabTorrentBtn"
                aria-pressed={tab === "torrent"}
                onClick={() => {
                  setTab("torrent");
                  setResolveError("");
                }}
                style={{ flex: 1, textAlign: "center" }}
              >
                BT 种子文件 (.torrent)
              </button>
            </div>
          </div>

          <div
            id="magnetSection"
            style={{
              height: "180px",
              display: tab === "magnet" ? "flex" : "none",
              flexDirection: "column",
            }}
          >
            <p
              style={{
                fontSize: "13px",
                color: "var(--text-secondary)",
                marginBottom: "8px",
              }}
            >
              输入 magnet:?xt=urn:btih: 磁力链接或 HTTP 下载直链：
            </p>
            <textarea
              id="magnetInput"
              aria-label="磁力链接或下载网址"
              value={magnet}
              onChange={(event) => {
                setMagnet(event.target.value);
                setResolveError("");
              }}
              placeholder="magnet:?xt=urn:btih:... 或 http://... / https://..."
              style={{
                flex: 1,
                width: "100%",
                boxSizing: "border-box",
                resize: "none",
                padding: "12px",
                borderRadius: "10px",
                border: "1px solid var(--border)",
                background: "var(--bg-input)",
                color: "var(--text-main)",
                fontSize: "13px",
                lineHeight: 1.5,
                outline: "none",
              }}
            />
          </div>

          <div
            id="torrentSection"
            style={{
              height: "180px",
              display: tab === "torrent" ? "flex" : "none",
              flexDirection: "column",
            }}
          >
            <div
              className="dropzone"
              onClick={() => torrentInputRef.current?.click()}
              onDragOver={(event) => event.preventDefault()}
              onDrop={onTorrentDrop}
              style={{
                flex: 1,
                width: "100%",
                boxSizing: "border-box",
                border: "2px dashed var(--border)",
                borderRadius: "12px",
                background: "var(--bg-input)",
                display: "flex",
                flexDirection: "column",
                alignItems: "center",
                justifyContent: "center",
                gap: "8px",
                cursor: "pointer",
                transition: "all 0.2s",
              }}
            >
              <span style={{ fontSize: "32px" }} aria-hidden="true">
                📑
              </span>
              <p
                id="torrentFileName"
                style={{
                  fontSize: "13px",
                  color: "var(--text-main)",
                  fontWeight: 500,
                  margin: 0,
                }}
              >
                {torrent
                  ? `已选择: ${torrent.name} (${formatBytes(torrent.size)})`
                  : "点击选择或拖拽 .torrent 种子文件至此处"}
              </p>
              <span style={{ fontSize: "11.5px", color: "var(--text-muted)" }}>
                支持单个 BT 种子解析，快速提交至光鸭云端
              </span>
              <input
                ref={torrentInputRef}
                id="torrentFileInput"
                type="file"
                accept=".torrent"
                aria-label="选择 .torrent 种子文件"
                onChange={onTorrentChange}
                style={{ display: "none" }}
              />
            </div>
          </div>

          {resolveError && (
            <p
              role="alert"
              className="legacy-error"
              style={{ marginTop: "12px" }}
            >
              {resolveError}
            </p>
          )}

          <div
            className="modal-footer"
            style={{
              marginTop: "18px",
              display: "flex",
              justifyContent: "flex-end",
              gap: "10px",
            }}
          >
            <button type="button" className="btn-secondary" onClick={close}>
              取消
            </button>
            <button
              type="button"
              className="btn-primary"
              id="cloudAddNextBtn"
              disabled={resolving}
              onClick={onResolve}
            >
              {resolving ? "正在解析资源信息，请稍候..." : "下一步：解析任务 ➔"}
            </button>
          </div>
        </div>

        <div
          id="cloudAddStep2"
          style={{ display: resolved ? "block" : "none" }}
        >
          <div
            style={{
              border: "1px solid var(--border)",
              borderRadius: "12px",
              padding: "12px 14px",
              display: "flex",
              alignItems: "center",
              gap: "12px",
              marginBottom: "12px",
              background: "var(--bg-card)",
            }}
          >
            <div
              id="cloudAddTypeBadge"
              style={{
                width: "44px",
                height: "44px",
                borderRadius: "9px",
                background: resolved?.type === "url" ? "#3b82f6" : "#22c55e",
                color: "#fff",
                display: "flex",
                alignItems: "center",
                justifyContent: "center",
                fontWeight: 700,
                fontSize: "16px",
                flexShrink: 0,
                boxShadow: "0 2px 6px rgba(34, 197, 94, 0.25)",
              }}
            >
              {resolved?.type === "url" ? "URL" : "BT"}
            </div>
            <div style={{ flex: 1, minWidth: 0 }}>
              <div
                style={{
                  display: "flex",
                  alignItems: "center",
                  gap: "6px",
                  marginBottom: "4px",
                }}
              >
                <input
                  ref={titleInput}
                  type="text"
                  id="cloudAddTitleInput"
                  aria-label="任务名称"
                  title="点击可直接修改任务名称"
                  value={title}
                  onChange={(event) => setTitle(event.target.value)}
                  onFocus={() => setTitleFocused(true)}
                  onBlur={() => setTitleFocused(false)}
                  style={titleInputStyle}
                />
                <button
                  type="button"
                  onClick={() => {
                    titleInput.current?.focus();
                    titleInput.current?.select();
                  }}
                  aria-label="编辑任务名称"
                  title="编辑任务名称"
                  style={{
                    background: "none",
                    border: "none",
                    cursor: "pointer",
                    color: "var(--text-dim)",
                    padding: "2px",
                    fontSize: "14px",
                    fontWeight: 400,
                    lineHeight: "normal",
                    display: "block",
                    height: "auto",
                    borderRadius: 0,
                    flexShrink: 0,
                  }}
                >
                  ✏️
                </button>
              </div>
              <div
                style={{
                  fontSize: "12px",
                  color: "var(--text-muted)",
                  display: "flex",
                  gap: "16px",
                }}
              >
                <span id="cloudAddFileCountDisplay">
                  {resolved ? `共 ${files.length} 个文件` : null}
                </span>
                <span id="cloudAddTotalSizeDisplay">
                  {resolved
                    ? resolved.formattedTotalSize ||
                      formatBytes(resolved.totalSize)
                    : "0 B"}
                </span>
              </div>
            </div>
          </div>

          <div
            style={{
              display: "flex",
              justifyContent: "space-between",
              alignItems: "center",
              padding: "4px 2px 10px 2px",
              fontSize: "13px",
              color: "var(--text)",
            }}
          >
            <div style={{ display: "flex", alignItems: "center", gap: "8px" }}>
              <input
                ref={selectAllRef}
                type="checkbox"
                id="cloudAddSelectAllCb"
                checked={files.length > 0 && selectedCount === files.length}
                onChange={(event) => toggleSelectAll(event.target.checked)}
                style={{
                  width: "16px",
                  height: "16px",
                  accentColor: "#ff6600",
                  cursor: "pointer",
                }}
              />
              <label
                htmlFor="cloudAddSelectAllCb"
                style={{ cursor: "pointer", fontWeight: 500 }}
              >
                全选
              </label>
              <span
                id="cloudAddSelectedCountText"
                style={{
                  color: "var(--text-muted)",
                  fontSize: "12.5px",
                  marginLeft: "2px",
                }}
              >
                已选{selectedCount}项
              </span>
            </div>
            <div style={{ display: "flex", alignItems: "center", gap: "14px" }}>
              <label
                style={{
                  display: "flex",
                  alignItems: "center",
                  gap: "5px",
                  cursor: "pointer",
                  fontSize: "13px",
                }}
              >
                <input
                  ref={videoFilterRef}
                  type="checkbox"
                  id="filterVideoCb"
                  checked={
                    videoFiles.length > 0 && videoChecked === videoFiles.length
                  }
                  disabled={videoFiles.length === 0}
                  onChange={(event) =>
                    toggleGroup(videoFiles, event.target.checked)
                  }
                  style={{
                    width: "15px",
                    height: "15px",
                    accentColor: "#ff6600",
                    cursor: "pointer",
                  }}
                />
                <span>视频</span>
              </label>
              <label
                style={{
                  display: "flex",
                  alignItems: "center",
                  gap: "5px",
                  cursor: "pointer",
                  fontSize: "13px",
                }}
              >
                <input
                  ref={otherFilterRef}
                  type="checkbox"
                  id="filterOtherCb"
                  checked={
                    otherFiles.length > 0 && otherChecked === otherFiles.length
                  }
                  disabled={otherFiles.length === 0}
                  onChange={(event) =>
                    toggleGroup(otherFiles, event.target.checked)
                  }
                  style={{
                    width: "15px",
                    height: "15px",
                    accentColor: "#ff6600",
                    cursor: "pointer",
                  }}
                />
                <span>其他</span>
              </label>
            </div>
          </div>

          <div
            style={{
              border: "1px solid var(--border)",
              borderRadius: "10px",
              overflow: "hidden",
              background: "var(--bg-card)",
              marginBottom: "14px",
            }}
          >
            <div
              style={{
                display: "grid",
                gridTemplateColumns: "1fr 65px 85px",
                padding: "8px 12px",
                fontSize: "12px",
                color: "var(--text-dim)",
                background: "var(--bg-subtle)",
                borderBottom: "1px solid var(--border-subtle)",
              }}
            >
              <div>文件名</div>
              <div style={{ textAlign: "center" }}>格式</div>
              <div style={{ textAlign: "right" }}>大小</div>
            </div>
            <div
              id="cloudAddFileListContainer"
              style={{ maxHeight: "250px", overflowY: "auto" }}
            >
              {files.length === 0 ? (
                <div
                  style={{
                    padding: "28px 16px",
                    textAlign: "center",
                    color: "var(--text-muted)",
                    fontSize: "13px",
                  }}
                >
                  ⚠️ 该资源为单文件或未返回具体子文件列表，将直接整体下载。
                </div>
              ) : (
                files.map((file, idx) => {
                  const ext = legacyExt(file.fileName);
                  return (
                    <div
                      key={`${file.fileIndex}-${file.fileName}`}
                      className="cloud-file-row"
                      onClick={(event) => {
                        if ((event.target as HTMLElement).tagName !== "INPUT")
                          toggleFile(file.fileIndex);
                      }}
                      style={
                        idx === files.length - 1
                          ? { borderBottom: "none" }
                          : undefined
                      }
                    >
                      <div
                        style={{
                          display: "flex",
                          alignItems: "center",
                          gap: "8px",
                          minWidth: 0,
                          overflow: "hidden",
                        }}
                      >
                        <input
                          type="checkbox"
                          className="cloud-file-cb"
                          aria-label={`选择 ${file.fileName}`}
                          checked={selected.has(file.fileIndex)}
                          onChange={() => toggleFile(file.fileIndex)}
                          style={{
                            cursor: "pointer",
                            width: "16px",
                            height: "16px",
                            accentColor: "#ff6600",
                            flexShrink: 0,
                          }}
                        />
                        {renderFileIcon(file, ext)}
                        <span
                          style={{
                            whiteSpace: "nowrap",
                            overflow: "hidden",
                            textOverflow: "ellipsis",
                            color: "var(--text-main)",
                            fontSize: "13px",
                            minWidth: 0,
                          }}
                          title={file.fileName}
                        >
                          {file.fileName}
                        </span>
                      </div>
                      <div
                        style={{
                          textAlign: "center",
                          color: "var(--text-muted)",
                          fontSize: "12px",
                          fontFamily: "monospace",
                          whiteSpace: "nowrap",
                        }}
                      >
                        {ext || "-"}
                      </div>
                      <div
                        style={{
                          textAlign: "right",
                          color: "var(--text-muted)",
                          fontSize: "12.5px",
                          fontFamily: "monospace",
                          whiteSpace: "nowrap",
                        }}
                      >
                        {file.formattedSize || formatBytes(file.fileSize || 0)}
                      </div>
                    </div>
                  );
                })
              )}
            </div>
          </div>

          {submitError && (
            <p
              role="alert"
              className="legacy-error"
              style={{ marginBottom: "10px" }}
            >
              {submitError}
            </p>
          )}

          <div
            className="cloud-add-footer"
            style={{
              display: "flex",
              justifyContent: "space-between",
              alignItems: "center",
              gap: "10px",
              flexWrap: "wrap",
            }}
          >
            <div
              className="cloud-dest-pill"
              id="cloudAddTargetFolderBtn"
              role="button"
              tabIndex={0}
              title="点击更改保存到网盘的具体文件夹位置"
              onClick={() => setPickerOpen(true)}
              onKeyDown={(event) => {
                if (event.key === "Enter" || event.key === " ") {
                  event.preventDefault();
                  setPickerOpen(true);
                }
              }}
            >
              <span style={{ color: "var(--text-dim)", flexShrink: 0 }}>
                添加到:
              </span>{" "}
              <span
                id="cloudAddTargetFolderDisplay"
                style={{
                  fontWeight: 500,
                  color: "var(--text)",
                  flex: 1,
                  whiteSpace: "nowrap",
                  overflow: "hidden",
                  textOverflow: "ellipsis",
                }}
              >
                {parentPath}
              </span>{" "}
              <span style={{ color: "var(--text-dim)", flexShrink: 0 }}>
                剩余: <span id="cloudAddQuotaDisplay">{quota}</span>
              </span>{" "}
              <span style={{ fontSize: "15px", flexShrink: 0 }}>
                <FolderIcon />
              </span>
            </div>

            <div
              className="cloud-add-actions"
              style={{
                display: "flex",
                alignItems: "center",
                gap: "10px",
                marginLeft: "auto",
              }}
            >
              {showWrap && (
                <label
                  id="cloudAddWrapFolderOption"
                  title="勾选后将在目标目录下创建与任务同名的文件夹，并把选中的单个文件放进去"
                  style={{
                    display: "inline-flex",
                    alignItems: "center",
                    gap: "6px",
                    padding: "6px 10px",
                    border: "1px solid var(--border-subtle)",
                    borderRadius: "8px",
                    background: "var(--bg-input)",
                    cursor: "pointer",
                    fontSize: "12.5px",
                    color: "var(--text-main)",
                    userSelect: "none",
                  }}
                >
                  <input
                    type="checkbox"
                    id="cloudAddWrapFolderCb"
                    aria-label="同名文件夹"
                    checked={effectiveWrap}
                    onChange={(event) => setWrapFolder(event.target.checked)}
                    style={{
                      width: "16px",
                      height: "16px",
                      accentColor: "var(--brand)",
                      cursor: "pointer",
                    }}
                  />
                  <span>
                    <FolderIcon /> 同名文件夹
                  </span>
                </label>
              )}
              <button
                type="button"
                className="btn-secondary"
                disabled={submitting}
                onClick={backToStep1}
                style={{ padding: "9px 14px", fontSize: "13px" }}
              >
                ⬅️ 返回修改
              </button>
              <button
                type="button"
                className="btn-primary"
                id="confirmCloudAddBtn"
                disabled={submitting || needsSelection}
                onClick={() => void onSubmit()}
              >
                {submitting ? "正在提交离线任务..." : submitLabel}
              </button>
            </div>
          </div>
        </div>
      </Dialog>
      {pickerOpen && (
        <FolderPicker
          initialId={parentId}
          initialPath={parentPath}
          onClose={() => setPickerOpen(false)}
          onConfirm={(id, path) => {
            setParentId(id);
            setParentPath(path);
            setPickerOpen(false);
          }}
        />
      )}
    </>
  );
}

export default CloudAddDialog;
