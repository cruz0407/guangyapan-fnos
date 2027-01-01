export function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

export interface IntegrationRequest {
  request_id: string;
  client_name: string;
  client_version: string;
  source_ip: string;
  proposed_dir: string;
  created_at: number;
  remaining_seconds: number;
}

export interface IntegrationClient {
  client_id: string;
  client_name: string;
  client_version: string;
  source_ip: string;
  approved_dir: string;
  connected_at: number;
  last_seen_at: number;
}

export interface IntegrationState {
  enabled: boolean;
  requests: IntegrationRequest[];
  clients: IntegrationClient[];
}

function requireString(record: Record<string, unknown>, key: string): string {
  const value = record[key];
  if (value === undefined || value === null) return "";
  if (typeof value !== "string") throw new Error("联动授权响应格式异常");
  return value;
}

function optionalNumber(record: Record<string, unknown>, key: string): number {
  const value = record[key];
  if (value === undefined || value === null) return 0;
  if (typeof value !== "number" || !Number.isFinite(value))
    throw new Error("联动授权响应格式异常");
  return value;
}

export function decodeIntegrationConfig(payload: unknown): boolean {
  if (!isRecord(payload) || typeof payload.enabled !== "boolean")
    throw new Error("联动接口配置格式异常");
  return payload.enabled;
}

export function decodeIntegrationToggle(payload: unknown): boolean {
  if (!isRecord(payload) || typeof payload.enabled !== "boolean")
    throw new Error("联动接口配置格式异常");
  return payload.enabled;
}

// Never fill in missing authorization details. Drop only the malformed
// request/client, retaining independently validated records.
function authorizationRows<T>(
  rows: unknown[],
  decode: (item: unknown) => T,
): T[] {
  const result: T[] = [];
  for (const item of rows) {
    try {
      result.push(decode(item));
    } catch (error) {
      if (!(error instanceof Error) || error.message !== "联动授权响应格式异常")
        throw error;
    }
  }
  if (rows.length && !result.length) throw new Error("联动授权响应格式异常");
  return result;
}
export function decodeRequestsList(payload: unknown): IntegrationRequest[] {
  if (!isRecord(payload) || !Array.isArray(payload.requests))
    throw new Error("联动授权响应格式异常");
  return authorizationRows(payload.requests, (item) => {
    if (!isRecord(item)) throw new Error("联动授权响应格式异常");
    const requestId = requireString(item, "request_id");
    if (!requestId) throw new Error("联动授权响应格式异常");
    return {
      request_id: requestId,
      client_name: requireString(item, "client_name"),
      client_version: requireString(item, "client_version"),
      source_ip: requireString(item, "source_ip"),
      proposed_dir: requireString(item, "proposed_dir"),
      created_at: optionalNumber(item, "created_at"),
      remaining_seconds: optionalNumber(item, "remaining_seconds"),
    };
  });
}

export function decodeClientsList(payload: unknown): IntegrationClient[] {
  if (!isRecord(payload) || !Array.isArray(payload.clients))
    throw new Error("联动授权响应格式异常");
  return authorizationRows(payload.clients, (item) => {
    if (!isRecord(item)) throw new Error("联动授权响应格式异常");
    const clientId = requireString(item, "client_id");
    if (!clientId) throw new Error("联动授权响应格式异常");
    return {
      client_id: clientId,
      client_name: requireString(item, "client_name"),
      client_version: requireString(item, "client_version"),
      source_ip: requireString(item, "source_ip"),
      approved_dir: requireString(item, "approved_dir"),
      connected_at: optionalNumber(item, "connected_at"),
      last_seen_at: optionalNumber(item, "last_seen_at"),
    };
  });
}

export function decodeApproveResult(payload: unknown): void {
  if (!isRecord(payload)) throw new Error("批准失败");
  if (payload.status !== undefined && payload.status !== "approved")
    throw new Error("批准失败");
}

export function decodeRejectResult(payload: unknown): void {
  if (!isRecord(payload)) throw new Error("拒绝失败");
  if (payload.status !== undefined && payload.status !== "rejected")
    throw new Error("拒绝失败");
}

export function decodeRevokeResult(payload: unknown): void {
  if (
    !isRecord(payload) ||
    payload.success !== true ||
    payload.revoked !== true
  )
    throw new Error("断开失败");
}

export function formatIntegrationRemaining(seconds: number): string {
  const value = Math.max(0, Math.ceil(Number(seconds) || 0));
  if (value >= 60) {
    const mins = Math.floor(value / 60);
    const secs = value % 60;
    return `${mins} 分 ${secs} 秒`;
  }
  return `${value} 秒`;
}

export function formatIntegrationTime(ts: number): string {
  const value = Number(ts);
  if (!value || !Number.isFinite(value)) return "--";
  try {
    const date = new Date(value * 1000);
    if (Number.isNaN(date.getTime())) return "--";
    return date.toLocaleString();
  } catch {
    return "--";
  }
}

export function integrationItemName(name: string, version: string): string {
  const base = name || "JavSP";
  return version ? `${base} v${version}` : base;
}

export function integrationBadgeText(state: IntegrationState): string {
  if (!state.enabled) return "未启用";
  if (state.requests.length > 0) return `待确认 ${state.requests.length}`;
  if (state.clients.length > 0) return `已连接 ${state.clients.length}`;
  return "未连接";
}

export const DISABLE_CONFIRM_TEXT =
  "关闭联动接口后，外部客户端将无法发起配对或调用联动作业接口（/api/integration/* 将不可用），但已连接的客户端绑定与作业数据会保留，重新开启后可恢复。确认关闭联动接口？";

export const REJECT_CONFIRM_TEXT = "确认拒绝该联动配对请求？";

export const REVOKE_CONFIRM_TEXT =
  "确认断开并吊销该客户端？吊销后其凭据立即失效，需要重新配对才能再次连接。";
