import { useSyncExternalStore } from "react";

/**
 * Navigation-rail badges updated by the feature that already owns the data
 * (never a new clock): cloud task active count, STRM sync running, update
 * available. Mirrors the legacy `updateOfflineSummary` /
 * `renderStrmStatus` / `checkForUpdates` badge updates.
 */
interface ShellBadges {
  cloudActive: number;
  strmRunning: boolean;
  updateAvailable: boolean;
}

let badges: ShellBadges = {
  cloudActive: 0,
  strmRunning: false,
  updateAvailable: false,
};
const listeners = new Set<() => void>();

function emit() {
  for (const listener of listeners) listener();
}
function set(patch: Partial<ShellBadges>) {
  const next = { ...badges, ...patch };
  if (
    next.cloudActive === badges.cloudActive &&
    next.strmRunning === badges.strmRunning &&
    next.updateAvailable === badges.updateAvailable
  )
    return;
  badges = next;
  emit();
}
function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}
function snapshot() {
  return badges;
}

export function publishCloudActive(count: number | null): void {
  set({ cloudActive: typeof count === "number" && count > 0 ? count : 0 });
}
export function publishStrmRunning(running: boolean): void {
  set({ strmRunning: running });
}
export function publishUpdateAvailable(available: boolean): void {
  set({ updateAvailable: available });
}
export function useShellBadges(): ShellBadges {
  return useSyncExternalStore(subscribe, snapshot, snapshot);
}
export function resetShellBadges(): void {
  badges = { cloudActive: 0, strmRunning: false, updateAvailable: false };
  emit();
}
