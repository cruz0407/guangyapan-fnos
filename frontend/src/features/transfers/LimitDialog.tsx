import { useEffect, useRef, useState } from "react";
import { Dialog, useNotify } from "../../shared/ui";
import { errorMessage, formatTransferLimit } from "./format";
import { LIMIT_MAX_KBPS } from "./model";
import {
  ensureTransferSettings,
  saveDownloadDiagnostics,
  saveLimits,
  useTransferSettings,
} from "./settingsStore";
import styles from "./transfers.module.css";

function clampLimit(raw: string): number {
  const n = parseInt(raw, 10);
  if (!Number.isFinite(n) || n < 0) return 0;
  return Math.min(LIMIT_MAX_KBPS, n);
}

export function LimitDialog({ onClose }: { onClose: () => void }) {
  const notify = useNotify();
  const state = useTransferSettings();
  const settings = state.settings;
  const [downloadDraft, setDownloadDraft] = useState(
    String(settings?.download_limit_kbps ?? 0),
  );
  const [uploadDraft, setUploadDraft] = useState(
    String(settings?.upload_limit_kbps ?? 0),
  );
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const [diagBusy, setDiagBusy] = useState(false);
  const busyRef = useRef(false);
  const diagRef = useRef(false);

  useEffect(() => {
    if (state.status === "idle") {
      void ensureTransferSettings().catch(() => {});
    }
  }, [state.status]);

  const storeDownload = settings?.download_limit_kbps ?? 0;
  const storeUpload = settings?.upload_limit_kbps ?? 0;
  useEffect(() => {
    setDownloadDraft(String(storeDownload));
  }, [storeDownload]);
  useEffect(() => {
    setUploadDraft(String(storeUpload));
  }, [storeUpload]);

  const diagnosticsEnabled = settings?.download_diagnostics_enabled === true;

  async function save() {
    if (busyRef.current) return;
    busyRef.current = true;
    setBusy(true);
    setError("");
    const download = clampLimit(downloadDraft);
    const upload = clampLimit(uploadDraft);
    try {
      const saved = await saveLimits(download, upload);
      notify(
        `限速已保存：下载 ${formatTransferLimit(saved.download_limit_kbps)} / 上传 ${formatTransferLimit(saved.upload_limit_kbps)}`,
      );
      onClose();
    } catch (cause) {
      setDownloadDraft(String(storeDownload));
      setUploadDraft(String(storeUpload));
      setError(`保存限速失败：${errorMessage(cause, "保存失败")}`);
      busyRef.current = false;
      setBusy(false);
    }
  }

  async function toggleDiagnostics(desired: boolean) {
    if (diagRef.current) return;
    diagRef.current = true;
    setDiagBusy(true);
    setError("");
    const previous = diagnosticsEnabled;
    try {
      const value = await saveDownloadDiagnostics(desired);
      notify(value ? "已开启下载详情诊断日志" : "已关闭下载详情诊断日志");
    } catch (cause) {
      setError(
        `保存下载详情诊断开关失败：${errorMessage(cause, "保存失败")}（保持${
          previous ? "开启" : "关闭"
        }）`,
      );
    } finally {
      diagRef.current = false;
      setDiagBusy(false);
    }
  }

  return (
    <Dialog
      title="传输限速"
      onClose={() => {
        if (!busyRef.current) onClose();
      }}
    >
      <div className={styles.dialogBody}>
        <p className={styles.footerHint}>
          下载、上传分别按长期平均速率限制，允许短时突发。上传重传计入，秒传不计。填{" "}
          <b>0</b> 表示不限速。保存后立即生效（运行中下载在 250ms
          内按新速率生效），在途上传按下一数据块调整。
        </p>
        <p className={styles.footerHint}>
          当前：下载 {formatTransferLimit(storeDownload)} · 上传{" "}
          {formatTransferLimit(storeUpload)}
        </p>
        <div className={styles.fieldGroup}>
          <label htmlFor="transfer-limit-download">⬇️ 下载限速</label>
          <div className={styles.dialogRow}>
            <input
              id="transfer-limit-download"
              type="number"
              min={0}
              max={LIMIT_MAX_KBPS}
              aria-label="下载限速 KB/s"
              value={downloadDraft}
              onChange={(event) => setDownloadDraft(event.target.value)}
            />
            <span className={styles.footerHint}>KB/s</span>
          </div>
        </div>
        <div className={styles.fieldGroup}>
          <label htmlFor="transfer-limit-upload">⬆️ 上传限速</label>
          <div className={styles.dialogRow}>
            <input
              id="transfer-limit-upload"
              type="number"
              min={0}
              max={LIMIT_MAX_KBPS}
              aria-label="上传限速 KB/s"
              value={uploadDraft}
              onChange={(event) => setUploadDraft(event.target.value)}
            />
            <span className={styles.footerHint}>KB/s</span>
          </div>
        </div>
        <div className={styles.fieldGroup}>
          <label className={styles.checkboxRow}>
            <input
              type="checkbox"
              aria-label="开启下载详情诊断日志"
              checked={diagnosticsEnabled}
              disabled={diagBusy}
              onChange={(event) => void toggleDiagnostics(event.target.checked)}
            />
            <span>
              开启下载详情诊断日志（默认关闭；仅保存此开关，不影响其它设置）
            </span>
          </label>
        </div>
        {error ? (
          <p role="alert" className={styles.errorText}>
            {error}
          </p>
        ) : null}
        <footer className={styles.dialogFooter}>
          <button
            type="button"
            className={styles.primary}
            disabled={busy}
            onClick={() => void save()}
          >
            {busy ? "正在保存..." : "保存限速"}
          </button>
        </footer>
      </div>
    </Dialog>
  );
}
