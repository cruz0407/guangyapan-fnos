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
export class ErrorBoundary extends Component<{ children: ReactNode }> {
  state = { failed: false };
  static getDerivedStateFromError() {
    return { failed: true };
  }
  render() {
    if (this.state.failed)
      return (
        <main className="center">
          <p role="alert">页面加载失败，请刷新或返回完整版。</p>
          <a href="/">返回完整版</a>
        </main>
      );
    return this.props.children;
  }
}
export function Dialog({
  title,
  onClose,
  children,
}: {
  title: string;
  onClose: () => void;
  children: ReactNode;
}) {
  const ref = useRef<HTMLDialogElement>(null);
  const id = useId();
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    const trigger = document.activeElement;
    el.showModal();
    return () => {
      el.close();
      if (trigger instanceof HTMLElement && trigger.isConnected)
        trigger.focus();
    };
  }, []);
  return (
    <dialog
      ref={ref}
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
