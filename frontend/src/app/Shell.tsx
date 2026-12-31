import { lazy, Suspense, useState, useEffect } from "react";
import { HashRouter, NavLink, Route, Routes, Navigate } from "react-router";
import { api } from "../api/transport";
import { Dialog, Notifications, useNotify } from "../shared/ui";
import { useAccount, useSession } from "./SessionGate";
import styles from "./shell.module.css";
import { TransferSummary } from "./TransferSummary";

const Logs = lazy(() => import("../features/logs/Page"));
const views = [
  ["files", "文件"],
  ["transfers", "传输"],
  ["offline", "云添加"],
  ["strm", "STRM"],
  ["logs", "日志"],
  ["trash", "回收站"],
  ["settings", "设置"],
] as const;
function Legacy({ label }: { label: string }) {
  return (
    <section>
      <h1>{label}</h1>
      <p>此功能请使用完整版。</p>
      <a href="/">返回完整版首页</a>
    </section>
  );
}
function Account() {
  const session = useSession();
  const user = useAccount();
  const notify = useNotify();
  const [confirm, setConfirm] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  async function logout(cloud: boolean) {
    if (busy) return;
    setBusy(true);
    setError("");
    try {
      if (cloud) {
        await api("/api/auth/logout", { method: "POST" });
        session.resetAccount();
      } else {
        await session.logoutWeb();
      }
    } catch {
      if (cloud) setError("退出失败，请重试");
      else notify("锁定失败，请重试");
    } finally {
      setBusy(false);
    }
  }
  return (
    <>
      {user.isPending && <span>读取账号…</span>}
      {user.error && (
        <button type="button" onClick={() => void user.refetch()}>
          重试账号查询
        </button>
      )}
      {user.data?.is_logged_in === false && (
        <a href="/">登录云账号（完整版）</a>
      )}
      {user.data?.is_logged_in && (
        <button type="button" onClick={() => setConfirm(true)}>
          退出云账号
        </button>
      )}
      {session.passwordEnabled && (
        <button
          type="button"
          disabled={busy}
          onClick={() => void logout(false)}
        >
          锁定
        </button>
      )}
      {confirm && (
        <Dialog
          title="退出云账号？"
          onClose={() => {
            if (!busy) setConfirm(false);
          }}
        >
          <p>退出后将无法浏览和下载网盘文件。</p>
          <p role="alert">{error}</p>
          <button
            type="button"
            disabled={busy}
            onClick={() => void logout(true)}
          >
            确认退出
          </button>
        </Dialog>
      )}
    </>
  );
}
function initialTheme() {
  try {
    if (localStorage.getItem("gyp_theme") === "light") return "light";
  } catch {
    /* embedded host */
  }
  return "dark";
}
function Theme() {
  const [theme, setTheme] = useState(initialTheme);
  useEffect(() => {
    document.documentElement.dataset.theme = theme;
    try {
      localStorage.setItem("gyp_theme", theme);
    } catch {
      /* memory only */
    }
  }, [theme]);
  return (
    <button
      type="button"
      onClick={() => setTheme(theme === "dark" ? "light" : "dark")}
    >
      {theme === "dark" ? "浅色" : "深色"}
    </button>
  );
}
export function Shell() {
  return (
    <Notifications>
      <HashRouter>
        <div className={styles.shell}>
          <header className={styles.header}>
            <a href="/" className={styles.brand}>
              <img src="/icon.png" alt="" width="32" height="32" />
              返回完整版
            </a>
            <TransferSummary />
            <Theme />
            <Account />
          </header>
          <nav className={styles.nav} aria-label="主导航">
            {views.map(([path, label]) => (
              <NavLink key={path} to={`/${path}`}>
                {label}
              </NavLink>
            ))}
          </nav>
          <main className={styles.content}>
            <Suspense fallback={<p role="status">加载中…</p>}>
              <Routes>
                {views.map(([path, label]) => (
                  <Route
                    key={path}
                    path={path}
                    element={
                      path === "logs" ? <Logs /> : <Legacy label={label} />
                    }
                  />
                ))}
                <Route path="*" element={<Navigate to="/logs" replace />} />
              </Routes>
            </Suspense>
          </main>
        </div>
      </HashRouter>
    </Notifications>
  );
}
