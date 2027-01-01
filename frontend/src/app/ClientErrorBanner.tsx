import { useEffect, useState } from "react";
import { api } from "../api/transport";

// Error messages/stacks can contain credentials, signed URLs, server responses
// and file names. Send only a fixed classification and numeric coordinates.
export function ClientErrorBanner() {
  const [issue, setIssue] = useState("");
  const [copy, setCopy] = useState("复制详情");
  useEffect(() => {
    const reported = new Set<string>();
    function report(message: string, line = 0, column = 0) {
      const details = `${message} · ${line}:${column}`;
      if (reported.has(details) || reported.size >= 10) return;
      reported.add(details);
      setIssue(details);
      setCopy("复制详情");
      void api("/api/logs/report", {
        method: "POST",
        json: { category: "system", level: "ERROR", message, details },
      }).catch(() => {
        /* Reporting must not recursively trigger a second error. */
      });
    }
    const exception = (event: ErrorEvent) =>
      report("前端脚本遇到异常", event.lineno, event.colno);
    const rejection = () => report("未处理的异步异常");
    window.addEventListener("error", exception);
    window.addEventListener("unhandledrejection", rejection);
    return () => {
      window.removeEventListener("error", exception);
      window.removeEventListener("unhandledrejection", rejection);
    };
  }, []);
  if (!issue) return null;
  async function copyIssue() {
    try {
      await navigator.clipboard.writeText(issue);
      setCopy("已复制");
    } catch {
      window.prompt("请手动复制异常详情：", issue);
    }
  }
  return (
    <div id="globalErrorBanner" role="alert">
      <strong>⚠️ {issue}</strong>
      <button
        type="button"
        className="btn-secondary"
        onClick={() => void copyIssue()}
      >
        {copy}
      </button>
      <button
        type="button"
        className="btn-secondary"
        onClick={() => window.location.reload()}
      >
        强制刷新
      </button>
      <button
        type="button"
        className="close-btn"
        aria-label="关闭"
        onClick={() => setIssue("")}
      >
        ×
      </button>
    </div>
  );
}
