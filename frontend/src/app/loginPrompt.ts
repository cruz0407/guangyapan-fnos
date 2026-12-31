/**
 * One-shot hand-off used after a cloud logout: the legacy UI re-opens the
 * login dialog once `/api/user` reports the logged-out profile. The React
 * private tree remounts on the new identity generation, so the prompt is
 * carried across that remount and expires after a few seconds so it can never
 * pop up unexpectedly later.
 */
const TTL_MS = 5000;
let pendingAt = 0;

export function requestLoginPrompt(now = Date.now()): void {
  pendingAt = now;
}

export function consumeLoginPrompt(now = Date.now()): boolean {
  const due = pendingAt !== 0 && now - pendingAt <= TTL_MS;
  pendingAt = 0;
  return due;
}

export function resetLoginPromptForTests(): void {
  pendingAt = 0;
}
