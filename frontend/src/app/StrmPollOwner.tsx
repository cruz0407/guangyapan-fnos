import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { useQuery } from "@tanstack/react-query";
import { useLocation } from "react-router";
import { fetchStrmConfig } from "../features/strm/api";
import { STRM_QUERY_KEY, type StrmPayload } from "../features/strm/model";
import { StrmPollOwnerContext } from "../features/strm/pollContext";
import { sharedPollGroup, useGroupedPolledQuery } from "../shared/pollGroup";

const POLL_MS = 1500;

function loadStrm(_previous: StrmPayload | undefined, signal: AbortSignal) {
  return fetchStrmConfig(signal);
}

interface PollApi {
  refresh: () => void;
  refreshAsync: () => Promise<void>;
}

/**
 * The single shell/session-level STRM 1500 ms poll owner (legacy parity:
 * `currentView === 'strm' || strmState.running`). It subscribes through the
 * shared PollGroup only while the STRM page is open, while a sync is running
 * (even off-page), or for the first bootstrap fetch. Terminal off-page state
 * unsubscribes immediately; hidden tabs are paused by the group.
 */
export function StrmPollOwner({ children }: { children: ReactNode }) {
  const location = useLocation();
  const cache = useQuery<StrmPayload>({
    queryKey: STRM_QUERY_KEY,
    queryFn: () => Promise.reject(new Error("STRM 缓存观察不主动请求")),
    enabled: false,
  });
  const data = cache.data;
  const error = cache.error ?? null;
  const [settledOnce, setSettledOnce] = useState(false);
  useEffect(() => {
    if (data || error) setSettledOnce(true);
  }, [data, error]);
  const onStrmPage = location.pathname === "/strm";
  const running = data?.status.running === true;
  const settled = settledOnce || Boolean(data || error);
  const active = onStrmPage || running || !settled;
  const apiRef = useRef<PollApi | null>(null);
  const register = useCallback((api: PollApi | null) => {
    apiRef.current = api;
  }, []);
  const refresh = useCallback(() => {
    apiRef.current?.refresh();
  }, []);
  const refetch = useCallback(async () => {
    await apiRef.current?.refreshAsync();
  }, []);
  const value = useMemo(
    () => ({ data, error, refresh, refetch }),
    [data, error, refresh, refetch],
  );
  return (
    <StrmPollOwnerContext.Provider value={value}>
      {active ? <StrmPollSubscription register={register} /> : null}
      {children}
    </StrmPollOwnerContext.Provider>
  );
}

function StrmPollSubscription({
  register,
}: {
  register: (api: PollApi | null) => void;
}) {
  const query = useGroupedPolledQuery(
    sharedPollGroup,
    STRM_QUERY_KEY,
    loadStrm,
    POLL_MS,
  );
  const api = useMemo<PollApi>(
    () => ({
      refresh: query.refresh,
      refreshAsync: query.refreshAsync,
    }),
    [query.refresh, query.refreshAsync],
  );
  useLayoutEffect(() => {
    register(api);
    return () => register(null);
  }, [api, register]);
  return null;
}
