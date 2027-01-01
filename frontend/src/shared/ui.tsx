import {
  Component,
  createContext,
  useCallback,
  useContext,
  useState,
  useEffect,
  useRef,
  useId,
  type ReactNode,
} from "react";

import { createPortal } from "react-dom";

export class ErrorBoundary extends Component<
  { children: ReactNode },
  { failed: boolean; chunkError: boolean }
> {
  state = { failed: false, chunkError: false };
  static getDerivedStateFromError(error: unknown) {
    const message =
      error instanceof Error ? error.message : String(error ?? "");
    const chunkError =
      /dynamically imported module|Importing a module script failed|Loading chunk|Failed to fetch/i.test(
        message,
      );
    return { failed: true, chunkError };
  }
  render() {
    if (this.state.failed)
      return (
        <main className="center">
          <p role="alert">
            {this.state.chunkError
              ? "页面资源加载失败（可能应用已更新）。已保留当前内容，不会自动刷新，也不会重新提交任何操作。"
              : "页面加载失败，请刷新或返回旧版入口。"}
          </p>
          <p>可先进入旧版入口继续使用；需要重试新版时请手动重新加载页面。</p>
          <a href="/legacy/">进入旧版入口</a>
          <button
            type="button"
            className="btn-primary"
            onClick={() => {
              window.location.reload();
            }}
          >
            重新加载页面
          </button>
        </main>
      );
    return this.props.children;
  }
}

const FOCUSABLE =
  'a[href], button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])';

export interface DialogProps {
  title: string;
  onClose: () => void;
  children: ReactNode;
  /** Legacy `.modal` inline width (e.g. "420px") and any extra class. */
  width?: string;
  className?: string;
  /** Footer buttons (legacy `.modal-footer`). Defaults to a 取消 button. */
  footer?: ReactNode;
  /** Action shown next to the standard cancel button. */
  action?: ReactNode;
  /** Hide the default 取消 footer when the body already owns its actions. */
  hideCancel?: boolean;
  /** Prevent closing through Esc/backdrop while a write is in flight. */
  busy?: boolean;
  /** Accessible heading id suffix for tests targeting a named heading. */
  bodyClassName?: string;
}

/**
 * Legacy modal (`assets/web/index.html` `.modal-backdrop` / `.modal` /
 * `.modal-header` / `.modal-body` / `.modal-footer`) with the existing React
 * accessibility contract: role dialog, aria-modal, Esc close, Tab cycling and
 * focus restore to the trigger.
 */
export function Dialog({
  title,
  onClose,
  children,
  width,
  className = "",
  footer,
  action,
  hideCancel = false,
  busy = false,
  bodyClassName = "",
}: DialogProps) {
  const id = useId();
  const dialogRef = useRef<HTMLDivElement>(null);
  const triggerRef = useRef<HTMLElement | null>(null);

  useEffect(() => {
    triggerRef.current =
      document.activeElement instanceof HTMLElement
        ? document.activeElement
        : null;
    const dialog = dialogRef.current;
    if (dialog) {
      if (!dialog.getAttribute("tabindex"))
        dialog.setAttribute("tabindex", "-1");
      const first = dialog.querySelector<HTMLElement>(FOCUSABLE);
      (first ?? dialog).focus();
    }
    return () => {
      const trigger = triggerRef.current;
      if (trigger && trigger.isConnected) trigger.focus();
    };
  }, []);

  useEffect(() => {
    function onKeyDown(event: KeyboardEvent) {
      const stack = document.querySelectorAll(
        '.modal-backdrop [role="dialog"]',
      );
      if (stack[stack.length - 1] !== dialogRef.current) return;
      if (event.key === "Escape") {
        if (busy) return;
        event.preventDefault();
        onClose();
        return;
      }
      if (event.key !== "Tab") return;
      const dialog = dialogRef.current;
      if (!dialog) return;
      const focusable = Array.from(
        dialog.querySelectorAll<HTMLElement>(FOCUSABLE),
      ).filter(
        (el) => el.offsetParent !== null || el === document.activeElement,
      );
      if (focusable.length === 0) {
        event.preventDefault();
        dialog.focus();
        return;
      }
      const first = focusable[0];
      const last = focusable[focusable.length - 1];
      if (!first || !last) return;
      const active = document.activeElement;
      const outside = !dialog.contains(active) || active === dialog;
      if (event.shiftKey && (active === first || outside)) {
        event.preventDefault();
        last.focus();
      } else if (!event.shiftKey && (active === last || outside)) {
        event.preventDefault();
        first.focus();
      }
    }
    document.addEventListener("keydown", onKeyDown, true);
    return () => document.removeEventListener("keydown", onKeyDown, true);
  }, [onClose, busy]);

  const close = useCallback(() => {
    if (!busy) onClose();
  }, [busy, onClose]);

  // Legacy modals are siblings of the shell. Never inherit page-specific
  // button rules or a transformed/scrolled ancestor's stacking context.
  return createPortal(
    <div
      className="modal-backdrop"
      role="presentation"
      style={{ display: "flex" }}
      aria-hidden="false"
      onMouseDown={(event) => {
        if (event.target === event.currentTarget) close();
      }}
    >
      <div
        ref={dialogRef}
        className={`modal ${className}`.trim()}
        role="dialog"
        aria-modal="true"
        aria-labelledby={id}
        tabIndex={-1}
        style={width ? { width } : undefined}
      >
        <div className="modal-header">
          <h2 className="modal-title" id={id}>
            {title}
          </h2>
          <button
            type="button"
            className="close-btn"
            aria-label="关闭"
            onClick={close}
          >
            ×
          </button>
        </div>
        <div className={`modal-body ${bodyClassName}`.trim()}>{children}</div>
        {footer && <div className="modal-footer">{footer}</div>}
        {!footer && !hideCancel && (
          <div className="modal-footer">
            <button
              type="button"
              className="btn-secondary"
              disabled={busy}
              onClick={close}
            >
              取消
            </button>
            {action}
          </div>
        )}
      </div>
    </div>,
    document.body,
  );
}

const Notify = createContext<(message: string) => void>(() => {});
export function useNotify() {
  return useContext(Notify);
}
export function Notifications({ children }: { children: ReactNode }) {
  const [notice, set] = useState("");
  useEffect(() => {
    if (!notice) return;
    const timer = window.setTimeout(() => set(""), 4000);
    return () => window.clearTimeout(timer);
  }, [notice]);
  return (
    <Notify.Provider value={set}>
      {children}
      <div className="toast" role="status">
        {notice}
      </div>
    </Notify.Provider>
  );
}
