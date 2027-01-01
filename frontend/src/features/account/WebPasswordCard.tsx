import { useEffect, useId, useRef, useState } from "react";
import { useSession } from "../../app/SessionGate";
import { setSession } from "../../api/transport";
import { Dialog, useNotify } from "../../shared/ui";
import { updateWebPassword } from "./api";
import { validatePasswordChange, validatePasswordDisable } from "./model";

export interface WebPasswordViewProps {
  passwordEnabled: boolean;
  onLock?: () => Promise<void>;
  onEnabledChange?: (enabled: boolean) => void;
}

export function WebPasswordView({
  passwordEnabled,
  onLock,
  onEnabledChange,
}: WebPasswordViewProps) {
  const notify = useNotify();
  const baseId = useId();
  const [enabled, setEnabled] = useState(passwordEnabled);
  const [currentPassword, setCurrentPassword] = useState("");
  const [newPassword, setNewPassword] = useState("");
  const [confirmPassword, setConfirmPassword] = useState("");
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const [disableOpen, setDisableOpen] = useState(false);
  const aliveRef = useRef(true);
  const busyRef = useRef(false);
  const controllerRef = useRef<AbortController | null>(null);
  const currentRef = useRef<HTMLInputElement | null>(null);
  const newRef = useRef<HTMLInputElement | null>(null);
  const confirmRef = useRef<HTMLInputElement | null>(null);

  useEffect(() => {
    setEnabled(passwordEnabled);
  }, [passwordEnabled]);

  useEffect(() => {
    aliveRef.current = true;
    return () => {
      aliveRef.current = false;
      controllerRef.current?.abort();
    };
  }, []);

  function focusField(field: "current" | "new" | "confirm") {
    if (field === "current") currentRef.current?.focus();
    else if (field === "new") newRef.current?.focus();
    else confirmRef.current?.focus();
  }

  function clearInputs() {
    setCurrentPassword("");
    setNewPassword("");
    setConfirmPassword("");
  }

  async function savePassword() {
    if (busyRef.current) return;
    const check = validatePasswordChange(
      enabled,
      currentPassword,
      newPassword,
      confirmPassword,
    );
    if (!check.ok) {
      setError(check.message);
      focusField(check.field);
      return;
    }
    busyRef.current = true;
    setBusy(true);
    setError("");
    controllerRef.current?.abort();
    const controller = new AbortController();
    controllerRef.current = controller;
    try {
      const result = await updateWebPassword(
        currentPassword,
        check.newPassword,
        controller.signal,
      );
      if (!aliveRef.current || controller.signal.aborted) return;
      setSession(result.sessionToken);
      setEnabled(result.enabled);
      clearInputs();
      onEnabledChange?.(result.enabled);
      notify(
        result.enabled
          ? "🔐 Web 访问密码已生效！"
          : "🔓 已关闭 Web 访问密码保护",
      );
    } catch (failure) {
      if (!aliveRef.current || controller.signal.aborted) return;
      const message =
        failure instanceof Error && failure.message ? failure.message : "";
      setError(`保存访问密码失败: ${message || "请重试"}`);
    } finally {
      if (aliveRef.current && !controller.signal.aborted) {
        busyRef.current = false;
        setBusy(false);
      }
    }
  }

  async function disablePassword() {
    if (busyRef.current) return;
    const check = validatePasswordDisable(currentPassword);
    if (!check.ok) {
      setError(check.message);
      setDisableOpen(false);
      focusField(check.field);
      return;
    }
    busyRef.current = true;
    setBusy(true);
    setError("");
    controllerRef.current?.abort();
    const controller = new AbortController();
    controllerRef.current = controller;
    try {
      const result = await updateWebPassword(
        currentPassword,
        "",
        controller.signal,
      );
      if (!aliveRef.current || controller.signal.aborted) return;
      setSession(result.sessionToken);
      setEnabled(result.enabled);
      setDisableOpen(false);
      clearInputs();
      onEnabledChange?.(result.enabled);
      notify("🔓 已关闭 Web 访问密码保护");
    } catch (failure) {
      if (!aliveRef.current || controller.signal.aborted) return;
      const message =
        failure instanceof Error && failure.message ? failure.message : "";
      setError(`关闭密码保护失败: ${message || "请重试"}`);
    } finally {
      if (aliveRef.current && !controller.signal.aborted) {
        busyRef.current = false;
        setBusy(false);
      }
    }
  }

  function requestDisable() {
    const check = validatePasswordDisable(currentPassword);
    if (!check.ok) {
      setError(check.message);
      focusField(check.field);
      return;
    }
    setError("");
    setDisableOpen(true);
  }

  async function lockSession() {
    if (busyRef.current) return;
    if (!onLock) {
      setError("当前环境不支持锁定会话");
      return;
    }
    busyRef.current = true;
    setBusy(true);
    setError("");
    try {
      await onLock();
    } catch {
      if (aliveRef.current) {
        setError("锁定失败，请重试");
        busyRef.current = false;
        setBusy(false);
      }
    } finally {
      if (aliveRef.current) {
        busyRef.current = false;
        setBusy(false);
      }
    }
  }

  return (
    <section className="setting-card" aria-labelledby={`${baseId}-title`}>
      <div className="legacy-card-header">
        <h2
          className="setting-card-title"
          style={{ marginBottom: 0 }}
          id={`${baseId}-title`}
        >
          🔒 Web 访问密码与安全保护
        </h2>
        <span className="legacy-badge">
          {enabled ? "🔐 已启用密码保护" : "🔓 未启用"}
        </span>
      </div>
      <p>
        启用后，打开本应用网页管理界面需先输入访问密码（采用 PBKDF2-SHA256
        加密存储）。飞牛影视 / Emby / Infuse 播放 .strm 302 串流不受影响。
      </p>
      {enabled && (
        <div className="legacy-field">
          <label htmlFor={`${baseId}-current`}>当前访问密码</label>
          <input
            ref={currentRef}
            id={`${baseId}-current`}
            type="password"
            aria-label="当前访问密码"
            autoComplete="current-password"
            placeholder="修改或关闭密码时需输入当前密码验证身份"
            value={currentPassword}
            onChange={(event) => {
              setCurrentPassword(event.target.value);
              setError("");
            }}
          />
        </div>
      )}
      <div className="legacy-grid">
        <div className="legacy-field">
          <label htmlFor={`${baseId}-new`}>新访问密码</label>
          <input
            ref={newRef}
            id={`${baseId}-new`}
            type="password"
            aria-label="新访问密码"
            autoComplete="new-password"
            placeholder="输入新访问密码（至少 4 位）"
            value={newPassword}
            onChange={(event) => {
              setNewPassword(event.target.value);
              setError("");
            }}
          />
        </div>
        <div className="legacy-field">
          <label htmlFor={`${baseId}-confirm`}>确认新密码</label>
          <input
            ref={confirmRef}
            id={`${baseId}-confirm`}
            type="password"
            aria-label="确认新访问密码"
            autoComplete="new-password"
            placeholder="再次输入新访问密码"
            value={confirmPassword}
            onChange={(event) => {
              setConfirmPassword(event.target.value);
              setError("");
            }}
          />
        </div>
      </div>
      {error && !disableOpen && (
        <p role="alert" className="legacy-error">
          {error}
        </p>
      )}
      <div className="legacy-row">
        <button
          type="button"
          className="btn-primary btn-sm"
          disabled={busy}
          onClick={() => void savePassword()}
        >
          💾 保存/更新密码
        </button>
        {enabled && (
          <button
            type="button"
            className="btn-danger btn-sm"
            disabled={busy}
            onClick={requestDisable}
          >
            🔓 关闭密码保护
          </button>
        )}
        {enabled && (
          <button
            type="button"
            className="btn-secondary btn-sm"
            disabled={busy}
            onClick={() => void lockSession()}
          >
            🔒 锁定当前会话
          </button>
        )}
      </div>
      {disableOpen && (
        <Dialog
          title="关闭 Web 访问密码保护？"
          onClose={() => {
            if (!busy) {
              setDisableOpen(false);
              setError("");
            }
          }}
          busy={busy}
          width="440px"
          action={
            <button
              type="button"
              className="btn-danger btn-sm"
              disabled={busy}
              onClick={() => void disablePassword()}
            >
              {busy ? "正在关闭…" : "确认关闭密码保护"}
            </button>
          }
        >
          <p>
            确定要关闭 Web 访问密码保护吗？关闭后局域网内可直接打开管理页面。
          </p>
          {error && (
            <p role="alert" className="legacy-error">
              {error}
            </p>
          )}
        </Dialog>
      )}
    </section>
  );
}

export interface WebPasswordCardProps {
  enabled?: boolean;
  onEnabledChange?: (enabled: boolean) => void;
}

export function WebPasswordCard({
  enabled,
  onEnabledChange,
}: WebPasswordCardProps) {
  const session = useSession();
  return (
    <WebPasswordView
      passwordEnabled={enabled ?? session.passwordEnabled}
      onLock={session.logoutWeb}
      onEnabledChange={onEnabledChange}
    />
  );
}
