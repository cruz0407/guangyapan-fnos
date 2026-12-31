import {
  useEffect,
  useId,
  useRef,
  useState,
  type FormEvent,
  type KeyboardEvent,
} from "react";
import { ApiError } from "../../api/transport";
import { Dialog, useNotify } from "../../shared/ui";
import {
  loginWithSms,
  loginWithToken,
  pollDeviceLogin,
  requestDeviceCode,
  sendSmsCode,
} from "./api";
import {
  PHONE_PATTERN,
  normalizePhoneDigits,
  normalizeSmsCode,
  type DeviceCodePayload,
} from "./model";
import styles from "./account.module.css";

type LoginTab = "qr" | "sms" | "token";
const TAB_ORDER: LoginTab[] = ["qr", "sms", "token"];

type QrPhase =
  "loading" | "ready" | "expired" | "denied" | "failed" | "success";
interface QrState {
  phase: QrPhase;
  deviceCode: string;
  authUrl: string;
  message: string;
}
const EMPTY_QR: QrState = {
  phase: "loading",
  deviceCode: "",
  authUrl: "",
  message: "",
};

interface QrOptions {
  text: string;
  width: number;
  height: number;
  colorDark: string;
  colorLight: string;
  correctLevel: number;
}
interface QrCodeInstance {
  readonly _brand?: "qrcode";
}
interface QrConstructor {
  new (element: HTMLElement, options: QrOptions): QrCodeInstance;
  CorrectLevel?: { M?: number };
}

let qrLoader: Promise<QrConstructor> | null = null;

function existingQrConstructor(): QrConstructor | null {
  // SAFETY: qrcode.min.js is the fixed same-origin asset that installs this
  // global constructor; the runtime shape is checked below before use.
  const candidate = (window as typeof window & { QRCode?: QrConstructor })
    .QRCode;
  if (
    typeof candidate === "function" &&
    candidate.CorrectLevel &&
    typeof candidate.CorrectLevel.M === "number"
  )
    return candidate;
  return null;
}

function loadQrLibrary(): Promise<QrConstructor> {
  const existing = existingQrConstructor();
  if (existing) return Promise.resolve(existing);
  if (qrLoader) return qrLoader;
  qrLoader = new Promise<QrConstructor>((resolve, reject) => {
    const script = document.createElement("script");
    script.src = "/qrcode.min.js";
    script.async = true;
    script.onload = () => {
      const loaded = existingQrConstructor();
      if (loaded) resolve(loaded);
      else {
        qrLoader = null;
        reject(new Error("二维码组件不可用"));
      }
    };
    script.onerror = () => {
      qrLoader = null;
      reject(new Error("二维码组件加载失败"));
    };
    document.head.appendChild(script);
  });
  return qrLoader;
}

function clearTimer(holder: { current: number | undefined }) {
  if (holder.current !== undefined) {
    window.clearTimeout(holder.current);
    holder.current = undefined;
  }
}

export interface LoginDialogProps {
  onClose: () => void;
  onLoggedIn: () => void;
}

