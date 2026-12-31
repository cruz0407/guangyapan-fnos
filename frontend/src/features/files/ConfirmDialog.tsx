import type { ReactNode } from "react";
import { Dialog } from "../../shared/ui";

export interface ConfirmDialogProps {
  title: string;
  children: ReactNode;
  confirmLabel: string;
  danger?: boolean;
  busy?: boolean;
  error?: string;
  onConfirm: () => void;
  onCancel: () => void;
}

export function ConfirmDialog({
  title,
  children,
  confirmLabel,
  danger = false,
  busy = false,
  error = "",
  onConfirm,
  onCancel,
}: ConfirmDialogProps) {
  return (
    <Dialog
      title={title}
      onClose={() => {
        if (!busy) onCancel();
      }}
    >
      <div>{children}</div>
      {error && <p role="alert">{error}</p>}
      <button
        type="button"
        className={danger ? "danger" : "primary"}
        disabled={busy}
        onClick={onConfirm}
      >
        {busy ? "处理中…" : confirmLabel}
      </button>
    </Dialog>
  );
}
