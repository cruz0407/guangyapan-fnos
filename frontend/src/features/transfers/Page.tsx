import { useCallback, useEffect, useLayoutEffect, useState } from "react";
import { useNotify } from "../../shared/ui";
import { UploadsPanel } from "../uploads/Page";
import { DownloadsSection, type TransferCounts } from "./DownloadsSection";
import { errorMessage, formatTransferLimit } from "./format";
import { Icon } from "./icons";
import { LimitDialog } from "./LimitDialog";
import { ensureTransferSettings, useTransferSettings } from "./settingsStore";
import {
  consumeRequestedTransfersDirection,
  setTransfersTabMode,
} from "./tabMode";
import { usePickCloudFolder } from "../../app/folderPickerContext";
import { publishUploadsActive } from "../../app/transferBadge";

export default function TransfersPage() {
  const notify = useNotify();
  const settingsState = useTransferSettings();
  const settings = settingsState.settings;
  const [direction, setDirection] = useState<"download" | "upload">(
    () => consumeRequestedTransfersDirection() ?? "download",
  );
  const [uploadTarget, setUploadTarget] = useState({
    parentId: "",
    label: "全部文件",
  });
  const pickCloudFolder = usePickCloudFolder();
  const [limitOpen, setLimitOpen] = useState(false);
  const [settingsError, setSettingsError] = useState("");
  const [counts, setCounts] = useState<TransferCounts>({
    downloadsActive: 0,
    downloadsDone: 0,
    uploadsActive: 0,
    uploadsDone: 0,
  });

  useLayoutEffect(() => {
    setTransfersTabMode(direction);
    return () => setTransfersTabMode("unmounted");
  }, [direction]);

  useEffect(() => {
    if (settingsState.status === "idle") {
      void ensureTransferSettings().catch((cause: unknown) => {
        setSettingsError(errorMessage(cause, "读取设置失败"));
      });
    }
  }, [settingsState.status]);

  const handleCounts = useCallback((next: TransferCounts) => {
    setCounts((previous) =>
      previous.downloadsActive === next.downloadsActive &&
      previous.downloadsDone === next.downloadsDone &&
      previous.uploadsActive === next.uploadsActive &&
      previous.uploadsDone === next.uploadsDone
        ? previous
        : next,
    );
  }, []);

  useEffect(() => {
    if (direction !== "upload") return;
    publishUploadsActive(counts.uploadsActive);
    return () => publishUploadsActive(null);
  }, [direction, counts.uploadsActive]);

  const chooseUploadTarget = useCallback(async () => {
    const picked = await pickCloudFolder(
      "选择上传目标目录",
      uploadTarget.parentId,
      uploadTarget.label,
    );
    if (picked) {
      setUploadTarget({ parentId: picked.id, label: picked.path });
    }
  }, [pickCloudFolder, uploadTarget.parentId, uploadTarget.label]);

  const handleUploadActive = useCallback((active: number) => {
    setCounts((previous) =>
      previous.uploadsActive === active
        ? previous
        : { ...previous, uploadsActive: active },
    );
  }, []);

  async function retrySettings() {
    setSettingsError("");
    try {
      await ensureTransferSettings(true);
    } catch (cause) {
      const message = errorMessage(cause, "读取设置失败");
      setSettingsError(message);
      notify(`读取传输设置失败：${message}`);
    }
  }

  const downloadLimit = settings?.download_limit_kbps ?? 0;
  const uploadLimit = settings?.upload_limit_kbps ?? 0;

  return (
    <div className="official-card">
      <h1 className="sr-only">传输任务</h1>
      <div className="transfer-toolbar">
        <div className="transfer-types" role="group" aria-label="传输方向">
          <button
            type="button"
            id="transferTypeDlBtn"
            aria-pressed={direction === "download"}
            aria-controls="transferDownloadSection"
            onClick={() => setDirection("download")}
          >
            <Icon name="download" /> 本地下载
            {counts.downloadsActive > 0 ? (
              <span id="badgeActiveDlCount">{counts.downloadsActive}</span>
            ) : null}
          </button>
          <button
            type="button"
            id="transferTypeUpBtn"
            aria-pressed={direction === "upload"}
            aria-controls="transferUploadSection"
            onClick={() => setDirection("upload")}
          >
            <Icon name="upload" /> 网盘上传
            {counts.uploadsActive > 0 ? (
              <span id="badgeActiveUpCount">{counts.uploadsActive}</span>
            ) : null}
          </button>
        </div>
        <button
          type="button"
          id="transferLimitChip"
          title="调整下载和上传限速"
          aria-haspopup="dialog"
          onClick={() => setLimitOpen(true)}
        >
          <Icon name="settings" />
          <span id="transferLimitSummary">
            下载 {formatTransferLimit(downloadLimit)} · 上传{" "}
            {formatTransferLimit(uploadLimit)}
          </span>
          <strong>调整</strong>
        </button>
      </div>

      {settingsError ? (
        <div
          role="alert"
          className="legacy-alert"
          style={{ margin: "8px 20px 0" }}
        >
          <p style={{ margin: 0 }}>读取传输设置失败：{settingsError}</p>
          <button
            type="button"
            className="btn-secondary btn-sm"
            onClick={() => void retrySettings()}
          >
            重试
          </button>
        </div>
      ) : null}

      {direction === "download" ? (
        <div id="transferDownloadSection">
          <DownloadsSection onCounts={handleCounts} />
        </div>
      ) : (
        <div id="transferUploadSection">
          <UploadsPanel
            target={uploadTarget}
            onChooseTarget={() => void chooseUploadTarget()}
            onActiveCount={handleUploadActive}
            onOpenTransfers={() => setDirection("upload")}
          />
        </div>
      )}

      {limitOpen ? <LimitDialog onClose={() => setLimitOpen(false)} /> : null}
    </div>
  );
}
