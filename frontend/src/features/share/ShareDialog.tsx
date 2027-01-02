import { useEffect, useRef, useState } from "react";
import { Dialog, useNotify } from "../../shared/ui";
import { ApiError } from "../../api/transport";
import {
  FolderTreePicker,
  type FolderSelection,
} from "../files/FolderTreePicker";
import {
  createShare,
  describeShareError,
  loadShareItems,
  queryShareStatus,
  saveShare,
} from "./api";
import {
  buildCreateBody,
  buildListRequest,
  buildRefBody,
  buildSaveBody,
  mergeShareItems,
  shareInfoText,
  validateShareIds,
  type ShareCreateResult,
  type ShareItem,
} from "./model";

export interface ShareDialogProps {
  mode: "create" | "receive";
  selectedIds?: readonly string[];
  defaultTarget?: { id: string; path: string };
  onClose: () => void;
  /** Called with the destination folder ID after a restore task completes. */
  onSaved?: (targetId: string) => void;
}

export function ShareDialog({
  mode,
  selectedIds = [],
  defaultTarget,
  onClose,
  onSaved,
}: ShareDialogProps) {
  const notify = useNotify();
  const createMode = mode === "create";
  const idsRef = useRef<string[]>(Array.from(selectedIds, String));
  const [title, setTitle] = useState("");
  const [kind, setKind] = useState<"0" | "1" | "2">("1");
  const [custom, setCustom] = useState("");
  const [duration, setDuration] = useState("0");
  const [guest, setGuest] = useState(false);

  const [url, setUrl] = useState("");
  const [code, setCode] = useState("");
  const [keyword, setKeyword] = useState("");
  const [rows, setRows] = useState<ShareItem[]>([]);
  const rowsRef = useRef<ShareItem[]>([]);
  const [selected, setSelected] = useState<string[]>([]);
  const selectedRef = useRef<string[]>([]);
  const [page, setPage] = useState(0);
  const [hasMore, setHasMore] = useState(false);
  const [target, setTarget] = useState<{ id: string; path: string }>(() => ({
    id: defaultTarget?.id ?? "",
    path: defaultTarget?.path ?? "全部文件",
  }));
  const targetRef = useRef(target);
  const [result, setResult] = useState<ShareCreateResult | null>(null);
  const outputRef = useRef<HTMLTextAreaElement>(null);
  const [notice, setNotice] = useState(
    createMode
      ? "转存次数不限。生成链接不代表内容已可见。"
      : "查看根目录或搜索后勾选文件，最多 100 项。",
  );
  const [locked, setLocked] = useState(false);
  const lockedRef = useRef(false);
  const [busy, setBusy] = useState(false);
  const writingRef = useRef(false);
  const [polling, setPolling] = useState(false);
  const [taskId, setTaskId] = useState<string | null>(null);
  const taskIdRef = useRef<string | null>(null);
  const [pickerOpen, setPickerOpen] = useState(false);

  const aliveRef = useRef(true);
  const controllerRef = useRef<AbortController | null>(null);
  const timerRef = useRef<number | null>(null);
  const pollTokenRef = useRef(0);

  function updateRows(next: ShareItem[]) {
    rowsRef.current = next;
    setRows(next);
  }

  function updateSelected(next: string[]) {
    selectedRef.current = next;
    setSelected(next);
  }

  function lock() {
    lockedRef.current = true;
    setLocked(true);
  }

  function cancelPollTimer() {
    if (timerRef.current !== null) {
      window.clearTimeout(timerRef.current);
      timerRef.current = null;
    }
    pollTokenRef.current += 1;
  }

  useEffect(() => {
    aliveRef.current = true;
    return () => {
      aliveRef.current = false;
      controllerRef.current?.abort();
      controllerRef.current = null;
      cancelPollTimer();
    };
  }, []);

  useEffect(() => {
    if (result) outputRef.current?.focus();
  }, [result]);

  function resetList() {
    updateRows([]);
    updateSelected([]);
    setPage(0);
    setHasMore(false);
    setNotice("");
  }

  async function runRequest<T>(
    action: string,
    call: (signal: AbortSignal) => Promise<T>,
    onSuccess: (data: T) => void,
    options: { writing?: boolean } = {},
  ) {
    if (controllerRef.current) return;
    if (lockedRef.current && action !== "status") return;
    const active = new AbortController();
    controllerRef.current = active;
    const isWriting = options.writing === true;
    writingRef.current = isWriting;
    setBusy(true);
    setNotice(
      taskIdRef.current
        ? `正在查询转存任务 ${taskIdRef.current}…`
        : "正在处理…",
    );
    try {
      const data = await call(active.signal);
      if (!aliveRef.current || active.signal.aborted) return;
      onSuccess(data);
    } catch (cause) {
      if (!aliveRef.current || active.signal.aborted) return;
      const info = describeShareError(cause);
      if (info.code === "REMOTE_RESULT_UNKNOWN") lock();
      if (action === "status") setPolling(false);
      if (taskIdRef.current && info.code === "REMOTE_OPERATION_FAILED") {
        taskIdRef.current = null;
        setTaskId(null);
      }
      if (cause instanceof ApiError) {
        setNotice(
          info.message +
            (taskIdRef.current
              ? `（任务 ${taskIdRef.current}，请勿重复转存）`
              : ""),
        );
      } else if (isWriting) {
        lock();
        setNotice("提交结果未确认，请先核对，勿重复提交。");
      } else if (taskIdRef.current) {
        setNotice(`任务 ${taskIdRef.current} 暂时无法查询。`);
      } else {
        setNotice("读取失败，请重试。");
      }
    } finally {
      if (controllerRef.current === active) {
        controllerRef.current = null;
        writingRef.current = false;
        setBusy(false);
      }
    }
  }

  function schedulePoll(task: string) {
    cancelPollTimer();
    const token = pollTokenRef.current;
    setPolling(true);
    timerRef.current = window.setTimeout(() => {
      timerRef.current = null;
      if (
        !aliveRef.current ||
        token !== pollTokenRef.current ||
        taskIdRef.current !== task
      )
        return;
      void pollTask(task);
    }, 1000);
  }

  function pollTask(task: string) {
    if (!aliveRef.current || controllerRef.current) return;
    if (taskIdRef.current !== task) return;
    setPolling(true);
    void runRequest(
      "status",
      (signal) => queryShareStatus(task, signal),
      (data) => {
        if (data.state !== "COMPLETED") {
          schedulePoll(task);
          return;
        }
        taskIdRef.current = null;
        setTaskId(null);
        setPolling(false);
        const destination = targetRef.current;
        setNotice(`转存完成，已保存到：${destination.path}`);
        onSaved?.(destination.id);
      },
    );
  }

  function resumePoll() {
    const task = taskIdRef.current;
    if (!task || controllerRef.current) return;
    cancelPollTimer();
    void pollTask(task);
  }

  function create() {
    if (!aliveRef.current) return;
    const built = buildCreateBody(idsRef.current, {
      title,
      shareType: Number(kind) as 0 | 1 | 2,
      code: custom,
      validitySeconds: duration,
      guestDownload: guest,
    });
    if (built.error || !built.body) {
      setNotice(built.error ?? "请检查分享参数");
      return;
    }
    const body = built.body;
    void runRequest(
      "create",
      (signal) => createShare(body, signal),
      (data) => {
        lock();
        setResult(data);
        setNotice(
          "分享链接已创建，内容需经分享审核，审核通过前文件可能暂不可见。请妥善保管分享信息。",
        );
      },
      { writing: true },
    );
  }

  async function copyResult() {
    if (!result) return;
    const text = shareInfoText(result);
    try {
      if (!navigator.clipboard?.writeText)
        throw new Error("clipboard unavailable");
      await navigator.clipboard.writeText(text);
      setNotice("已复制分享信息。");
    } catch {
      const output = outputRef.current;
      if (output) {
        output.focus();
        output.select();
      }
      setNotice("已选中，请手动复制。");
    }
  }

  function list(more: boolean) {
    if (controllerRef.current || lockedRef.current) return;
    if (more && rowsRef.current.length === 0) return;
    const refBuilt = buildRefBody(url, code);
    if (refBuilt.error || !refBuilt.ref) {
      setNotice(refBuilt.error ?? "请粘贴光鸭分享链接。");
      return;
    }
    const keywordTrim = keyword.trim();
    const pageToUse = more ? page : 0;
    if (!more) resetList();
    const request = buildListRequest(refBuilt.ref, keyword, pageToUse);
    if (request.error) {
      setNotice(request.error);
      return;
    }
    const beforeCount = more ? rowsRef.current.length : 0;
    void runRequest(
      request.action,
      (signal) => loadShareItems(request.action, request.body, signal),
      (data) => {
        const previous = more ? rowsRef.current : [];
        const merged = mergeShareItems(previous, data.items);
        updateRows(merged);
        setPage(data.page + 1);
        const progressed = merged.length > beforeCount;
        setHasMore(Boolean(keywordTrim && data.hasMore && progressed));
        setNotice(
          merged.length
            ? `已显示 ${merged.length} 项，请勾选要转存的内容。`
            : "暂未找到可见内容，可换关键词或稍后重试。",
        );
      },
    );
  }

  function toggleItem(id: string, checked: boolean) {
    const current = selectedRef.current;
    if (checked) {
      if (current.includes(id)) return;
      if (current.length >= 100) {
        setNotice("一次最多转存 100 项。");
        return;
      }
      updateSelected([...current, id]);
    } else {
      updateSelected(current.filter((value) => value !== id));
    }
  }

  function selectAll() {
    const current = selectedRef.current;
    const clear =
      current.length === rowsRef.current.length || current.length === 100;
    if (clear) {
      updateSelected([]);
      return;
    }
    const next = rowsRef.current.slice(0, 100).map((item) => item.id);
    updateSelected(next);
    if (rowsRef.current.length > 100)
      setNotice("已选择前 100 项，请确认勾选范围。");
  }

  function save() {
    if (!aliveRef.current) return;
    const current = selectedRef.current;
    if (current.length === 0 || lockedRef.current || controllerRef.current)
      return;
    const refBuilt = buildRefBody(url, code);
    if (refBuilt.error || !refBuilt.ref) {
      setNotice(refBuilt.error ?? "请粘贴光鸭分享链接。");
      return;
    }
    const saveBuilt = buildSaveBody(
      refBuilt.ref,
      current,
      targetRef.current.id,
    );
    if (saveBuilt.error || !saveBuilt.body) {
      setNotice(saveBuilt.error ?? "转存参数无效");
      return;
    }
    const body = saveBuilt.body;
    void runRequest(
      "save",
      (signal) => saveShare(body, signal),
      (data) => {
        taskIdRef.current = data.taskId;
        setTaskId(data.taskId);
        lock();
        setNotice(`云端正在转存（任务 ${data.taskId}）。关闭仅停止本地查询。`);
        schedulePoll(data.taskId);
      },
      { writing: true },
    );
  }

  function close() {
    if (taskIdRef.current || writingRef.current)
      notify("已停止本地等待，云端可能继续执行。请先核对结果，勿重复提交。");
    controllerRef.current?.abort();
    controllerRef.current = null;
    cancelPollTimer();
    taskIdRef.current = null;
    lockedRef.current = false;
    writingRef.current = false;
    onClose();
  }

  if (createMode) {
    const invalidIds = validateShareIds(idsRef.current);
    if (invalidIds && !result) {
      return (
        <Dialog title="创建分享" onClose={onClose}>
          <p role="alert">{invalidIds}</p>
        </Dialog>
      );
    }
  }

  const disabled = locked || busy;
  const keywordTrim = keyword.trim();
  const showResume = Boolean(taskId) && !polling && !busy;
  const heading = createMode
    ? `创建分享（${idsRef.current.length} 项）`
    : "转存分享";

  // Legacy `.modal-header` markup (`assets/web/index.html` shareTemplate).
  const header = (
    <div className="modal-header">
      <div
        className="modal-title"
        id="shareHeading"
        role="heading"
        aria-level={2}
      >
        {heading}
      </div>
      <button
        type="button"
        className="close-btn"
        aria-label="关闭分享窗口"
        onClick={close}
      >
        &times;
      </button>
    </div>
  );

  return (
    <>
      <Dialog
        header={header}
        labelledBy="shareHeading"
        backdropId="shareModal"
        onClose={close}
        footer={
          <button type="button" className="btn-secondary" onClick={close}>
            关闭
          </button>
        }
      >
        {!(createMode && result) && (
          <fieldset id="shareInputs" disabled={disabled}>
            <div className="share-fields" id="shareCreate" hidden={!createMode}>
              <label>
                分享标题
                <input
                  id="shareTitle"
                  aria-label="分享标题"
                  className="form-input"
                  type="text"
                  maxLength={255}
                  autoComplete="off"
                  placeholder="留空使用首个文件名自动生成"
                  value={title}
                  onChange={(event) => setTitle(event.target.value)}
                />
              </label>
              <div className="share-row">
                <label>
                  提取方式
                  <select
                    id="shareKind"
                    aria-label="提取方式"
                    className="form-input"
                    value={kind}
                    onChange={(event) => {
                      const next = event.target.value as "0" | "1" | "2";
                      setKind(next);
                      if (next !== "2") setCustom("");
                    }}
                  >
                    <option value="1">随机提取码</option>
                    <option value="0">无需提取码</option>
                    <option value="2">自定义提取码</option>
                  </select>
                </label>
                {kind === "2" && (
                  <label id="shareCustomLabel">
                    4 位字母或数字
                    <input
                      id="shareCustom"
                      aria-label="自定义提取码"
                      className="form-input"
                      type="text"
                      maxLength={4}
                      autoComplete="off"
                      value={custom}
                      onChange={(event) => setCustom(event.target.value)}
                    />
                  </label>
                )}
              </div>
              <label>
                有效期（秒，0 为永久）
                <input
                  id="shareDuration"
                  aria-label="有效期（秒，0 为永久）"
                  className="form-input"
                  type="number"
                  min={0}
                  max={31536000}
                  step={1}
                  value={duration}
                  onChange={(event) => setDuration(event.target.value)}
                />
              </label>
              <label>
                <input
                  id="shareGuest"
                  type="checkbox"
                  checked={guest}
                  onChange={(event) => setGuest(event.target.checked)}
                />
                允许免登录下载（默认使用普通流量）
              </label>
              <button
                type="button"
                className="btn-primary"
                disabled={disabled}
                onClick={create}
              >
                生成分享链接
              </button>
            </div>

            <div className="share-fields" id="shareReceive" hidden={createMode}>
              <label>
                光鸭分享链接
                <input
                  id="shareUrlInput"
                  aria-label="光鸭分享链接"
                  className="form-input"
                  type="text"
                  autoComplete="off"
                  spellCheck={false}
                  maxLength={2048}
                  placeholder="粘贴 HTTPS 分享链接"
                  value={url}
                  onChange={(event) => {
                    setUrl(event.target.value);
                    resetList();
                  }}
                />
              </label>
              <label>
                提取码（可选）
                <input
                  id="shareCodeInput"
                  aria-label="提取码（可选）"
                  className="form-input"
                  type="text"
                  maxLength={64}
                  autoComplete="off"
                  value={code}
                  onChange={(event) => {
                    setCode(event.target.value);
                    resetList();
                  }}
                />
              </label>
              <div className="share-row">
                <label>
                  分享内搜索
                  <input
                    id="shareKeyword"
                    aria-label="分享内搜索"
                    className="form-input"
                    type="text"
                    maxLength={512}
                    autoComplete="off"
                    placeholder="留空查看根目录"
                    value={keyword}
                    onChange={(event) => {
                      setKeyword(event.target.value);
                      resetList();
                    }}
                    onKeyDown={(event) => {
                      if (
                        event.key === "Enter" &&
                        !event.nativeEvent.isComposing
                      ) {
                        event.preventDefault();
                        list(false);
                      }
                    }}
                  />
                </label>
                <button
                  type="button"
                  className="btn-secondary"
                  disabled={disabled}
                  onClick={() => list(false)}
                >
                  查看 / 搜索
                </button>
              </div>
              <div id="shareItems" role="group" aria-label="分享内容">
                {rows.map((item) => (
                  <label key={item.id}>
                    <input
                      type="checkbox"
                      checked={selected.includes(item.id)}
                      onChange={(event) =>
                        toggleItem(item.id, event.target.checked)
                      }
                    />
                    {(item.isDir ? "文件夹 · " : "") + (item.name || item.id)}
                  </label>
                ))}
              </div>
              <div className="share-row">
                <button
                  type="button"
                  id="shareAll"
                  className="btn-secondary btn-sm"
                  hidden={rows.length === 0}
                  disabled={disabled}
                  onClick={selectAll}
                >
                  全选 / 取消全选
                </button>
                <button
                  type="button"
                  id="shareMore"
                  className="btn-secondary btn-sm"
                  hidden={!(keywordTrim && hasMore)}
                  disabled={disabled}
                  onClick={() => list(true)}
                >
                  加载更多
                </button>
              </div>
              <button
                type="button"
                id="shareDestination"
                className="btn-secondary"
                disabled={disabled}
                onClick={() => setPickerOpen(true)}
              >
                转存到：{target.path}（更改）
              </button>
              <button
                type="button"
                id="shareSave"
                className="btn-primary"
                disabled={disabled || selected.length === 0}
                onClick={save}
              >
                转存所选（{selected.length}/100）
              </button>
            </div>
          </fieldset>
        )}

        {result && (
          <div id="shareResult" className="share-fields">
            <label>
              分享信息
              <textarea
                ref={outputRef}
                id="shareOutput"
                aria-label="分享信息"
                className="form-input"
                readOnly
                rows={4}
                autoComplete="off"
                value={shareInfoText(result)}
              />
            </label>
            <button
              type="button"
              className="btn-secondary"
              onClick={() => void copyResult()}
            >
              复制分享信息
            </button>
          </div>
        )}

        <div id="shareNotice" role="status" aria-live="polite">
          {notice}
        </div>
        <button
          type="button"
          id="shareResume"
          className="btn-secondary"
          hidden={!showResume}
          onClick={resumePoll}
        >
          继续查询原任务
        </button>
      </Dialog>
      {pickerOpen && (
        <FolderTreePicker
          title="选择转存目录"
          initialId={targetRef.current.id}
          initialPath={targetRef.current.path}
          onClose={() => setPickerOpen(false)}
          onSelect={(selection: FolderSelection) => {
            targetRef.current = { id: selection.id, path: selection.path };
            setTarget(targetRef.current);
            setPickerOpen(false);
          }}
        />
      )}
    </>
  );
}
