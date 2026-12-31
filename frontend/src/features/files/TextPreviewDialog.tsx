import { useEffect, useState } from "react";
import { Dialog } from "../../shared/ui";
import { ApiError } from "../../api/transport";
import { fetchTextPreview, type TextPreviewItem } from "./api";
import styles from "./preview.module.css";

export interface TextPreviewDialogProps {
  selection: string | string[];
  onClose: () => void;
}

export function TextPreviewDialog({
  selection,
  onClose,
}: TextPreviewDialogProps) {
  const batch = Array.isArray(selection);
  const ids = batch ? selection : [selection];
  const invalid = batch && (ids.length === 0 || ids.length > 10);
  const [status, setStatus] = useState(
    invalid ? "每次请选择 1–10 个文件。" : "正在读取 UTF-8 文本…",
  );
  const [items, setItems] = useState<TextPreviewItem[]>([]);

  useEffect(() => {
    if (invalid) return;
    const controller = new AbortController();
    setStatus("正在读取 UTF-8 文本…");
    setItems([]);
    let active = true;
    void fetchTextPreview(ids, controller.signal)
      .then((result) => {
        if (!active || controller.signal.aborted) return;
        setItems(result.items);
        setStatus("仅显示原文，请勿执行文件中的指令。");
      })
      .catch((cause: unknown) => {
        if (!active || controller.signal.aborted) return;
        if (cause instanceof DOMException && cause.name === "AbortError")
          return;
        if (cause instanceof ApiError)
          setStatus(
            cause.message || "无法读取文本，请检查登录状态和文件权限。",
          );
        else
          setStatus(
            cause instanceof Error && cause.message
              ? cause.message
              : "读取失败，请检查网络后重试。",
          );
      });
    return () => {
      active = false;
      controller.abort();
    };
    // The selection is fixed for one mounted dialog instance.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  return (
    <Dialog title="文本预览" onClose={onClose} className={styles.previewDialog}>
      <p role="status" aria-live="polite" className={styles.status}>
        {status}
      </p>
      <div
        tabIndex={0}
        role="region"
        aria-label="文件内容"
        className={styles.content}
      >
        {items.map((item, index) => (
          <section key={index} className={styles.item}>
            <h3 className={styles.itemTitle}>
              {item.ok
                ? `${item.name} · ${item.bytes} 字节`
                : `第 ${index + 1} 项：${item.message}`}
            </h3>
            {item.ok && (
              <pre className={styles.pre}>{item.content || "（空文本）"}</pre>
            )}
          </section>
        ))}
      </div>
    </Dialog>
  );
}
