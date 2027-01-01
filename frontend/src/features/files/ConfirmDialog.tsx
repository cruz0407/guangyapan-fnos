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
      width="460px"
      busy={busy}
      onClose={onCancel}
      action={
        <button
          type="button"
          className={danger ? "btn-danger" : "btn-primary"}
          disabled={busy}
          onClick={onConfirm}
        >
          {busy ? "处理中…" : confirmLabel}
        </button>
      }
    >
      <div>{children}</div>
      {error && (
        <p role="alert" className="legacy-error">
          {error}
        </p>
      )}
    </Dialog>
  );
}
