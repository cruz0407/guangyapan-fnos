import { useCallback } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useSession } from "../../app/SessionGate";
import { readAccountProfile } from "./api";
import type { AccountProfile } from "./model";

export const ACCOUNT_QUERY_KEY = ["account"] as const;

/** Shared with the existing SessionGate `useAccount` query key and raw shape. */
export function useAccountProfile() {
  return useQuery<AccountProfile>({
    queryKey: ACCOUNT_QUERY_KEY,
    queryFn: ({ signal }) => readAccountProfile(signal),
  });
}

/**
 * Cloud login/logout changes only the cloud account, never the independent Web
 * access session. Invalidating + resetting the session query client mirrors the
 * legacy `initUser` reload while dropping stale account-bound caches.
 */
export function useCloudAccountChanged() {
  const session = useSession();
  const client = useQueryClient();
  return useCallback(() => {
    void client.invalidateQueries({ queryKey: ACCOUNT_QUERY_KEY });
    session.resetAccount();
  }, [client, session]);
}
