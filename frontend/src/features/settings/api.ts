import { api } from "../../api/transport";
import {
  decodeSettings,
  decodeSettingsSave,
  type Settings,
  type SettingsPatch,
} from "./model";

export function readSettings(signal?: AbortSignal): Promise<Settings> {
  return api<unknown>("/api/settings", { signal }).then(decodeSettings);
}

export async function saveSettingsPatch(
  patch: SettingsPatch,
  signal?: AbortSignal,
): Promise<SettingsPatch> {
  const payload = await api<unknown>("/api/settings", {
    method: "POST",
    json: patch,
    signal,
  });
  return decodeSettingsSave(payload);
}
