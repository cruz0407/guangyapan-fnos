import {
  createContext,
  useContext,
  useState,
  useEffect,
  useRef,
  type ReactNode,
  type FormEvent,
} from "react";
import { QueryClientProvider, useQuery } from "@tanstack/react-query";
import {
  adoptSessionToken,
  api,
  cancelSessionRequests,
  setSession,
  sessionExpired,
} from "../api/transport";
import { createClient } from "./query";
import {
  announceCloudAccountChanged,
  subscribeCloudAccountChanges,
} from "./cloudSession";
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
        <a href="/legacy/">返回旧版入口</a>
      </form>
    </main>
  );
}
export function SessionGate({ children }: { children: ReactNode }) {
  const [status, setStatus] = useState<WebStatus | null>(null);
  const [failed, setFailed] = useState(false);
  const [attempt, retry] = useState(0);
  const [generation, advance] = useState(0);
  const [recheckingAccount, setRecheckingAccount] = useState(false);
  const statusRef = useRef<WebStatus | null>(null);
  const mountedRef = useRef(true);
  statusRef.current = status;
  function lock() {
    setRecheckingAccount(false);
    resetFeatureSessionState();
    setStatus({ enabled: true, authenticated: false });
    setSession("");
  }
  function check() {
    setFailed(false);
    setStatus(null);
    retry((n) => n + 1);
  }
  function recheckCloudIdentity() {
    // Clear private DOM, caches and in-flight actions immediately; only mount
    // the private tree again after the server confirms the current identity.
    cancelSessionRequests();
    resetFeatureSessionState();
    advance((n) => n + 1);
    setRecheckingAccount(true);
  }
  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);
  useEffect(() => {
    if (!recheckingAccount) return;
    const controller = new AbortController();
    void api<unknown>("/api/user", { signal: controller.signal })
      .catch(() => undefined)
      .finally(() => {
        if (controller.signal.aborted || !mountedRef.current) return;
        setRecheckingAccount(false);
        advance((n) => n + 1);
      });
    return () => controller.abort();
  }, [recheckingAccount]);
  useEffect(() => {
    const unsubscribe = subscribeCloudAccountChanges(() => {
      if (!statusRef.current?.authenticated) return;
      recheckCloudIdentity();
    });
    return unsubscribe;
  }, []);
  useEffect(() => {
    const controller = new AbortController();
    const { signal } = controller;
    window.addEventListener(sessionExpired, lock, { signal });
    window.addEventListener(
      "storage",
      (e) => {
        if (e.key !== "gyp_web_session" && e.key !== null) return;
        let next = "";
        try {
          next =
            e.key === "gyp_web_session"
              ? (e.newValue ?? "")
              : (localStorage.getItem("gyp_web_session") ?? "");
        } catch {
          next = "";
        }
        // Adopt the other tab's Web token without reloading or aborting
        // foreground uploads/drafts, then revalidate access in the background.
        adoptSessionToken(next);
        void api<WebStatus>("/api/web-auth/status")
          .then((data) => {
            if (
              typeof data.authenticated !== "boolean" ||
              typeof data.enabled !== "boolean"
            )
              return;
            if (!mountedRef.current) return;
            if (!data.authenticated) lock();
            else
              setStatus((previous) =>
                previous ? { ...previous, enabled: data.enabled } : data,
              );
          })
          .catch(() => undefined);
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
        <a href="/legacy/">返回旧版入口</a>
      </main>
    );
  if (!status) return <p role="status">正在验证访问权限…</p>;
  if (!status.authenticated) return <Lock check={check} />;
  if (recheckingAccount)
    return <p role="status">账号状态已变化，正在复核身份…</p>;
  const session: Session = {
    passwordEnabled: status.enabled,
    logoutWeb: async () => {
      await api("/api/web-auth/logout", { method: "POST" });
      lock();
    },
    resetAccount: () => {
      announceCloudAccountChanged();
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
