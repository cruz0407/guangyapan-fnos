import {
  createContext,
  useContext,
  useState,
  useEffect,
  useRef,
  useCallback,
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
import {
  decodeAccountProfile,
  type AccountProfile,
} from "../features/account/model";
import { BrandWordmark } from "./legacyIcons";
import { SessionTimeout, withinSessionDeadline } from "./sessionDeadline";
import { ClientErrorBanner } from "./ClientErrorBanner";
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
type ReadProfile = (signal: AbortSignal) => Promise<AccountProfile>;
const LOCAL_TIMEOUT = 4500;
interface Session {
  readProfile: ReadProfile;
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
  const session = useContext(Context);
  return useQuery<AccountProfile>({
    queryKey: ["account"],
    enabled: !!session,
    queryFn: ({ signal }) => session!.readProfile(signal),
  });
}

type IdentityPhase = "boot" | "ready" | "error";

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function readWebStatus(value: unknown): WebStatus | null {
  if (!isRecord(value)) return null;
  if (
    typeof value.authenticated !== "boolean" ||
    typeof value.enabled !== "boolean"
  )
    return null;
  return { enabled: value.enabled, authenticated: value.authenticated };
}

function identityKeyOf(payload: unknown): string | null {
  if (!isRecord(payload) || typeof payload.is_logged_in !== "boolean")
    return null;
  const text = (value: unknown) =>
    typeof value === "string" || typeof value === "number" ? String(value) : "";
  return JSON.stringify({
    loggedIn: payload.is_logged_in,
    name: typeof payload.name === "string" ? payload.name : "",
    nickname: typeof payload.nickname === "string" ? payload.nickname : "",
    // The backend explicitly accepts a profile identified only by `sub`
    // (same display name across accounts). Keep it in the in-memory comparison
    // key only; never broadcast, store, query, log or render it.
    sub: text(payload.sub),
    uid: text(payload.uid ?? payload.userId ?? payload.user_id ?? payload.id),
  });
}

type AccountSeed = AccountProfile;

/** Seed the per-session account cache from a verified `/api/user` payload. */
function accountSeedOf(payload: unknown): AccountSeed {
  const copy = decodeAccountProfile(payload);
  delete copy.sub;
  return copy;
}

const IDENTITY_GENERATION_PATTERN = /^[0-9a-f]{64}$/i;
const MAX_IDENTITY_VERIFY_ATTEMPTS = 2;

async function fetchIdentityGeneration(signal?: AbortSignal): Promise<string> {
  const payload = await withinSessionDeadline(
    (local) =>
      api<unknown>("/api/account/identity-generation", {
        signal: local,
      }),
    signal,
    LOCAL_TIMEOUT,
  );
  if (
    !isRecord(payload) ||
    typeof payload.generation !== "string" ||
    !IDENTITY_GENERATION_PATTERN.test(payload.generation)
  )
    throw new Error("身份世代响应异常");
  return payload.generation;
}

function webStatus(parent?: AbortSignal) {
  return withinSessionDeadline(
    (signal) => api<WebStatus>("/api/web-auth/status", { signal }),
    parent,
    LOCAL_TIMEOUT,
  );
}

function SessionPanel({
  children,
  loading,
}: {
  children: ReactNode;
  loading?: boolean;
}) {
  return (
    <main className="session-screen">
      <section className="session-panel">
        <div className="session-brand" role="img" aria-label="光鸭云端 · fnOS">
          <BrandWordmark />
          <span>fnOS</span>
        </div>
        {loading && <div className="session-progress" aria-hidden="true" />}
        {children}
      </section>
    </main>
  );
}

// Keep one observer alive across navigation. All account consumers, including
// explicit retries and global refreshes, share this generation-paired query.
function ProfileMonitor() {
  const { refetch } = useAccount();
  useEffect(() => {
    let lastResume = 0;
    const resume = () => {
      if (
        document.visibilityState === "hidden" ||
        Date.now() - lastResume < 400
      )
        return;
      lastResume = Date.now();
      void refetch({ cancelRefetch: false });
    };
    window.addEventListener("focus", resume);
    window.addEventListener("pageshow", resume);
    window.addEventListener("online", resume);
    document.addEventListener("visibilitychange", resume);
    return () => {
      window.removeEventListener("focus", resume);
      window.removeEventListener("pageshow", resume);
      window.removeEventListener("online", resume);
      document.removeEventListener("visibilitychange", resume);
    };
  }, [refetch]);
  return null;
}

function PrivateArea({
  children,
  session,
  initialAccount,
}: {
  children: ReactNode;
  session: Session;
  initialAccount?: AccountSeed;
}) {
  const [client] = useState(() => {
    const created = createClient();
    if (initialAccount !== undefined) {
      created.setQueryData(["account"], initialAccount);
    }
    return created;
  });
  useEffect(
    () => () => {
      client.clear();
    },
    [client],
  );
  return (
    <Context.Provider value={session}>
      <QueryClientProvider client={client}>
        <ProfileMonitor />
        <ClientErrorBanner />
        {children}
      </QueryClientProvider>
    </Context.Provider>
  );
}
function Lock({ check, notice = "" }: { check: () => void; notice?: string }) {
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  async function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (busy) return;
    const password = new FormData(event.currentTarget).get("password");
    setBusy(true);
    setError("");
    try {
      const result = await withinSessionDeadline((signal) =>
        api<{ success: boolean; session_token?: string }>(
          "/api/web-auth/login",
          { signal, method: "POST", json: { password } },
        ),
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
    <SessionPanel>
      <form onSubmit={submit}>
        <h1>解锁光鸭网盘</h1>
        <label>
          访问密码
          <input
            className="form-input"
            placeholder="请输入访问密码..."
            name="password"
            type="password"
            autoComplete="current-password"
            required
          />
        </label>
        <p role="alert">{error || notice}</p>
        <button className="btn-primary" disabled={busy} type="submit">
          解锁
        </button>{" "}
        <button
          className="btn-secondary"
          type="button"
          disabled={busy}
          onClick={check}
        >
          重新验证访问权限
        </button>{" "}
      </form>
    </SessionPanel>
  );
}
export function SessionGate({ children }: { children: ReactNode }) {
  const [status, setStatus] = useState<WebStatus | null>(null);
  const [failed, setFailed] = useState("");
  const [attempt, retry] = useState(0);
  const [generation, advance] = useState(0);
  const [identityPhase, setIdentityPhase] = useState<IdentityPhase>("boot");
  const [identityError, setIdentityError] = useState("");
  const [identityAttempt, setIdentityAttempt] = useState(0);
  const [accountSeed, setAccountSeed] = useState<AccountSeed | undefined>(
    undefined,
  );
  const [webRevalidateError, setWebRevalidateError] = useState("");
  const statusRef = useRef<WebStatus | null>(null);
  const mountedRef = useRef(true);
  statusRef.current = status;
  const identityPhaseRef = useRef<IdentityPhase>("boot");
  identityPhaseRef.current = identityPhase;
  const baselineRef = useRef<string | null>(null);
  const authEpochRef = useRef(0);
  const identityEpochRef = useRef(0);
  const identityInFlightRef = useRef<Promise<void> | null>(null);
  const generationRef = useRef<string | null>(null);
  const unstableReads = useRef(0);

  const lock = useCallback(() => {
    authEpochRef.current += 1;
    identityEpochRef.current += 1;
    baselineRef.current = null;
    identityInFlightRef.current = null;
    generationRef.current = null;
    identityPhaseRef.current = "boot";
    setIdentityPhase("boot");
    setIdentityError("");
    setWebRevalidateError("");
    resetFeatureSessionState();
    setAccountSeed(undefined);
    // Session expiry / explicit lock always shows the Web lock screen (with a
    // "重新验证访问权限" recovery action when the server password is disabled).
    setFailed("");
    setStatus({ enabled: true, authenticated: false });
    setSession("");
  }, []);

  const check = useCallback(() => {
    authEpochRef.current += 1;
    identityEpochRef.current += 1;
    identityInFlightRef.current = null;
    generationRef.current = null;
    baselineRef.current = null;
    setAccountSeed(undefined);
    setFailed("");
    setWebRevalidateError("");
    setStatus(null);
    retry((n) => n + 1);
  }, []);

  const refreshIdentityAfterChange = useCallback(() => {
    identityEpochRef.current += 1;
    identityInFlightRef.current = null;
    cancelSessionRequests();
    resetFeatureSessionState();
    setAccountSeed(undefined);
    baselineRef.current = null;
    generationRef.current = null;
    identityPhaseRef.current = "boot";
    setIdentityPhase("boot");
    setIdentityError("");
    advance((n) => n + 1);
    setIdentityAttempt((n) => n + 1);
  }, []);

  const failIdentityGuard = useCallback((message: string) => {
    identityEpochRef.current += 1;
    identityInFlightRef.current = null;
    cancelSessionRequests();
    resetFeatureSessionState();
    advance((n) => n + 1);
    identityPhaseRef.current = "error";
    setIdentityPhase("error");
    setIdentityError(message);
  }, []);

  const applyVerifiedIdentity = useCallback(
    (payload: AccountProfile, key: string, generation: string) => {
      // Verified identity change (including same display name with a different
      // `sub`): clear old cache/DOM/in-flight actions and mount a fresh tree
      // seeded with the newly verified `/api/user` payload (no second fetch).
      // The user payload and the local generation read around it are paired;
      // the mounted tree never adopts an unverified generation.
      identityEpochRef.current += 1;
      identityInFlightRef.current = null;
      cancelSessionRequests();
      resetFeatureSessionState();
      baselineRef.current = key;
      generationRef.current = generation;
      setAccountSeed(payload);
      advance((n) => n + 1);
    },
    [],
  );

  const invalidateGeneration = useCallback(() => {
    if (++unstableReads.current >= MAX_IDENTITY_VERIFY_ATTEMPTS)
      failIdentityGuard("账号身份复核期间状态变化，请重试");
    else refreshIdentityAfterChange();
  }, [failIdentityGuard, refreshIdentityAfterChange]);

  const readProfile = useCallback<ReadProfile>(
    async (signal) => {
      const epoch = identityEpochRef.current;
      const current = () =>
        mountedRef.current &&
        epoch === identityEpochRef.current &&
        !signal.aborted;
      let local = true;
      try {
        // The first read is paired with the admission generation. Later reads
        // take a fresh sample before fetching, including focus and manual retry.
        const before =
          baselineRef.current === null
            ? generationRef.current
            : await fetchIdentityGeneration(signal);
        if (!current() || !before) throw new Error("会话已失效");
        local = false;
        const payload = await withinSessionDeadline(
          (s) => api<unknown>("/api/user", { signal: s }),
          signal,
        );
        if (!current()) throw new Error("会话已失效");
        local = true;
        const after = await fetchIdentityGeneration(signal);
        if (!current()) throw new Error("会话已失效");
        if (before !== after) {
          invalidateGeneration();
          throw new Error("账号已变化");
        }
        local = false;
        const profile = accountSeedOf(payload);
        const key = identityKeyOf(payload);
        if (!key) throw new Error("账号信息格式异常");
        unstableReads.current = 0;
        if (baselineRef.current !== null && baselineRef.current !== key) {
          applyVerifiedIdentity(profile, key, after);
          throw new Error("账号已变化");
        }
        baselineRef.current = key;
        generationRef.current = after;
        return profile;
      } catch (error) {
        // A fresh tree has no prior account to expose. Only its cloud query
        // may fail in place; a broken local guard or failed recheck locks it.
        if (current() && (local || baselineRef.current !== null))
          failIdentityGuard(
            error instanceof SessionTimeout
              ? `账号身份复核失败：${error.message}`
              : "账号身份复核失败，请重试",
          );
        throw error;
      }
    },
    [applyVerifiedIdentity, failIdentityGuard, invalidateGeneration],
  );

  // Steady-state visible tick: only the lightweight local generation endpoint
  // (never cloud profile/rights). A changed generation unmounts the old tree
  // and runs one full `/api/user` boot verification; unchanged is a no-op.
  const checkIdentityGeneration = useCallback(async () => {
    if (!mountedRef.current) return;
    if (
      !statusRef.current?.authenticated ||
      identityPhaseRef.current !== "ready"
    )
      return;
    if (identityInFlightRef.current) return;
    const epoch = identityEpochRef.current;
    let tracked: Promise<void>;
    tracked = fetchIdentityGeneration()
      .then((generation) => {
        if (!mountedRef.current || epoch !== identityEpochRef.current) return;
        if (generation !== generationRef.current) invalidateGeneration();
      })
      .catch((error: unknown) => {
        if (!mountedRef.current || epoch !== identityEpochRef.current) return;
        failIdentityGuard(
          error instanceof SessionTimeout
            ? `账号身份复核失败：${error.message}`
            : "账号身份复核失败，请重试",
        );
      })
      .finally(() => {
        if (identityInFlightRef.current === tracked)
          identityInFlightRef.current = null;
      });
    identityInFlightRef.current = tracked;
    await tracked;
  }, [failIdentityGuard, invalidateGeneration]);

  const revokeWebSession = useCallback(() => {
    // Explicit removal/clear is a revocation: hide the private tree and abort
    // old in-flight actions immediately, even if the status recheck fails.
    authEpochRef.current += 1;
    identityEpochRef.current += 1;
    baselineRef.current = null;
    identityInFlightRef.current = null;
    generationRef.current = null;
    identityPhaseRef.current = "boot";
    setIdentityPhase("boot");
    setIdentityError("");
    cancelSessionRequests();
    resetFeatureSessionState();
    setFailed("");
    setAccountSeed(undefined);
    adoptSessionToken("");
    advance((n) => n + 1);
    setStatus((previous) => ({
      enabled: previous?.enabled ?? true,
      authenticated: false,
    }));
    setWebRevalidateError("");
    const epoch = authEpochRef.current;
    void webStatus()
      .then((data) => {
        if (!mountedRef.current || epoch !== authEpochRef.current) return;
        const valid = readWebStatus(data);
        if (!valid) {
          setWebRevalidateError("访问权限复核响应异常，请重试或解锁");
          return;
        }
        if (!valid.authenticated) {
          setStatus(valid);
          setWebRevalidateError("访问权限已失效，请重新解锁或重新验证");
          return;
        }
        setWebRevalidateError("");
        setStatus(valid);
      })
      .catch(() => {
        if (!mountedRef.current || epoch !== authEpochRef.current) return;
        setWebRevalidateError("无法复核访问权限，请检查网络后重试");
      });
  }, []);

  const rotateWebToken = useCallback(
    (nextToken: string) => {
      // Non-empty rotation (another tab logged in / changed password) keeps
      // the current tree and drafts; revalidate in the background.
      adoptSessionToken(nextToken);
      const epoch = ++authEpochRef.current;
      setWebRevalidateError("");
      void webStatus()
        .then((data) => {
          if (!mountedRef.current || epoch !== authEpochRef.current) return;
          const valid = readWebStatus(data);
          if (!valid) throw new Error("验证状态异常");
          setFailed("");
          if (!valid.authenticated) {
            lock();
            return;
          }
          setStatus((previous) =>
            previous
              ? {
                  ...previous,
                  enabled: valid.enabled,
                  authenticated: true,
                }
              : valid,
          );
        })
        .catch((error: unknown) => {
          // A rotation supersedes the initial status read. If no tree is
          // mounted yet, this is the only remaining path out of boot.
          if (
            mountedRef.current &&
            epoch === authEpochRef.current &&
            !statusRef.current
          )
            setFailed(
              error instanceof SessionTimeout
                ? error.message
                : "无法验证访问权限",
            );
        });
    },
    [lock],
  );

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  // Web access gate + cross-tab token events.
  useEffect(() => {
    const controller = new AbortController();
    const { signal } = controller;
    window.addEventListener(sessionExpired, lock);
    const onStorage = (e: StorageEvent) => {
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
      if (next) rotateWebToken(next);
      else revokeWebSession();
    };
    window.addEventListener("storage", onStorage);
    const epoch = authEpochRef.current;
    void webStatus(signal)
      .then((data) => {
        const valid = readWebStatus(data);
        if (!valid) throw new Error("验证状态异常");
        if (!signal.aborted && epoch === authEpochRef.current) setStatus(valid);
      })
      .catch((error: unknown) => {
        if (!signal.aborted && epoch === authEpochRef.current)
          setFailed(
            error instanceof SessionTimeout
              ? error.message
              : "无法验证访问权限",
          );
      });
    return () => {
      controller.abort();
      window.removeEventListener(sessionExpired, lock);
      window.removeEventListener("storage", onStorage);
    };
  }, [attempt, lock, revokeWebSession, rotateWebToken]);

  // Cloud account broadcasts (new shell tabs): clear private DOM/cache/in-flight
  // and re-verify identity before mounting the fresh tree.
  useEffect(() => {
    return subscribeCloudAccountChanges(() => {
      if (!statusRef.current?.authenticated) return;
      refreshIdentityAfterChange();
    });
  }, [refreshIdentityAfterChange]);

  // Identity bootstrap / re-verification before mounting (or restoring) the
  // private tree. Failures keep the previous identity hidden with retry.
  useEffect(() => {
    if (!status?.authenticated) return;
    if (identityPhaseRef.current === "ready") return;
    const controller = new AbortController();
    const epoch = identityEpochRef.current;
    identityPhaseRef.current = "boot";
    setIdentityPhase("boot");
    let tracked: Promise<void>;
    tracked = fetchIdentityGeneration(controller.signal)
      .then((localGeneration) => {
        if (
          controller.signal.aborted ||
          !mountedRef.current ||
          epoch !== identityEpochRef.current
        )
          return;
        baselineRef.current = null;
        generationRef.current = localGeneration;
        setAccountSeed(undefined);
        identityPhaseRef.current = "ready";
        setIdentityPhase("ready");
        setIdentityError("");
        advance((n) => n + 1);
      })
      .catch((error: unknown) => {
        if (
          controller.signal.aborted ||
          !mountedRef.current ||
          epoch !== identityEpochRef.current
        )
          return;
        // Only our own cancellation/obsolete epoch is ignorable. A host may
        // interrupt fetch with AbortError while this attempt is still current.
        identityPhaseRef.current = "error";
        setIdentityPhase("error");
        setIdentityError(
          error instanceof SessionTimeout
            ? error.message
            : "账号身份验证失败，请重试",
        );
      })
      .finally(() => {
        if (identityInFlightRef.current === tracked)
          identityInFlightRef.current = null;
      });
    identityInFlightRef.current = tracked;
    return () => controller.abort();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [status?.authenticated, identityAttempt]);

  // Bounded visible monitoring:
  // - focus/pageshow/online/visibility resume: one `/api/user` identity check
  //   (catches `sub`-only switches even when display fields are unchanged);
  // - steady 1500ms visible tick: only the local `/api/account/identity-generation`
  //   endpoint (no cloud profile/rights traffic while idle).
  // Unchanged identity keeps tree/drafts/uploads; changes/rebuilds on verify.
  useEffect(() => {
    if (!status?.authenticated || identityPhase !== "ready") return;
    // Do not suspend local checks while the cloud profile is pending.
    const onResume = () => {
      if (document.visibilityState !== "hidden") void checkIdentityGeneration();
    };
    const timer = window.setInterval(() => {
      if (document.visibilityState === "hidden") return;
      if (identityInFlightRef.current) return;
      void checkIdentityGeneration();
    }, 1500);
    document.addEventListener("visibilitychange", onResume);
    return () => {
      window.clearInterval(timer);
      document.removeEventListener("visibilitychange", onResume);
    };
  }, [status?.authenticated, identityPhase, checkIdentityGeneration]);

  function retryIdentity() {
    unstableReads.current = 0;
    identityEpochRef.current += 1;
    baselineRef.current = null;
    generationRef.current = null;
    identityInFlightRef.current = null;
    identityPhaseRef.current = "boot";
    setIdentityPhase("boot");
    setIdentityError("");
    setIdentityAttempt((n) => n + 1);
  }

  if (failed)
    return (
      <SessionPanel>
        <p role="alert">{failed}</p>
        <button className="btn-primary" type="button" onClick={check}>
          重试
        </button>
      </SessionPanel>
    );
  if (!status)
    return (
      <SessionPanel loading>
        <p role="status">正在验证访问权限…</p>
      </SessionPanel>
    );
  if (!status.authenticated) {
    if (!status.enabled)
      return (
        <SessionPanel>
          <p role="alert">
            {webRevalidateError || "访问权限已失效，请重新验证"}
          </p>
          <button className="btn-primary" type="button" onClick={check}>
            重新验证访问权限
          </button>
        </SessionPanel>
      );
    return <Lock check={check} notice={webRevalidateError} />;
  }
  if (identityPhase === "error")
    return (
      <SessionPanel>
        <p role="alert">{identityError || "账号身份验证失败，请重试"}</p>
        <button className="btn-primary" type="button" onClick={retryIdentity}>
          重试身份验证
        </button>
        <button className="btn-secondary" type="button" onClick={check}>
          重新验证访问权限
        </button>
      </SessionPanel>
    );
  if (identityPhase !== "ready")
    return (
      <SessionPanel loading>
        <p role="status">正在验证账号身份…</p>
      </SessionPanel>
    );
  const session: Session = {
    readProfile,
    passwordEnabled: status.enabled,
    logoutWeb: async () => {
      await api("/api/web-auth/logout", { method: "POST" });
      lock();
    },
    resetAccount: () => {
      announceCloudAccountChanged();
      refreshIdentityAfterChange();
    },
    updatePasswordEnabled: (enabled: boolean) => {
      // A successful same-account password change intentionally cancels the
      // old token's requests. Its background checks are now obsolete too.
      identityEpochRef.current += 1;
      identityInFlightRef.current = null;
      setStatus((previous) => (previous ? { ...previous, enabled } : previous));
    },
  };
  return (
    <PrivateArea
      session={session}
      initialAccount={accountSeed}
      key={generation}
    >
      {children}
    </PrivateArea>
  );
}
