import { ApiError, api } from "../../api/transport";
import {
  decodeApproveResult,
  decodeClientsList,
  decodeIntegrationConfig,
  decodeIntegrationToggle,
  decodeRejectResult,
  decodeRequestsList,
  decodeRevokeResult,
  type IntegrationState,
} from "./model";

export async function readIntegrationConfig(
  signal?: AbortSignal,
): Promise<boolean> {
  const payload = await api<unknown>("/api/integration-config", { signal });
  return decodeIntegrationConfig(payload);
}

export async function setIntegrationEnabled(
  enabled: boolean,
  signal?: AbortSignal,
): Promise<boolean> {
  const payload = await api<unknown>("/api/integration-config", {
    method: "POST",
    json: { enabled },
    signal,
  });
  return decodeIntegrationToggle(payload);
}

function rejectedReason(results: PromiseSettledResult<unknown>[]): Error {
  const rejected = results.filter(
    (item): item is PromiseRejectedResult => item.status === "rejected",
  );
  const reason =
    rejected.find(
      (item) =>
        !(item.reason instanceof ApiError && item.reason.status === 404),
    )?.reason ?? rejected[0]?.reason;
  if (reason instanceof Error) return reason;
  return new Error("加载联动授权信息失败");
}

export async function readIntegrationState(
  signal?: AbortSignal,
): Promise<IntegrationState> {
  const enabled = await readIntegrationConfig(signal);
  if (!enabled) return { enabled: false, requests: [], clients: [] };
  const [pending, clients] = await Promise.allSettled([
    api<unknown>("/api/integration/pair/requests", { signal }).then(
      decodeRequestsList,
    ),
    api<unknown>("/api/integration/clients", { signal }).then(
      decodeClientsList,
    ),
  ]);
  if (pending.status === "rejected" || clients.status === "rejected") {
    const bothRejected =
      pending.status === "rejected" && clients.status === "rejected";
    const allNotFound =
      bothRejected &&
      [pending.reason, clients.reason].every(
        (reason) => reason instanceof ApiError && reason.status === 404,
      );
    if (allNotFound) return { enabled: false, requests: [], clients: [] };
    throw rejectedReason([pending, clients]);
  }
  return { enabled: true, requests: pending.value, clients: clients.value };
}

export async function approveIntegrationRequest(
  requestId: string,
  signal?: AbortSignal,
): Promise<void> {
  const payload = await api<unknown>(
    `/api/integration/pair/requests/${encodeURIComponent(requestId)}/approve`,
    { method: "POST", json: {}, signal },
  );
  decodeApproveResult(payload);
}

export async function rejectIntegrationRequest(
  requestId: string,
  signal?: AbortSignal,
): Promise<void> {
  const payload = await api<unknown>(
    `/api/integration/pair/requests/${encodeURIComponent(requestId)}/reject`,
    { method: "POST", json: {}, signal },
  );
  decodeRejectResult(payload);
}

export async function revokeIntegrationClient(
  clientId: string,
  signal?: AbortSignal,
): Promise<void> {
  const payload = await api<unknown>(
    `/api/integration/clients/${encodeURIComponent(clientId)}`,
    { method: "DELETE", signal },
  );
  decodeRevokeResult(payload);
}
