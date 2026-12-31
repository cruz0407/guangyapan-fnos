import { api } from "../api/transport";
import { usePolledQuery } from "../shared/usePolledQuery";
interface Summary {
  downloadSpeed: string;
  uploadSpeed: string;
  etaText: string;
  activeCount?: number;
}
const key = ["transfers", "badge"] as const;
function load(_previous: Summary | undefined, signal: AbortSignal) {
  return api<Summary>("/api/transfers/summary?badge=1", { signal });
}
// Once the downloads page is connected, replace this owner there with a
// subscriber to its ?downloads=1 snapshot. Never run both clocks together.
export function TransferSummary() {
  const { data, error } = usePolledQuery(key, load, 1200, 0.2);
  if (error) return <span>传输状态暂不可用</span>;
  if (!data) return null;
  return (
    <span>
      下载 {data.downloadSpeed} · 上传 {data.uploadSpeed} · {data.etaText}
    </span>
  );
}
