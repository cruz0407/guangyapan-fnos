import { useCallback, useEffect, useId, useRef, useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { usePolledQuery } from "../../shared/usePolledQuery";
import { Dialog, useNotify } from "../../shared/ui";
import {
  approveIntegrationRequest,
  readIntegrationState,
  rejectIntegrationRequest,
  revokeIntegrationClient,
  setIntegrationEnabled,
} from "./api";
import {
  DISABLE_CONFIRM_TEXT,
  REJECT_CONFIRM_TEXT,
  REVOKE_CONFIRM_TEXT,
  formatIntegrationRemaining,
  formatIntegrationTime,
  integrationBadgeText,
  integrationItemName,
  type IntegrationClient,
  type IntegrationRequest,
  type IntegrationState,
} from "./model";

const INTEGRATION_STATE_KEY = ["integrations", "state"] as const;

function messageOf(error: unknown, fallback: string): string {
  if (error instanceof Error && error.message) return error.message;
  return fallback;
}

export function IntegrationCard() {
  const notify = useNotify();
  const client = useQueryClient();
  const titleId = useId();
  const aliveRef = useRef(true);
  const seqRef = useRef(0);
  const toggleBusyRef = useRef(false);
  const actionBusyRef = useRef(false);
  const refreshingRef = useRef(false);
  const toggleControllerRef = useRef<AbortController | null>(null);
  const actionControllerRef = useRef<AbortController | null>(null);
  const refreshControllerRef = useRef<AbortController | null>(null);

  const [actionError, setActionError] = useState("");
  const [toggleBusy, setToggleBusy] = useState(false);
  const [pendingAction, setPendingAction] = useState("");
  const [refreshing, setRefreshing] = useState(false);
  const [confirmDisable, setConfirmDisable] = useState(false);
  const [confirmReject, setConfirmReject] = useState<IntegrationRequest | null>(
    null,
  );
  const [confirmRevoke, setConfirmRevoke] = useState<IntegrationClient | null>(
    null,
  );

  useEffect(() => {
    aliveRef.current = true;
    return () => {
      aliveRef.current = false;
      toggleControllerRef.current?.abort();
      actionControllerRef.current?.abort();
      refreshControllerRef.current?.abort();
    };
  }, []);

  const load = useCallback(
    async (_previous: IntegrationState | undefined, signal: AbortSignal) => {
      const seq = seqRef.current;
      const state = await readIntegrationState(signal);
      if (seq !== seqRef.current)
        return (
          client.getQueryData<IntegrationState>(INTEGRATION_STATE_KEY) ?? state
        );
      return state;
    },
    [client],
  );

  const query = usePolledQuery(INTEGRATION_STATE_KEY, load, 5000);
  const data = query.data;

  async function reload(showBusy = true) {
    if (refreshingRef.current) return;
    refreshingRef.current = true;
    if (showBusy) setRefreshing(true);
    refreshControllerRef.current?.abort();
    const controller = new AbortController();
    refreshControllerRef.current = controller;
    seqRef.current += 1;
    try {
      const state = await readIntegrationState(controller.signal);
      if (!aliveRef.current || controller.signal.aborted) return;
      client.setQueryData<IntegrationState>(INTEGRATION_STATE_KEY, state);
      setActionError("");
    } catch (error) {
      if (!aliveRef.current || controller.signal.aborted) return;
      if (showBusy)
        setActionError(`加载联动授权信息失败: ${messageOf(error, "请重试")}`);
    } finally {
      if (aliveRef.current && !controller.signal.aborted) {
        refreshingRef.current = false;
        setRefreshing(false);
      }
    }
  }

  async function handleToggle(next: boolean) {
    if (toggleBusyRef.current || !data) return;
    toggleBusyRef.current = true;
    setToggleBusy(true);
    setActionError("");
    toggleControllerRef.current?.abort();
    const controller = new AbortController();
    toggleControllerRef.current = controller;
    seqRef.current += 1;
    try {
      const enabled = await setIntegrationEnabled(next, controller.signal);
      if (!aliveRef.current || controller.signal.aborted) return;
      if (!enabled) {
        seqRef.current += 1;
        client.setQueryData<IntegrationState>(INTEGRATION_STATE_KEY, {
          enabled: false,
          requests: [],
          clients: [],
        });
        notify("已关闭联动接口");
        return;
      }
      client.setQueryData<IntegrationState>(INTEGRATION_STATE_KEY, {
        enabled: true,
        requests: [],
        clients: [],
      });
      notify("已开启联动接口，外部客户端现在可以发起配对");
      seqRef.current += 1;
      try {
        const state = await readIntegrationState(controller.signal);
        if (!aliveRef.current || controller.signal.aborted) return;
        client.setQueryData<IntegrationState>(INTEGRATION_STATE_KEY, state);
      } catch (refreshError) {
        if (!aliveRef.current || controller.signal.aborted) return;
        setActionError(
          `加载联动授权信息失败: ${messageOf(refreshError, "请重试")}`,
        );
      }
    } catch (error) {
      if (!aliveRef.current || controller.signal.aborted) return;
      setActionError(`切换联动接口失败: ${messageOf(error, "请重试")}`);
    } finally {
      if (aliveRef.current && !controller.signal.aborted) {
        toggleBusyRef.current = false;
        setToggleBusy(false);
      }
    }
  }

  async function runAction(kind: "approve" | "reject" | "revoke", id: string) {
    if (actionBusyRef.current) return;
    actionBusyRef.current = true;
    setPendingAction(`${kind}:${id}`);
    setActionError("");
    actionControllerRef.current?.abort();
    const controller = new AbortController();
    actionControllerRef.current = controller;
    seqRef.current += 1;
    try {
      if (kind === "approve")
        await approveIntegrationRequest(id, controller.signal);
      else if (kind === "reject")
        await rejectIntegrationRequest(id, controller.signal);
      else await revokeIntegrationClient(id, controller.signal);
      if (!aliveRef.current || controller.signal.aborted) return;
      notify(
        kind === "approve"
          ? "已批准联动连接，等待客户端取回凭据"
          : kind === "reject"
            ? "已拒绝联动配对请求"
            : "已断开并吊销客户端凭据",
      );
      seqRef.current += 1;
      try {
        const state = await readIntegrationState(controller.signal);
        if (!aliveRef.current || controller.signal.aborted) return;
        client.setQueryData<IntegrationState>(INTEGRATION_STATE_KEY, state);
      } catch (refreshError) {
        if (!aliveRef.current || controller.signal.aborted) return;
        setActionError(
          `加载联动授权信息失败: ${messageOf(refreshError, "请重试")}`,
        );
      }
    } catch (error) {
      if (!aliveRef.current || controller.signal.aborted) return;
      const label =
        kind === "approve" ? "批准" : kind === "reject" ? "拒绝" : "断开";
      setActionError(`${label}失败: ${messageOf(error, "请重试")}`);
    } finally {
      if (aliveRef.current && !controller.signal.aborted) {
        actionBusyRef.current = false;
        setPendingAction("");
      }
    }
  }

  const queryError = query.error instanceof Error ? query.error.message : "";
  const errorText =
    actionError || (queryError ? `加载联动授权信息失败: ${queryError}` : "");
  const loading = !data && !errorText;
  const enabled = data?.enabled === true;
  const badge = data ? integrationBadgeText(data) : "读取中…";

  return (
    <section className="setting-card" aria-labelledby={titleId}>
      <div className="legacy-card-header">
        <h2
          className="setting-card-title"
          style={{ marginBottom: 0 }}
          id={titleId}
        >
          🔗 联动授权
        </h2>
        <span className="legacy-badge">{badge}</span>
      </div>
      <p>
        外部客户端（如
        JavSP）发起连接后，在此确认唯一联动目录。同意后客户端自动取回凭据，无需手工配置令牌；每个客户端只绑定一个获批目录，作业自动落入
        &lt;联动目录&gt;/&lt;job_id&gt;/。
      </p>
      <label className="legacy-toggle-label">
        <input
          type="checkbox"
          role="switch"
          aria-label="启用联动接口"
          checked={enabled}
          disabled={!data || toggleBusy}
          onChange={(event) => {
            if (!event.target.checked) setConfirmDisable(true);
            else void handleToggle(true);
          }}
        />
        <span>启用联动接口</span>
      </label>
      <p className="legacy-hint">
        联动接口默认关闭；打开开关后外部客户端即可发起配对，无需修改配置文件或重启服务。
      </p>
      {data && !enabled && (
        <p className="legacy-notice">
          联动接口已关闭，打开开关后外部客户端即可发起配对
        </p>
      )}
      {loading && <p role="status">正在读取联动授权…</p>}
      {errorText && (
        <div className="legacy-alert" role="alert">
          <span>{errorText}</span>
          <button
            type="button"
            className="btn-secondary btn-sm"
            disabled={refreshing}
            onClick={() => void reload()}
          >
            重试
          </button>
        </div>
      )}
      {data && enabled && (
        <>
          <div className="legacy-list-section">
            <h3>⏳ 待确认配对请求</h3>
            {data.requests.length === 0 ? (
              <p className="legacy-empty">暂无待确认请求</p>
            ) : (
              <ul className="legacy-list" aria-label="待确认配对请求">
                {data.requests.map((request) => {
                  const approveBusy =
                    pendingAction === `approve:${request.request_id}`;
                  const rejectBusy =
                    pendingAction === `reject:${request.request_id}`;
                  const name = request.client_name || "JavSP";
                  return (
                    <li key={request.request_id} className="legacy-item">
                      <div className="legacy-item-header">
                        <strong>
                          {integrationItemName(
                            request.client_name,
                            request.client_version,
                          )}
                        </strong>
                        <span className="legacy-meta">
                          剩余有效期:{" "}
                          {formatIntegrationRemaining(
                            request.remaining_seconds,
                          )}
                        </span>
                      </div>
                      <div className="legacy-meta">
                        来源: {request.source_ip || "--"} · 申请时间:{" "}
                        {formatIntegrationTime(request.created_at)}
                      </div>
                      <div className="legacy-path-row">
                        建议联动目录:{" "}
                        <code>
                          {request.proposed_dir || "（未提供建议目录）"}
                        </code>
                      </div>
                      <div className="legacy-item-actions">
                        <button
                          type="button"
                          className="btn-primary btn-sm"
                          disabled={pendingAction !== ""}
                          aria-label={`同意 ${name} 的配对请求`}
                          onClick={() =>
                            void runAction("approve", request.request_id)
                          }
                        >
                          {approveBusy ? "处理中…" : "同意"}
                        </button>
                        <button
                          type="button"
                          className="btn-danger btn-sm"
                          disabled={pendingAction !== ""}
                          aria-label={`拒绝 ${name} 的配对请求`}
                          onClick={() => setConfirmReject(request)}
                        >
                          {rejectBusy ? "处理中…" : "拒绝"}
                        </button>
                      </div>
                    </li>
                  );
                })}
              </ul>
            )}
          </div>
          <div className="legacy-list-section">
            <h3>✅ 已连接客户端</h3>
            {data.clients.length === 0 ? (
              <p className="legacy-empty">暂无已连接客户端</p>
            ) : (
              <ul className="legacy-list" aria-label="已连接客户端">
                {data.clients.map((item) => {
                  const name = item.client_name || "JavSP";
                  const actionKey = `revoke:${item.client_id}`;
                  return (
                    <li key={item.client_id} className="legacy-item">
                      <div className="legacy-item-header">
                        <strong>
                          {integrationItemName(
                            item.client_name,
                            item.client_version,
                          )}
                        </strong>
                        <button
                          type="button"
                          className="btn-danger btn-sm"
                          disabled={pendingAction !== ""}
                          aria-label={`断开并吊销 ${name}`}
                          onClick={() => setConfirmRevoke(item)}
                        >
                          {pendingAction === actionKey
                            ? "处理中…"
                            : "断开并吊销"}
                        </button>
                      </div>
                      <div className="legacy-meta">
                        来源: {item.source_ip || "--"} · 连接时间:{" "}
                        {formatIntegrationTime(item.connected_at)} · 最后活动:{" "}
                        {formatIntegrationTime(item.last_seen_at)}
                      </div>
                      <div className="legacy-path-row">
                        联动目录（只读）:{" "}
                        <code>{item.approved_dir || "--"}</code>
                      </div>
                    </li>
                  );
                })}
              </ul>
            )}
          </div>
        </>
      )}
      <div className="legacy-row">
        <button
          type="button"
          className="btn-secondary btn-sm"
          disabled={refreshing}
          onClick={() => void reload()}
        >
          {refreshing ? "刷新中..." : "🔄 刷新联动授权"}
        </button>
      </div>

      {confirmDisable && (
        <Dialog
          title="关闭联动接口？"
          onClose={() => {
            if (!toggleBusy) setConfirmDisable(false);
          }}
          width="460px"
          busy={toggleBusy}
          action={
            <button
              type="button"
              className="btn-danger btn-sm"
              disabled={toggleBusy}
              onClick={() => {
                setConfirmDisable(false);
                void handleToggle(false);
              }}
            >
              {toggleBusy ? "处理中…" : "确认关闭联动接口"}
            </button>
          }
        >
          <p>{DISABLE_CONFIRM_TEXT}</p>
        </Dialog>
      )}
      {confirmReject && (
        <Dialog
          title="拒绝联动配对请求？"
          onClose={() => {
            if (pendingAction === "") setConfirmReject(null);
          }}
          width="460px"
          busy={pendingAction !== ""}
          action={
            <button
              type="button"
              className="btn-danger btn-sm"
              disabled={pendingAction !== ""}
              onClick={() => {
                const target = confirmReject;
                setConfirmReject(null);
                if (target) void runAction("reject", target.request_id);
              }}
            >
              {pendingAction.startsWith("reject:") ? "处理中…" : "确认拒绝"}
            </button>
          }
        >
          <p>{REJECT_CONFIRM_TEXT}</p>
        </Dialog>
      )}
      {confirmRevoke && (
        <Dialog
          title="断开并吊销客户端？"
          onClose={() => {
            if (pendingAction === "") setConfirmRevoke(null);
          }}
          width="460px"
          busy={pendingAction !== ""}
          action={
            <button
              type="button"
              className="btn-danger btn-sm"
              disabled={pendingAction !== ""}
              onClick={() => {
                const target = confirmRevoke;
                setConfirmRevoke(null);
                if (target) void runAction("revoke", target.client_id);
              }}
            >
              {pendingAction.startsWith("revoke:")
                ? "处理中…"
                : "确认断开并吊销"}
            </button>
          }
        >
          <p>{REVOKE_CONFIRM_TEXT}</p>
        </Dialog>
      )}
    </section>
  );
}
