import { ApiError, api } from "../../api/transport";
import { isRecord } from "../files/model";
import {
  OrganizeProtocolError,
  parseOrganizeResponse,
  type OrganizeResponse,
} from "./model";

export class OrganizeUnconfirmedError extends Error {
  constructor() {
    super("未能确认结果，请先核对目录，勿重复提交。");
  }
}

export type OrganizeCall =
  ({ ok: true } & OrganizeResponse) | { ok: false; error: string };

function errorMessage(error: unknown): string {
  if (error instanceof ApiError) {
    if (isRecord(error.payload)) {
      if (typeof error.payload.error === "string" && error.payload.error)
        return error.payload.error;
      if (typeof error.payload.msg === "string" && error.payload.msg)
        return error.payload.msg;
    }
    return error.message;
  }
  return error instanceof Error ? error.message : "操作失败";
}

async function callOrganize(
  op: string,
  body: unknown,
  signal?: AbortSignal,
): Promise<OrganizeCall> {
  let payload: unknown;
  try {
    payload = await api<unknown>(`/api/files/${op}`, {
      method: "POST",
      json: body,
      signal,
    });
  } catch (error) {
    if (error instanceof DOMException && error.name === "AbortError")
      throw error;
    if (signal?.aborted) throw new DOMException("已取消", "AbortError");
    if (error instanceof ApiError) {
      // Partial per-item failures set top-level `success:false`; the transport
      // intentionally throws that envelope while still carrying `results`.
      if (isRecord(error.payload) && Array.isArray(error.payload.results)) {
        try {
          return { ok: true, ...parseOrganizeResponse(error.payload) };
        } catch {
          /* fall through to status handling */
        }
      }
      if ([400, 401, 403].includes(error.status)) {
        return { ok: false, error: errorMessage(error) };
      }
    }
    throw new OrganizeUnconfirmedError();
  }
  try {
    return { ok: true, ...parseOrganizeResponse(payload) };
  } catch (error) {
    if (error instanceof OrganizeProtocolError)
      throw new OrganizeUnconfirmedError();
    throw error;
  }
}

export function renameFiles(
  items: readonly { fileId: string; newName: string }[],
  signal?: AbortSignal,
): Promise<OrganizeCall> {
  return callOrganize("rename", { items }, signal);
}

export function copyFiles(
  fileIds: readonly string[],
  targetParentId: string,
  signal?: AbortSignal,
): Promise<OrganizeCall> {
  return callOrganize("copy", { fileIds, targetParentId }, signal);
}

export function fetchFileDetails(
  fileIds: readonly string[],
  signal?: AbortSignal,
): Promise<OrganizeCall> {
  return callOrganize("detail", { fileIds }, signal);
}

export function fetchCopyStatus(
  taskId: string,
  signal?: AbortSignal,
): Promise<OrganizeCall> {
  return callOrganize("copy-status", { taskId }, signal);
}
