import { useEffect, useMemo, useRef, useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { sharedPollGroup, useGroupedPolledQuery } from "../../shared/pollGroup";
import { Dialog, useNotify } from "../../shared/ui";
import {
  clearStrmCache,
  clearStrmFiles,
  cancelStrmSync,
  fetchStrmConfig,
  startStrmSync,
  updateStrmConfig,
} from "./api";
import {
  activityText,
  autoBaseUrl,
  buildAccessUrl,
  configPayloadFromForm,
  copyText,
  errorMessage,
  formFromConfig,
  formsEqual,
  safeStreamUrl,
  startButtonState,
  statsOf,
  statusBadge,
  STRM_QUERY_KEY,
  syncRequestFromForm,
  type StrmForm,
  type StrmPayload,
  type StrmRecentFile,
} from "./model";
import { FolderPicker } from "../cloud/FolderPicker";
import { useStrmPollOwner, type StrmPollOwnerState } from "./pollContext";

const POLL_MS = 1500;
const SCHEDULE_OPTIONS: readonly { value: number; label: string }[] = [
  { value: 0, label: "关闭定时同步" },
  { value: 60, label: "每 1 小时" },
  { value: 180, label: "每 3 小时" },
  { value: 360, label: "每 6 小时" },
  { value: 720, label: "每 12 小时" },
  { value: 1440, label: "每 24 小时" },
];

function loadStrm(_previous: StrmPayload | undefined, signal: AbortSignal) {
  return fetchStrmConfig(signal);
}

type Busy =
  "" | "toggle" | "save" | "sync" | "cancel" | "clearCache" | "clearFiles";

interface Props {
  /** Cross-domain NAS directory picker owned by feature B (optional). */
  onBrowseOutputDir?: (
    current: string,
  ) => Promise<string | null> | string | null;
}

function StrmView({
  onBrowseOutputDir,
  owner,
}: Props & { owner: StrmPollOwnerState }) {
  const client = useQueryClient();
  const notify = useNotify();
  const { data, error, refetch } = owner;

  const [form, setForm] = useState<StrmForm | null>(null);
  const [dirty, setDirty] = useState(false);
  const [busy, setBusy] = useState<Busy>("");
  const [actionError, setActionError] = useState("");
  const [tab, setTab] = useState<"recent" | "logs">("recent");
  const [clearFilesOpen, setClearFilesOpen] = useState(false);
  const [clearFilesError, setClearFilesError] = useState("");
  const [pickerOpen, setPickerOpen] = useState(false);

  const busyRef = useRef(false);
  const mountedRef = useRef(true);
  const abortRef = useRef<AbortController | null>(null);
  const logsRef = useRef<HTMLPreElement>(null);

  const logsSignature = data?.status.logs.join("\n") ?? "";

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      abortRef.current?.abort();
    };
  }, []);

  useEffect(() => {
    if (!data || dirty) return;
    const next = formFromConfig(data.config, data.detected_ip);
    setForm((current) =>
      current && formsEqual(current, next) ? current : next,
    );
  }, [data, dirty]);

  useEffect(() => {
    if (tab !== "logs" || !logsRef.current) return;
    logsRef.current.scrollTop = logsRef.current.scrollHeight;
  }, [logsSignature, tab]);

  if (!data) {
    return (
      <div className="official-card">
        <h1 className="sr-only">STRM 影视库 &amp; 302 动态串流网关</h1>
        {error ? (
          <div
            className="empty-container"
            role="alert"
            style={{ padding: "40px 20px" }}
          >
            <div style={{ fontSize: 34 }}>⚠️</div>
            <div className="empty-title">读取 STRM 配置失败</div>
            <div className="empty-sub">{errorMessage(error)}</div>
            <button
              type="button"
              className="btn-secondary btn-sm"
              style={{ marginTop: 12 }}
              onClick={() => void refetch()}
            >
              重试
            </button>
          </div>
        ) : (
          <p
            role="status"
            style={{ padding: "40px 20px", textAlign: "center" }}
          >
            正在读取 STRM 配置…
          </p>
        )}
      </div>
    );
  }

  const payload = data;
  const badge = statusBadge(payload);
  const startState = startButtonState(payload);
  const activity = activityText(payload);
  const stats = statsOf(payload);
  const enabled = payload.config.enabled;
  const running = payload.status.running;
  const logsText = payload.status.logs.join("\n");

  function beginAction(action: Busy) {
    if (busyRef.current) return false;
    busyRef.current = true;
    setBusy(action);
    setActionError("");
    return true;
  }

  function endAction() {
    busyRef.current = false;
    if (mountedRef.current) setBusy("");
  }

  function patchForm(patch: Partial<StrmForm>) {
    setForm((prev) => (prev ? { ...prev, ...patch } : prev));
    setDirty(true);
  }

  async function performSave(signal: AbortSignal) {
    if (!form) return null;
    const config = await updateStrmConfig(configPayloadFromForm(form), signal);
    client.setQueryData<StrmPayload | undefined>(STRM_QUERY_KEY, (old) =>
      old ? { ...old, config } : old,
    );
    setForm(formFromConfig(config, payload.detected_ip));
    setDirty(false);
    return config;
  }

  async function onToggle(next: boolean) {
    if (busyRef.current) return;
    if (!beginAction("toggle")) return;
    const controller = new AbortController();
    abortRef.current = controller;
    try {
      const config = await updateStrmConfig(
        { enabled: next },
        controller.signal,
      );
      if (!mountedRef.current) return;
      client.setQueryData<StrmPayload | undefined>(STRM_QUERY_KEY, (old) =>
        old ? { ...old, config } : old,
      );
      notify(
        config.enabled
          ? "已启用 STRM 影视库与 302 网关"
          : "已关闭 STRM 影视库与 302 网关",
      );
      void refetch();
    } catch (e) {
      if (mountedRef.current && !controller.signal.aborted) {
        setActionError(`切换 STRM 开关失败: ${errorMessage(e)}`);
      }
    } finally {
      abortRef.current = null;
      endAction();
    }
  }

  async function onSave() {
    if (!form || busyRef.current) return;
    if (!beginAction("save")) return;
    const controller = new AbortController();
    abortRef.current = controller;
    try {
      const config = await performSave(controller.signal);
      if (!config || !mountedRef.current) return;
      notify("STRM 映射与播放网关配置已保存");
    } catch (e) {
      if (mountedRef.current && !controller.signal.aborted) {
        setActionError(`保存 STRM 配置失败: ${errorMessage(e)}`);
      }
    } finally {
      abortRef.current = null;
      endAction();
    }
  }

  async function onStartSync() {
    if (!form || busyRef.current) return;
    if (!payload.config.enabled) {
      setActionError("STRM 功能已关闭，请先打开右上角开关");
      return;
    }
    if (!beginAction("sync")) return;
    const controller = new AbortController();
    abortRef.current = controller;
    try {
      const saved = await performSave(controller.signal);
      if (!saved || !mountedRef.current) return;
      const request = syncRequestFromForm(form);
      await startStrmSync(request, controller.signal);
      if (!mountedRef.current) return;
      notify("已启动 STRM 影视库后台同步任务！");
      await refetch();
    } catch (e) {
      if (mountedRef.current && !controller.signal.aborted) {
        setActionError(`启动 STRM 同步失败: ${errorMessage(e)}`);
      }
    } finally {
      abortRef.current = null;
      endAction();
    }
  }

  async function onCancelSync() {
    if (busyRef.current) return;
    if (!beginAction("cancel")) return;
    const controller = new AbortController();
    abortRef.current = controller;
    try {
      await cancelStrmSync(controller.signal);
      if (!mountedRef.current) return;
      notify("正在停止 STRM 同步任务...");
      await refetch();
    } catch (e) {
      if (mountedRef.current && !controller.signal.aborted) {
        setActionError(`停止 STRM 同步失败: ${errorMessage(e)}`);
      }
    } finally {
      abortRef.current = null;
      endAction();
    }
  }

  async function onClearCache() {
    if (busyRef.current) return;
    if (!beginAction("clearCache")) return;
    const controller = new AbortController();
    abortRef.current = controller;
    try {
      const cleared = await clearStrmCache(controller.signal);
      if (!mountedRef.current) return;
      notify(`已清空 ${cleared} 条 302 直链缓存`);
      await refetch();
    } catch (e) {
      if (mountedRef.current && !controller.signal.aborted) {
        setActionError(`清空直链缓存失败: ${errorMessage(e)}`);
      }
    } finally {
      abortRef.current = null;
      endAction();
    }
  }

  async function onConfirmClearFiles() {
    if (busyRef.current) return;
    if (!beginAction("clearFiles")) return;
    setClearFilesError("");
    const controller = new AbortController();
    abortRef.current = controller;
    try {
      const reply = await clearStrmFiles(controller.signal);
      if (!mountedRef.current) return;
      setClearFilesOpen(false);
      notify(
        `已清除 ${reply.deleted} 个 STRM 文件` +
          (reply.errors.length > 0 ? `（${reply.errors.length} 个失败）` : ""),
      );
      await refetch();
    } catch (e) {
      if (mountedRef.current && !controller.signal.aborted) {
        setClearFilesError(errorMessage(e));
      }
    } finally {
      abortRef.current = null;
      endAction();
    }
  }

  async function onCopyStream(item: StrmRecentFile) {
    const url = safeStreamUrl(item.streamUrl);
    if (!url) return;
    const copied = await copyText(url);
    if (copied) notify("302 动态串流链接已复制！可粘贴至播放器测试");
    else setActionError("复制失败，请手动选择并复制串流地址");
  }

  async function browseOutput() {
    if (!onBrowseOutputDir || !form) return;
    try {
      const picked = await onBrowseOutputDir(form.output_dir);
      if (picked) patchForm({ output_dir: picked });
    } catch (e) {
      setActionError(`选择 NAS 目录失败: ${errorMessage(e)}`);
    }
  }

  const scheduleOptions = SCHEDULE_OPTIONS.some(
    (option) => option.value === (form?.schedule_interval_min ?? 0),
  )
    ? SCHEDULE_OPTIONS
    : [
        ...SCHEDULE_OPTIONS,
        {
          value: form?.schedule_interval_min ?? 0,
          label: `每 ${form?.schedule_interval_min ?? 0} 分钟`,
        },
      ];

  const topTone =
    badge.tone === "active"
      ? "status-active"
      : badge.tone === "failed"
        ? "status-failed"
        : badge.tone === "warning"
          ? "status-warning"
          : "status-success";
  const recentFiles = payload.status.recentFiles;
  const cacheCount = payload.cache_count;

  return (
    <div
      style={{
        display: "flex",
        flexDirection: "column",
        flex: 1,
        minHeight: 0,
        overflowY: "auto",
        padding: "2px 4px 20px 4px",
        gap: 18,
      }}
    >
      <h1 className="sr-only">STRM 影视库 &amp; 302 动态串流网关</h1>
      <div
        className="strm-page-header"
        style={{
          display: "flex",
          justifyContent: "space-between",
          alignItems: "center",
          flexWrap: "wrap",
          gap: 14,
          padding: "16px 20px",
          borderRadius: "var(--radius-md)",
          background: "var(--bg-subtle)",
          border: "1px solid var(--border)",
        }}
      >
        <div style={{ display: "flex", alignItems: "center", gap: 14 }}>
          <div
            style={{
              width: 44,
              height: 44,
              borderRadius: 12,
              background: "var(--vip-gradient)",
              color: "#fff",
              display: "flex",
              alignItems: "center",
              justifyContent: "center",
              fontSize: 22,
              flexShrink: 0,
              boxShadow: "var(--shadow-brand)",
            }}
          >
            🎬
          </div>
          <div>
            <div
              style={{
                fontSize: 16,
                fontWeight: 700,
                color: "var(--text-main)",
                display: "flex",
                alignItems: "center",
                gap: 8,
              }}
            >
              <span>STRM 影视库 &amp; 302 动态串流网关</span>
              <span
                className={`status-badge ${topTone}`}
                id="strmTopStatusBadge"
              >
                {badge.label}
              </span>
            </div>
            <div
              style={{
                fontSize: 12.5,
                color: "var(--text-muted)",
                marginTop: 4,
                lineHeight: 1.5,
              }}
            >
              将光鸭网盘海量视频以百字节 <code>.strm</code> 映射至飞牛影视 /
              Emby / Jellyfin / Infuse，零占用本地硬盘，302 动态直连光鸭 CDN
              原画秒播。
            </div>
            <div
              style={{
                fontSize: 11.5,
                color: "#10b981",
                marginTop: 4,
                display: "flex",
                alignItems: "center",
                gap: 4,
              }}
            >
              <span>🛡️</span>
              <span>
                STRM
                映射路径与配置已受持久化保护，后续套件版本升级更新将自动完整保留，无需重新配置。
              </span>
            </div>
          </div>
        </div>
        <div
          className="strm-header-actions"
          style={{
            display: "flex",
            gap: 10,
            alignItems: "center",
            flexWrap: "wrap",
          }}
        >
          <div
            style={{
              display: "flex",
              alignItems: "center",
              gap: 8,
              padding: "5px 10px",
              borderRadius: 999,
              background: "var(--bg-input)",
              border: "1px solid var(--border-subtle)",
            }}
          >
            <span
              style={{
                fontSize: 12,
                color: "var(--text-secondary)",
                fontWeight: 600,
              }}
            >
              启用
            </span>
            <label
              className="switch"
              title="开启 / 关闭 STRM 影视库与 302 动态串流网关"
            >
              <input
                type="checkbox"
                id="strmEnabledSwitch"
                aria-label="启用 STRM 影视库与 302 网关"
                checked={enabled}
                disabled={busy !== ""}
                onChange={(event) => void onToggle(event.target.checked)}
              />
              <span className="slider" />
            </label>
            <span
              id="strmEnabledText"
              style={{
                fontSize: 12,
                color: "var(--text-muted)",
                fontWeight: 600,
              }}
            >
              {enabled ? "已启用" : "已关闭"}
            </span>
          </div>
          {running && (
            <button
              type="button"
              className="btn-danger"
              id="strmCancelSyncBtn"
              disabled={busy !== ""}
              onClick={() => void onCancelSync()}
            >
              {busy === "cancel" ? "正在停止..." : "⏹️ 停止同步"}
            </button>
          )}
          <button
            type="button"
            className="btn-outline"
            id="strmClearFilesBtn"
            disabled={busy !== ""}
            onClick={() => {
              setClearFilesError("");
              setClearFilesOpen(true);
            }}
          >
            🧹 清除已生成 STRM
          </button>
          <button
            type="button"
            className="btn-primary"
            id="strmStartSyncBtn"
            disabled={busy !== "" || startState.disabled}
            onClick={() => void onStartSync()}
          >
            {busy === "sync" ? "正在启动同步..." : startState.label}
          </button>
        </div>
      </div>

      {error && (
        <div
          role="alert"
          style={{
            display: "flex",
            alignItems: "center",
            gap: 10,
            padding: "10px 14px",
            borderRadius: "var(--radius-sm)",
            border: "1px solid rgba(248,113,113,.45)",
            background: "rgba(248,113,113,.12)",
            color: "#b91c1c",
            fontSize: 12.5,
            flexWrap: "wrap",
          }}
        >
          <span>刷新 STRM 状态失败: {errorMessage(error)}</span>
          <button
            type="button"
            className="btn-secondary btn-sm"
            onClick={() => void refetch()}
          >
            🔄 重试
          </button>
        </div>
      )}

      {actionError && (
        <div
          role="alert"
          style={{
            padding: "10px 14px",
            borderRadius: "var(--radius-sm)",
            border: "1px solid rgba(248,113,113,.45)",
            background: "rgba(248,113,113,.12)",
            color: "#b91c1c",
            fontSize: 12.5,
          }}
        >
          {actionError}
        </div>
      )}

      {!enabled && (
        <div
          id="strmDisabledBanner"
          style={{
            display: "flex",
            alignItems: "center",
            gap: 8,
            padding: "10px 14px",
            borderRadius: "var(--radius-sm)",
            background: "rgba(245, 158, 11, 0.12)",
            border: "1px solid rgba(245, 158, 11, 0.35)",
            color: "#b45309",
            fontSize: 12.5,
            lineHeight: 1.5,
          }}
          role="status"
        >
          <span style={{ fontSize: 15 }}>⏸</span>
          <span>
            STRM 影视库与 302 网关已关闭：不会自动同步，<code>/strm/...</code>{" "}
            播放地址返回 403。重新打开右上角开关即可恢复（已生成的 .strm
            文件不会被自动删除）。
          </span>
        </div>
      )}

      <div
        className="strm-columns"
        style={{
          display: "grid",
          gridTemplateColumns:
            "repeat(auto-fit, minmax(min(100%, 360px), 1fr))",
          gap: 18,
          alignItems: "start",
        }}
      >
        <div className="setting-card" style={{ gap: 14 }}>
          <div
            className="setting-card-title"
            style={{
              display: "flex",
              justifyContent: "space-between",
              alignItems: "center",
            }}
          >
            <h2
              style={{ margin: 0, fontSize: "inherit", fontWeight: "inherit" }}
            >
              ⚙️ 映射路径与播放网关配置
            </h2>
            <button
              type="button"
              className="btn-primary btn-sm"
              disabled={busy !== "" || !form}
              onClick={() => void onSave()}
            >
              {busy === "save" ? "正在保存..." : "💾 保存配置"}
            </button>
          </div>

          {form ? (
            <>
              <div>
                <label
                  style={{
                    fontSize: 12.5,
                    fontWeight: 600,
                    color: "var(--text-main)",
                    display: "block",
                    marginBottom: 6,
                  }}
                >
                  1. 光鸭网盘源目录（扫描范围）：
                </label>
                <div style={{ display: "flex", gap: 8 }}>
                  <input
                    type="text"
                    className="form-input"
                    id="strmCloudPathInput"
                    aria-label="云端同步目录路径"
                    readOnly
                    style={{
                      flex: 1,
                      fontFamily: "monospace",
                      cursor: "pointer",
                    }}
                    value={form.cloud_folder_path}
                    onClick={() => setPickerOpen(true)}
                  />
                  <button
                    type="button"
                    className="btn-secondary"
                    style={{ flexShrink: 0 }}
                    onClick={() => setPickerOpen(true)}
                  >
                    ☁️ 选择网盘目录
                  </button>
                </div>
                <div
                  style={{
                    fontSize: 11.5,
                    color: "var(--text-muted)",
                    marginTop: 4,
                  }}
                >
                  支持映射整个网盘或指定特定影视文件夹（自动保持多级子目录树结构）。
                </div>
              </div>

              <div>
                <label
                  style={{
                    fontSize: 12.5,
                    fontWeight: 600,
                    color: "var(--text-main)",
                    display: "block",
                    marginBottom: 6,
                  }}
                >
                  2. NAS 本地 STRM 存放目录（供飞牛影视/Emby 挂载）：
                </label>
                <div style={{ display: "flex", gap: 8 }}>
                  <input
                    type="text"
                    className="form-input"
                    id="strmOutputDirInput"
                    aria-label="STRM 输出目录"
                    style={{ flex: 1, fontFamily: "monospace" }}
                    placeholder="/vol1/1000/光鸭网盘/STRM影视库"
                    value={form.output_dir}
                    onChange={(event) =>
                      patchForm({ output_dir: event.target.value })
                    }
                  />
                  {onBrowseOutputDir && (
                    <button
                      type="button"
                      className="btn-secondary"
                      style={{ flexShrink: 0 }}
                      onClick={() => void browseOutput()}
                    >
                      <svg
                        className="folder-icon"
                        viewBox="0 -960 960 960"
                        width="1em"
                        height="1em"
                        aria-hidden="true"
                        focusable="false"
                      >
                        <path
                          fill="currentColor"
                          d="M140-160q-24 0-42-18.5T80-220v-520q0-23 18-41.5t42-18.5h256q12 0 23.5 5t19.5 13l42 42h339q23 0 41.5 18.5T880-680v460q0 23-18.5 41.5T820-160H140Z"
                        />
                      </svg>{" "}
                      浏览 NAS 目录
                    </button>
                  )}
                </div>
                <div
                  style={{
                    fontSize: 11.5,
                    color: "var(--text-muted)",
                    marginTop: 4,
                  }}
                >
                  在飞牛影视 / Emby / Jellyfin 媒体库中添加该 NAS
                  目录即可自动刮削海报墙。
                </div>
              </div>

              <div>
                <label
                  style={{
                    fontSize: 12.5,
                    fontWeight: 600,
                    color: "var(--text-main)",
                    display: "block",
                    marginBottom: 6,
                  }}
                >
                  3. STRM 局域网/外网播放网关地址：
                </label>
                <div style={{ display: "flex", gap: 8 }}>
                  <input
                    type="text"
                    className="form-input"
                    id="strmBaseUrlInput"
                    aria-label="STRM 网关地址"
                    style={{ flex: 1, fontFamily: "monospace" }}
                    placeholder={buildAccessUrl("192.168.x.x")}
                    value={form.base_url}
                    onChange={(event) =>
                      patchForm({ base_url: event.target.value })
                    }
                  />
                  <button
                    type="button"
                    className="btn-secondary"
                    style={{ flexShrink: 0 }}
                    title="自动填入检测到的 NAS 局域网 IP"
                    onClick={() => {
                      const url = autoBaseUrl(payload.detected_ip);
                      patchForm({ base_url: url });
                      notify(`已填入 NAS 局域网网关地址: ${url}`);
                    }}
                  >
                    🔄 自动获取IP
                  </button>
                </div>
                <div
                  style={{
                    fontSize: 11.5,
                    color: "var(--text-muted)",
                    marginTop: 4,
                  }}
                >
                  请勿填写 127.0.0.1，应使用 NAS 局域网 IP
                  或反代域名，确保电视/手机/Docker 均可访问。
                </div>
              </div>

              <div
                style={{
                  display: "flex",
                  alignItems: "center",
                  justifyContent: "space-between",
                  gap: 10,
                  padding: "10px 12px",
                  background: "var(--bg-input)",
                  borderRadius: "var(--radius-sm)",
                  border: "1px solid var(--border-subtle)",
                }}
              >
                <div>
                  <div
                    style={{
                      fontSize: 13,
                      fontWeight: 600,
                      color: "var(--text-main)",
                    }}
                  >
                    ⏰ 定时自动增量同步
                  </div>
                  <div style={{ fontSize: 11.5, color: "var(--text-muted)" }}>
                    后台定期扫描网盘新增影视并自动生成 .strm
                  </div>
                </div>
                <select
                  id="strmScheduleSelect"
                  aria-label="定时同步间隔"
                  className="form-input"
                  style={{ width: 150, height: 34, padding: "0 8px" }}
                  value={form.schedule_interval_min ?? 0}
                  onChange={(event) =>
                    patchForm({
                      schedule_interval_min: Number(event.target.value),
                    })
                  }
                >
                  {scheduleOptions.map((option) => (
                    <option key={option.value} value={option.value}>
                      {option.label}
                    </option>
                  ))}
                </select>
              </div>

              <div
                style={{
                  display: "flex",
                  flexDirection: "column",
                  gap: 9,
                  padding: 12,
                  background: "var(--bg-input)",
                  borderRadius: "var(--radius-sm)",
                  border: "1px solid var(--border-subtle)",
                  fontSize: 12.5,
                  color: "var(--text-main)",
                }}
              >
                <label
                  style={{
                    display: "flex",
                    alignItems: "center",
                    gap: 8,
                    cursor: "pointer",
                  }}
                >
                  <input
                    type="checkbox"
                    id="strmDlSubsCb"
                    style={{
                      width: 15,
                      height: 15,
                      accentColor: "var(--brand)",
                    }}
                    checked={form.download_subtitles}
                    onChange={(event) =>
                      patchForm({ download_subtitles: event.target.checked })
                    }
                  />
                  <span>
                    <strong>自动同步外挂字幕</strong>（下载同目录{" "}
                    <code>.srt / .ass / .vtt / .sub</code> 到本地）
                  </span>
                </label>
                <label
                  style={{
                    display: "flex",
                    alignItems: "center",
                    gap: 8,
                    cursor: "pointer",
                  }}
                >
                  <input
                    type="checkbox"
                    id="strmDlMetaCb"
                    style={{
                      width: 15,
                      height: 15,
                      accentColor: "var(--brand)",
                    }}
                    checked={form.download_metadata}
                    onChange={(event) =>
                      patchForm({ download_metadata: event.target.checked })
                    }
                  />
                  <span>
                    <strong>同步 NFO 与海报图</strong>（下载同目录{" "}
                    <code>.nfo / .jpg / .png</code> 元数据）
                  </span>
                </label>
                <label
                  style={{
                    display: "flex",
                    alignItems: "center",
                    gap: 8,
                    cursor: "pointer",
                  }}
                >
                  <input
                    type="checkbox"
                    id="strmAutoOfflineCb"
                    style={{
                      width: 15,
                      height: 15,
                      accentColor: "var(--brand)",
                    }}
                    checked={form.auto_sync_offline}
                    onChange={(event) =>
                      patchForm({ auto_sync_offline: event.target.checked })
                    }
                  />
                  <span>
                    <strong>离线下载完成自动联动</strong>
                    （云添加任务完成后自动增量生成 STRM）
                  </span>
                </label>
                <label
                  style={{
                    display: "flex",
                    alignItems: "center",
                    gap: 8,
                    cursor: "pointer",
                  }}
                >
                  <input
                    type="checkbox"
                    id="strmOverwriteCb"
                    style={{
                      width: 15,
                      height: 15,
                      accentColor: "var(--brand)",
                    }}
                    checked={form.overwrite}
                    onChange={(event) =>
                      patchForm({ overwrite: event.target.checked })
                    }
                  />
                  <span>
                    <strong>覆盖更新同名 STRM</strong>
                    （当网关地址变更时自动刷新已有 .strm 内容）
                  </span>
                </label>
                <label
                  style={{
                    display: "flex",
                    alignItems: "center",
                    gap: 8,
                    cursor: "pointer",
                  }}
                >
                  <input
                    type="checkbox"
                    id="strmCleanOrphansCb"
                    style={{
                      width: 15,
                      height: 15,
                      accentColor: "var(--brand)",
                    }}
                    checked={form.clean_orphans}
                    onChange={(event) =>
                      patchForm({ clean_orphans: event.target.checked })
                    }
                  />
                  <span>
                    <strong>清理失效残留 STRM</strong>
                    （网盘源文件删除后，同步移除本地对应 .strm）
                  </span>
                </label>
                <label
                  style={{
                    display: "flex",
                    alignItems: "center",
                    gap: 8,
                    cursor: "pointer",
                  }}
                >
                  <input
                    type="checkbox"
                    id="strmUseProxyCb"
                    style={{
                      width: 15,
                      height: 15,
                      accentColor: "var(--brand)",
                    }}
                    checked={form.use_proxy}
                    onChange={(event) =>
                      patchForm({ use_proxy: event.target.checked })
                    }
                  />
                  <span>
                    <strong>启用本地流式代理中转</strong>（默认关闭，推荐 302
                    直连光鸭 CDN 零 CPU 占用）
                  </span>
                </label>
              </div>
            </>
          ) : (
            <p role="status">正在准备配置表单…</p>
          )}
        </div>

        <div className="setting-card" style={{ gap: 14 }}>
          <div
            className="setting-card-title"
            style={{
              display: "flex",
              justifyContent: "space-between",
              alignItems: "center",
            }}
          >
            <h2
              style={{ margin: 0, fontSize: "inherit", fontWeight: "inherit" }}
            >
              📊 同步状态与直链缓存监控
            </h2>
            <button
              type="button"
              className="btn-outline btn-sm"
              disabled={busy !== ""}
              onClick={() => void onClearCache()}
            >
              🧹 清空直链缓存 (<span id="strmCacheCountText">{cacheCount}</span>
              )
            </button>
          </div>

          <div
            className="strm-stats"
            style={{
              display: "grid",
              gridTemplateColumns: "repeat(4, 1fr)",
              gap: 10,
            }}
          >
            <div
              style={{
                background: "var(--bg-input)",
                border: "1px solid var(--border-subtle)",
                borderRadius: "var(--radius-sm)",
                padding: 10,
                textAlign: "center",
              }}
            >
              <div
                style={{ fontSize: 18, fontWeight: 700, color: "var(--brand)" }}
                id="statStrmCreated"
              >
                {stats.created}
              </div>
              <div
                style={{
                  fontSize: 11,
                  color: "var(--text-muted)",
                  marginTop: 2,
                }}
              >
                生成/更新 STRM
              </div>
            </div>
            <div
              style={{
                background: "var(--bg-input)",
                border: "1px solid var(--border-subtle)",
                borderRadius: "var(--radius-sm)",
                padding: 10,
                textAlign: "center",
              }}
            >
              <div
                style={{
                  fontSize: 18,
                  fontWeight: 700,
                  color: "var(--text-main)",
                }}
                id="statStrmSkipped"
              >
                {stats.skipped}
              </div>
              <div
                style={{
                  fontSize: 11,
                  color: "var(--text-muted)",
                  marginTop: 2,
                }}
              >
                跳过未变更
              </div>
            </div>
            <div
              style={{
                background: "var(--bg-input)",
                border: "1px solid var(--border-subtle)",
                borderRadius: "var(--radius-sm)",
                padding: 10,
                textAlign: "center",
              }}
            >
              <div
                style={{ fontSize: 18, fontWeight: 700, color: "#22c55e" }}
                id="statStrmSubs"
              >
                {stats.subs}
              </div>
              <div
                style={{
                  fontSize: 11,
                  color: "var(--text-muted)",
                  marginTop: 2,
                }}
              >
                同步字幕/元数据
              </div>
            </div>
            <div
              style={{
                background: "var(--bg-input)",
                border: "1px solid var(--border-subtle)",
                borderRadius: "var(--radius-sm)",
                padding: 10,
                textAlign: "center",
              }}
            >
              <div
                style={{ fontSize: 18, fontWeight: 700, color: "#3b82f6" }}
                id="statStrmScanned"
              >
                {stats.scanned}
              </div>
              <div
                style={{
                  fontSize: 11,
                  color: "var(--text-muted)",
                  marginTop: 2,
                }}
              >
                扫描目录数
              </div>
            </div>
          </div>

          <div
            style={{
              background: "var(--bg-input)",
              border: "1px solid var(--border-subtle)",
              borderRadius: "var(--radius-sm)",
              padding: "10px 12px",
              fontSize: 12,
              lineHeight: 1.6,
            }}
          >
            <div
              style={{
                display: "flex",
                justifyContent: "space-between",
                color: "var(--text-secondary)",
              }}
            >
              <span id="strmCurrentActionText">{activity.action}</span>
              <span
                id="strmTotalHitsText"
                style={{ color: "var(--brand)", fontWeight: 600 }}
              >
                302 缓存命中: {payload.total_hits} 次
              </span>
            </div>
            <div
              id="strmCurrentFileText"
              style={{
                color: "var(--text-muted)",
                fontFamily: "monospace",
                whiteSpace: "nowrap",
                overflow: "hidden",
                textOverflow: "ellipsis",
                marginTop: 2,
              }}
            >
              {activity.file ||
                "点击右上角「立即同步 STRM 影视库」或在文件列表中对任意文件夹点击「🎬 STRM」即可生成。"}
            </div>
          </div>

          <div
            className="subtabs"
            style={{
              padding: 0,
              borderBottom: "1px solid var(--border-subtle)",
              paddingBottom: 8,
            }}
          >
            <div
              className="subtabs-left"
              role="group"
              aria-label="STRM 状态面板"
            >
              <button
                type="button"
                className={`subtab-btn${tab === "recent" ? " active" : ""}`}
                id="tabStrmRecentBtn"
                aria-pressed={tab === "recent"}
                onClick={() => setTab("recent")}
              >
                最近生成的 .strm (
                <span id="countStrmRecent">{recentFiles.length}</span>)
              </button>
              <button
                type="button"
                className={`subtab-btn${tab === "logs" ? " active" : ""}`}
                id="tabStrmLogsBtn"
                aria-pressed={tab === "logs"}
                onClick={() => setTab("logs")}
              >
                执行日志
              </button>
            </div>
          </div>

          {tab === "recent" && (
            <div
              id="strmRecentListContainer"
              style={{
                maxHeight: 290,
                overflowY: "auto",
                display: "flex",
                flexDirection: "column",
                gap: 6,
              }}
            >
              {recentFiles.length === 0 ? (
                <div
                  style={{
                    textAlign: "center",
                    color: "var(--text-muted)",
                    padding: "36px 12px",
                    fontSize: 12.5,
                  }}
                >
                  尚未生成 STRM 记录，点击「⚡ 立即同步 STRM
                  影视库」开始构建海报墙音源。
                </div>
              ) : (
                recentFiles.map((item, index) => {
                  const key = item.strmPath || item.strmName || String(index);
                  const safeUrl = safeStreamUrl(item.streamUrl);
                  return (
                    <div
                      key={`${key}-${index}`}
                      className="task-card"
                      style={{ padding: 10 }}
                    >
                      <div className="task-card-header">
                        <div
                          className="task-title"
                          title={item.strmName || item.strmPath}
                        >
                          <span style={{ marginRight: 6 }}>🎬</span>
                          <span>{item.strmName || item.strmPath}</span>
                        </div>
                        <div
                          style={{
                            display: "flex",
                            gap: 8,
                            alignItems: "center",
                            flexWrap: "wrap",
                          }}
                        >
                          {safeUrl ? (
                            <button
                              type="button"
                              className="btn-secondary btn-sm"
                              aria-label={`复制串流 ${item.strmName || item.strmPath}`}
                              onClick={() => void onCopyStream(item)}
                            >
                              复制串流
                            </button>
                          ) : (
                            <span style={{ color: "#f87171", fontSize: 12 }}>
                              串流地址异常
                            </span>
                          )}
                        </div>
                      </div>
                      <div className="task-details">
                        <div className="task-details-left">
                          <span style={{ fontFamily: "monospace" }}>
                            {item.strmPath}
                          </span>
                        </div>
                      </div>
                    </div>
                  );
                })
              )}
            </div>
          )}

          {tab === "logs" && (
            <pre
              ref={logsRef}
              id="strmLogsContainer"
              aria-label="STRM 执行日志"
              style={{
                maxHeight: 290,
                overflowY: "auto",
                background: "#141414",
                color: "#d1d5db",
                fontFamily: "monospace",
                fontSize: 11.5,
                lineHeight: 1.6,
                padding: "10px 12px",
                borderRadius: "var(--radius-sm)",
                border: "1px solid var(--border)",
                margin: 0,
                whiteSpace: "pre-wrap",
              }}
            >
              {logsText || "暂无日志"}
            </pre>
          )}
        </div>
      </div>

      {clearFilesOpen && (
        <Dialog
          title="清除已生成的 STRM 文件？"
          busy={busy === "clearFiles"}
          onClose={() => {
            if (busy !== "clearFiles") setClearFilesOpen(false);
          }}
          footer={
            <>
              <button
                type="button"
                className="btn-secondary"
                disabled={busy === "clearFiles"}
                onClick={() => setClearFilesOpen(false)}
              >
                取消
              </button>
              <button
                type="button"
                className="btn-danger"
                disabled={busy === "clearFiles"}
                onClick={() => void onConfirmClearFiles()}
              >
                {busy === "clearFiles" ? "正在清除..." : "确认清除"}
              </button>
            </>
          }
        >
          <p>确定要删除 STRM 输出目录下所有已生成的 .strm 文件吗？</p>
          <p>目录：{payload.config.output_dir || "（未配置）"}</p>
          <p>
            只会删除 .strm 文件，不会删除视频、字幕或其它文件；操作不可恢复。
          </p>
          {clearFilesError && (
            <p role="alert" style={{ color: "#b91c1c", fontSize: 12.5 }}>
              {clearFilesError}
            </p>
          )}
        </Dialog>
      )}

      {pickerOpen && form && (
        <FolderPicker
          initialId={form.cloud_parent_id}
          initialPath={form.cloud_folder_path}
          onClose={() => setPickerOpen(false)}
          onConfirm={(id, path) => {
            patchForm({ cloud_parent_id: id, cloud_folder_path: path });
            setPickerOpen(false);
          }}
        />
      )}
    </div>
  );
}

function StandaloneStrmPage(props: Props) {
  const query = useGroupedPolledQuery(
    sharedPollGroup,
    STRM_QUERY_KEY,
    loadStrm,
    POLL_MS,
  );
  const owner = useMemo<StrmPollOwnerState>(
    () => ({
      data: query.data,
      error: query.error,
      refetch: query.refreshAsync,
      refresh: query.refresh,
    }),
    [query.data, query.error, query.refreshAsync, query.refresh],
  );
  return <StrmView {...props} owner={owner} />;
}

export default function StrmPage(props: Props = {}) {
  const owner = useStrmPollOwner();
  if (owner) return <StrmView {...props} owner={owner} />;
  return <StandaloneStrmPage {...props} />;
}
