import { useEffect, useLayoutEffect, useSyncExternalStore } from "react";
import { api } from "../api/transport";
import { sharedPollGroup, useGroupedPolledQuery } from "../shared/pollGroup";
import { useTransfersTabMode } from "../features/transfers/tabMode";
import { publishDownloadsActive } from "./transferBadge";

export interface TransferSummaryData {
  downloadSpeed: string;
  uploadSpeed: string;
  etaText: string;
  activeCount?: number;
}

interface SummaryFeed {
  owner: boolean;
  data: TransferSummaryData | null;
}

const key = ["transfers", "badge"] as const;

let feed: SummaryFeed = { owner: false, data: null };

function load(
  _previous: TransferSummaryData | undefined,
  signal: AbortSignal,
): Promise<TransferSummaryData> {
  // A downloads list that mounts in the same commit owns the snapshot; never
  // let the badge poller issue even its initial request in that case.
  if (feed.owner) {
    return Promise.resolve({
      downloadSpeed: "",
      uploadSpeed: "",
      etaText: "",
      activeCount: undefined,
    });
  }
  return api<TransferSummaryData>("/api/transfers/summary?badge=1", { signal });
}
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

function getFeed() {
  return feed;
}

/** Called by the active downloads list with its `summary?downloads=1` snapshot. */
export function publishDownloadsSummary(data: TransferSummaryData | null) {
  if (feed.data === data) return;
  feed = { owner: feed.owner, data };
  emit();
}

export function useTransferSummaryFeed(): SummaryFeed {
  return useSyncExternalStore(subscribe, getFeed, getFeed);
}

/**
 * Marks the downloads list as the owner of the header snapshot. While active,
 * `TransferSummary` unmounts the badge clock (and its `/summary?badge=1`
 * request); leaving the page restores it.
 */
export function useDownloadsSummaryOwner(active: boolean) {
  // Layout effect: ownership registers before passive poll effects can start
  // the badge clock, so the downloads page never fires a single badge request.
  useLayoutEffect(() => {
    if (!active) return;
    feed = { owner: true, data: feed.data };
    emit();
    return () => {
      feed = { owner: false, data: null };
      emit();
    };
  }, [active]);
}

function SummaryText({ data }: { data: TransferSummaryData }) {
  return (
    <span>
      下载 {data.downloadSpeed} · 上传 {data.uploadSpeed} · {data.etaText}
    </span>
  );
}

function BadgeSummary() {
  const { data, error } = useGroupedPolledQuery(
    sharedPollGroup,
    key,
    load,
    1200,
    0.2,
  );
  useEffect(() => {
    if (error || !data) return;
    publishDownloadsActive(
      typeof data.activeCount === "number" ? data.activeCount : null,
    );
  }, [data, error]);
  if (error) return <span>传输状态暂不可用</span>;
  if (!data) return null;
  return <SummaryText data={data} />;
}

// Once the downloads page is connected, replace this owner there with a
// subscriber to its ?downloads=1 snapshot. Never run both clocks together.
// The shell additionally reports the active route so the lazy-loaded
// transfers page never lets the badge poll slip out before its downloads list
// registers ownership; switching to the uploads tab restores the badge clock.
export function TransferSummary({
  transfersRoute = false,
}: {
  transfersRoute?: boolean;
} = {}) {
  const current = useTransferSummaryFeed();
  const tab = useTransfersTabMode();
  useEffect(() => {
    if (!current.owner) {
      publishDownloadsActive(null);
      return;
    }
    publishDownloadsActive(
      current.data && typeof current.data.activeCount === "number"
        ? current.data.activeCount
        : null,
    );
  }, [current.owner, current.data]);
  if (current.owner) {
    return current.data ? <SummaryText data={current.data} /> : null;
  }
  if (transfersRoute && tab !== "upload") return null;
  return <BadgeSummary />;
}
