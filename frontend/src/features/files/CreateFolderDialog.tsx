import { useState } from "react";
import { Dialog } from "../../shared/ui";
import { validateFolderName } from "./model";
import { FolderPlusIcon } from "./icons";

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
  const [name, setName] = useState("");
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);

  async function submit() {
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

  const header = (
    <div
      className="modal-header"
      style={{
        borderBottom: "1px solid var(--border-subtle)",
        paddingBottom: "12px",
        marginBottom: "14px",
      }}
    >
      <div
        style={{
          display: "flex",
          alignItems: "center",
          gap: "8px",
          fontWeight: 700,
          fontSize: "15px",
          color: "var(--brand)",
        }}
      >
        <FolderPlusIcon />
        <span id="createCloudFolderModalTitle" role="heading" aria-level={2}>
          新建网盘文件夹
        </span>
      </div>
      <button
        type="button"
        className="close-btn"
        aria-label="关闭"
        onClick={() => {
          if (!busy) onClose();
        }}
      >
        &times;
      </button>
    </div>
  );

  return (
    <Dialog
      header={header}
      labelledBy="createCloudFolderModalTitle"
      backdropId="createCloudFolderModal"
      onClose={() => {
        if (!busy) onClose();
      }}
      modalStyle={{
        width: "440px",
        maxWidth: "95vw",
        borderRadius: "14px",
        padding: "22px",
      }}
      raw
      hideCancel
      busy={busy}
      footerStyle={{
        display: "flex",
        justifyContent: "flex-end",
        gap: "10px",
        marginTop: "18px",
        borderTop: "1px solid var(--border-subtle)",
        paddingTop: "14px",
      }}
      footer={
        <>
          <button
            type="button"
            className="btn-secondary"
            disabled={busy}
            onClick={onClose}
          >
            取消
          </button>
          <button
            type="button"
            className="btn-primary"
            id="submitCreateCloudFolderBtn"
            disabled={busy}
            onClick={() => void submit()}
            style={{ padding: "7px 20px" }}
          >
            {busy ? "创建中..." : "确定"}
          </button>
        </>
      }
    >
      <div>
        <div
          style={{
            fontSize: "13px",
            color: "var(--text-muted)",
            marginBottom: "12px",
            wordBreak: "break-all",
          }}
          id="createCloudFolderModalLocation"
        >
          创建位置：{parentPath}
        </div>
        <div
          style={{
            display: "flex",
            flexDirection: "column",
            gap: "6px",
          }}
        >
          <label
            htmlFor="createCloudFolderNameInput"
            style={{
              fontSize: "13px",
              fontWeight: 500,
              color: "var(--text)",
            }}
          >
            文件夹名称
          </label>
          <input
            type="text"
            id="createCloudFolderNameInput"
            name="folderName"
            className="form-input"
            placeholder="请输入文件夹名称"
            maxLength={255}
            autoComplete="off"
            value={name}
            disabled={busy}
            onChange={(event) => setName(event.target.value)}
            onKeyDown={(event) => {
              if (event.key === "Enter") void submit();
            }}
            style={{ width: "100%", boxSizing: "border-box" }}
          />
          {error && (
            <div
              role="alert"
              id="createCloudFolderErrorHint"
              style={{
                fontSize: "12px",
                color: "#ef4444",
                display: "block",
                marginTop: "2px",
              }}
            >
              {error}
            </div>
          )}
        </div>
      </div>
    </Dialog>
  );
}
