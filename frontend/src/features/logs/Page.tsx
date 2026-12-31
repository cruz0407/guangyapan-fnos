import { useCallback, useEffect, useRef, useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { sharedPollGroup, useGroupedPolledQuery } from "../../shared/pollGroup";
import { Dialog, useNotify } from "../../shared/ui";
import {
  LOG_CATEGORIES,
  LOG_LEVELS,
  countsFor,
  errorMessage,
  filterLogs,
  formatLogRowMeta,
  readLogs,
  type LogCategory,
  type LogLevel,
  type LogPage,
} from "./model";
import { clearLogs, downloadLogs } from "./api";
import styles from "./logs.module.css";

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

  return (
    <section aria-labelledby="logs-title" className={styles.page}>
      <header className={styles.header}>
        <div>
          <h1 id="logs-title">系统运行日志</h1>
          <p className={styles.summary}>
            只读 · 自动刷新 · 已加载 {rows.length} 条
            {data?.total !== undefined ? ` · 共 ${data.total} 条` : ""}
          </p>
        </div>
      </header>

      <div className={styles.categories} role="group" aria-label="日志分类">
        {LOG_CATEGORIES.map((item) => (
          <button
            key={item.id}
            type="button"
            aria-pressed={category === item.id}
            className={styles.categoryButton}
            onClick={() => setCategory(item.id)}
          >
            {item.label}
            <span className={styles.count}>{counts[item.id]}</span>
          </button>
        ))}
      </div>

      <div className={styles.toolbar}>
        <label className={styles.field}>
          <span>级别</span>
          <select
            aria-label="日志级别"
            value={level}
            onChange={(event) => setLevel(event.target.value as LogLevel)}
          >
            {LOG_LEVELS.map((item) => (
              <option key={item.id} value={item.id}>
                {item.label}
              </option>
            ))}
          </select>
        </label>
        <label className={styles.field}>
          <span>搜索</span>
          <input
            type="search"
            aria-label="搜索日志"
            placeholder="按关键词搜索日志..."
            value={keyword}
            onChange={(event) => setKeyword(event.target.value)}
          />
        </label>
        <label className={styles.check}>
          <input
            type="checkbox"
            checked={follow}
            onChange={(event) => setFollow(event.target.checked)}
          />
          <span>自动滚动</span>
        </label>
        <div className={styles.actions}>
          <button
            type="button"
            disabled={busy !== ""}
            onClick={() => void runReload(true)}
          >
            刷新
          </button>
          <button
            type="button"
            disabled={busy !== ""}
            onClick={() => setConfirmClear(true)}
          >
            清空
          </button>
          <button
            type="button"
            className="primary"
            disabled={busy !== ""}
            onClick={() => void exportLogFile()}
          >
            导出 TXT
          </button>
        </div>
      </div>

      {actionError && (
        <p role="alert" className={styles.error}>
          {actionError}
        </p>
      )}

      {confirmClear && (
        <Dialog
          title="清空系统运行日志？"
          onClose={() => {
            if (busy !== "clear") setConfirmClear(false);
          }}
        >
          <p>确定要清空当前的系统运行日志吗？此操作不可撤销。</p>
          <button
            type="button"
            className="primary"
            disabled={busy === "clear"}
            onClick={() => void confirmClearLogs()}
          >
            确认清空
          </button>
        </Dialog>
      )}

      <div
        ref={consoleRef}
        className={styles.console}
        tabIndex={0}
        aria-label="运行日志列表"
      >
        {error && (
          <div className={styles.errorBox} role="alert">
            <strong>加载日志失败</strong>
            <span>{errorMessage(error, "加载日志失败")}</span>
            <button
              type="button"
              disabled={busy !== ""}
              onClick={() => void runReload(true)}
            >
              重试
            </button>
          </div>
        )}
        {!error && !data && <p role="status">正在读取日志…</p>}
        {!error && data && filtered.length === 0 && (
          <div className={styles.empty}>
            <strong>暂无匹配的运行日志</strong>
            <span>下载、云离线、STRM串流或系统事件触发时将实时在此记录</span>
          </div>
        )}
        {!error && filtered.length > 0 && (
          <ol className={styles.rows}>
            {filtered.map((row) => (
              <li key={row.id}>
                <span className={styles.meta}>{formatLogRowMeta(row)}</span>
                <strong className={styles.level}>{row.level}</strong>
                <div className={styles.message}>
                  <span>{row.message}</span>
                  {row.details && (
                    <details>
                      <summary>详情</summary>
                      <div className={styles.details}>{row.details}</div>
                    </details>
                  )}
                </div>
              </li>
            ))}
          </ol>
        )}
      </div>
    </section>
  );
}
