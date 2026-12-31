import { ApiError, api } from "../../api/transport";
import {
  decodeUpdateConfirm,
  decodeUpdateStart,
  decodeUpdateStatus,
  decodeVersionCheck,
  isRecord,
  type UpdateConfirmResult,
  type UpdateStartResult,
  type UpdateStatus,
  type VersionCheck,
} from "./model";

export interface UpdateActionErrorInfo {
  message: string;
  unsupported: boolean;
  fallbackManual: boolean;
  blocked: boolean;
  releaseUrl: string;
  network: boolean;
}

/**
 * `/api/version/check` reports GitHub failures as an HTTP 200 payload with a
 * non-empty `error`; the shared transport throws on any non-empty error, so
 * recover only a valid version payload here. Malformed failures still throw.
 */
export async function readVersionCheck(
  force = false,
  signal?: AbortSignal,
): Promise<VersionCheck> {
  let payload: unknown;
  try {
    payload = await api<unknown>(
      `/api/version/check${force ? "?force=1" : ""}`,
      {
        signal,
      },
    );
  } catch (error) {
    if (
      error instanceof ApiError &&
      error.status >= 200 &&
      error.status < 300 &&
      isRecord(error.payload) &&
      typeof error.payload.current_version === "string" &&
      typeof error.payload.has_update === "boolean"
    ) {
      payload = error.payload;
    } else {
      throw error;
    }
  }
  return decodeVersionCheck(payload);
}

/** `/api/update/status` carries failed-stage errors in its `error` field. */
export async function readUpdateStatus(
  signal?: AbortSignal,
): Promise<UpdateStatus> {
  let payload: unknown;
  try {
    payload = await api<unknown>("/api/update/status", { signal });
  } catch (error) {
    if (
      error instanceof ApiError &&
      error.status >= 200 &&
      error.status < 300 &&
      isRecord(error.payload) &&
      typeof error.payload.stage === "string"
    ) {
      payload = error.payload;
    } else {
      throw error;
    }
  }
  return decodeUpdateStatus(payload);
}

export async function startUpdate(
  signal?: AbortSignal,
): Promise<UpdateStartResult> {
  const payload = await api<unknown>("/api/update/start", {
    method: "POST",
    json: {},
    signal,
  });
  return decodeUpdateStart(payload);
}

export async function confirmUpdate(
  fingerprint: string,
  signal?: AbortSignal,
): Promise<UpdateConfirmResult> {
  const payload = await api<unknown>("/api/update/confirm", {
    method: "POST",
    json: { fingerprint },
    signal,
  });
  return decodeUpdateConfirm(payload);
}

export function describeUpdateActionError(
  error: unknown,
  fallback: string,
): UpdateActionErrorInfo {
  const network = !(error instanceof ApiError);
  const message =
    error instanceof Error && error.message ? error.message : fallback;
  const base: UpdateActionErrorInfo = {
    message,
    unsupported: false,
    fallbackManual: false,
    blocked: false,
    releaseUrl: "",
    network,
  };
  if (!(error instanceof ApiError) || !isRecord(error.payload)) return base;
  const payload = error.payload;
  return {
    ...base,
    unsupported: payload.unsupported === true,
    fallbackManual: payload.fallback_manual === true,
    blocked: payload.blocked === true,
    releaseUrl:
      typeof payload.release_url === "string" ? payload.release_url : "",
  };
}
