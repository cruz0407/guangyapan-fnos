import { useEffect } from "react";
// One in-flight request per mounted owner. Query handles errors and data;
// this scheduler owns visibility, cancellation and completion-based cadence.
export function startPoll(
  run: (signal: AbortSignal) => Promise<void>,
  period: number,
  jitter = 0,
) {
  let current: AbortController | undefined,
    timer: number | undefined,
    stopped = false;
  async function tick() {
    if (stopped || document.hidden || current) return;
    const owner = new AbortController();
    current = owner;
    const watchdog = window.setTimeout(() => owner.abort(), 35000);
    try {
      await run(owner.signal);
    } finally {
      window.clearTimeout(watchdog);
      if (owner === current) {
        current = undefined;
        if (!stopped && !document.hidden)
          timer = window.setTimeout(
            tick,
            period * (1 + Math.random() * jitter),
          );
      }
    }
  }
  function pause() {
    window.clearTimeout(timer);
    current?.abort();
    current = undefined;
  }
  function visibility() {
    pause();
    if (!document.hidden) void tick();
  }
  document.addEventListener("visibilitychange", visibility);
  void tick();
  return () => {
    stopped = true;
    pause();
    document.removeEventListener("visibilitychange", visibility);
  };
}
export function usePoll(
  run: Parameters<typeof startPoll>[0],
  period: number,
  jitter = 0,
) {
  useEffect(() => startPoll(run, period, jitter), [run, period, jitter]);
}
