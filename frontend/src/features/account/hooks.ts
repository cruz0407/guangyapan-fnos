import { useCallback } from "react";
import { useSession, useAccount } from "../../app/SessionGate";

export const ACCOUNT_QUERY_KEY = ["account"] as const;

/** Shared with the existing SessionGate `useAccount` query key and raw shape. */
export function useAccountProfile() {
  return useAccount();
}

/**
 * Cloud login/logout changes only the cloud account, never the independent Web
 * access session. Invalidating + resetting the session query client mirrors the
 * legacy `initUser` reload while dropping stale account-bound caches.
 */
export function useCloudAccountChanged() {
  const session = useSession();
  return useCallback(() => session.resetAccount(), [session]);
}
