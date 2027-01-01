import { useState, useId, type FormEvent } from "react";
import { Dialog } from "../../shared/ui";
import { validateFolderName } from "./model";
import { FolderIcon } from "./icons";

export interface CreateFolderDialogProps {
  parentPath: string;
  onSubmit: (name: string) => Promise<{ ok: boolean; error?: string }>;
  onClose: () => void;
}

export function CreateFolderDialog({
  parentPath,
  onSubmit,
  onClose,
}: CreateFolderDialogProps) {
  const formId = useId();
  const [name, setName] = useState("");
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);

  async function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (busy) return;
    const validation = validateFolderName(name);
    if (validation) {
      setError(validation);
      return;
    }
    setError("");
    setBusy(true);
    try {
      const result = await onSubmit(name.trim());
      if (!result.ok) {
        setError(result.error || "创建失败");
        setBusy(false);
      }
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : "创建失败");
      setBusy(false);
    }
  }

  return (
    <Dialog
      title="新建网盘文件夹"
      width="440px"
      busy={busy}
      action={
        <button
          form={formId}
          className="btn-primary"
          type="submit"
          disabled={busy}
        >
          {busy ? "创建中…" : "确定"}
        </button>
      }
      onClose={() => {
        if (!busy) onClose();
      }}
    >
      <form id={formId} className="legacy-stack" onSubmit={submit}>
        <p>
          <FolderIcon /> 创建位置：{parentPath}
        </p>
        <label className="legacy-field">
          文件夹名称
          <input
            name="folderName"
            aria-label="文件夹名称"
            type="text"
            maxLength={255}
            className="form-input"
            value={name}
            onChange={(event) => setName(event.target.value)}
            disabled={busy}
          />
        </label>
        {error && <p role="alert">{error}</p>}
      </form>
    </Dialog>
  );
}
