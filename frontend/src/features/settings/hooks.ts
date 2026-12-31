import { useQuery } from "@tanstack/react-query";
import { readSettings } from "./api";
import type { Settings } from "./model";

export const SETTINGS_QUERY_KEY = ["settings"] as const;

export function useSettingsQuery() {
  return useQuery<Settings>({
    queryKey: SETTINGS_QUERY_KEY,
    queryFn: ({ signal }) => readSettings(signal),
  });
}
