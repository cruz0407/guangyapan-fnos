import { Fragment, useEffect, useState } from "react";
import { Dialog } from "../../shared/ui";
import { ApiError } from "../../api/transport";
import { fetchTextPreview, type TextPreviewItem } from "./api";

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

  // Legacy closed and cleared the preview on pagehide so a back/forward
  // cache entry never restores the viewed file contents.
  useEffect(() => {
    function onPageHide() {
      setItems([]);
      setStatus("");
      onClose();
    }
    window.addEventListener("pagehide", onPageHide);
    return () => window.removeEventListener("pagehide", onPageHide);
  }, [onClose]);

  const header = (
    <header>
      <strong id="textPreviewTitle" role="heading" aria-level={2}>
        文本预览
      </strong>
      <button type="button" className="btn-secondary" onClick={onClose}>
        关闭
      </button>
    </header>
  );

  return (
    <Dialog
      header={header}
      labelledBy="textPreviewTitle"
      backdropId="textPreviewBackdrop"
      modalId="textPreviewDialog"
      onClose={onClose}
      raw
      hideCancel
      modalStyle={{ gap: "0" }}
    >
      <div id="textPreviewStatus" role="status" aria-live="polite">
        {status}
      </div>
      <div
        id="textPreviewBody"
        tabIndex={0}
        role="region"
        aria-label="文件内容"
        translate="no"
      >
        {items.map((item, index) => (
          <Fragment key={index}>
            <h3>
              {item.ok
                ? `${item.name} · ${item.bytes} 字节`
                : `第 ${index + 1} 项：${item.message}`}
            </h3>
            {item.ok && <pre>{item.content || "（空文本）"}</pre>}
          </Fragment>
        ))}
      </div>
    </Dialog>
  );
}
