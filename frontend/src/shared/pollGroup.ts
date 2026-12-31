import { useCallback, useEffect, useRef } from "react";
import {
  useQuery,
  useQueryClient,
  type QueryKey,
  type UseQueryResult,
} from "@tanstack/react-query";
import { throwIfAborted } from "../api/transport";

export interface PollJobHandle {
  period: number;
  jitter: number;
  run: (signal: AbortSignal) => Promise<void>;
}

export interface PollSubscription {
  dispose(): void;
  trigger(): void;
  /** Triggers one pass after any in-flight request and resolves when it ends. */
  triggerAsync(): Promise<void>;
}

interface Job extends PollJobHandle {
  due: number;
  order: number;
  rerun: boolean;
  waiters: Array<() => void>;
}

let orderSeq = 0;
const WATCHDOG_MS = 35000;

/**
 * Shared cadence scheduler for the legacy 1500 ms transfer poll class.
 * At most one request of the group is in flight; the next job starts only
 * after the previous completion (plus its own period and jitter). Hidden tabs
 * pause and abort; visibility-resume triggers one immediate pass.
 * The interface is intentionally generic so the integrator can promote it to
 * `shared/` and attach logs/STRM/badge pollers to the same group.
 */
export class PollGroup {
  private readonly jobs = new Set<Job>();
  private timer: number | undefined;
  private active: { job: Job; controller: AbortController } | undefined;
  private visibilityBound = false;
  private readonly onVisibility = () => this.handleVisibility();

  subscribe(handle: PollJobHandle): PollSubscription {
    const job: Job = {
      ...handle,
      due: Date.now(),
      order: ++orderSeq,
      rerun: false,
      waiters: [],
    };
    this.jobs.add(job);
    this.bindVisibility();
    this.pump();
    return {
      dispose: () => {
        this.jobs.delete(job);
        this.resolveWaiters(job);
        if (this.active?.job === job) this.active.controller.abort();
        if (this.jobs.size === 0) this.teardown();
        else this.pump();
      },
      trigger: () => {
        void this.triggerJob(job);
      },
      triggerAsync: () => this.triggerJob(job),
    };
  }

  /** Manual refresh (header refresh button): run every subscribed job now. */
  triggerAll(): void {
    const now = Date.now();
    for (const job of this.jobs) {
      job.due = now;
      if (this.active?.job === job) job.rerun = true;
    }
    this.pump();
  }

  private resolveWaiters(job: Job) {
    const waiters = job.waiters.splice(0);
    for (const resolve of waiters) resolve();
  }

  private triggerJob(job: Job): Promise<void> {
    if (!this.jobs.has(job)) return Promise.resolve();
    return new Promise<void>((resolve) => {
      job.waiters.push(resolve);
      if (this.active?.job === job) {
        job.rerun = true;
        return;
      }
      job.due = 0;
      this.pump();
    });
  }

  private bindVisibility() {
    if (this.visibilityBound || typeof document === "undefined") return;
    this.visibilityBound = true;
    document.addEventListener("visibilitychange", this.onVisibility);
  }

  private teardown() {
    this.clearTimer();
    this.active?.controller.abort();
    this.active = undefined;
    for (const job of this.jobs) this.resolveWaiters(job);
    if (this.visibilityBound && typeof document !== "undefined") {
      this.visibilityBound = false;
      document.removeEventListener("visibilitychange", this.onVisibility);
    }
  }

  private clearTimer() {
    if (this.timer !== undefined) {
      window.clearTimeout(this.timer);
      this.timer = undefined;
    }
  }

  private handleVisibility() {
    if (typeof document === "undefined") return;
    if (document.hidden) {
      this.clearTimer();
      this.active?.controller.abort();
      for (const job of this.jobs) {
        job.rerun = false;
        this.resolveWaiters(job);
      }
      return;
    }
    const now = Date.now();
    for (const job of this.jobs) job.due = now;
    this.pump();
  }

  private pump() {
    if (this.active || this.jobs.size === 0) return;
    if (typeof document !== "undefined" && document.hidden) {
      this.clearTimer();
      return;
    }
    const now = Date.now();
    let next: Job | undefined;
    for (const job of this.jobs) {
      if (
        !next ||
        job.due < next.due ||
        (job.due === next.due && job.order < next.order)
      ) {
        next = job;
      }
    }
    if (!next) return;
    if (next.due > now) {
      this.clearTimer();
      this.timer = window.setTimeout(
        () => {
          this.timer = undefined;
          this.pump();
        },
        Math.min(next.due - now, WATCHDOG_MS),
      );
      return;
    }
    this.clearTimer();
    const controller = new AbortController();
    this.active = { job: next, controller };
    const watchdog = window.setTimeout(() => {
      if (this.active?.controller === controller) controller.abort();
    }, WATCHDOG_MS);
    const finish = () => {
      window.clearTimeout(watchdog);
      if (this.active?.job === next) this.active = undefined;
      if (next.rerun) {
        next.due = Date.now();
        next.rerun = false;
      } else {
        next.due = Date.now() + next.period * (1 + Math.random() * next.jitter);
        this.resolveWaiters(next);
      }
      this.pump();
    };
    let promise: Promise<void>;
    try {
      promise = next.run(controller.signal);
    } catch (error) {
      promise = Promise.reject(error);
    }
    promise.then(finish, finish);
  }
}

/**
 * Shared cadence class promoted from business line B: downloads snapshot,
 * uploads list, running STRM sync and the incremental log tail all schedule
 * through this one group so at most one request of the 1500 ms class is in
 * flight. The header badge adds its 1200 ms (0-20% jitter) job to the same group.
 */
export const sharedPollGroup = new PollGroup();

/** Legacy name kept for the transfers domain imports. */
export const transferPollGroup = sharedPollGroup;

export type GroupedPolledQuery<T> = UseQueryResult<T, Error> & {
  refresh: () => void;
  /** Group-triggered immediate pass that resolves after the new run ends. */
  refreshAsync: () => Promise<void>;
};

/**
 * Mirrors `shared/usePolledQuery` but schedules through a PollGroup instead of
 * owning a per-key timer, so several 1500 ms pollers never overlap.
 */
export function useGroupedPolledQuery<T>(
  group: PollGroup,
  key: QueryKey,
  load: (previous: T | undefined, signal: AbortSignal) => Promise<T>,
  period: number,
  jitter = 0,
): GroupedPolledQuery<T> {
  const client = useQueryClient();
  const result = useQuery({
    queryKey: key,
    enabled: false,
    queryFn: ({ signal }) => load(client.getQueryData<T>(key), signal),
  });
  const { refetch } = result;
  const tick = useCallback(
    async (signal: AbortSignal) => {
      const cancel = () => {
        void client.cancelQueries({ queryKey: key, exact: true });
      };
      signal.addEventListener("abort", cancel, { once: true });
      try {
        await refetch({ cancelRefetch: false });
        throwIfAborted(signal);
      } finally {
        signal.removeEventListener("abort", cancel);
      }
    },
    [client, key, refetch],
  );
  const subscription = useRef<PollSubscription | null>(null);
  useEffect(() => {
    const sub = group.subscribe({ run: tick, period, jitter });
    subscription.current = sub;
    return () => {
      subscription.current = null;
      sub.dispose();
    };
  }, [group, tick, period, jitter]);
  const refreshAsync = useCallback(() => {
    return subscription.current?.triggerAsync() ?? Promise.resolve();
  }, []);
  const refresh = useCallback(() => {
    void refreshAsync();
  }, [refreshAsync]);
  return { ...result, refresh, refreshAsync };
}
