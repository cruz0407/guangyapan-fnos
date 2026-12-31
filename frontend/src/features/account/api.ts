import { ApiError, api } from "../../api/transport";
import {
  decodeAccountProfile,
  decodeAccountRights,
  decodeAccountRightsFailure,
  decodeDeviceCode,
  decodeDevicePoll,
  decodeLogout,
  decodeSmsLogin,
  decodeSmsSend,
  decodeTokenLogin,
  decodeWebPasswordResult,
  failureMessageFromPayload,
  isRecord,
  type AccountProfile,
  type AccountRights,
  type DeviceCodePayload,
  type DevicePollResult,
  type SmsSendPayload,
  type WebPasswordResult,
} from "./model";

/**
 * Cloud auth endpoints answer HTTP 200 with `{status:"failed", error}` for
 * business failures. The shared transport intentionally throws on a non-empty
 * `error`, so cloud flows unwrap only that sanitized message and never expose
 * the raw payload.
 */
async function cloudRequest<T>(
  path: string,
  decode: (payload: unknown) => T,
  options: { method?: "POST"; json?: unknown; signal?: AbortSignal } = {},
): Promise<T> {
  let payload: unknown;
  try {
    payload = await api<unknown>(path, options);
  } catch (error) {
    if (
      error instanceof ApiError &&
      error.status >= 200 &&
      error.status < 300 &&
      error.payload !== undefined
    ) {
      const message = failureMessageFromPayload(error.payload);
      throw new Error(message || "云端请求失败");
    }
    throw error;
  }
  return decode(payload);
}

export function readAccountProfile(
  signal?: AbortSignal,
): Promise<AccountProfile> {
  return api<unknown>("/api/user", { signal }).then(decodeAccountProfile);
}

export function sendSmsCode(
  phone: string,
  signal?: AbortSignal,
): Promise<SmsSendPayload> {
  return cloudRequest("/api/auth/send-sms", decodeSmsSend, {
    method: "POST",
    json: { phone, phone_prefix: "+86" },
    signal,
  });
}

export async function loginWithSms(
  input: {
    phone: string;
    verificationCode: string;
    verificationId: string;
    isUser: boolean;
  },
  signal?: AbortSignal,
): Promise<void> {
  await cloudRequest("/api/auth/sms-login", decodeSmsLogin, {
    method: "POST",
    json: {
      phone: input.phone,
      phone_prefix: "+86",
      verification_code: input.verificationCode,
      verification_id: input.verificationId,
      is_user: input.isUser,
    },
    signal,
  });
}

export async function requestDeviceCode(
  signal?: AbortSignal,
): Promise<DeviceCodePayload> {
  try {
    return await cloudRequest("/api/auth/device-code", decodeDeviceCode, {
      method: "POST",
      signal,
    });
  } catch (error) {
    if (error instanceof ApiError && error.status === 401)
      throw new Error("请先解锁页面后重试");
    throw error;
  }
}

export async function pollDeviceLogin(
  deviceCode: string,
  signal?: AbortSignal,
): Promise<DevicePollResult> {
  let payload: unknown;
  try {
    payload = await api<unknown>("/api/auth/poll-login", {
      method: "POST",
      json: { device_code: deviceCode },
      signal,
    });
  } catch (error) {
    // Expired/denied/failed statuses carry a sanitized `error` field with
    // HTTP 200; the shared transport throws, so recover the poll payload.
    if (
      error instanceof ApiError &&
      error.status >= 200 &&
      error.status < 300 &&
      isRecord(error.payload) &&
      typeof error.payload.status === "string"
    ) {
      payload = error.payload;
    } else {
      throw error;
    }
  }
  return decodeDevicePoll(payload);
}

export async function loginWithToken(
  accessToken: string,
  refreshToken: string,
  signal?: AbortSignal,
): Promise<void> {
  await cloudRequest("/api/auth/token-login", decodeTokenLogin, {
    method: "POST",
    json: { access_token: accessToken, refresh_token: refreshToken },
    signal,
  });
}

export async function logoutCloud(signal?: AbortSignal): Promise<void> {
  await cloudRequest("/api/auth/logout", decodeLogout, {
    method: "POST",
    signal,
  });
}

export async function updateWebPassword(
  currentPassword: string,
  newPassword: string,
  signal?: AbortSignal,
): Promise<WebPasswordResult> {
  return cloudRequest("/api/web-auth/password", decodeWebPasswordResult, {
    method: "POST",
    json: { current_password: currentPassword, new_password: newPassword },
    signal,
  });
}

export async function fetchAccountRights(
  signal?: AbortSignal,
): Promise<AccountRights> {
  try {
    const payload = await api<unknown>("/api/account/rights", { signal });
    return decodeAccountRights(payload);
  } catch (error) {
    if (signal?.aborted) throw error;
    if (error instanceof ApiError) {
      return decodeAccountRightsFailure(
        error.status,
        error.payload,
        error.status === 401 ? "未登录光鸭网盘账号" : "权益接口暂不可用",
      );
    }
    return decodeAccountRightsFailure(0, undefined, "权益接口暂不可用");
  }
}
