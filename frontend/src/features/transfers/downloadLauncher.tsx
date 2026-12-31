import { useSyncExternalStore } from "react";
import { DownloadConfirmDialog } from "./DownloadConfirmDialog";
import {
  CONCURRENCY_DEFAULT,
  normalizeDownloadItems,
  type DownloadItem,
} from "./model";
import { ensureTransferSettings, useTransferSettings } from "./settingsStore";

export interface DownloadPrompt {
  id: number;
  items: DownloadItem[];
}

let prompt: DownloadPrompt | null = null;
let promptSeq = 0;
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
  return prompt;
}

export function useDownloadPrompt(): DownloadPrompt | null {
  return useSyncExternalStore(subscribe, snapshot, snapshot);
}

/**
 * Entry point for the files view (line A): opens the NAS download
 * confirmation dialog with single/batch/folder items. Returns false when no
 * valid item is provided (nothing opens, no request is sent).
 */
export function openDownloadPrompt(items: DownloadItem[]): boolean {
  const normalized = normalizeDownloadItems(items);
  if (normalized.length === 0) return false;
  promptSeq += 1;
  prompt = { id: promptSeq, items: normalized };
  emit();
  void ensureTransferSettings().catch(() => {});
  return true;
}

export function closeDownloadPrompt() {
  if (!prompt) return;
  prompt = null;
  emit();
}

/** Test seam. */
export function resetDownloadPromptForTests() {
  prompt = null;
  emit();
}

export interface DownloadFlowProps {
  onSubmitted?: (message: string) => void;
}

/**
 * Mount once (Shell or files view). Renders the shared download confirmation
 * and duplicate dialogs opened through `openDownloadPrompt`.
 */
export function DownloadFlow({ onSubmitted }: DownloadFlowProps) {
  const current = useDownloadPrompt();
  const { settings } = useTransferSettings();
  if (!current) return null;
  return (
    <DownloadConfirmDialog
      key={current.id}
      items={current.items}
      defaultDownloadDir={settings?.download_dir ?? ""}
      defaultConcurrent={
        settings?.max_concurrent_downloads ?? CONCURRENCY_DEFAULT
      }
      onSubmitted={(message) => {
        closeDownloadPrompt();
        onSubmitted?.(message);
      }}
      onClose={closeDownloadPrompt}
    />
  );
}
