import { useEffect, useRef } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { clampPageSize } from "../features/files/model";
import { SETTINGS_QUERY_KEY } from "../features/settings/hooks";
import type { Settings } from "../features/settings/model";
import {
  applyTransferSettingsFromServer,
  transferSettingsSnapshot,
  useTransferSettings,
} from "../features/transfers/settingsStore";

/**
 * Keeps the two `/api/settings` owners consistent across routes:
 * - feature D (`useSettingsQuery` cache, settings page) → feature B store
 *   (transfers toolbar / download dialog concurrency, limits, diagnostics)
 * - feature B store → feature D cache (when the settings page was already
 *   loaded and the transfers toolbar saved a changed value).
 * Neither side triggers a request here; only cached values are mirrored.
 */
export function SettingsSyncBridge() {
  const client = useQueryClient();
  const store = useTransferSettings();
  const settingsQuery = useQuery<Settings>({
    queryKey: SETTINGS_QUERY_KEY,
    queryFn: () => Promise.reject(new Error("设置同步不主动请求")),
    enabled: false,
  });
  const settingsData = settingsQuery.data;
  const filesPageSizeQuery = useQuery<number>({
    queryKey: ["files", "page-size"],
    queryFn: () => Promise.reject(new Error("分页设置同步不主动请求")),
    enabled: false,
  });
  const filesPageSize = filesPageSizeQuery.data;
  const filesToSettingsReadyRef = useRef(false);

  // settings page ↔ files page pagination: keep the files page-size cache in
  // sync with the persisted settings value (settings save → files page and
  // files page save → settings cache) without triggering another request.
  useEffect(() => {
    if (!settingsData || typeof settingsData.file_page_size !== "number")
      return;
    const next = clampPageSize(settingsData.file_page_size);
    if (client.getQueryData<number>(["files", "page-size"]) === next) return;
    client.setQueryData<number>(["files", "page-size"], next);
  }, [settingsData, client]);

  useEffect(() => {
    if (!filesToSettingsReadyRef.current) {
      // Initial mount: the persisted settings snapshot wins over any stale
      // files cache; only later files-page edits flow back to settings.
      filesToSettingsReadyRef.current = true;
      return;
    }
    if (typeof filesPageSize !== "number") return;
    const next = clampPageSize(filesPageSize);
    const current = client.getQueryData<Settings>(SETTINGS_QUERY_KEY);
    if (!current || current.file_page_size === next) return;
    client.setQueryData<Settings>(SETTINGS_QUERY_KEY, (previous) =>
      previous ? { ...previous, file_page_size: next } : previous,
    );
  }, [filesPageSize, client]);

  useEffect(() => {
    if (!settingsData) return;
    applyTransferSettingsFromServer({
      download_dir: settingsData.download_dir,
      max_concurrent_downloads: settingsData.max_concurrent_downloads,
      download_limit_kbps: settingsData.download_limit_kbps,
      upload_limit_kbps: settingsData.upload_limit_kbps,
      download_buffer_kb: settingsData.download_buffer_kb,
      download_connections: settingsData.download_connections,
      download_diagnostics_enabled:
        settingsData.download_diagnostics_enabled === true,
    });
  }, [settingsData]);

  const live = store.settings;
  useEffect(() => {
    if (!live) return;
    const current = client.getQueryData<Settings>(SETTINGS_QUERY_KEY);
    if (!current) return;
    const patch = transferSettingsSnapshot(live);
    if (
      current.download_dir === patch.download_dir &&
      current.max_concurrent_downloads === patch.max_concurrent_downloads &&
      current.download_limit_kbps === patch.download_limit_kbps &&
      current.upload_limit_kbps === patch.upload_limit_kbps &&
      current.download_buffer_kb === patch.download_buffer_kb &&
      current.download_connections === patch.download_connections &&
      current.download_diagnostics_enabled ===
        patch.download_diagnostics_enabled
    )
      return;
    client.setQueryData<Settings>(SETTINGS_QUERY_KEY, (previous) =>
      previous ? { ...previous, ...patch } : previous,
    );
  }, [live, client]);

  return null;
}
