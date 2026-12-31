import { useSyncExternalStore } from "react";

export type TransfersTabMode = "unmounted" | "download" | "upload";

let mode: TransfersTabMode = "unmounted";
const listeners = new Set<() => void>();

/**
 * Reports which transfers sub-tab is mounted so the header summary can drop
 * its badge clock on the downloads tab (owned by the `?downloads=1` snapshot)
 * while still restoring it on the uploads tab.
 */
export function setTransfersTabMode(next: TransfersTabMode): void {
  if (mode === next) return;
  mode = next;
  for (const listener of listeners) listener();
}

function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export function useTransfersTabMode(): TransfersTabMode {
  return useSyncExternalStore(
    subscribe,
    () => mode,
    () => mode,
  );
}

/** Test seam: drops the reported tab without touching network/storage. */
export function resetTransfersTabModeForTests(): void {
  setTransfersTabMode("unmounted");
}
