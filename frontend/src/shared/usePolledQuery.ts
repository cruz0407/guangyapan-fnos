import { useCallback } from "react";
import { useQuery, useQueryClient, type QueryKey } from "@tanstack/react-query";
import { usePoll } from "./poll";
// Keep key referentially stable (module constant or useMemo); only one mounted
// owner schedules a given key. Other consumers subscribe to the cached result.
export function usePolledQuery<T>(
  key: QueryKey,
  load: (previous: T | undefined, signal: AbortSignal) => Promise<T>,
  period: number,
  jitter = 0,
) {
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
      } finally {
        signal.removeEventListener("abort", cancel);
      }
    },
    [client, key, refetch],
  );
  usePoll(tick, period, jitter);
  return result;
}
