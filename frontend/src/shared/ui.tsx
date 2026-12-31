import {
  Component,
  createContext,
  useContext,
  useState,
  useEffect,
  useLayoutEffect,
  useRef,
  useId,
  type ReactNode,
} from "react";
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
export function Dialog({
  title,
  onClose,
  children,
  className = "",
}: {
  title: string;
  onClose: () => void;
  children: ReactNode;
  className?: string;
}) {
  const ref = useRef<HTMLDialogElement>(null);
  const id = useId();
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    const trigger = document.activeElement;
    // Compatibility for WebViews that predate native modal dialogs.
    if (typeof el.showModal === "function") el.showModal();
    else el.setAttribute("open", "");
    return () => {
      if (typeof el.close === "function") el.close();
      else el.removeAttribute("open");
      if (trigger instanceof HTMLElement && trigger.isConnected)
        trigger.focus();
    };
  }, []);
  return (
    <dialog
      ref={ref}
      className={className || undefined}
      aria-labelledby={id}
      onCancel={(event) => {
        event.preventDefault();
        onClose();
      }}
    >
      <h2 id={id}>{title}</h2>
      {children}
      <button type="button" onClick={onClose}>
        取消
      </button>
    </dialog>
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
