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


function FastMeter({ data }: { data?: TransferSummaryData | null }) {
  return (
    <div
      className="global-speed-meter"
      id="globalSpeedMeter"
      title="所有任务合计速度与预计完成时间"
    >
      <div className="gsm-row">
        <span className="gsm-down">
          ↓ <b id="globalDownSpeed">{data?.downloadSpeed || "0 KB/s"}</b>
        </span>
        <span className="gsm-sep">·</span>
        <span className="gsm-up">
          ↑ <b id="globalUpSpeed">{data?.uploadSpeed || "0 KB/s"}</b>
        </span>
      </div>
      <div className="gsm-eta" id="globalEtaText">
        {data?.etaText || "当前无进行中的任务"}
      </div>
    </div>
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
  return (
    <>
      <FastMeter data={error ? null : data} />
      {error ? (
        <span className="sr-only" role="status">
          传输状态暂不可用
        </span>
      ) : null}
    </>
  );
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
    return <FastMeter data={current.data} />;
  }
  if (transfersRoute && tab !== "upload") return <FastMeter data={null} />;
  return <BadgeSummary />;
}
