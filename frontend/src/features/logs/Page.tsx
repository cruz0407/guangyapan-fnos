import { useCallback, useEffect, useRef, useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { sharedPollGroup, useGroupedPolledQuery } from "../../shared/pollGroup";
import { Dialog, useNotify } from "../../shared/ui";
import {
  LOG_CATEGORIES,
  countsFor,
  errorMessage,
  filterLogs,
  readLogs,
  type LogCategory,
  type LogLevel,
  type LogPage,
} from "./model";
import { clearLogs, downloadLogs } from "./api";

const KEY = ["logs", "all"] as const;
const POLL_MS = 1500;

type Busy = "" | "reload" | "clear" | "export";

export default function Logs() {
  const client = useQueryClient();
  const notify = useNotify();
  const forceFullRef = useRef(false);
  const load = useCallback(
    (previous: LogPage | undefined, signal: AbortSignal) => {
      if (forceFullRef.current) {
        forceFullRef.current = false;
        return readLogs(undefined, signal);
      }
      return readLogs(previous, signal);
    },
    [],
  );
  const { data, error, refreshAsync } = useGroupedPolledQuery(
    sharedPollGroup,
    KEY,
    load,
    POLL_MS,
  );

  const [category, setCategory] = useState<LogCategory>("all");
  const [level, setLevel] = useState<LogLevel>("ALL");
  const [keyword, setKeyword] = useState("");
  const [follow, setFollow] = useState(true);
  const [busy, setBusy] = useState<Busy>("");
  const [confirmClear, setConfirmClear] = useState(false);
  const [actionError, setActionError] = useState("");

  const busyRef = useRef(false);
  const mountedRef = useRef(true);
  const abortRef = useRef<AbortController | null>(null);
  const consoleRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      abortRef.current?.abort();
    };
  }, []);

  const scrollToEnd = useCallback(() => {
    const el = consoleRef.current;
    if (el) el.scrollTop = el.scrollHeight;
  }, []);

  useEffect(() => {
    if (follow) scrollToEnd();
  }, [
    follow,
    data?.max_id,
    data?.logs.length,
    category,
    level,
    keyword,
    scrollToEnd,
  ]);

  const runReload = useCallback(
    async (forceScroll: boolean) => {
      if (busyRef.current) return;
      busyRef.current = true;
      setBusy("reload");
      setActionError("");
      try {
        await client.cancelQueries({ queryKey: KEY, exact: true });
        // Drop the incremental cursor so the next read is a full 600-row page.
        forceFullRef.current = true;
        // Trigger through the shared group so a manual refresh never overlaps
        // the automatic 1500 ms log tail or other group jobs.
        await refreshAsync();
        if (forceScroll) scrollToEnd();
      } catch (e) {
        if (mountedRef.current)
          setActionError(`刷新日志失败: ${errorMessage(e)}`);
      } finally {
        forceFullRef.current = false;
        busyRef.current = false;
        if (mountedRef.current) setBusy("");
      }
    },
    [client, refreshAsync, scrollToEnd],
  );

  const confirmClearLogs = useCallback(async () => {
    if (busyRef.current) return;
    busyRef.current = true;
    setBusy("clear");
    setActionError("");
    const controller = new AbortController();
    abortRef.current = controller;
    try {
      await clearLogs(controller.signal);
      if (!mountedRef.current) return;
      await client.cancelQueries({ queryKey: KEY, exact: true });
      forceFullRef.current = true;
      await refreshAsync();
      if (!mountedRef.current) return;
      setConfirmClear(false);
      notify("已清空系统运行日志");
      scrollToEnd();
    } catch (e) {
      if (mountedRef.current && !controller.signal.aborted) {
        setConfirmClear(false);
        setActionError(`清空日志失败: ${errorMessage(e)}`);
      }
    } finally {
      forceFullRef.current = false;
      abortRef.current = null;
      busyRef.current = false;
      if (mountedRef.current) setBusy("");
    }
  }, [client, notify, refreshAsync, scrollToEnd]);

  const exportLogFile = useCallback(async () => {
    if (busyRef.current) return;
    busyRef.current = true;
    setBusy("export");
    setActionError("");
    const controller = new AbortController();
    abortRef.current = controller;
    try {
      const { blob, filename } = await downloadLogs(controller.signal);
      if (controller.signal.aborted || !mountedRef.current) return;
      const url = URL.createObjectURL(blob);
      try {
        const link = document.createElement("a");
        link.href = url;
        link.download = filename;
        link.rel = "noopener";
        link.style.display = "none";
        document.body.appendChild(link);
        link.click();
        link.remove();
      } finally {
        URL.revokeObjectURL(url);
      }
      notify("日志导出已开始下载");
    } catch (e) {
      if (mountedRef.current && !controller.signal.aborted) {
        setActionError(`导出日志失败: ${errorMessage(e)}`);
      }
    } finally {
      abortRef.current = null;
      busyRef.current = false;
      if (mountedRef.current) setBusy("");
    }
  }, [notify]);

  const rows = data?.logs ?? [];
  const counts = countsFor(data, rows);
  const filtered = filterLogs(rows, { category, level, keyword });

  const catLabels: Record<string, string> = {
    download: "下载",
    cloud: "云端",
    strm: "STRM",
    system: "系统",
  };
  const catGlyphs: Record<string, string> = {
    all: "",
    download: "⬇️ ",
    cloud: "⚡ ",
    strm: "🎬 ",
    system: "⚙️ ",
  };

  return (
    <div className="official-card">
      <h1 className="sr-only">系统运行日志</h1>
      <div
        className="subtabs"
        style={{
          padding: "12px 18px",
          borderBottom: "1px solid var(--border-subtle)",
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
          background: "var(--bg-card)",
          flexWrap: "wrap",
          gap: 10,
        }}
      >
        <div
          className="subtabs-left"
          style={{
            display: "flex",
            alignItems: "center",
            gap: 8,
            flexWrap: "wrap",
          }}
          role="group"
          aria-label="日志分类"
        >
          {LOG_CATEGORIES.map((item) => (
            <button
              key={item.id}
              type="button"
              id={`logSubtab-${item.id}`}
              className={`subtab-btn${category === item.id ? " active" : ""}`}
              aria-pressed={category === item.id}
              onClick={() => setCategory(item.id)}
            >
              {catGlyphs[item.id]}
              {item.label}{" "}
              <span className="badge-pill" id={`logCount-${item.id}`}>
                {counts[item.id]}
              </span>
            </button>
          ))}
        </div>
        <div
          style={{
            fontSize: 12,
            color: "var(--text-muted)",
            display: "flex",
            alignItems: "center",
            gap: 6,
          }}
        >
          <span>实时轮询刷新 (1.5s)</span>
        </div>
      </div>

      <div
        style={{
          padding: "10px 18px",
          background: "var(--bg-subtle)",
          borderBottom: "1px solid var(--border-subtle)",
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
          flexWrap: "wrap",
          gap: 12,
        }}
      >
        <div
          style={{
            display: "flex",
            alignItems: "center",
            gap: 10,
            flexWrap: "wrap",
          }}
        >
          <select
            className="form-select"
            id="logLevelSelect"
            aria-label="日志级别"
            style={{
              height: 34,
              padding: "0 10px",
              fontSize: 12.5,
              borderRadius: "var(--radius-sm)",
              border: "1px solid var(--border)",
              background: "var(--bg-card)",
              color: "var(--text-main)",
              cursor: "pointer",
            }}
            value={level}
            onChange={(event) => setLevel(event.target.value as LogLevel)}
          >
            <option value="ALL">全部级别</option>
            <option value="INFO">ℹ️ INFO 提示</option>
            <option value="SUCCESS">✅ SUCCESS 成功</option>
            <option value="WARN">⚠️ WARN 警告</option>
            <option value="ERROR">❌ ERROR 异常</option>
          </select>
          <div
            className="search-box"
            style={{
              height: 34,
              width: 220,
              background: "var(--bg-card)",
            }}
          >
            <svg
              width="14"
              height="14"
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              strokeWidth="2"
              aria-hidden="true"
            >
              <circle cx="11" cy="11" r="8" />
              <line x1="21" y1="21" x2="16.65" y2="16.65" />
            </svg>
            <input
              type="text"
              id="logSearchInput"
              aria-label="搜索日志"
              placeholder="按关键词搜索日志..."
              style={{ fontSize: 12.5 }}
              value={keyword}
              onChange={(event) => setKeyword(event.target.value)}
            />
          </div>
        </div>

        <div
          style={{
            display: "flex",
            alignItems: "center",
            gap: 10,
            flexWrap: "wrap",
          }}
        >
          <label
            style={{
              display: "inline-flex",
              alignItems: "center",
              gap: 6,
              fontSize: 12.5,
              color: "var(--text-secondary)",
              cursor: "pointer",
              userSelect: "none",
              padding: "4px 6px",
            }}
          >
            <input
              type="checkbox"
              id="logAutoScrollCheck"
              checked={follow}
              onChange={(event) => setFollow(event.target.checked)}
              style={{
                width: 15,
                height: 15,
                accentColor: "var(--brand)",
                cursor: "pointer",
              }}
            />
            <span>自动滚动</span>
          </label>
          <div
            style={{
              width: 1,
              height: 18,
              background: "var(--border)",
              margin: "0 2px",
            }}
          />
          <button
            type="button"
            className="btn-secondary btn-sm"
            title="刷新日志"
            disabled={busy !== ""}
            style={{
              height: 32,
              padding: "0 12px",
              fontSize: 12.5,
              borderRadius: 6,
            }}
            onClick={() => void runReload(true)}
          >
            🔄 刷新
          </button>
          <button
            type="button"
            className="btn-secondary btn-sm"
            title="清空全部日志"
            disabled={busy !== ""}
            style={{
              height: 32,
              padding: "0 12px",
              fontSize: 12.5,
              borderRadius: 6,
              color: "var(--text-secondary)",
            }}
            onClick={() => setConfirmClear(true)}
          >
            🗑️ 清空
          </button>
          <button
            type="button"
            className="btn-primary btn-sm"
            title="导出日志为 TXT 文件"
            disabled={busy !== ""}
            style={{
              height: 32,
              padding: "0 14px",
              fontSize: 12.5,
              borderRadius: 6,
            }}
            onClick={() => void exportLogFile()}
          >
            📥 导出 TXT
          </button>
        </div>
      </div>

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

      {confirmClear && (
        <Dialog
          title="清空系统运行日志？"
          width="440px"
          busy={busy === "clear"}
          onClose={() => {
            if (busy !== "clear") setConfirmClear(false);
          }}
          footer={
            <>
              <button
                type="button"
                className="btn-secondary"
                disabled={busy === "clear"}
                onClick={() => setConfirmClear(false)}
              >
                取消
              </button>
              <button
                type="button"
                className="btn-danger"
                disabled={busy === "clear"}
                onClick={() => void confirmClearLogs()}
              >
                {busy === "clear" ? "正在清空…" : "确认清空"}
              </button>
            </>
          }
        >
          <p>确定要清空当前的系统运行日志吗？此操作不可撤销。</p>
        </Dialog>
      )}

      <div
        ref={consoleRef}
        id="logConsoleContainer"
        className="log-console-wrap"
        tabIndex={0}
        aria-label="运行日志列表"
      >
        {error && (
          <div
            role="alert"
            style={{
              display: "flex",
              alignItems: "center",
              gap: 10,
              padding: "10px 12px",
              borderRadius: 8,
              border: "1px solid rgba(248,113,113,.45)",
              background: "rgba(248,113,113,.12)",
              color: "#b91c1c",
              fontSize: 12.5,
              flexWrap: "wrap",
            }}
          >
            <strong>加载日志失败</strong>
            <span>{errorMessage(error, "加载日志失败")}</span>
            <button
              type="button"
              className="btn-secondary btn-sm"
              disabled={busy !== ""}
              onClick={() => void runReload(true)}
            >
              重试
            </button>
          </div>
        )}
        {!error && !data && (
          <p role="status" style={{ padding: "40px 0", textAlign: "center" }}>
            正在读取日志…
          </p>
        )}
        <div id="logConsoleList" className="log-console-list">
          {!error &&
            filtered.map((row) => {
              const catKey = (row.category || "system").toLowerCase();
              return (
                <div
                  key={row.id}
                  className="log-entry"
                  id={`log-item-${row.id}`}
                >
                  <span className="log-entry-time">{row.time}</span>
                  <span className={`log-entry-cat log-cat-${catKey}`}>
                    {catLabels[catKey] || row.category}
                  </span>
                  <span
                    className={`log-entry-level log-level-${(row.level || "info").toLowerCase()}`}
                  >
                    {row.level}
                  </span>
                  <div className="log-entry-msg">
                    <div>{row.message}</div>
                    {row.details && (
                      <div className="log-entry-details">{row.details}</div>
                    )}
                  </div>
                </div>
              );
            })}
        </div>
        {!error && data && filtered.length === 0 && (
          <div
            id="logEmptyState"
            style={{
              padding: "60px 0",
              textAlign: "center",
              color: "var(--text-muted)",
            }}
          >
            <div style={{ fontSize: 28, marginBottom: 8 }}>📜</div>
            <div style={{ fontSize: 14, fontWeight: 500 }}>
              暂无匹配的运行日志
            </div>
            <div
              style={{
                fontSize: 12,
                marginTop: 4,
                color: "var(--text-placeholder)",
              }}
            >
              下载、云离线、STRM串流或系统事件触发时将实时在此记录
            </div>
          </div>
        )}
      </div>
    </div>
  );
}
