import { useQuery } from "@tanstack/react-query";
import { fetchStrmConfig } from "./api";
import { STRM_QUERY_KEY, type StrmPayload } from "./model";

interface Props {
  label?: string;
  onOpen?: (payload: StrmPayload) => void;
  /** When false the shell's poll owner performs the only fetch. */
  autoFetch?: boolean;
}

/**
 * Quick-entry button for feature A/B surfaces. It stays hidden until the
 * backend explicitly reports `enabled: true` (fail-closed on missing/error
 * config) and shares the `["strm","config"]` cache with the STRM page.
 */
export function StrmQuickEntry({
  label = "快捷 STRM",
  onOpen,
  autoFetch = true,
}: Props) {
  const query = useQuery({
    queryKey: STRM_QUERY_KEY,
    queryFn: ({ signal }) => fetchStrmConfig(signal),
    enabled: autoFetch,
  });
  const payload = query.data;
  if (!payload || payload.config.enabled !== true) return null;
  return (
    <button type="button" onClick={() => onOpen?.(payload)}>
      {label}
    </button>
  );
}

export default StrmQuickEntry;
