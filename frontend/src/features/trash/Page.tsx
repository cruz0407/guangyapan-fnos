import { useEffect, useMemo, useRef, useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { ConfirmDialog } from "../files/ConfirmDialog";
import { FileIcon, FolderIcon } from "../files/icons";
import { formatBytes, formatDate } from "../files/model";
import { useNotify } from "../../shared/ui";
import { clearTrash, deleteTrashForever, listTrash, restoreTrash } from "./api";
import {
  filterTrash,
  leftDaysText,
  removeTrashItems,
  type TrashItem,
  type TrashList,
} from "./model";

const TRASH_KEY = ["trash", "list"] as const;

type ConfirmState =
  | { kind: "restore"; ids: string[] }
  | { kind: "delete"; ids: string[]; name?: string }
  | { kind: "clear" };

interface Snapshot {
  list: TrashItem[];
  total: number;
  selected: string[];
}

function errorText(error: unknown): string {
  return error instanceof Error && error.message ? error.message : "未知错误";
}

export default function TrashPage() {
  const notify = useNotify();
  const queryClient = useQueryClient();
  const query = useQuery({
    queryKey: TRASH_KEY,
    queryFn: ({ signal }) => listTrash(signal),
    staleTime: 0,
  });
  const items = query.data?.list ?? [];
  const [selected, setSelected] = useState<string[]>([]);
  const selectedRef = useRef<string[]>([]);
  const [search, setSearch] = useState("");
  const [busy, setBusy] = useState(false);
  const [actionError, setActionError] = useState("");
  const [confirm, setConfirm] = useState<ConfirmState | null>(null);
  const abortRef = useRef<AbortController | null>(null);
  const aliveRef = useRef(true);
  const selectAllRef = useRef<HTMLInputElement>(null);

  function updateSelected(next: string[]) {
    selectedRef.current = next;
    setSelected(next);
  }

  useEffect(() => {
    aliveRef.current = true;
    return () => {
      aliveRef.current = false;
      abortRef.current?.abort();
      abortRef.current = null;
    };
  }, []);

  // Drop IDs that are no longer present after a load/refresh.
  useEffect(() => {
    const existing = new Set(items.map((item) => item.fileId));
    const filtered = selectedRef.current.filter((id) => existing.has(id));
    if (filtered.length !== selectedRef.current.length)
      updateSelected(filtered);
  }, [items]);

  const filtered = useMemo(() => filterTrash(items, search), [items, search]);

  useEffect(() => {
    const box = selectAllRef.current;
    if (!box) return;
    const pageIds = filtered.map((item) => item.fileId);
    const selectedSet = new Set(selected);
    const allSelected =
      pageIds.length > 0 && pageIds.every((id) => selectedSet.has(id));
    const someSelected = pageIds.some((id) => selectedSet.has(id));
    box.checked = allSelected;
    box.indeterminate = !allSelected && someSelected;
  }, [filtered, selected]);

  function snapshot(): Snapshot | null {
    const data = queryClient.getQueryData<TrashList>(TRASH_KEY);
    if (!data) return null;
    return {
      list: data.list,
      total: data.total,
      selected: selectedRef.current.slice(),
    };
  }

  function restoreSnapshot(snap: Snapshot) {
    queryClient.setQueryData<TrashList>(TRASH_KEY, {
      list: snap.list,
      total: snap.total,
    });
    updateSelected(snap.selected);
  }

  function removeOptimistically(ids: readonly string[]): Snapshot | null {
    const snap = snapshot();
    const data = queryClient.getQueryData<TrashList>(TRASH_KEY);
    if (!snap || !data) return null;
    const removed = new Set(ids);
    queryClient.setQueryData<TrashList>(TRASH_KEY, {
      list: removeTrashItems(data.list, ids),
      total: data.total,
    });
    updateSelected(selectedRef.current.filter((id) => !removed.has(id)));
    return snap;
  }

  async function runAction(
    kind: "restore" | "delete" | "clear",
    ids: readonly string[],
    successMessage: string,
    failureLabel: string,
  ) {
    if (busy) return;
    setConfirm(null);
    setActionError("");
    const snap = removeOptimistically(ids);
    if (!snap) return;
    setBusy(true);
    const controller = new AbortController();
    abortRef.current = controller;
    try {
      if (kind === "restore") await restoreTrash(ids, controller.signal);
      else if (kind === "delete")
        await deleteTrashForever(ids, controller.signal);
      else await clearTrash(controller.signal);
      if (!aliveRef.current || controller.signal.aborted) return;
      notify(successMessage);
    } catch (cause) {
      if (!aliveRef.current || controller.signal.aborted) return;
      restoreSnapshot(snap);
      const message = errorText(cause);
      setActionError(`${failureLabel}：${message}`);
      notify(`${failureLabel}：${message}`);
    } finally {
      if (abortRef.current === controller) {
        abortRef.current = null;
        setBusy(false);
      }
    }
  }

  function toggleOne(id: string, checked: boolean) {
    if (checked) {
      if (!selectedRef.current.includes(id))
        updateSelected([...selectedRef.current, id]);
    } else {
      updateSelected(selectedRef.current.filter((value) => value !== id));
    }
  }

  function toggleAll(checked: boolean) {
    const pageIds = filtered.map((item) => item.fileId);
    if (checked) {
      const next = selectedRef.current.slice();
      for (const id of pageIds) {
        if (!next.includes(id)) next.push(id);
      }
      updateSelected(next);
    } else {
      const pageSet = new Set(pageIds);
      updateSelected(selectedRef.current.filter((id) => !pageSet.has(id)));
    }
  }

  function requestBatchRestore() {
    const ids = selectedRef.current.slice();
    if (ids.length === 0) return;
    setConfirm({ kind: "restore", ids });
  }

  function requestBatchDelete() {
    const ids = selectedRef.current.slice();
    if (ids.length === 0) return;
    setConfirm({ kind: "delete", ids });
  }

  function requestDeleteOne(item: TrashItem) {
    setConfirm({ kind: "delete", ids: [item.fileId], name: item.fileName });
  }

  function requestClear() {
    if (items.length === 0) {
      notify("回收站当前已为空，无需清空");
      return;
    }
    setConfirm({ kind: "clear" });
  }

  function confirmAction() {
    const current = confirm;
    if (!current) return;
    if (current.kind === "restore") {
      const count = current.ids.length;
      void runAction(
        "restore",
        current.ids,
        count === 1 ? "已成功还原" : `已成功还原 ${count} 个项目`,
        count === 1 ? "还原失败" : "批量还原失败",
      );
    } else if (current.kind === "delete") {
      const count = current.ids.length;
      const singleName = current.name;
      const success =
        count === 1
          ? `已彻底删除${singleName ? `: ${singleName}` : ""}`
          : `已彻底永久删除 ${count} 个项目`;
      void runAction("delete", current.ids, success, "彻底删除失败");
    } else {
      void runAction(
        "clear",
        items.map((item) => item.fileId),
        "已清空云端回收站！",
        "清空回收站失败",
      );
    }
  }

  function restoreSingle(item: TrashItem) {
    void runAction(
      "restore",
      [item.fileId],
      `已成功还原: ${item.fileName}`,
      "还原失败",
    );
  }

  const queryError = query.error ? errorText(query.error) : "";
  const loading = query.isPending && !query.data;
  const refreshing = query.isFetching && !query.isPending;
  const selectedSet = new Set(selected);

  const totalInfo = queryError && !query.data
    ? "回收站加载失败"
    : `共 ${items.length} 项 (总共 ${items.length} 项)`;

  return (
    <div className="official-card">
      <h1 className="sr-only">回收站</h1>
      <div className="trash-toolbar" role="group" aria-label="回收站操作">
        <div className="trash-tools">
          <div className="trash-actions">
            <button
              type="button"
              id="trashBatchRestoreBtn"
              disabled={selected.length === 0 || busy}
              title="将勾选的文件或文件夹还原恢复至原网盘目录"
              onClick={requestBatchRestore}
            >
              <svg
                className="tx-icon"
                aria-hidden="true"
                viewBox="0 0 24 24"
              >
                <path d="M9 4 4 9l5 5M4 9h10a6 6 0 0 1 0 12h-3" />
              </svg>
              还原选中项{" "}
              <span id="trashSelectedRestoreCount">{selected.length}</span>
            </button>
            <button
              type="button"
              className="trash-danger"
              id="trashBatchDeleteBtn"
              disabled={selected.length === 0 || busy}
              title="彻底删除勾选的项目，无法撤销"
              onClick={requestBatchDelete}
            >
              <svg
                className="tx-icon"
                aria-hidden="true"
                viewBox="0 0 24 24"
              >
                <path d="M3 6h18M9 6V3h6v3M6 6l1 15h10l1-15m-8 4v7m4-7v7" />
              </svg>
              彻底删除{" "}
              <span id="trashSelectedDeleteCount">{selected.length}</span>
            </button>
            <button
              type="button"
              className="trash-danger trash-clear"
              disabled={busy}
              title="一键清空回收站内的所有文件与文件夹"
              onClick={requestClear}
            >
              清空回收站
            </button>
          </div>
          <div className="trash-query">
            <input
              type="search"
              id="trashSearchInput"
              aria-label="搜索回收站文件"
              placeholder="搜索回收站文件"
              value={search}
              onChange={(event) => setSearch(event.target.value)}
            />
            <button
              type="button"
              title="刷新回收站列表"
              disabled={refreshing || busy}
              onClick={() => {
                void query.refetch().then((result) => {
                  if (!aliveRef.current) return;
                  if (result.error) {
                    setActionError(
                      `加载回收站失败：${errorText(result.error)}`,
                    );
                  } else {
                    notify("回收站已刷新");
                  }
                });
              }}
            >
              <svg
                className="tx-icon"
                aria-hidden="true"
                viewBox="0 0 24 24"
              >
                <path d="M4 11a8 8 0 1 1 2 7M4 5v6h6" />
              </svg>
              刷新
            </button>
          </div>
        </div>
        <p>文件保留约 100 天后自动清理</p>
      </div>

      {actionError && (
        <div
          role="alert"
          style={{
            margin: "8px 14px 0",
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

      <div
        className="file-table-wrap"
        id="trashTableWrap"
        style={{
          flex: 1,
          overflowY: "auto",
          display: items.length === 0 && !loading && !queryError ? "none" : undefined,
        }}
      >
        <table className="file-table">
          <thead>
            <tr>
              <th style={{ width: 44, textAlign: "center" }}>
                <label>
                  <input
                    ref={selectAllRef}
                    type="checkbox"
                    id="selectAllTrashCheck"
                    aria-label="全选当前回收站列表"
                    style={{
                      cursor: "pointer",
                      width: 16,
                      height: 16,
                      accentColor: "var(--brand)",
                    }}
                    checked={
                      filtered.length > 0 &&
                      filtered.every((item) => selectedSet.has(item.fileId))
                    }
                    onChange={(event) => toggleAll(event.target.checked)}
                  />
                </label>
              </th>
              <th>文件名</th>
              <th style={{ width: 130 }}>大小</th>
              <th style={{ width: 170 }}>删除时间</th>
              <th style={{ width: 130 }}>剩余保留</th>
              <th
                style={{ width: 180, textAlign: "right", paddingRight: 20 }}
              >
                操作
              </th>
            </tr>
          </thead>
          <tbody id="trashTableBody">
            {loading && (
              <tr>
                <td
                  colSpan={6}
                  style={{
                    textAlign: "center",
                    color: "var(--text-muted)",
                    padding: 50,
                  }}
                  role="status"
                >
                  正在加载回收站文件...
                </td>
              </tr>
            )}
            {queryError && !query.data && !loading && (
              <tr>
                <td colSpan={6} style={{ textAlign: "center", padding: 40 }}>
                  <div role="alert">
                    <div
                      style={{
                        color: "#ef4444",
                        fontWeight: 600,
                        marginBottom: 10,
                      }}
                    >
                      加载回收站失败
                    </div>
                    <div
                      style={{
                        color: "var(--text-muted)",
                        fontSize: 12,
                        marginBottom: 12,
                      }}
                    >
                      {queryError}
                    </div>
                    <button
                      type="button"
                      className="btn-secondary btn-sm"
                      onClick={() => void query.refetch()}
                    >
                      重试
                    </button>
                  </div>
                </td>
              </tr>
            )}
            {!loading && !(queryError && !query.data) && filtered.length === 0 && (
              <tr>
                <td colSpan={6} style={{ textAlign: "center", padding: 40 }}>
                  {items.length === 0 ? null : (
                    <div>
                      <p
                        style={{
                          color: "var(--text-muted)",
                          marginBottom: 10,
                        }}
                      >
                        未找到匹配「{search.trim()}」的项目
                      </p>
                      <button
                        type="button"
                        className="btn-secondary btn-sm"
                        onClick={() => setSearch("")}
                      >
                        清除搜索
                      </button>
                    </div>
                  )}
                </td>
              </tr>
            )}
            {filtered.map((item) => {
              const isDir = item.resType === 2;
              const checked = selectedSet.has(item.fileId);
              return (
                <tr
                  key={item.fileId}
                  className={checked ? "row-selected" : undefined}
                  style={
                    checked
                      ? { background: "var(--bg-active)" }
                      : undefined
                  }
                >
                  <td style={{ textAlign: "center" }}>
                    <label onClick={(event) => event.stopPropagation()}>
                      <input
                        type="checkbox"
                        className="trash-item-cb"
                        aria-label={`选择 ${item.fileName}`}
                        style={{
                          cursor: "pointer",
                          width: 16,
                          height: 16,
                          accentColor: "var(--brand)",
                        }}
                        checked={checked}
                        onChange={(event) =>
                          toggleOne(item.fileId, event.target.checked)
                        }
                      />
                    </label>
                  </td>
                  <td>
                    <div className="file-name-cell">
                      <span className="file-icon">
                        {isDir ? <FolderIcon /> : <FileIcon fileName={item.fileName} />}
                      </span>
                      <span className="file-name-text" title={item.fileName}>
                        {item.fileName}
                      </span>
                    </div>
                  </td>
                  <td
                    style={{ color: "var(--text-muted)", fontSize: 12.5 }}
                  >
                    {isDir ? "--" : formatBytes(item.fileSize)}
                  </td>
                  <td style={{ color: "var(--text-muted)", fontSize: 12 }}>
                    {formatDate(item.utime || item.ctime)}
                  </td>
                  <td
                    style={{ color: "var(--text-muted)", fontSize: 12.5 }}
                  >
                    <span
                      style={{
                        background: "var(--bg-input)",
                        padding: "2px 7px",
                        borderRadius: 4,
                        fontWeight: 500,
                        color: "var(--brand)",
                        border: "1px solid var(--border-subtle)",
                      }}
                    >
                      {leftDaysText(item.leftTime)}
                    </span>
                  </td>
                  <td>
                    <div
                      className="actions-cell"
                      style={{ justifyContent: "flex-end", gap: 6 }}
                    >
                      <button
                        type="button"
                        disabled={busy}
                        title="还原恢复该文件"
                        aria-label={`还原 ${item.fileName}`}
                        onClick={() => restoreSingle(item)}
                      >
                        <span>还原</span>
                      </button>
                      <button
                        type="button"
                        className="trash-danger"
                        disabled={busy}
                        title="彻底永久删除该文件"
                        aria-label={`彻底删除 ${item.fileName}`}
                        onClick={() => requestDeleteOne(item)}
                      >
                        <span>彻底删除</span>
                      </button>
                    </div>
                  </td>
                </tr>
              );
            })}
          </tbody>
        </table>
      </div>

      {query.data && items.length === 0 && !loading && (
        <div
          id="trashEmptyContainer"
          style={{ padding: "60px 0", textAlign: "center" }}
        >
          <img
            src="/empty.png"
            className="empty-duck-img"
            alt="回收站空空如也"
          />
          <div className="empty-title">回收站空空如也</div>
          <div className="empty-sub">
            没有被删除的文件，所有云盘数据均安全在库
          </div>
        </div>
      )}

      <div className="file-pagination-bar" id="trashFooterBar">
        <div style={{ display: "flex", alignItems: "center", gap: 12 }}>
          <span
            id="trashTotalInfo"
            style={{ color: "var(--text-secondary)", fontWeight: 500 }}
          >
            {totalInfo}
          </span>
          <span
            id="trashSelectedInfo"
            aria-live="polite"
            style={{
              color: "var(--brand)",
              fontWeight: 600,
              fontSize: 12,
              display: selected.length > 0 ? "inline" : "none",
            }}
          >
            已选中 {selected.length} 项
          </span>
        </div>
        <div style={{ fontSize: 12, color: "var(--text-dim)" }}>
          提示：还原后文件将直接放回其原本所在的网盘文件夹中
        </div>
      </div>

      {confirm && (
        <ConfirmDialog
          title={
            confirm.kind === "restore"
              ? "还原选中项"
              : confirm.kind === "delete" && confirm.name
                ? "彻底删除"
                : confirm.kind === "delete"
                  ? "彻底删除选中项"
                  : "清空回收站"
          }
          confirmLabel={
            confirm.kind === "restore"
              ? "确认还原"
              : confirm.kind === "delete"
                ? "彻底删除"
                : "确认清空"
          }
          danger={confirm.kind !== "restore"}
          busy={busy}
          onCancel={() => setConfirm(null)}
          onConfirm={confirmAction}
        >
          {confirm.kind === "restore" ? (
            <p>
              确定要将选中的 {confirm.ids.length}{" "}
              个文件/文件夹还原恢复至网盘原位置吗？
            </p>
          ) : confirm.kind === "delete" && confirm.name ? (
            <p>⚠️ 警告：确定要彻底删除“{confirm.name}”吗？此操作无法撤销！</p>
          ) : confirm.kind === "delete" ? (
            <p>
              ⚠️ 极度危险：确定要彻底永久删除选中的 {confirm.ids.length}{" "}
              个项目吗？文件将从云端彻底抹除，无法找回！
            </p>
          ) : (
            <p>
              ⚠️ 危险操作：确定要一键清空回收站内的全部 {items.length}{" "}
              个文件吗？此操作不可逆！
            </p>
          )}
        </ConfirmDialog>
      )}
    </div>
  );
}