export function LoginDialog({ onClose, onLoggedIn }: LoginDialogProps) {
  const notify = useNotify();
  const baseId = useId();
  const [tab, setTab] = useState<LoginTab>("qr");
  const [qrAttempt, setQrAttempt] = useState(0);
  const [qr, setQr] = useState<QrState>(EMPTY_QR);
  const [qrTransient, setQrTransient] = useState("");
  const [qrLib, setQrLib] = useState<"idle" | "loading" | "ready" | "failed">(
    "idle",
  );

  const [phone, setPhone] = useState("");
  const [smsCode, setSmsCode] = useState("");
  const [smsVerificationId, setSmsVerificationId] = useState("");
  const [smsIsUser, setSmsIsUser] = useState(true);
  const [smsMessage, setSmsMessage] = useState<{
    text: string;
    error: boolean;
  } | null>(null);
  const [smsSending, setSmsSending] = useState(false);
  const [smsSubmitting, setSmsSubmitting] = useState(false);
  const [smsCountdown, setSmsCountdown] = useState(0);

  const [tokenError, setTokenError] = useState("");
  const [tokenSubmitting, setTokenSubmitting] = useState(false);

  const aliveRef = useRef(true);
  const closedRef = useRef(false);
  const onCloseRef = useRef(onClose);
  const onLoggedInRef = useRef(onLoggedIn);
  const notifyRef = useRef(notify);
  onCloseRef.current = onClose;
  onLoggedInRef.current = onLoggedIn;
  notifyRef.current = notify;

  const qrControllerRef = useRef<AbortController | null>(null);
  const qrTimerRef = useRef<number | undefined>(undefined);
  const qrSuccessTimerRef = useRef<number | undefined>(undefined);
  const smsSuccessTimerRef = useRef<number | undefined>(undefined);
  const smsControllerRef = useRef<AbortController | null>(null);
  const smsSubmitControllerRef = useRef<AbortController | null>(null);
  const tokenControllerRef = useRef<AbortController | null>(null);
  const qrContainerRef = useRef<HTMLDivElement | null>(null);
  const phoneRef = useRef<HTMLInputElement | null>(null);
  const codeRef = useRef<HTMLInputElement | null>(null);
  const accessTokenRef = useRef<HTMLTextAreaElement | null>(null);
  const refreshTokenRef = useRef<HTMLInputElement | null>(null);
  const tabRefs = useRef<Record<LoginTab, HTMLButtonElement | null>>({
    qr: null,
    sms: null,
    token: null,
  });

  function abortAll() {
    qrControllerRef.current?.abort();
    qrControllerRef.current = null;
    smsControllerRef.current?.abort();
    smsControllerRef.current = null;
    smsSubmitControllerRef.current?.abort();
    smsSubmitControllerRef.current = null;
    tokenControllerRef.current?.abort();
    tokenControllerRef.current = null;
    clearTimer(qrTimerRef);
    clearTimer(qrSuccessTimerRef);
    clearTimer(smsSuccessTimerRef);
  }

  useEffect(() => {
    aliveRef.current = true;
    return () => {
      aliveRef.current = false;
      abortAll();
    };
    // Cleanup only; refs and abort helpers are stable per mount.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  function handleClose() {
    closedRef.current = true;
    abortAll();
    onCloseRef.current();
  }

  function finishLogin(toast: string) {
    if (!aliveRef.current || closedRef.current) return;
    closedRef.current = true;
    abortAll();
    notifyRef.current(toast);
    onLoggedInRef.current();
    onCloseRef.current();
  }

  // QR tab: request device code + completion-based polling, fully cleaned up
  // on tab switch, close, refresh or unmount.
  useEffect(() => {
    if (tab !== "qr") return;
    const controller = new AbortController();
    qrControllerRef.current = controller;
    let cancelled = false;
    setQr(EMPTY_QR);
    setQrTransient("");
    void (async () => {
      try {
        const code: DeviceCodePayload = await requestDeviceCode(
          controller.signal,
        );
        if (cancelled || controller.signal.aborted || !aliveRef.current) return;
        setQr({
          phase: "ready",
          deviceCode: code.deviceCode,
          authUrl: code.authUrl,
          message: "",
        });
        let intervalMs = Math.max(2, code.interval) * 1000;
        function schedule(delay: number) {
          clearTimer(qrTimerRef);
          qrTimerRef.current = window.setTimeout(() => {
            void poll();
          }, delay);
        }
        async function poll() {
          if (cancelled || controller.signal.aborted || !aliveRef.current)
            return;
          try {
            const result = await pollDeviceLogin(
              code.deviceCode,
              controller.signal,
            );
            if (cancelled || controller.signal.aborted || !aliveRef.current)
              return;
            if (result.status === "success") {
              clearTimer(qrTimerRef);
              setQr((previous) => ({
                ...previous,
                phase: "success",
                message: "",
              }));
              notifyRef.current("🎉 登录成功，欢迎使用光鸭网盘！");
              qrSuccessTimerRef.current = window.setTimeout(() => {
                if (aliveRef.current && !closedRef.current) {
                  closedRef.current = true;
                  onLoggedInRef.current();
                  onCloseRef.current();
                }
              }, 800);
              return;
            }
            if (result.status === "expired") {
              setQr((previous) => ({
                ...previous,
                phase: "expired",
                message: result.error || "二维码已过期",
              }));
              return;
            }
            if (result.status === "denied") {
              setQr((previous) => ({
                ...previous,
                phase: "denied",
                message: result.error || "用户已取消或拒绝授权",
              }));
              return;
            }
            if (result.status === "failed") {
              setQr((previous) => ({
                ...previous,
                phase: "failed",
                message: result.error || "扫码登录失败，请重试",
              }));
              return;
            }
            if (result.status === "slow_down") {
              intervalMs = Math.min(intervalMs + 5000, 60000);
            }
            setQrTransient("");
            schedule(intervalMs);
          } catch (error) {
            if (cancelled || controller.signal.aborted || !aliveRef.current)
              return;
            if (error instanceof ApiError && error.status === 401) {
              setQr((previous) => ({
                ...previous,
                phase: "failed",
                message: "请先解锁页面后重试",
              }));
              return;
            }
            setQrTransient("网络异常，正在重试…");
            schedule(intervalMs);
          }
        }
        schedule(intervalMs);
      } catch (error) {
        if (cancelled || controller.signal.aborted || !aliveRef.current) return;
        if (error instanceof ApiError && error.status === 401) {
          setQr({
            phase: "failed",
            deviceCode: "",
            authUrl: "",
            message: "请先解锁页面后重试",
          });
          return;
        }
        setQr({
          phase: "failed",
          deviceCode: "",
          authUrl: "",
          message:
            error instanceof Error
              ? error.message
              : "授权服务暂时不可用，请稍后重试",
        });
      }
    })();
    return () => {
      cancelled = true;
      controller.abort();
      if (qrControllerRef.current === controller)
        qrControllerRef.current = null;
      clearTimer(qrTimerRef);
      clearTimer(qrSuccessTimerRef);
    };
  }, [tab, qrAttempt]);

  useEffect(() => {
    if (tab !== "qr") {
      setQr(EMPTY_QR);
      setQrTransient("");
      setQrLib("idle");
    }
  }, [tab]);

  useEffect(() => {
    if (tab !== "qr" || qr.phase !== "ready" || !qr.authUrl) return;
    let cancelled = false;
    setQrLib("loading");
    void loadQrLibrary()
      .then((QrCode) => {
        if (cancelled || !aliveRef.current) return;
        const container = qrContainerRef.current;
        if (!container) return;
        try {
          container.replaceChildren();
          new QrCode(container, {
            text: qr.authUrl,
            width: 168,
            height: 168,
            colorDark: "#000000",
            colorLight: "#ffffff",
            correctLevel: QrCode.CorrectLevel?.M ?? 0,
          });
          setQrLib("ready");
        } catch {
          setQrLib("failed");
        }
      })
      .catch(() => {
        if (!cancelled) setQrLib("failed");
      });
    return () => {
      cancelled = true;
    };
  }, [tab, qr.phase, qr.authUrl]);

  useEffect(() => {
    if (smsCountdown <= 0) return;
    const timer = window.setTimeout(() => {
      if (aliveRef.current)
        setSmsCountdown((seconds) => Math.max(0, seconds - 1));
    }, 1000);
    return () => window.clearTimeout(timer);
  }, [smsCountdown]);

  function switchTab(next: LoginTab) {
    setTab(next);
  }

  function onTabKeyDown(
    event: KeyboardEvent<HTMLButtonElement>,
    current: LoginTab,
  ) {
    const index = TAB_ORDER.indexOf(current);
    let nextIndex = index;
    if (event.key === "ArrowRight") nextIndex = (index + 1) % TAB_ORDER.length;
    else if (event.key === "ArrowLeft")
      nextIndex = (index + TAB_ORDER.length - 1) % TAB_ORDER.length;
    else if (event.key === "Home") nextIndex = 0;
    else if (event.key === "End") nextIndex = TAB_ORDER.length - 1;
    else return;
    event.preventDefault();
    const next = TAB_ORDER[nextIndex];
    if (!next) return;
    switchTab(next);
    tabRefs.current[next]?.focus();
  }

  function refreshQr() {
    if (qr.phase === "loading") return;
    clearTimer(qrSuccessTimerRef);
    setQrAttempt((attempt) => attempt + 1);
  }

  async function handleSendSms() {
    if (smsSending || smsCountdown > 0) return;
    const digits = normalizePhoneDigits(phone);
    if (!PHONE_PATTERN.test(digits)) {
      setSmsMessage({ text: "❌ 请输入正确的 11 位手机号码", error: true });
      phoneRef.current?.focus();
      return;
    }
    setSmsSending(true);
    setSmsMessage(null);
    smsControllerRef.current?.abort();
    const controller = new AbortController();
    smsControllerRef.current = controller;
    try {
      const result = await sendSmsCode(digits, controller.signal);
      if (!aliveRef.current || controller.signal.aborted) return;
      setSmsVerificationId(result.verificationId);
      setSmsIsUser(result.isUser);
      setSmsMessage({
        text: "✅ 验证码已发送至您的手机，请注意查收",
        error: false,
      });
      notify("📨 短信验证码已发送");
      codeRef.current?.focus();
      setSmsCountdown(60);
    } catch (error) {
      if (!aliveRef.current || controller.signal.aborted) return;
      const message = error instanceof Error ? error.message : "发送请求异常";
      setSmsMessage({ text: `❌ ${message}`, error: true });
    } finally {
      if (aliveRef.current && !controller.signal.aborted) setSmsSending(false);
    }
  }

  async function handleSmsSubmit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (smsSubmitting) return;
    const digits = normalizePhoneDigits(phone);
    const code = normalizeSmsCode(smsCode);
    if (!PHONE_PATTERN.test(digits)) {
      setSmsMessage({ text: "❌ 请输入正确的 11 位手机号码", error: true });
      phoneRef.current?.focus();
      return;
    }
    if (!smsVerificationId) {
      setSmsMessage({ text: "❌ 请先点击【获取验证码】", error: true });
      return;
    }
    if (!code) {
      setSmsMessage({ text: "❌ 请输入短信验证码", error: true });
      codeRef.current?.focus();
      return;
    }
    setSmsSubmitting(true);
    setSmsMessage(null);
    smsSubmitControllerRef.current?.abort();
    const controller = new AbortController();
    smsSubmitControllerRef.current = controller;
    try {
      await loginWithSms(
        {
          phone: digits,
          verificationCode: code,
          verificationId: smsVerificationId,
          isUser: smsIsUser,
        },
        controller.signal,
      );
      if (!aliveRef.current || controller.signal.aborted) return;
      setSmsMessage({ text: "✅ 登录成功！正在加载网盘数据...", error: false });
      notify("🎉 手机号验证登录成功，欢迎使用光鸭网盘！");
      setSmsCode("");
      setSmsVerificationId("");
      clearTimer(smsSuccessTimerRef);
      smsSuccessTimerRef.current = window.setTimeout(() => {
        if (aliveRef.current && !closedRef.current) {
          closedRef.current = true;
          onLoggedInRef.current();
          onCloseRef.current();
        }
      }, 500);
    } catch (error) {
      if (!aliveRef.current || controller.signal.aborted) return;
      const message = error instanceof Error ? error.message : "登录异常";
      setSmsMessage({
        text: `❌ ${message || "验证码登录失败，请检查后重试"}`,
        error: true,
      });
    } finally {
      if (aliveRef.current && !controller.signal.aborted)
        setSmsSubmitting(false);
    }
  }

  async function handleTokenSubmit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (tokenSubmitting) return;
    const access = accessTokenRef.current?.value.trim() ?? "";
    const refresh = refreshTokenRef.current?.value.trim() ?? "";
    if (!access) {
      setTokenError("请输入 Access Token");
      accessTokenRef.current?.focus();
      return;
    }
    setTokenSubmitting(true);
    setTokenError("");
    tokenControllerRef.current?.abort();
    const controller = new AbortController();
    tokenControllerRef.current = controller;
    try {
      await loginWithToken(access, refresh, controller.signal);
      if (!aliveRef.current || controller.signal.aborted) return;
      if (accessTokenRef.current) accessTokenRef.current.value = "";
      if (refreshTokenRef.current) refreshTokenRef.current.value = "";
      finishLogin("🎉 Token 登录成功！");
    } catch (error) {
      if (!aliveRef.current || controller.signal.aborted) return;
      const message = error instanceof Error ? error.message : "未知错误";
      setTokenError(`登录失败: ${message}`);
    } finally {
      if (aliveRef.current && !controller.signal.aborted)
        setTokenSubmitting(false);
    }
  }

  const qrBadge =
    qr.phase === "loading"
      ? "⌛ 正在获取官方授权码..."
      : qr.phase === "ready"
        ? "⌛ 等待扫码..."
        : qr.phase === "success"
          ? "✅ 登录成功！"
          : qr.phase === "expired"
            ? "❌ 二维码已过期"
            : qr.phase === "denied"
              ? "❌ 用户取消或拒绝登录"
              : qr.authUrl
                ? `❌ ${qr.message || "扫码登录失败"}`
                : `❌ 获取授权码失败: ${qr.message || "授权服务暂时不可用，请稍后重试"}`;

  const sendButtonText = smsSending
    ? "发送中..."
    : smsCountdown > 0
      ? `${smsCountdown}s 后重发`
      : "获取验证码";

  return (
    <Dialog title="光鸭网盘 · 账号登录" onClose={handleClose}>
      <div className={styles.loginBody}>
        <div className={styles.tabs} role="tablist" aria-label="登录方式">
          {(
            [
              ["qr", "扫码登录"],
              ["sms", "短信验证"],
              ["token", "Token 导入"],
            ] as const
          ).map(([key, label]) => (
            <button
              key={key}
              ref={(element) => {
                tabRefs.current[key] = element;
              }}
              type="button"
              role="tab"
              id={`${baseId}-tab-${key}`}
              aria-selected={tab === key}
              aria-controls={`${baseId}-panel-${key}`}
              tabIndex={tab === key ? 0 : -1}
              className={
                tab === key ? `${styles.tab} ${styles.tabActive}` : styles.tab
              }
              onClick={() => switchTab(key)}
              onKeyDown={(event) => onTabKeyDown(event, key)}
            >
              {label}
            </button>
          ))}
        </div>

        <div
          role="tabpanel"
          id={`${baseId}-panel-qr`}
          aria-labelledby={`${baseId}-tab-qr`}
          hidden={tab !== "qr"}
          className={styles.tabPanel}
        >
          <div className={styles.qrLayout}>
            <div className={styles.qrBox}>
              {qr.phase === "loading" && (
                <p role="status" className={styles.qrStatus}>
                  正在获取二维码…
                </p>
              )}
              {qr.authUrl && qr.phase !== "loading" && (
                <>
                  <div
                    ref={qrContainerRef}
                    className={styles.qrCanvas}
                    role="img"
                    aria-label="登录二维码"
                  />
                  {qrLib === "loading" && (
                    <p className={styles.qrStatus}>二维码渲染组件加载中...</p>
                  )}
                  {qrLib === "failed" && (
                    <p role="alert" className={styles.errorText}>
                      二维码组件加载失败，请刷新重试
                    </p>
                  )}
                  {(qr.phase === "expired" ||
                    qr.phase === "denied" ||
                    qr.phase === "failed") && (
                    <div className={styles.qrOverlay}>
                      <p role="alert" className={styles.qrOverlayText}>
                        {qr.phase === "expired"
                          ? "二维码已过期"
                          : qr.phase === "denied"
                            ? "用户取消或拒绝登录"
                            : qr.message || "扫码登录失败"}
                      </p>
                      <button
                        type="button"
                        className={styles.primaryButton}
                        onClick={refreshQr}
                      >
                        {qr.phase === "expired" ? "点击刷新" : "重试获取二维码"}
                      </button>
                    </div>
                  )}
                </>
              )}
              {!qr.authUrl && qr.phase === "failed" && (
                <div className={styles.qrErrorBox}>
                  <p role="alert" className={styles.errorText}>
                    {qr.message || "授权服务暂时不可用，请稍后重试"}
                  </p>
                  <button
                    type="button"
                    className={styles.secondaryButton}
                    onClick={refreshQr}
                  >
                    重试获取二维码
                  </button>
                </div>
              )}
            </div>
            <p role="status" aria-live="polite" className={styles.badge}>
              {qrBadge}
            </p>
            {qrTransient && (
              <p role="status" className={styles.hint}>
                {qrTransient}
              </p>
            )}
            <p className={styles.hint}>
              请使用手机 光鸭网盘 APP
              扫码，在手机端点击【确认登录】即可自动完成授权。
            </p>
            <button
              type="button"
              className={styles.primaryButton}
              disabled={qr.phase === "loading"}
              onClick={refreshQr}
            >
              {qr.phase === "loading" ? "正在获取..." : "刷新二维码"}
            </button>
          </div>
        </div>

        <div
          role="tabpanel"
          id={`${baseId}-panel-sms`}
          aria-labelledby={`${baseId}-tab-sms`}
          hidden={tab !== "sms"}
          className={styles.tabPanel}
        >
          <form
            className={styles.form}
            onSubmit={handleSmsSubmit}
            aria-label="短信验证码登录"
          >
            <p className={styles.hint}>
              使用手机号码获取短信验证码直接登录光鸭网盘账号：
            </p>
            <div className={styles.field}>
              <label htmlFor={`${baseId}-phone`}>手机号码</label>
              <div className={styles.phoneRow}>
                <span className={styles.prefix} aria-hidden="true">
                  +86
                </span>
                <input
                  ref={phoneRef}
                  id={`${baseId}-phone`}
                  type="tel"
                  aria-label="手机号码"
                  maxLength={11}
                  inputMode="numeric"
                  autoComplete="tel"
                  placeholder="请输入 11 位手机号"
                  value={phone}
                  onChange={(event) => {
                    setPhone(normalizePhoneDigits(event.target.value));
                    setSmsMessage(null);
                  }}
                />
              </div>
            </div>
            <div className={styles.field}>
              <label htmlFor={`${baseId}-sms-code`}>短信验证码</label>
              <div className={styles.codeRow}>
                <input
                  ref={codeRef}
                  id={`${baseId}-sms-code`}
                  type="text"
                  aria-label="短信验证码"
                  maxLength={6}
                  inputMode="numeric"
                  autoComplete="one-time-code"
                  placeholder="请输入短信验证码"
                  value={smsCode}
                  onChange={(event) => {
                    setSmsCode(normalizeSmsCode(event.target.value));
                    setSmsMessage(null);
                  }}
                />
                <button
                  type="button"
                  className={styles.secondaryButton}
                  disabled={smsSending || smsCountdown > 0}
                  onClick={() => void handleSendSms()}
                >
                  {sendButtonText}
                </button>
              </div>
            </div>
            {smsMessage && (
              <p
                role={smsMessage.error ? "alert" : "status"}
                className={styles.smsMessage}
              >
                {smsMessage.text}
              </p>
            )}
            <button
              type="submit"
              className={styles.primaryButton}
              disabled={smsSubmitting}
            >
              {smsSubmitting ? "正在登录..." : "立即登录"}
            </button>
          </form>
        </div>

        <div
          role="tabpanel"
          id={`${baseId}-panel-token`}
          aria-labelledby={`${baseId}-tab-token`}
          hidden={tab !== "token"}
          className={styles.tabPanel}
        >
          <form
            className={styles.form}
            onSubmit={handleTokenSubmit}
            aria-label="Token 登录"
          >
            <p className={styles.hint}>
              支持填入已有光鸭网盘账号的 Access Token 及 Refresh Token：
            </p>
            <div className={styles.field}>
              <label htmlFor={`${baseId}-access-token`}>
                Access Token (必填)
              </label>
              <textarea
                ref={accessTokenRef}
                id={`${baseId}-access-token`}
                aria-label="Access Token"
                rows={3}
                autoComplete="off"
                spellCheck={false}
                placeholder="请输入 Access Token"
                onInput={() => setTokenError("")}
              />
            </div>
            <div className={styles.field}>
              <label htmlFor={`${baseId}-refresh-token`}>
                Refresh Token (可选)
              </label>
              <input
                ref={refreshTokenRef}
                id={`${baseId}-refresh-token`}
                type="text"
                aria-label="Refresh Token"
                autoComplete="off"
                spellCheck={false}
                placeholder="请输入 Refresh Token"
                onInput={() => setTokenError("")}
              />
            </div>
            {tokenError && (
              <p role="alert" className={styles.errorText}>
                {tokenError}
              </p>
            )}
            <button
              type="submit"
              className={styles.primaryButton}
              disabled={tokenSubmitting}
            >
              {tokenSubmitting ? "正在登录..." : "确认登录"}
            </button>
          </form>
        </div>
      </div>
    </Dialog>
  );
}
