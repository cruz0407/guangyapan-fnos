import { usePolledQuery } from "../../shared/usePolledQuery";
import { readLogs } from "./model";
import styles from "./logs.module.css";
const key = ["logs", "all"] as const;
export default function Logs() {
  const { data, error } = usePolledQuery(key, readLogs, 1500);
  return (
    <section aria-labelledby="logs-title">
      <h1 id="logs-title">系统运行日志</h1>
      <p>只读 · 自动刷新 · 最近 {data?.logs.length ?? 0} 条</p>
      {error && <p role="alert">{error.message}，稍后自动重试</p>}
      {!data && !error && <p role="status">正在读取日志…</p>}
      {data?.logs.length === 0 && <p>暂无日志</p>}
      <ol className={styles.rows}>
        {data?.logs.map((row) => (
          <li key={row.id}>
            <span>
              {row.time} · {row.category}
            </span>
            <strong>{row.level}</strong>
            <div>
              {row.message}
              {row.details && (
                <details>
                  <summary>详情</summary>
                  {row.details}
                </details>
              )}
            </div>
          </li>
        ))}
      </ol>
    </section>
  );
}
