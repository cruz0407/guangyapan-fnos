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
  type BadgeTone,
  type StrmForm,
  type StrmPayload,
  type StrmRecentFile,
} from "./model";
import { FolderPicker } from "../cloud/FolderPicker";
import { useStrmPollOwner, type StrmPollOwnerState } from "./pollContext";
import styles from "./strm.module.css";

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

function toneClass(tone: BadgeTone) {
  if (tone === "active") return styles.badgeActive;
  if (tone === "failed") return styles.badgeFailed;
  if (tone === "warning") return styles.badgeWarning;
  return styles.badgeSuccess;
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
      <section aria-labelledby="strm-title" className={styles.page}>
        <h1 id="strm-title">STRM 影视库 &amp; 302 动态串流网关</h1>
        {error ? (
          <div className={styles.error} role="alert">
            <span>读取 STRM 配置失败: {errorMessage(error)}</span>
            <button type="button" onClick={() => void refetch()}>
              重试
            </button>
          </div>
        ) : (
          <p role="status">正在读取 STRM 配置…</p>
        )}
      </section>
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

  return (
    <section aria-labelledby="strm-title" className={styles.page}>
      <header className={styles.header}>
        <div>
          <div className={styles.headerTitle}>
            <h1 id="strm-title">STRM 影视库 &amp; 302 动态串流网关</h1>
            <span className={`${styles.badge} ${toneClass(badge.tone)}`}>
              {badge.label}
            </span>
          </div>
          <p className={styles.description}>
            将光鸭网盘视频以百字节 .strm 映射至飞牛影视 / Emby / Jellyfin /
            Infuse，302 动态直连光鸭 CDN 原画秒播。
          </p>
        </div>
        <div className={styles.headerActions}>
          <label className={styles.switchLabel}>
            <span>启用</span>
            <input
              type="checkbox"
              aria-label="启用 STRM 影视库与 302 网关"
              checked={enabled}
              disabled={busy !== ""}
              onChange={(event) => void onToggle(event.target.checked)}
            />
            <span>{enabled ? "已启用" : "已关闭"}</span>
          </label>
          {running && (
            <button
              type="button"
              disabled={busy !== ""}
              onClick={() => void onCancelSync()}
            >
              {busy === "cancel" ? "正在停止..." : "停止同步"}
            </button>
          )}
          <button
            type="button"
            disabled={busy !== ""}
            onClick={() => {
              setClearFilesError("");
              setClearFilesOpen(true);
            }}
          >
            清除已生成 STRM
          </button>
          <button
            type="button"
            className="primary"
            disabled={busy !== "" || startState.disabled}
            onClick={() => void onStartSync()}
          >
            {busy === "sync" ? "正在启动同步..." : startState.label}
          </button>
        </div>
      </header>

      {error && (
        <div className={styles.error} role="alert">
          <span>刷新 STRM 状态失败: {errorMessage(error)}</span>
          <button type="button" onClick={() => void refetch()}>
            重试
          </button>
        </div>
      )}

      {actionError && (
        <p className={styles.error} role="alert">
          {actionError}
        </p>
      )}

      {!enabled && (
        <div className={styles.disabledBanner} role="status">
          STRM 影视库与 302 网关已关闭：不会自动同步，/strm/... 播放地址返回
          403。重新打开右上角开关即可恢复（已生成的 .strm 文件不会被自动删除）。
        </div>
      )}

      <div className={styles.columns}>
        <section className={styles.panel} aria-labelledby="strm-config-title">
          <div className={styles.panelHeader}>
            <h2 id="strm-config-title">映射路径与播放网关配置</h2>
            <button
              type="button"
              className="primary"
              disabled={busy !== "" || !form}
              onClick={() => void onSave()}
            >
              {busy === "save" ? "正在保存..." : "保存配置"}
            </button>
          </div>

          {form ? (
            <>
              <div className={styles.field}>
                <span>1. 光鸭网盘源目录（扫描范围）：</span>
                <div className={styles.fieldRow}>
                  <input
                    aria-label="云端同步目录路径"
                    value={form.cloud_folder_path}
                    readOnly
                    onClick={() => setPickerOpen(true)}
                  />
                  <button type="button" onClick={() => setPickerOpen(true)}>
                    选择网盘目录
                  </button>
                </div>
                <p className={styles.hint}>
                  支持映射整个网盘或指定特定影视文件夹（自动保持多级子目录树结构）。
                </p>
              </div>

              <div className={styles.field}>
                <span>2. NAS 本地 STRM 存放目录（供飞牛影视/Emby 挂载）：</span>
                <div className={styles.fieldRow}>
                  <input
                    aria-label="STRM 输出目录"
                    value={form.output_dir}
                    placeholder="/vol1/1000/光鸭网盘/STRM影视库"
                    onChange={(event) =>
                      patchForm({ output_dir: event.target.value })
                    }
                  />
                  {onBrowseOutputDir && (
                    <button type="button" onClick={() => void browseOutput()}>
                      浏览 NAS 目录
                    </button>
                  )}
                </div>
                <p className={styles.hint}>
                  在飞牛影视 / Emby / Jellyfin 媒体库中添加该 NAS
                  目录即可自动刮削海报墙。
                </p>
              </div>

              <div className={styles.field}>
                <span>3. STRM 局域网/外网播放网关地址：</span>
                <div className={styles.fieldRow}>
                  <input
                    aria-label="STRM 网关地址"
                    value={form.base_url}
                    placeholder={buildAccessUrl("192.168.x.x")}
                    onChange={(event) =>
                      patchForm({ base_url: event.target.value })
                    }
                  />
                  <button
                    type="button"
                    onClick={() => {
                      const url = autoBaseUrl(payload.detected_ip);
                      patchForm({ base_url: url });
                      notify(`已填入 NAS 局域网网关地址: ${url}`);
                    }}
                  >
                    自动获取IP
                  </button>
                </div>
                <p className={styles.hint}>
                  请勿填写 127.0.0.1，应使用 NAS 局域网 IP
                  或反代域名，确保电视/手机/Docker 均可访问。
                </p>
              </div>

              <div className={styles.scheduleRow}>
                <div>
                  <div className={styles.field}>
                    <span>定时自动增量同步</span>
                    <span className={styles.hint}>
                      后台定期扫描网盘新增影视并自动生成 .strm
                    </span>
                  </div>
                </div>
                <label className={styles.field}>
                  <span className={styles.hint}>同步间隔</span>
                  <select
                    aria-label="定时同步间隔"
                    value={String(form.schedule_interval_min)}
                    onChange={(event) =>
                      patchForm({
                        schedule_interval_min: Number(event.target.value) || 0,
                      })
                    }
                  >
                    {scheduleOptions.map((option) => (
                      <option key={option.value} value={String(option.value)}>
                        {option.label}
                      </option>
                    ))}
                  </select>
                </label>
              </div>

              <div className={styles.checkGroup}>
                <label className={styles.check}>
                  <input
                    type="checkbox"
                    checked={form.download_subtitles}
                    onChange={(event) =>
                      patchForm({ download_subtitles: event.target.checked })
                    }
                  />
                  <span>自动同步外挂字幕（.srt / .ass / .vtt / .sub）</span>
                </label>
                <label className={styles.check}>
                  <input
                    type="checkbox"
                    checked={form.download_metadata}
                    onChange={(event) =>
                      patchForm({ download_metadata: event.target.checked })
                    }
                  />
                  <span>同步 NFO 与海报图（.nfo / .jpg / .png）</span>
                </label>
                <label className={styles.check}>
                  <input
                    type="checkbox"
                    checked={form.auto_sync_offline}
                    onChange={(event) =>
                      patchForm({ auto_sync_offline: event.target.checked })
                    }
                  />
                  <span>离线下载完成自动联动</span>
                </label>
                <label className={styles.check}>
                  <input
                    type="checkbox"
                    checked={form.overwrite}
                    onChange={(event) =>
                      patchForm({ overwrite: event.target.checked })
                    }
                  />
                  <span>覆盖更新同名 STRM</span>
                </label>
                <label className={styles.check}>
                  <input
                    type="checkbox"
                    checked={form.clean_orphans}
                    onChange={(event) =>
                      patchForm({ clean_orphans: event.target.checked })
                    }
                  />
                  <span>清理失效残留 STRM</span>
                </label>
                <label className={styles.check}>
                  <input
                    type="checkbox"
                    checked={form.use_proxy}
                    onChange={(event) =>
                      patchForm({ use_proxy: event.target.checked })
                    }
                  />
                  <span>启用本地流式代理中转（默认 302 直连）</span>
                </label>
              </div>
            </>
          ) : (
            <p role="status">正在准备配置表单…</p>
          )}
        </section>

        <section className={styles.panel} aria-labelledby="strm-status-title">
          <div className={styles.panelHeader}>
            <h2 id="strm-status-title">同步状态与直链缓存监控</h2>
            <button
              type="button"
              disabled={busy !== ""}
              onClick={() => void onClearCache()}
            >
              清空直链缓存 ({payload.cache_count})
            </button>
          </div>

          <div className={styles.stats}>
            <div className={styles.stat}>
              <strong>{stats.created}</strong>
              <span>生成/更新 STRM</span>
            </div>
            <div className={styles.stat}>
              <strong>{stats.skipped}</strong>
              <span>跳过未变更</span>
            </div>
            <div className={styles.stat}>
              <strong>{stats.subs}</strong>
              <span>同步字幕/元数据</span>
            </div>
            <div className={styles.stat}>
              <strong>{stats.scanned}</strong>
              <span>扫描目录数</span>
            </div>
          </div>

          <div className={styles.activity}>
            <div className={styles.activityTop}>
              <span>{activity.action}</span>
              <span>302 缓存命中: {payload.total_hits} 次</span>
            </div>
            <div className={styles.activityFile}>{activity.file}</div>
          </div>

          <div className={styles.tabs} role="group" aria-label="STRM 状态面板">
            <button
              type="button"
              aria-pressed={tab === "recent"}
              onClick={() => setTab("recent")}
            >
              最近生成的 .strm ({payload.status.recentFiles.length})
            </button>
            <button
              type="button"
              aria-pressed={tab === "logs"}
              onClick={() => setTab("logs")}
            >
              执行日志
            </button>
          </div>

          {tab === "recent" &&
            (payload.status.recentFiles.length === 0 ? (
              <p className={styles.empty}>
                尚未生成 STRM 记录，点击「立即同步 STRM
                影视库」开始构建海报墙音源。
              </p>
            ) : (
              <ul className={styles.recentList}>
                {payload.status.recentFiles.map((item, index) => {
                  const safeUrl = safeStreamUrl(item.streamUrl);
                  const key =
                    item.strmPath || item.streamUrl || item.strmName || index;
                  return (
                    <li key={`${key}-${index}`} className={styles.recentRow}>
                      <div className={styles.recentInfo}>
                        <span
                          className={styles.recentName}
                          title={item.strmName}
                        >
                          {item.strmName || "未命名 STRM"}
                        </span>
                        <span
                          className={styles.recentPath}
                          title={item.strmPath}
                        >
                          {item.strmPath}
                        </span>
                      </div>
                      <div className={styles.recentActions}>
                        {safeUrl ? (
                          <button
                            type="button"
                            aria-label={`复制串流 ${item.strmName || item.strmPath}`}
                            onClick={() => void onCopyStream(item)}
                          >
                            复制串流
                          </button>
                        ) : (
                          <span className={styles.warnText}>串流地址异常</span>
                        )}
                      </div>
                    </li>
                  );
                })}
              </ul>
            ))}

          {tab === "logs" && (
            <pre
              ref={logsRef}
              className={styles.strmLogs}
              aria-label="STRM 执行日志"
            >
              {logsText || "暂无执行日志"}
            </pre>
          )}
        </section>
      </div>

      {clearFilesOpen && (
        <Dialog
          title="清除已生成的 STRM 文件？"
          onClose={() => {
            if (busyRef.current) return;
            setClearFilesOpen(false);
            setClearFilesError("");
          }}
        >
          <p>确定要删除 STRM 输出目录下所有已生成的 .strm 文件吗？</p>
          <p>目录：{payload.config.output_dir || "（未配置）"}</p>
          <p>
            只会删除 .strm 文件，不会删除视频、字幕或其它文件；操作不可恢复。
          </p>
          {clearFilesError && (
            <p className={styles.error} role="alert">
              {clearFilesError}
            </p>
          )}
          <button
            type="button"
            className="primary"
            disabled={busy === "clearFiles"}
            onClick={() => void onConfirmClearFiles()}
          >
            {busy === "clearFiles" ? "正在清除..." : "确认清除"}
          </button>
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
    </section>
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
