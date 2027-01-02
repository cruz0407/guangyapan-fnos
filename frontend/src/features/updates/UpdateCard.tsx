import {
  useCallback,
  useEffect,
  useId,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { publishUpdateAvailable } from "../../app/shellBadges";
import { Dialog, useNotify } from "../../shared/ui";
import { usePolledQuery } from "../../shared/usePolledQuery";
import {
  confirmUpdate,
  describeUpdateActionError,
  readUpdateStatus,
  readVersionCheck,
  startUpdate,
} from "./api";
import {
  DEFAULT_RELEASE_URL,
  DEFAULT_REPO_URL,
  displayedUpdateMessage,
  getWebAccessInfo,
  isUpdateActive,
  isUpdateLocked,
  needsFingerprintConfirmation,
  releasesUrlForRepo,
  sanitizeReleaseUrl,
  sanitizeRepoUrl,
  updateStageLabel,
  type UpdateStatus,
  type VersionCheck,
} from "./model";

const VERSION_KEY = ["updates", "version"] as const;
const STATUS_KEY = ["updates", "status"] as const;

function messageOf(error: unknown, fallback: string): string {
  if (error instanceof Error && error.message) return error.message;
  return fallback;
}

function blankStatus(current: UpdateStatus | undefined): UpdateStatus {
  if (current) return current;
  return {
    supported: true,
    support_reason: "",
    fallback_manual: false,
    release_url: "",
    stage: "idle",
    progress: 0,
    message: "",
    needs_confirmation: false,
    fingerprint: "",
    target_version: "",
    current_version: "",
    package_sha256: "",
    error: "",
    stale: false,
    can_retry: false,
    blocked_reason: "",
  };
}

function UpdateStatusPoller({ seqRef }: { seqRef: { current: number } }) {
  const client = useQueryClient();
  const load = useCallback(
    async (_previous: UpdateStatus | undefined, signal: AbortSignal) => {
      const seq = seqRef.current;
      const result = await readUpdateStatus(signal);
      if (seq !== seqRef.current)
        return client.getQueryData<UpdateStatus>(STATUS_KEY) ?? result;
      return result;
    },
    [client, seqRef],
  );
  usePolledQuery(STATUS_KEY, load, 1500);
  return null;
}

export interface UpdateCardProps {
  version?: string;
  githubUrl?: string;
}

export function UpdateCard({ version, githubUrl }: UpdateCardProps) {
  const notify = useNotify();
  const client = useQueryClient();
  const titleId = useId();
  const aliveRef = useRef(true);
  const checkingRef = useRef(false);
  const startingRef = useRef(false);
  const confirmingRef = useRef(false);
  const seqRef = useRef(0);
  const lastTerminalRef = useRef("");
  const manualControllerRef = useRef<AbortController | null>(null);
  const startControllerRef = useRef<AbortController | null>(null);
  const confirmControllerRef = useRef<AbortController | null>(null);

  const [checking, setChecking] = useState(false);
  const [manualError, setManualError] = useState("");
  const [starting, setStarting] = useState(false);
  const [confirming, setConfirming] = useState(false);
  const [confirmError, setConfirmError] = useState("");
  const [actionError, setActionError] = useState("");
  const [fallbackManual, setFallbackManual] = useState<{
    message: string;
    releaseUrl: string;
  } | null>(null);
  const [forcePoll, setForcePoll] = useState(false);
  const [dismissedFingerprint, setDismissedFingerprint] = useState("");

  useEffect(() => {
    aliveRef.current = true;
    return () => {
      aliveRef.current = false;
      manualControllerRef.current?.abort();
      startControllerRef.current?.abort();
      confirmControllerRef.current?.abort();
    };
  }, []);

  const versionQuery = useQuery<VersionCheck>({
    queryKey: VERSION_KEY,
    queryFn: ({ signal }) => readVersionCheck(false, signal),
  });
  // Legacy `checkForUpdates` lights the settings dock dot when a release is
  // available and hides it when the current version is up to date.
  const hasUpdate = versionQuery.data?.has_update === true;
  useEffect(() => {
    publishUpdateAvailable(hasUpdate);
    return () => publishUpdateAvailable(false);
  }, [hasUpdate]);
  const statusQuery = useQuery<UpdateStatus>({
    queryKey: STATUS_KEY,
    queryFn: ({ signal }) => readUpdateStatus(signal),
  });

  const status = statusQuery.data;
  const versionData = versionQuery.data;
  const repoUrl = sanitizeRepoUrl(githubUrl);
  const releaseFallback = githubUrl
    ? releasesUrlForRepo(repoUrl)
    : DEFAULT_RELEASE_URL;
  const latestVersion =
    versionData && versionData.has_update && versionData.latest_version
      ? versionData.latest_version
      : "";
  const versionErrorText =
    manualError ||
    (versionQuery.error && !versionData
      ? messageOf(versionQuery.error, "网络异常或 GitHub 连接受限")
      : "");
  const statusError =
    statusQuery.error instanceof Error ? statusQuery.error.message : "";
  const active = status ? isUpdateActive(status) : false;
  const confirmNeeded = status ? needsFingerprintConfirmation(status) : false;
  const confirmOpen =
    confirmNeeded && dismissedFingerprint !== (status?.fingerprint ?? "");
  const shouldPoll = forcePoll || active || confirmNeeded;
  const stage = status?.stage ?? "idle";
  const progress = status?.progress ?? 0;
  const supported = status ? status.supported !== false : true;

  useEffect(() => {
    if (
      status &&
      !isUpdateActive(status) &&
      !needsFingerprintConfirmation(status)
    )
      setForcePoll(false);
  }, [status]);

  useEffect(() => {
    if (!confirmNeeded) {
      setConfirmError("");
      setDismissedFingerprint("");
    }
  }, [confirmNeeded]);

  const terminalKey =
    status && ["success", "failed", "unknown"].includes(status.stage)
      ? `${status.stage}|${status.error}|${status.message}|${status.target_version}`
      : "";
  useEffect(() => {
    if (!status || !terminalKey || lastTerminalRef.current === terminalKey)
      return;
    lastTerminalRef.current = terminalKey;
    if (status.stage === "success")
      notify("更新完成，请重新加载页面或等待应用重启");
    else if (status.stage === "failed")
      notify(displayedUpdateMessage(status) || "更新失败");
    else if (status.stage === "unknown")
      notify(
        displayedUpdateMessage(status) ||
          "需前往应用中心确认更新结果，请勿重复提交",
      );
    // Terminal transition toast is keyed by terminalKey to fire once.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [terminalKey]);

  async function checkForUpdatesManual() {
    if (checkingRef.current || versionQuery.isFetching) return;
    checkingRef.current = true;
    setChecking(true);
    setManualError("");
    manualControllerRef.current?.abort();
    const controller = new AbortController();
    manualControllerRef.current = controller;
    try {
      const result = await readVersionCheck(true, controller.signal);
      if (!aliveRef.current || controller.signal.aborted) return;
      client.setQueryData<VersionCheck>(VERSION_KEY, result);
      setFallbackManual(null);
      setActionError("");
      notify(
        result.has_update
          ? `发现新版本 v${result.latest_version}！`
          : "当前已是最新版本",
      );
    } catch (error) {
      if (!aliveRef.current || controller.signal.aborted) return;
      setManualError(messageOf(error, "检查更新超时"));
      notify("检查更新超时，请直接访问 GitHub 页面");
    } finally {
      if (aliveRef.current && !controller.signal.aborted) {
        checkingRef.current = false;
        setChecking(false);
      }
    }
  }

  async function startInAppUpdate() {
    const currentStatus =
      client.getQueryData<UpdateStatus>(STATUS_KEY) ?? status;
    if (
      startingRef.current ||
      confirmingRef.current ||
      (currentStatus ? isUpdateLocked(currentStatus) : false)
    ) {
      notify("更新任务正在进行中，请勿重复提交");
      return;
    }
    startingRef.current = true;
    setStarting(true);
    setActionError("");
    setFallbackManual(null);
    startControllerRef.current?.abort();
    const controller = new AbortController();
    startControllerRef.current = controller;
    try {
      const result = await startUpdate(controller.signal);
      if (!aliveRef.current || controller.signal.aborted) return;
      seqRef.current += 1;
      const base = blankStatus(currentStatus);
      client.setQueryData<UpdateStatus>(STATUS_KEY, {
        ...base,
        stage: result.stage || "checking",
        target_version: result.target_version || base.target_version,
        current_version: result.current_version || base.current_version,
        progress: base.progress,
        message: "",
        error: "",
        needs_confirmation: false,
        fingerprint: "",
        active: true,
        stale: false,
        blocked_reason: "",
      });
      setForcePoll(true);
    } catch (failure) {
      if (!aliveRef.current || controller.signal.aborted) return;
      const info = describeUpdateActionError(failure, "启动应用内更新失败");
      const message = info.network ? "启动应用内更新失败" : info.message;
      if (info.unsupported || info.fallbackManual || info.network) {
        setFallbackManual({
          message: info.network
            ? "启动应用内更新失败，请检查网络或前往 GitHub Releases 手动下载。"
            : info.message,
          releaseUrl: sanitizeReleaseUrl(info.releaseUrl, releaseFallback),
        });
      }
      setActionError(message);
      notify(message);
    } finally {
      if (aliveRef.current && !controller.signal.aborted) {
        startingRef.current = false;
        setStarting(false);
      }
    }
  }

  async function confirmInAppUpdate() {
    if (confirmingRef.current) return;
    const currentStatus =
      client.getQueryData<UpdateStatus>(STATUS_KEY) ?? status;
    const fingerprint = (currentStatus?.fingerprint ?? "").trim();
    if (!fingerprint) {
      notify("缺少包校验指纹，无法确认安装");
      return;
    }
    confirmingRef.current = true;
    setConfirming(true);
    setConfirmError("");
    confirmControllerRef.current?.abort();
    const controller = new AbortController();
    confirmControllerRef.current = controller;
    try {
      const result = await confirmUpdate(fingerprint, controller.signal);
      if (!aliveRef.current || controller.signal.aborted) return;
      setDismissedFingerprint(fingerprint);
      seqRef.current += 1;
      const base = blankStatus(currentStatus);
      client.setQueryData<UpdateStatus>(STATUS_KEY, {
        ...base,
        stage: result.stage || "installing",
        target_version: result.target_version || base.target_version,
        message: "",
        error: "",
        needs_confirmation: false,
        fingerprint: "",
        active: true,
        stale: false,
        blocked_reason: "",
      });
      setForcePoll(true);
    } catch (failure) {
      if (!aliveRef.current || controller.signal.aborted) return;
      const info = describeUpdateActionError(failure, "确认更新失败");
      const message = info.network
        ? "确认更新失败，请重试"
        : info.message || "确认更新失败";
      setConfirmError(message);
      notify(message);
      seqRef.current += 1;
      try {
        const fresh = await readUpdateStatus(controller.signal);
        if (!aliveRef.current || controller.signal.aborted) return;
        client.setQueryData<UpdateStatus>(STATUS_KEY, fresh);
      } catch {
        /* keep the prior status for manual retry */
      }
    } finally {
      if (aliveRef.current && !controller.signal.aborted) {
        confirmingRef.current = false;
        setConfirming(false);
      }
    }
  }

  function dismissConfirm() {
    if (confirming) return;
    setDismissedFingerprint(status?.fingerprint ?? "");
    setConfirmError("");
  }

  const fallbackActive = fallbackManual !== null;
  let badgeText = "已是最新版本";
  let desc: ReactNode = "点击下方按钮可实时检测 GitHub Releases 最新套件更新。";
  if (status?.stage === "success") {
    badgeText = `已更新至 v${status.target_version || latestVersion || versionData?.current_version || ""}`;
    desc = "✅ 更新完成！请重新加载页面或等待应用重启。";
  } else if (versionErrorText) {
    badgeText = "检测受限";
    desc =
      "网络异常或 GitHub 连接受限，可直接访问上方 GitHub 主页查看最新版本。";
  } else if (versionData) {
    if (versionData.has_update) {
      badgeText = `发现新版本 v${versionData.latest_version}`;
      desc = (
        <>
          <strong>🎉 发现新版本 v{versionData.latest_version} 发布！</strong>
          <br />
          <span>
            {versionData.release_title ||
              "请前往 GitHub Releases 下载并安装最新 .fpk 套件。"}
          </span>
        </>
      );
    } else if (versionData.error) {
      desc = (
        <>
          当前版本 <strong>v{versionData.current_version}</strong>。
          <br />
          <span>
            {versionData.error_hint ||
              "无法直接连接 GitHub API，您可随时访问 GitHub Releases 页面查看最新发布包。"}
          </span>
        </>
      );
    } else {
      desc = (
        <>
          当前版本 <strong>v{versionData.current_version}</strong>{" "}
          为最新版本，系统运行稳定。
        </>
      );
    }
  }
  if (fallbackManual) {
    desc = (
      <>
        <strong>应用内自动更新不可用</strong>
        <br />
        <span>{fallbackManual.message}</span>
      </>
    );
  }

  const downloadHref = sanitizeReleaseUrl(
    fallbackManual?.releaseUrl ||
      versionData?.release_url ||
      status?.release_url,
    releaseFallback,
  );
  const showDownload = Boolean(latestVersion) || fallbackActive;

  let installVisible = false;
  let installLabel = "🚀 立即更新";
  let installDisabled = false;
  if (confirmNeeded) {
    installVisible = Boolean(latestVersion);
    installLabel = "⏳ 等待确认";
    installDisabled = true;
  } else if (active) {
    installVisible = Boolean(latestVersion);
    installLabel = "⏳ 更新中...";
    installDisabled = true;
  } else if (stage === "unknown") {
    installVisible = Boolean(latestVersion);
    installLabel = "⚠️ 需应用中心确认";
    installDisabled = true;
  } else if (latestVersion && supported && !status?.blocked_reason) {
    installVisible = true;
    installLabel = starting ? "⏳ 正在启动更新..." : "🚀 立即更新";
    installDisabled = starting;
  }

  const panelMessage = status ? displayedUpdateMessage(status) : "";
  const access = getWebAccessInfo(window.location);
  const targetLabel = status?.target_version
    ? `v${status.target_version}`
    : "--";

  return (
    <section className="setting-card" aria-labelledby={titleId}>
      <h2 className="setting-card-title" id={titleId}>
        ℹ️ 应用介绍与更新检查
      </h2>
      <p className="setting-card-desc">
        当前运行版本:{" "}
        <strong style={{ color: "var(--brand)" }}>
          {version ? `v${version}` : "读取中…"}
        </strong>
      </p>
      <div className="legacy-info-block">
        <div className="legacy-info-row">
          <span>
            🌐 网页独立访问地址 (当前端口: <code>{access.port}</code>):
          </span>
          <a href={access.origin} target="_blank" rel="noopener noreferrer">
            {access.origin}
          </a>
        </div>
        <p className="legacy-hint">
          除在飞牛桌面点击图标以微应用窗口打开外，您也可以在任意局域网浏览器直接输入{" "}
          <code>{access.origin}</code> 独立全屏访问。
        </p>
      </div>
      <div className="legacy-info-block">
        <div className="legacy-info-row">
          <a
            href={repoUrl || DEFAULT_REPO_URL}
            target="_blank"
            rel="noopener noreferrer"
          >
            GitHub 官方发布源:
          </a>
          <span className="legacy-badge">{badgeText}</span>
        </div>
        <div className="legacy-desc">{desc}</div>
        {!fallbackManual &&
          status &&
          !supported &&
          latestVersion &&
          status.support_reason && (
            <p className="legacy-warning">
              应用内自动更新不可用：{status.support_reason}
            </p>
          )}
        {status?.blocked_reason && (
          <p role="status" className="legacy-warning">
            {status.blocked_reason}
          </p>
        )}
      </div>

      {actionError && (
        <p role="alert" className="legacy-error">
          {actionError}
        </p>
      )}
      {statusError && (
        <div className="legacy-alert" role="alert">
          <span>读取更新状态失败：{statusError}</span>
          <button
            type="button"
            className="btn-secondary btn-sm"
            disabled={statusQuery.isFetching}
            onClick={() => void statusQuery.refetch()}
          >
            重试状态
          </button>
        </div>
      )}
      {statusQuery.isPending && !status && (
        <p role="status" className="legacy-hint">
          正在读取更新状态…
        </p>
      )}
      {shouldPoll && <UpdateStatusPoller seqRef={seqRef} />}

      {status && stage !== "idle" && (
        <div className="legacy-progress-panel" aria-live="polite">
          <div className="legacy-progress-header">
            <span role="status">{updateStageLabel(stage)}</span>
            <span className="legacy-progress-percent">{progress}%</span>
          </div>
          <div
            className="legacy-progress-bar"
            role="progressbar"
            aria-label="更新进度"
            aria-valuemin={0}
            aria-valuemax={100}
            aria-valuenow={progress}
          >
            <div
              className="legacy-progress-fill"
              style={{ width: `progress%` }}
            />
          </div>
          <p role="status" className="legacy-hint">
            {panelMessage}
          </p>
          {status.stale && (
            <p role="status" className="legacy-warning">
              上次更新已中断，可重新尝试；如仍异常请前往 GitHub Releases
              手动下载。
            </p>
          )}
          <div className="legacy-row">
            {stage === "success" && (
              <button
                type="button"
                className="btn-secondary btn-sm"
                onClick={() => window.location.reload()}
              >
                🔄 重新加载页面
              </button>
            )}
            {confirmNeeded && !confirmOpen && (
              <button
                type="button"
                className="btn-primary btn-sm"
                disabled={confirming}
                onClick={() => setDismissedFingerprint("")}
              >
                ✅ 确认继续更新
              </button>
            )}
          </div>
        </div>
      )}

      <div className="legacy-row">
        <button
          type="button"
          className="btn-secondary btn-sm"
          disabled={checking || versionQuery.isFetching}
          onClick={() => void checkForUpdatesManual()}
        >
          {checking ? "⏳ 检查中..." : "🔍 检查更新"}
        </button>
        {installVisible && (
          <button
            type="button"
            className="btn-primary btn-sm"
            disabled={installDisabled}
            onClick={() => void startInAppUpdate()}
          >
            {installLabel}
          </button>
        )}
        {showDownload && (
          <a
            className="btn-primary btn-sm"
            href={downloadHref}
            target="_blank"
            rel="noopener noreferrer"
          >
            ⬇️ 立即获取最新包
          </a>
        )}
      </div>

      {confirmOpen &&
        status &&
        (() => {
          const releaseUrl = sanitizeReleaseUrl(
            status.release_url,
            releaseFallback,
          );
          const header = (
            <div className="modal-header">
              <div className="modal-title">
                <span style={{ fontSize: "18px" }}>⚠️</span>
                <span
                  id="updateConfirmModalTitle"
                  role="heading"
                  aria-level={2}
                >
                  确认安装未签名更新包
                </span>
              </div>
              <button
                type="button"
                className="close-btn"
                aria-label="关闭"
                onClick={dismissConfirm}
              >
                &times;
              </button>
            </div>
          );
          return (
            <Dialog
              header={header}
              labelledBy="updateConfirmModalTitle"
              backdropId="updateConfirmModal"
              onClose={dismissConfirm}
              modalStyle={{ width: "560px", maxWidth: "95vw" }}
              bodyStyle={{ padding: "20px 24px", gap: "14px" }}
              busy={confirming}
              hideCancel
            >
              <div
                style={{
                  fontSize: "13px",
                  lineHeight: 1.7,
                  color: "var(--text-main)",
                }}
              >
                应用中心未自动验证该安装包（未签名或需要手动确认）。请核对下方指纹，确认来源可信后再继续；如不确认可取消并前往
                GitHub Releases 手动下载安装。
              </div>
              <div
                style={{
                  background: "var(--bg-input)",
                  border: "1px solid var(--border-subtle)",
                  borderRadius: "10px",
                  padding: "12px 14px",
                  fontSize: "12px",
                }}
              >
                <div
                  style={{ color: "var(--text-muted)", marginBottom: "4px" }}
                >
                  目标版本:{" "}
                  <strong
                    id="updateConfirmVersion"
                    style={{ color: "var(--brand)" }}
                  >
                    {targetLabel}
                  </strong>
                </div>
                <div
                  style={{ color: "var(--text-muted)", marginBottom: "4px" }}
                >
                  包校验指纹 (SHA256):
                </div>
                <code
                  id="updateConfirmFingerprint"
                  style={{
                    display: "block",
                    wordBreak: "break-all",
                    fontFamily: "monospace",
                    fontSize: "12px",
                    color: "var(--text-main)",
                  }}
                >
                  {status.fingerprint}
                </code>
              </div>
              <div style={{ fontSize: "12px", color: "var(--text-muted)" }}>
                不会自动接受风险：必须由您明确确认后才会提交
                signatureConfirmation。也可选择
                <a
                  id="updateConfirmManualLink"
                  href={releaseUrl}
                  target="_blank"
                  rel="noopener noreferrer"
                  style={{ color: "var(--brand)", textDecoration: "underline" }}
                >
                  前往 GitHub Releases 手动下载
                </a>
                。
              </div>
              <div
                style={{
                  display: "flex",
                  justifyContent: "flex-end",
                  gap: "10px",
                  marginTop: "4px",
                  flexWrap: "wrap",
                }}
              >
                <a
                  id="updateConfirmManualBtn"
                  href={releaseUrl}
                  target="_blank"
                  rel="noopener noreferrer"
                  className="btn-secondary btn-sm"
                  style={{ textDecoration: "none" }}
                >
                  ⬇️ 手动下载安装包
                </a>
                <button
                  type="button"
                  className="btn-secondary btn-sm"
                  disabled={confirming}
                  onClick={dismissConfirm}
                >
                  取消
                </button>
                <button
                  type="button"
                  className="btn-primary btn-sm"
                  id="updateConfirmSubmitBtn"
                  disabled={confirming}
                  onClick={() => void confirmInAppUpdate()}
                >
                  {confirming ? "⏳ 提交中..." : "✅ 我已核对指纹，确认安装"}
                </button>
              </div>
              {confirmError && (
                <p role="alert" className="legacy-error">
                  {confirmError}
                </p>
              )}
            </Dialog>
          );
        })()}
    </section>
  );
}
