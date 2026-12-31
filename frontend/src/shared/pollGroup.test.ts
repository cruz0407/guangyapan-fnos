import { it, expect, vi } from "vitest";
import { PollGroup, sharedPollGroup } from "./pollGroup";

it("serializes jobs from different domains through one shared group", async () => {
  vi.useFakeTimers();
  const group = new PollGroup();
  let active = 0;
  let maxActive = 0;
  const events: string[] = [];
  const makeJob = (name: string, delay: number) => async () => {
    active += 1;
    maxActive = Math.max(maxActive, active);
    events.push(`start:${name}`);
    await new Promise<void>((resolve) => setTimeout(resolve, delay));
    active -= 1;
    events.push(`end:${name}`);
  };
  const logs = group.subscribe({
    run: makeJob("logs", 100),
    period: 1500,
    jitter: 0,
  });
  const strm = group.subscribe({
    run: makeJob("strm", 50),
    period: 1500,
    jitter: 0,
  });
  await vi.advanceTimersByTimeAsync(4000);
  expect(maxActive).toBe(1);
  const starts = events.filter((e) => e.startsWith("start:"));
  expect(starts.length).toBeGreaterThanOrEqual(3);
  expect(events).toContain("start:logs");
  expect(events).toContain("start:strm");
  logs.dispose();
  strm.dispose();
  vi.useRealTimers();
});

it("aborts the in-flight job when its subscription is disposed", async () => {
  vi.useFakeTimers();
  const group = new PollGroup();
  let received: AbortSignal | undefined;
  const sub = group.subscribe({
    run: (signal) =>
      new Promise<void>(() => {
        received = signal;
      }),
    period: 1000,
    jitter: 0,
  });
  await vi.advanceTimersByTimeAsync(10);
  expect(received?.aborted).toBe(false);
  sub.dispose();
  expect(received?.aborted).toBe(true);
  vi.useRealTimers();
});

it("exposes one shared group instance for transfers, logs, STRM and badge", () => {
  expect(sharedPollGroup).toBeInstanceOf(PollGroup);
});
