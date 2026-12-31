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

export async function saveDownloadPrefs(
  patch: {
    max_concurrent_downloads?: number;
    download_dir?: string;
  },
  signal?: AbortSignal,
): Promise<TransferSettings> {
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
  const response = await postSettings(body, signal);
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

function sameTransferSettings(
  left: TransferSettings,
  right: TransferSettings,
): boolean {
  return (
    left.download_dir === right.download_dir &&
    left.max_concurrent_downloads === right.max_concurrent_downloads &&
    left.download_limit_kbps === right.download_limit_kbps &&
    left.upload_limit_kbps === right.upload_limit_kbps &&
    left.download_buffer_kb === right.download_buffer_kb &&
    left.download_connections === right.download_connections &&
    left.download_diagnostics_enabled === right.download_diagnostics_enabled
  );
}

/**
 * Integration bridge: applies a persisted `/api/settings` snapshot coming from
 * the settings page (or another owner) without issuing another request. Shared
 * so concurrency/limit/diagnostics edits stay consistent across the transfers
 * toolbar, the download confirmation dialog and the settings page.
 */
export function applyTransferSettingsFromServer(
  patch: Partial<TransferSettings>,
): void {
  const next = mergeTransferSettings(state.settings, patch);
  if (
    state.status === "ready" &&
    state.settings &&
    sameTransferSettings(state.settings, next)
  )
    return;
  setState({
    status: "ready",
    settings: next,
    error: state.status === "error" ? state.error : "",
  });
}

/** Snapshot of the transfer-owned fields for syncing into other caches. */
export function transferSettingsSnapshot(
  settings: TransferSettings,
): TransferSettings {
  return {
    download_dir: settings.download_dir,
    max_concurrent_downloads: settings.max_concurrent_downloads,
    download_limit_kbps: settings.download_limit_kbps,
    upload_limit_kbps: settings.upload_limit_kbps,
    download_buffer_kb: settings.download_buffer_kb,
    download_connections: settings.download_connections,
    download_diagnostics_enabled: settings.download_diagnostics_enabled,
  };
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
