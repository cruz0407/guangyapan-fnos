import {
  useCallback,
  useEffect,
  useRef,
  useState,
  type ChangeEvent,
  type DragEvent,
} from "react";
import { Dialog } from "../../shared/ui";
import {
  cleanCloudAddError,
  errorMessage,
  fileExtension,
  formatBytes,
  isVideoFile,
  pickDefaultDestination,
  prepareSubmission,
  quotaTextFromUser,
  submissionKey,
  validateTorrentFile,
  type ResolvedResource,
  type SubmitReply,
} from "./model";
import {
  loadCloudFolders,
  readCloudQuota,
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
  const [wrapFolder, setWrapFolder] = useState(false);
  const [submitting, setSubmitting] = useState(false);
  const [submitError, setSubmitError] = useState("");
  const [parentId, setParentId] = useState(initialDestination?.id ?? "");
  const [parentPath, setParentPath] = useState(
    initialDestination?.path || "全部文件",
  );
  const [quota, setQuota] = useState("--");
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
      try {
        const user = await readCloudQuota(controller.signal);
        if (!controller.signal.aborted && mountedRef.current)
          setQuota(quotaTextFromUser(user));
      } catch {
        /* quota unavailable keeps "--" */
      }
      if (!initialDestination) {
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

  const onTorrentDrop = useCallback((event: DragEvent<HTMLLabelElement>) => {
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
  return (
    <Dialog
      title="云添加任务解析"
      onClose={close}
      width="620px"
      action={
        resolved ? (
          <button
            type="button"
            className="btn-primary"
            disabled={submitting || needsSelection}
            onClick={() => void onSubmit()}
          >
            {submitting ? "正在提交离线任务..." : submitLabel}
          </button>
        ) : (
          <button
            type="button"
            className="btn-primary"
            disabled={resolving}
            onClick={onResolve}
          >
            {resolving ? "正在解析资源信息，请稍候..." : "下一步：解析任务 ➔"}
          </button>
        )
      }
    >
      <div>
        {!resolved && (
          <>
            <fieldset className="legacy-tabs" aria-label="添加方式">
              <button
                type="button"
                aria-pressed={tab === "magnet"}
                onClick={() => {
                  setTab("magnet");
                  setResolveError("");
                }}
              >
                磁力 / HTTP 链接
              </button>
              <button
                type="button"
                aria-pressed={tab === "torrent"}
                onClick={() => {
                  setTab("torrent");
                  setResolveError("");
                }}
              >
                BT 种子文件 (.torrent)
              </button>
            </fieldset>

            {tab === "magnet" ? (
              <label className="legacy-field">
                <span>
                  输入 magnet:?xt=urn:btih: 磁力链接或 HTTP 下载直链：
                </span>
                <textarea
                  aria-label="磁力链接或下载网址"
                  rows={4}
                  placeholder="magnet:?xt=urn:btih:... 或 http://... / https://..."
                  value={magnet}
                  onChange={(event) => {
                    setMagnet(event.target.value);
                    setResolveError("");
                  }}
                />
              </label>
            ) : (
              <label
                className="dropzone"
                onDragOver={(event) => event.preventDefault()}
                onDrop={onTorrentDrop}
              >
                <span aria-hidden="true">📑</span>
                <span>
                  {torrent
                    ? `已选择: ${torrent.name} (${formatBytes(torrent.size)})`
                    : "点击选择或拖拽 .torrent 种子文件至此处"}
                </span>
                <span className="legacy-hint">
                  支持单个 BT 种子解析，快速提交至光鸭云端
                </span>
                <input
                  ref={torrentInputRef}
                  className="sr-only"
                  type="file"
                  accept=".torrent"
                  aria-label="选择 .torrent 种子文件"
                  onChange={onTorrentChange}
                />
              </label>
            )}

            {resolveError && (
              <p role="alert" className="legacy-error">
                {resolveError}
              </p>
            )}
          </>
        )}

        {resolved && (
          <>
            <div className="legacy-item-header">
              <span
                className="legacy-badge"
                title={resolved.type === "bt" ? "BT 资源" : "URL 资源"}
              >
                {resolved.type === "bt" ? "BT" : "URL"}
              </span>
              <div className="legacy-info-block">
                <label className="legacy-field">
                  <span className="sr-only">任务名称</span>
                  <input
                    ref={titleInput}
                    className="form-input"
                    title="点击可直接修改任务名称"
                    aria-label="任务名称"
                    value={title}
                    onChange={(event) => setTitle(event.target.value)}
                  />
                </label>
                <button
                  className="btn-secondary btn-sm"
                  type="button"
                  onClick={() => {
                    titleInput.current?.focus();
                    titleInput.current?.select();
                  }}
                >
                  编辑任务名称
                </button>
                <div className="legacy-meta">
                  <span>共 {files.length} 个文件</span>
                  <span>
                    {resolved.formattedTotalSize ||
                      formatBytes(resolved.totalSize)}
                  </span>
                </div>
              </div>
            </div>

            <div className="legacy-row">
              <label className="legacy-row">
                <input
                  ref={selectAllRef}
                  type="checkbox"
                  checked={files.length > 0 && selectedCount === files.length}
                  disabled={files.length === 0}
                  onChange={(event) => toggleSelectAll(event.target.checked)}
                />
                <span>全选</span>
              </label>
              <span className="legacy-meta">已选{selectedCount}项</span>
              <div className="legacy-row">
                <label className="legacy-row">
                  <input
                    ref={videoFilterRef}
                    type="checkbox"
                    checked={
                      videoFiles.length > 0 &&
                      videoChecked === videoFiles.length
                    }
                    disabled={videoFiles.length === 0}
                    onChange={(event) =>
                      toggleGroup(videoFiles, event.target.checked)
                    }
                  />
                  <span>视频</span>
                </label>
                <label className="legacy-row">
                  <input
                    ref={otherFilterRef}
                    type="checkbox"
                    checked={
                      otherFiles.length > 0 &&
                      otherChecked === otherFiles.length
                    }
                    disabled={otherFiles.length === 0}
                    onChange={(event) =>
                      toggleGroup(otherFiles, event.target.checked)
                    }
                  />
                  <span>其他</span>
                </label>
              </div>
            </div>

            <div>
              <div className="legacy-meta" aria-hidden="true">
                <span>文件名</span>
                <span>格式</span>
                <span>大小</span>
              </div>
              <div className="cloud-resolved-files">
                {files.length === 0 ? (
                  <p className="legacy-empty">
                    该资源为单文件或未返回具体子文件列表，将直接整体下载。
                  </p>
                ) : (
                  <ul className="legacy-list">
                    {files.map((file) => (
                      <li
                        key={`${file.fileIndex}-${file.fileName}`}
                        className="legacy-row"
                      >
                        <label>
                          <input
                            type="checkbox"
                            aria-label={`选择 ${file.fileName}`}
                            checked={selected.has(file.fileIndex)}
                            onChange={() => toggleFile(file.fileIndex)}
                          />
                          <span className="legacy-badge" aria-hidden="true">
                            {isVideoFile(file.fileName) ? "▶" : "≡"}
                          </span>
                          <span
                            className="legacy-item-title"
                            title={file.fileName}
                          >
                            {file.fileName}
                          </span>
                        </label>
                        <span className="legacy-meta">
                          {fileExtension(file.fileName) || "-"}
                        </span>
                        <span className="legacy-meta">
                          {file.formattedSize}
                        </span>
                      </li>
                    ))}
                  </ul>
                )}
              </div>
            </div>

            {submitError && (
              <p role="alert" className="legacy-error">
                {submitError}
              </p>
            )}

            <div className="legacy-row">
              <button
                type="button"
                className="btn-secondary btn-sm"
                title="点击更改保存到网盘的具体文件夹位置"
                onClick={() => setPickerOpen(true)}
              >
                添加到: {parentPath} · 剩余: {quota}
              </button>
              <div className="legacy-row">
                {showWrap && (
                  <label className="legacy-row">
                    <input
                      type="checkbox"
                      checked={effectiveWrap}
                      onChange={(event) => setWrapFolder(event.target.checked)}
                    />
                    <span>同名文件夹</span>
                  </label>
                )}
                <button
                  type="button"
                  disabled={submitting}
                  onClick={backToStep1}
                >
                  返回修改
                </button>
              </div>
            </div>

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
        )}
      </div>
    </Dialog>
  );
}

export default CloudAddDialog;
