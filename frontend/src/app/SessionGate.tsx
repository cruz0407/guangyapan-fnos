import {
  createContext,
  useContext,
  useState,
  useEffect,
  type ReactNode,
  type FormEvent,
} from "react";
import { QueryClientProvider, useQuery } from "@tanstack/react-query";
import {
  api,
  cancelSessionRequests,
  setSession,
  sessionExpired,
} from "../api/transport";
import { createClient } from "./query";
import { resetFeatureSessionState } from "./sessionCleanup";

interface WebStatus {
  enabled: boolean;
  authenticated: boolean;
}
interface User {
  is_logged_in: boolean;
  name?: string;
  nickname?: string;
}
interface Session {
  passwordEnabled: boolean;
  logoutWeb: () => Promise<void>;
  resetAccount: () => void;
  /** Keeps the independent Web lock control in sync with the settings page. */
  updatePasswordEnabled: (enabled: boolean) => void;
}
const Context = createContext<Session | null>(null);
export function useSession() {
  const value = useContext(Context);
  if (!value) throw new Error("缺少访问会话");
  return value;
}
export function useAccount() {
  return useQuery({
    queryKey: ["account"],
    queryFn: ({ signal }) => api<User>("/api/user", { signal }),
  });
}

function PrivateArea({
  children,
  session,
}: {
  children: ReactNode;
  session: Session;
}) {
  const [client] = useState(createClient);
  useEffect(
    () => () => {
      client.clear();
    },
    [client],
  );
  return (
    <Context.Provider value={session}>
      <QueryClientProvider client={client}>{children}</QueryClientProvider>
    </Context.Provider>
  );
}
function Lock({ check }: { check: () => void }) {
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  async function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (busy) return;
    const password = new FormData(event.currentTarget).get("password");
    setBusy(true);
    setError("");
    try {
      const result = await api<{ success: boolean; session_token?: string }>(
        "/api/web-auth/login",
        { method: "POST", json: { password } },
      );
      if (result.success !== true) throw new Error("访问密码错误");
      setSession(result.session_token ?? "");
      check();
    } catch (e) {
      setError(e instanceof Error ? e.message : "解锁失败");
      setBusy(false);
    }
  }
  return (
    <main className="center">
      <form onSubmit={submit}>
        <h1>解锁光鸭网盘</h1>
        <label>
          访问密码
          <input
            name="password"
            type="password"
            autoComplete="current-password"
            required
          />
        </label>
        <p role="alert">{error}</p>
        <button className="primary" disabled={busy} type="submit">
          解锁
        </button>{" "}
        <a href="/">返回完整版</a>
      </form>
    </main>
  );
}
export function SessionGate({ children }: { children: ReactNode }) {
  const [status, setStatus] = useState<WebStatus | null>(null);
  const [failed, setFailed] = useState(false);
  const [attempt, retry] = useState(0);
  const [generation, advance] = useState(0);
  function lock() {
    resetFeatureSessionState();
    setStatus({ enabled: true, authenticated: false });
    setSession("");
  }
  function check() {
    setFailed(false);
    setStatus(null);
    retry((n) => n + 1);
  }
  useEffect(() => {
    const controller = new AbortController();
    const { signal } = controller;
    window.addEventListener(sessionExpired, lock, { signal });
    window.addEventListener(
      "storage",
      (e) => {
        if (e.key === "gyp_web_session" || e.key === null) {
          cancelSessionRequests();
          window.location.reload();
        }
      },
      { signal },
    );
    void api<WebStatus>("/api/web-auth/status", { signal })
      .then((data) => {
        if (
          typeof data.authenticated !== "boolean" ||
          typeof data.enabled !== "boolean"
        )
          throw new Error("验证状态异常");
        if (!signal.aborted) setStatus(data);
      })
      .catch(() => {
        if (!signal.aborted) setFailed(true);
      });
    return () => controller.abort();
  }, [attempt]);
  if (failed)
    return (
      <main className="center">
        <p role="alert">无法验证访问权限</p>
        <button type="button" onClick={check}>
          重试
        </button>
        <a href="/">返回完整版</a>
      </main>
    );
  if (!status) return <p role="status">正在验证访问权限…</p>;
  if (!status.authenticated) return <Lock check={check} />;
  const session: Session = {
    passwordEnabled: status.enabled,
    logoutWeb: async () => {
      await api("/api/web-auth/logout", { method: "POST" });
      lock();
    },
    resetAccount: () => {
      cancelSessionRequests();
      resetFeatureSessionState();
      advance((n) => n + 1);
    },
    updatePasswordEnabled: (enabled: boolean) => {
      setStatus((previous) => (previous ? { ...previous, enabled } : previous));
    },
  };
  return (
    <PrivateArea session={session} key={generation}>
      {children}
    </PrivateArea>
  );
}
