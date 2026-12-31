import { api } from "../../api/transport";
import {
  decodeClearCacheReply,
  decodeClearFilesReply,
  decodeConfigReply,
  decodeStrmPayload,
  decodeSyncReply,
  isRecord,
  type StrmPayload,
  type StrmConfig,
} from "./model";

export interface StrmConfigPatch {
  enabled?: boolean;
  cloud_parent_id?: string;
  cloud_folder_path?: string;
  output_dir?: string;
  base_url?: string;
  schedule_interval_min?: number;
  download_subtitles?: boolean;
  download_metadata?: boolean;
  auto_sync_offline?: boolean;
  overwrite?: boolean;
  clean_orphans?: boolean;
  use_proxy?: boolean;
}

export interface StrmSyncRequest {
  cloudParentId: string;
  cloudFolderPath: string;
  outputDir: string;
  reason: string;
  /** Quick-generate options accepted by `/api/strm/sync` (legacy quick modal). */
  downloadSubtitles?: boolean;
  keepRootFolder?: boolean;
  singleFile?: { fileId: string; fileName: string };
}

export async function fetchStrmConfig(signal?: AbortSignal) {
  return decodeStrmPayload(await api<unknown>("/api/strm/config", { signal }));
}

export async function updateStrmConfig(
  patch: StrmConfigPatch,
  signal?: AbortSignal,
): Promise<StrmConfig> {
  return decodeConfigReply(
    await api<unknown>("/api/strm/config", {
      method: "POST",
      json: patch,
      signal,
    }),
  );
}

export async function startStrmSync(
  request: StrmSyncRequest,
  signal?: AbortSignal,
) {
  return decodeSyncReply(
    await api<unknown>("/api/strm/sync", {
      method: "POST",
      json: request,
      signal,
    }),
  );
}

export async function cancelStrmSync(signal?: AbortSignal) {
  const reply = await api<unknown>("/api/strm/cancel", {
    method: "POST",
    json: {},
    signal,
  });
  if (!isRecord(reply)) throw new Error("停止同步响应格式异常");
}

export async function clearStrmCache(signal?: AbortSignal) {
  return decodeClearCacheReply(
    await api<unknown>("/api/strm/clear-cache", {
      method: "POST",
      json: {},
      signal,
    }),
  );
}

export async function clearStrmFiles(signal?: AbortSignal) {
  return decodeClearFilesReply(
    await api<unknown>("/api/strm/clear-files", {
      method: "POST",
      json: {},
      signal,
    }),
  );
}

export type { StrmPayload };
