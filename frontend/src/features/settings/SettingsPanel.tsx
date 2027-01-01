import { useEffect, useId, useRef, useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { useNotify } from "../../shared/ui";
import { saveSettingsPatch } from "./api";
import { SETTINGS_QUERY_KEY } from "./hooks";
import {
  buildGeneralPatch,
  buildTransferPatch,
  formatDownloadConnections,
  formatTransferLimit,
  mergeSettings,
  patchIsEmpty,
  toFormValues,
  transferLimitStatusText,
  type Settings,
  type SettingsFormValues,
  type SettingsPatch,
} from "./model";

export interface SettingsPanelProps {
  settings: Settings | null;
  loading: boolean;
  error: string;
  onRetry: () => void;
  onPickFolder?: (
    currentPath: string,
  ) => Promise<string | null> | string | null;
}

function errorMessageOf(error: unknown, fallback: string): string {
  if (error instanceof Error && error.message) return error.message;
  return fallback;
}

type GeneralForm = Pick<
  SettingsFormValues,
  "downloadDir" | "maxConcurrentDownloads" | "filePageSize"
>;
type TransferForm = Pick<
  SettingsFormValues,
  | "downloadLimitKbps"
  | "uploadLimitKbps"
  | "downloadBufferKb"
  | "downloadConnections"
>;

function generalOf(values: SettingsFormValues): GeneralForm {
  return {
    downloadDir: values.downloadDir,
    maxConcurrentDownloads: values.maxConcurrentDownloads,
    filePageSize: values.filePageSize,
  };
}

function transferOf(values: SettingsFormValues): TransferForm {
  return {
    downloadLimitKbps: values.downloadLimitKbps,
    uploadLimitKbps: values.uploadLimitKbps,
    downloadBufferKb: values.downloadBufferKb,
    downloadConnections: values.downloadConnections,
  };
}

function generalKey(values: GeneralForm): string {
  return [
    values.downloadDir,
    values.maxConcurrentDownloads,
    values.filePageSize,
  ].join("\u001f");
}

function transferKey(values: TransferForm): string {
  return [
    values.downloadLimitKbps,
    values.uploadLimitKbps,
    values.downloadBufferKb,
    values.downloadConnections,
  ].join("\u001f");
}

export function SettingsPanel({
  settings,
  loading,
  error,
  onRetry,
  onPickFolder,
}: SettingsPanelProps) {
  const notify = useNotify();
  const client = useQueryClient();
  const baseId = useId();
  const [generalForm, setGeneralForm] = useState<GeneralForm | null>(null);
  const [generalBaseline, setGeneralBaseline] = useState<GeneralForm | null>(
    null,
  );
  const [transferForm, setTransferForm] = useState<TransferForm | null>(null);
  const [transferBaseline, setTransferBaseline] = useState<TransferForm | null>(
    null,
  );
  const [generalBusy, setGeneralBusy] = useState(false);
  const [transferBusy, setTransferBusy] = useState(false);
  const [generalError, setGeneralError] = useState("");
  const [transferError, setTransferError] = useState("");
  const [diagEnabled, setDiagEnabled] = useState(false);
  const [diagBusy, setDiagBusy] = useState(false);
  const [diagError, setDiagError] = useState("");

  const aliveRef = useRef(true);
  const generalBusyRef = useRef(false);
  const transferBusyRef = useRef(false);
  const diagBusyRef = useRef(false);
  const generalControllerRef = useRef<AbortController | null>(null);
  const transferControllerRef = useRef<AbortController | null>(null);
  const diagControllerRef = useRef<AbortController | null>(null);
  const pathRef = useRef<HTMLInputElement | null>(null);
  const bufferRef = useRef<HTMLInputElement | null>(null);
  const connectionsRef = useRef<HTMLInputElement | null>(null);
  const generalFormRef = useRef<GeneralForm | null>(null);
  const transferFormRef = useRef<TransferForm | null>(null);
  const generalBaselineRef = useRef<GeneralForm | null>(null);
  const transferBaselineRef = useRef<TransferForm | null>(null);

  const persisted = settings ? toFormValues(settings) : null;
  const persistedGeneral = persisted ? generalOf(persisted) : null;
  const persistedTransfer = persisted ? transferOf(persisted) : null;
  const persistedGeneralKey = persistedGeneral
    ? generalKey(persistedGeneral)
    : "";
  const persistedTransferKey = persistedTransfer
    ? transferKey(persistedTransfer)
    : "";

  useEffect(() => {
    aliveRef.current = true;
    return () => {
      aliveRef.current = false;
      generalControllerRef.current?.abort();
      transferControllerRef.current?.abort();
      diagControllerRef.current?.abort();
    };
  }, []);

  function applyGeneral(next: GeneralForm | null) {
    generalFormRef.current = next;
    setGeneralForm(next);
  }

  function applyTransfer(next: TransferForm | null) {
    transferFormRef.current = next;
    setTransferForm(next);
  }

  function applyGeneralBaseline(next: GeneralForm | null) {
    generalBaselineRef.current = next;
    setGeneralBaseline(next);
  }

  function applyTransferBaseline(next: TransferForm | null) {
    transferBaselineRef.current = next;
    setTransferBaseline(next);
  }

  // Per-section sync: a saved change (or failed save) in one section must not
  // wipe an unsaved draft in the other section (legacy parity: typing a limit
  // then editing page size and saving only the general section preserves it).
  useEffect(() => {
    if (!persistedGeneral) return;
    const draft = generalFormRef.current;
    const baseline = generalBaselineRef.current;
    applyGeneralBaseline(persistedGeneral);
    if (!draft || !baseline || generalKey(draft) === generalKey(baseline)) {
      applyGeneral(draft ? { ...persistedGeneral } : { ...persistedGeneral });
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [persistedGeneralKey]);

  useEffect(() => {
    if (!persistedTransfer) return;
    const draft = transferFormRef.current;
    const baseline = transferBaselineRef.current;
    applyTransferBaseline(persistedTransfer);
    if (!draft || !baseline || transferKey(draft) === transferKey(baseline)) {
      applyTransfer({ ...persistedTransfer });
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [persistedTransferKey]);

  useEffect(() => {
    setDiagEnabled(settings?.download_diagnostics_enabled === true);
  }, [settings?.download_diagnostics_enabled]);

  const form: SettingsFormValues | null =
    generalForm && transferForm ? { ...generalForm, ...transferForm } : null;
  const baseline: SettingsFormValues | null =
    generalBaseline && transferBaseline
      ? { ...generalBaseline, ...transferBaseline }
      : null;

  function updateGeneral<K extends keyof GeneralForm>(
    key: K,
    value: GeneralForm[K],
  ) {
    const previous = generalFormRef.current;
    if (!previous) return;
    const next = { ...previous, [key]: value };
    generalFormRef.current = next;
    setGeneralForm(next);
  }

  function updateTransfer<K extends keyof TransferForm>(
    key: K,
    value: TransferForm[K],
  ) {
    const previous = transferFormRef.current;
    if (!previous) return;
    const next = { ...previous, [key]: value };
    transferFormRef.current = next;
    setTransferForm(next);
  }

  function focusInvalid(field: string) {
    if (field === "downloadDir") pathRef.current?.focus();
    else if (field === "buffer") bufferRef.current?.focus();
    else if (field === "connections") connectionsRef.current?.focus();
  }

  async function pickFolder() {
    if (!form || !onPickFolder) return;
    try {
      const picked = await onPickFolder(form.downloadDir);
      if (typeof picked === "string" && picked) {
        updateGeneral("downloadDir", picked);
        setGeneralError("");
      }
    } catch (failure) {
      setGeneralError(`选择目录失败: ${errorMessageOf(failure, "请重试")}`);
    }
  }

  async function submitGeneral() {
    if (generalBusyRef.current || !form || !settings) return;
    const result = buildGeneralPatch(form, settings);
    if (!result.ok) {
      setGeneralError(result.message);
      focusInvalid(result.field);
      return;
    }
    if (patchIsEmpty(result.patch)) {
      setGeneralError("");
      notify("没有需要保存的更改");
      return;
    }
    generalBusyRef.current = true;
    setGeneralBusy(true);
    setGeneralError("");
    generalControllerRef.current?.abort();
    const controller = new AbortController();
    generalControllerRef.current = controller;
    try {
      const saved = await saveSettingsPatch(result.patch, controller.signal);
      if (!aliveRef.current || controller.signal.aborted) return;
      client.setQueryData<Settings>(SETTINGS_QUERY_KEY, (previous) =>
        previous ? mergeSettings(previous, saved, result.patch) : previous,
      );
      const savedGeneral: GeneralForm = {
        downloadDir: result.normalized.downloadDir,
        maxConcurrentDownloads: String(
          result.normalized.maxConcurrentDownloads,
        ),
        filePageSize: String(result.normalized.filePageSize),
      };
      applyGeneralBaseline(savedGeneral);
      applyGeneral({ ...savedGeneral });
      notify("NAS 下载目录、并发与分页设置已保存");
    } catch (failure) {
      if (!aliveRef.current || controller.signal.aborted) return;
      const message = errorMessageOf(failure, "请重试");
      setGeneralError(`保存失败: ${message}`);
      const sectionBaseline = generalBaselineRef.current;
      if (sectionBaseline) applyGeneral({ ...sectionBaseline });
    } finally {
      if (aliveRef.current && !controller.signal.aborted) {
        generalBusyRef.current = false;
        setGeneralBusy(false);
      }
    }
  }

  async function submitTransfer() {
    if (transferBusyRef.current || !form || !settings) return;
    const result = buildTransferPatch(form, settings);
    if (!result.ok) {
      setTransferError(result.message);
      focusInvalid(result.field);
      return;
    }
    if (patchIsEmpty(result.patch)) {
      setTransferError("");
      notify("没有需要保存的更改");
      return;
    }
    transferBusyRef.current = true;
    setTransferBusy(true);
    setTransferError("");
    transferControllerRef.current?.abort();
    const controller = new AbortController();
    transferControllerRef.current = controller;
    try {
      const saved = await saveSettingsPatch(result.patch, controller.signal);
      if (!aliveRef.current || controller.signal.aborted) return;
      client.setQueryData<Settings>(SETTINGS_QUERY_KEY, (previous) =>
        previous ? mergeSettings(previous, saved, result.patch) : previous,
      );
      const savedTransfer: TransferForm = {
        downloadLimitKbps: String(result.normalized.downloadLimitKbps),
        uploadLimitKbps: String(result.normalized.uploadLimitKbps),
        downloadBufferKb: String(result.normalized.downloadBufferKb),
        downloadConnections: String(result.normalized.downloadConnections),
      };
      applyTransferBaseline(savedTransfer);
      applyTransfer({ ...savedTransfer });
      notify(
        `限速已保存：下载 ${formatTransferLimit(result.normalized.downloadLimitKbps)} / 上传 ${formatTransferLimit(result.normalized.uploadLimitKbps)} · 缓冲 ${result.normalized.downloadBufferKb} KB · 连接 ${formatDownloadConnections(result.normalized.downloadConnections)}`,
      );
    } catch (failure) {
      if (!aliveRef.current || controller.signal.aborted) return;
      const message = errorMessageOf(failure, "请重试");
      setTransferError(`保存限速失败: ${message}`);
      const sectionBaseline = transferBaselineRef.current;
      if (sectionBaseline) applyTransfer({ ...sectionBaseline });
    } finally {
      if (aliveRef.current && !controller.signal.aborted) {
        transferBusyRef.current = false;
        setTransferBusy(false);
      }
    }
  }

  async function toggleDiagnostics(desired: boolean) {
    if (diagBusyRef.current) return;
    const previous = diagEnabled;
    diagBusyRef.current = true;
    setDiagBusy(true);
    setDiagError("");
    diagControllerRef.current?.abort();
    const controller = new AbortController();
    diagControllerRef.current = controller;
    const patch: SettingsPatch = { download_diagnostics_enabled: desired };
    try {
      const saved = await saveSettingsPatch(patch, controller.signal);
      if (!aliveRef.current || controller.signal.aborted) return;
      if (typeof saved.download_diagnostics_enabled !== "boolean")
        throw new Error("设置响应格式异常");
      const next = saved.download_diagnostics_enabled;
      client.setQueryData<Settings>(SETTINGS_QUERY_KEY, (current) =>
        current
          ? mergeSettings(
              current,
              { ...saved, download_diagnostics_enabled: next },
              patch,
            )
          : current,
      );
      setDiagEnabled(next);
      notify(next ? "已开启下载详情诊断日志" : "已关闭下载详情诊断日志");
    } catch (failure) {
      if (!aliveRef.current || controller.signal.aborted) return;
      const message = errorMessageOf(failure, "请重试");
      setDiagEnabled(previous);
      setDiagError(`保存下载详情诊断开关失败: ${message}`);
      notify(`保存下载详情诊断开关失败: ${message}`);
    } finally {
      if (aliveRef.current && !controller.signal.aborted) {
        diagBusyRef.current = false;
        setDiagBusy(false);
      }
    }
  }

  if (!settings) {
    if (loading)
      return (
        <section className="setting-card">
          <h2>系统设置</h2>
          <p role="status">正在读取设置…</p>
        </section>
      );
    if (error)
      return (
        <section className="setting-card">
          <h2>系统设置</h2>
          <div className="legacy-alert" role="alert">
            <span>加载设置失败：{error}</span>
            <button
              type="button"
              className="btn-secondary btn-sm"
              onClick={onRetry}
            >
              重试加载设置
            </button>
          </div>
        </section>
      );
    return null;
  }

  if (!form || !baseline) {
    return (
      <section className="setting-card">
        <h2>系统设置</h2>
        <p role="status">正在读取设置…</p>
      </section>
    );
  }

  const bufferHintId = `${baseId}-diag-hint`;

  return (
    <>
      {error && (
        <div className="legacy-alert" role="alert">
          <span>设置刷新失败：{error}</span>
          <button
            type="button"
            className="btn-secondary btn-sm"
            onClick={onRetry}
          >
            重试加载设置
          </button>
        </div>
      )}

      <section
        className="setting-card"
        aria-labelledby={`${baseId}-general-title`}
      >
        <h2 className="setting-card-title" id={`${baseId}-general-title`}>
          NAS 落地下载目录与并发控制
        </h2>
        <p>
          指定光鸭网盘文件下载至飞牛 NAS
          的本地共享文件夹路径，并设置最大同时下载个数。
        </p>
        <div className="legacy-field">
          <label htmlFor={`${baseId}-download-dir`}>NAS 本地下载目录</label>
          <div className="legacy-path-row">
            <input
              ref={pathRef}
              id={`${baseId}-download-dir`}
              type="text"
              aria-label="NAS 本地下载目录"
              placeholder="/vol1/1000/下载/光鸭网盘"
              value={form.downloadDir}
              onChange={(event) => {
                updateGeneral("downloadDir", event.target.value);
                setGeneralError("");
              }}
            />
            {onPickFolder && (
              <button
                type="button"
                className="btn-secondary btn-sm"
                onClick={() => void pickFolder()}
              >
                浏览...
              </button>
            )}
          </div>
        </div>
        <div className="legacy-number-row">
          <div className="legacy-number-copy">
            <span className="legacy-item-title">最大同时下载个数限制</span>
            <span className="legacy-item-hint">
              超出数量的任务自动排队，前序完成后自动接力（可手动输入 1 ~ 16）
            </span>
          </div>
          <div className="legacy-number-control">
            <input
              id={`${baseId}-max-downloads`}
              type="number"
              aria-label="最大同时下载个数"
              min={1}
              max={16}
              value={form.maxConcurrentDownloads}
              onChange={(event) => {
                updateGeneral("maxConcurrentDownloads", event.target.value);
                setGeneralError("");
              }}
            />
            <span>个</span>
          </div>
        </div>
        <div className="legacy-number-row">
          <div className="legacy-number-copy">
            <span className="legacy-item-title">文件列表每页显示数量</span>
            <span className="legacy-item-hint">
              可设为 10、20、50、100 或任意自定义条数（输入 0 代表单页全部显示）
            </span>
          </div>
          <div className="legacy-number-control">
            <input
              id={`${baseId}-page-size`}
              type="number"
              aria-label="文件列表每页显示数量"
              min={0}
              max={5000}
              value={form.filePageSize}
              onChange={(event) => {
                updateGeneral("filePageSize", event.target.value);
                setGeneralError("");
              }}
            />
            <span>条/页</span>
          </div>
        </div>
        {generalError && (
          <p role="alert" className="legacy-error">
            {generalError}
          </p>
        )}
        <div className="legacy-row" style={{ justifyContent: "space-between" }}>
          <label
            className="legacy-row"
            style={{
              gap: 6,
              fontSize: 12,
              color: "var(--text-muted)",
              cursor: "pointer",
            }}
          >
            <input
              type="checkbox"
              id={`${baseId}-set-default`}
              defaultChecked
            />{" "}
            同时设为默认保存路径
          </label>
          <button
            type="button"
            className="btn-primary btn-sm"
            disabled={generalBusy}
            onClick={() => void submitGeneral()}
          >
            {generalBusy ? "保存中..." : "保存配置"}
          </button>
        </div>
        {settings.config_path && (
          <div
            style={{
              marginTop: 10,
              padding: "8px 10px",
              background: "rgba(16, 185, 129, 0.08)",
              borderRadius: 6,
              border: "1px solid rgba(16, 185, 129, 0.25)",
              display: "flex",
              alignItems: "center",
              justifyContent: "space-between",
              gap: 6,
              flexWrap: "wrap",
              fontSize: 11.5,
            }}
          >
            <div
              style={{
                display: "flex",
                alignItems: "center",
                gap: 6,
                color: "var(--success-ink)",
                fontWeight: 500,
              }}
            >
              <span>🛡️ 永久保留保护已开启</span>
              <span style={{ color: "var(--text-muted)", fontSize: 11 }}>
                (版本更新将自动保留下载与STRM配置)
              </span>
            </div>
            <div
              className="legacy-config-notice"
              id="settingConfigPathNotice"
              title={`当前持久化配置路径: ${settings.config_path}`}
            >
              {settings.config_path}
            </div>
          </div>
        )}
      </section>

      <section
        className="setting-card"
        aria-labelledby={`${baseId}-transfer-title`}
      >
        <h2 className="setting-card-title" id={`${baseId}-transfer-title`}>
          🚦 传输限速
        </h2>
        <p>
          限制光鸭网盘下载 / 上传占用的带宽，所有任务合计生效；0 表示不限速。
        </p>
        <div className="legacy-number-row">
          <div className="legacy-number-copy">
            <span className="legacy-item-title">⬇️ 下载限速</span>
            <span className="legacy-item-hint">
              所有下载任务合计不超过该值；多连接分片仍受此合计限速，保存后运行中任务
              250ms 内按新速率生效
            </span>
          </div>
          <div className="legacy-number-control">
            <input
              id={`${baseId}-download-limit`}
              type="number"
              aria-label="下载限速 KB/s"
              min={0}
              max={1048576}
              value={form.downloadLimitKbps}
              onChange={(event) => {
                updateTransfer("downloadLimitKbps", event.target.value);
                setTransferError("");
              }}
            />
            <span>KB/s</span>
          </div>
        </div>
        <div className="legacy-number-row">
          <div className="legacy-number-copy">
            <span className="legacy-item-title">⬆️ 上传限速</span>
            <span className="legacy-item-hint">
              按长期平均速率，所有上传任务合计不超过该值；0
              表示不限速。允许短时突发，重传计入，秒传不计。
            </span>
          </div>
          <div className="legacy-number-control">
            <input
              id={`${baseId}-upload-limit`}
              type="number"
              aria-label="上传限速 KB/s"
              min={0}
              max={1048576}
              value={form.uploadLimitKbps}
              onChange={(event) => {
                updateTransfer("uploadLimitKbps", event.target.value);
                setTransferError("");
              }}
            />
            <span>KB/s</span>
          </div>
        </div>
        <div className="legacy-number-row">
          <div className="legacy-number-copy">
            <span className="legacy-item-title">🧮 下载缓冲上限</span>
            <span className="legacy-item-hint">
              仅限速时作为每任务批量令牌桶上限；越大越少限速器开销，但内存和进度刷新延迟增加（64-8192
              KB，默认 512）
            </span>
          </div>
          <div className="legacy-number-control">
            <input
              ref={bufferRef}
              id={`${baseId}-buffer`}
              type="number"
              aria-label="下载缓冲上限 KB"
              min={64}
              max={8192}
              step={64}
              value={form.downloadBufferKb}
              onChange={(event) => {
                updateTransfer("downloadBufferKb", event.target.value);
                setTransferError("");
              }}
            />
            <span>KB</span>
          </div>
        </div>
        <div className="legacy-number-row">
          <div className="legacy-number-copy">
            <span className="legacy-item-title">
              🔀 下载连接数（多连接 Range 分片）
            </span>
            <span className="legacy-item-hint">
              多连接 Range 分片，仅支持 Range
              的大文件生效，仍受总下载限速；连接越多占用更多连接/内存；0
              自动（0-16，默认 0）
            </span>
          </div>
          <div className="legacy-number-control">
            <input
              ref={connectionsRef}
              id={`${baseId}-connections`}
              type="number"
              aria-label="下载连接数"
              min={0}
              max={16}
              step={1}
              value={form.downloadConnections}
              onChange={(event) => {
                updateTransfer("downloadConnections", event.target.value);
                setTransferError("");
              }}
            />
            <span>连接</span>
          </div>
        </div>
        <div className="legacy-item-header">
          <div className="legacy-number-copy">
            <label htmlFor={`${baseId}-diag`} className="legacy-item-title">
              📝 下载详情诊断日志（调试）
            </label>
            <span id={bufferHintId} className="legacy-item-hint">
              默认关闭。开启后仅为进行中的下载任务在日志中心每秒记录一条脱敏诊断，并在限速变化、暂停、继续、完成、失败与取消时追加汇总，便于排查速度波动；不记录下载地址或凭据。关闭时仍保留普通下载开始/完成/暂停/取消日志。
            </span>
          </div>
          <input
            id={`${baseId}-diag`}
            type="checkbox"
            role="switch"
            aria-label="下载详情诊断日志"
            aria-describedby={bufferHintId}
            className="btn-icon"
            checked={diagEnabled}
            disabled={diagBusy}
            onChange={(event) => void toggleDiagnostics(event.target.checked)}
          />
        </div>
        {diagError && (
          <p role="alert" className="legacy-error">
            {diagError}
          </p>
        )}
        {transferError && (
          <p role="alert" className="legacy-error">
            {transferError}
          </p>
        )}
        <div className="legacy-row">
          <span className="legacy-status-line" role="status" aria-live="polite">
            {transferLimitStatusText(settings)}
          </span>
          <button
            type="button"
            className="btn-primary btn-sm"
            disabled={transferBusy}
            onClick={() => void submitTransfer()}
          >
            {transferBusy ? "保存中..." : "保存限速"}
          </button>
        </div>
      </section>
    </>
  );
}
