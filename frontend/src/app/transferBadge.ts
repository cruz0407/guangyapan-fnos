import { useSyncExternalStore } from "react";

interface ActiveSummary {
  downloads: number | null;
  uploads: number | null;
}

let summary: ActiveSummary = { downloads: null, uploads: null };
const listeners = new Set<() => void>();

function emit() {
  for (const listener of listeners) listener();
}

function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

function snapshot() {
  return summary;
}

/** Publishes the active download count already present in the summary poll. */
export function publishDownloadsActive(count: number | null): void {
  const next = typeof count === "number" && count >= 0 ? count : null;
  if (summary.downloads === next) return;
  summary = { ...summary, downloads: next };
  emit();
}

/** Publishes the active upload count already computed by the uploads list. */
export function publishUploadsActive(count: number | null): void {
  const next = typeof count === "number" && count >= 0 ? count : null;
  if (summary.uploads === next) return;
  summary = { ...summary, uploads: next };
  emit();
}

/** Combined active task count for the navigation badge (no extra clock). */
export function useTransferActiveCount(): number {
  const current = useSyncExternalStore(subscribe, snapshot, snapshot);
  return (current.downloads ?? 0) + (current.uploads ?? 0);
}

/** Test seam. */
export function resetTransferBadgeForTests(): void {
  summary = { downloads: null, uploads: null };
  emit();
}
