import { formatBytes, parseCapacity, vipLabel } from "./model";
import styles from "./files.module.css";

/**
 * Capacity summary for the files header. Accepts the `/api/user` payload so
 * other feature lines can reuse it without adding another request.
 */
export function CapacityMeter({ account }: { account: unknown }) {
  const info = parseCapacity(account);
  if (!info.loggedIn)
    return (
      <div className={styles.capacity} role="group" aria-label="网盘容量">
        <span>网盘容量：-- / --</span>
      </div>
    );
  const used = info.used;
  const total = info.total;
  const usedText = used === null ? "--" : formatBytes(used);
  const totalText = total === null ? "--" : formatBytes(total);
  const percent =
    used !== null && total !== null && total > 0
      ? Math.min(100, Math.max(0.5, (used / total) * 100))
      : 0;
  return (
    <div className={styles.capacity} role="group" aria-label="网盘容量">
      <span>
        网盘容量：{usedText} / {totalText} ·{" "}
        {vipLabel(info.vipStatus, info.vipExpireTime)}
      </span>
      <div
        className={styles.capacityBar}
        role="progressbar"
        aria-label="网盘空间使用率"
        aria-valuemin={0}
        aria-valuemax={100}
        aria-valuenow={Math.round(percent)}
      >
        <span
          className={styles.capacityFill}
          style={{ width: `${percent.toFixed(1)}%` }}
        />
      </div>
    </div>
  );
}
