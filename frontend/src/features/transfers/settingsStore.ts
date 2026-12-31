import { useSyncExternalStore } from "react";
import { fetchSettings, postSettings } from "./api";
import {
  clampConcurrency,
  mergeTransferSettings,
  type TransferSettings,
} from "./model";

export interface TransferSettingsState {
  status: "idle" | "loading" | "ready" | "error";
  settings: TransferSettings | null;
  error: string;
}

let state: TransferSettingsState = {
  status: "idle",
  settings: null,
  error: "",
};
const listeners = new Set<() => void>();
let pending: Promise<TransferSettings> | null = null;

function emit() {
  for (const listener of listeners) listener();
}

function setState(next: TransferSettingsState) {
  state = next;
  emit();
}

function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

function snapshot() {
  return state;
}

export function useTransferSettings(): TransferSettingsState {
  return useSyncExternalStore(subscribe, snapshot, snapshot);
}

export function getTransferSettingsState(): TransferSettingsState {
  return state;
}

export async function ensureTransferSettings(
  force = false,
): Promise<TransferSettings> {
  if (!force && state.status === "ready" && state.settings) {
    return state.settings;
  }
  if (pending) return pending;
  setState({ ...state, status: "loading", error: "" });
  pending = fetchSettings()
    .then((settings) => {
      setState({ status: "ready", settings, error: "" });
      return settings;
    })
    .catch((error: unknown) => {
      const message = error instanceof Error ? error.message : "读取设置失败";
      setState({ status: "error", settings: state.settings, error: message });
      throw error;
    })
    .finally(() => {
      pending = null;
    });
  return pending;
}

function applySettingsPatch(patch: Record<string, unknown>): TransferSettings {
  const merged = mergeTransferSettings(state.settings, patch);
  setState({ status: "ready", settings: merged, error: state.error });
  return merged;
}

export async function saveDownloadPrefs(patch: {
  max_concurrent_downloads?: number;
  download_dir?: string;
}): Promise<TransferSettings> {
  const body: Record<string, unknown> = {};
  if (patch.max_concurrent_downloads !== undefined) {
    body.max_concurrent_downloads = clampConcurrency(
      patch.max_concurrent_downloads,
    );
  }
  if (patch.download_dir !== undefined) {
    body.download_dir = patch.download_dir;
  }
  if (Object.keys(body).length === 0) {
    return (
      state.settings ?? {
        download_dir: "",
        max_concurrent_downloads: 3,
        download_limit_kbps: 0,
        upload_limit_kbps: 0,
        download_buffer_kb: 512,
        download_connections: 0,
        download_diagnostics_enabled: false,
      }
    );
  }
  const response = await postSettings(body);
  return applySettingsPatch({ ...body, ...response });
}

export async function saveLimits(
  downloadLimitKbps: number,
  uploadLimitKbps: number,
): Promise<TransferSettings> {
  const download = Math.max(
    0,
    Math.min(1048576, Math.trunc(Number(downloadLimitKbps) || 0)),
  );
  const upload = Math.max(
    0,
    Math.min(1048576, Math.trunc(Number(uploadLimitKbps) || 0)),
  );
  const response = await postSettings({
    download_limit_kbps: download,
    upload_limit_kbps: upload,
  });
  return applySettingsPatch({
    download_limit_kbps: download,
    upload_limit_kbps: upload,
    ...response,
  });
}

/** Only the diagnostics switch is sent; missing/false means off. */
export async function saveDownloadDiagnostics(
  enabled: boolean,
): Promise<boolean> {
  const response = await postSettings({
    download_diagnostics_enabled: enabled === true,
  });
  const value = response.download_diagnostics_enabled === true;
  applySettingsPatch({ download_diagnostics_enabled: value });
  return value;
}

/**
 * Clears the cached settings (call from SessionGate on web lock / account
 * switch, together with `resetUploadJobs()`).
 */
export function resetTransferSettings() {
  pending = null;
  state = { status: "idle", settings: null, error: "" };
  emit();
}

/** Test seam: resets the module store without touching network/storage. */
export function resetTransferSettingsForTests(next?: TransferSettings) {
  pending = null;
  state = next
    ? { status: "ready", settings: next, error: "" }
    : { status: "idle", settings: null, error: "" };
  emit();
}
