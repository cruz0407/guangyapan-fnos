import { useState } from "react";
import { useSession } from "../../app/SessionGate";
import { useNotify } from "../../shared/ui";
import { AccountControls } from "./AccountControls";
import { useAccountProfile, useCloudAccountChanged } from "./hooks";
import { isLoggedInProfile } from "./model";
import styles from "./account.module.css";

/**
 * Header account menu. Logged out dispatches only to the login dialog; logged
 * in opens the explicit logout confirmation. Web access lock/logout stays an
 * independent control (`WebLockButton`).
 */
export function AccountMenu() {
  const profileQuery = useAccountProfile();
  const onChanged = useCloudAccountChanged();
  if (profileQuery.isPending) return <span role="status">读取账号…</span>;
  if (profileQuery.error)
    return (
      <span className={styles.menuError}>
        <span role="alert">读取账号失败</span>
        <button type="button" onClick={() => void profileQuery.refetch()}>
          重试账号查询
        </button>
      </span>
    );
  const profile = profileQuery.data ?? null;
  const loggedIn = isLoggedInProfile(profile);
  const name = profile?.name || profile?.nickname || "";
  return (
    <span className={styles.accountMenu}>
      {loggedIn && name && <span className={styles.accountName}>{name}</span>}
      <AccountControls
        loggedIn={loggedIn}
        loginLabel="登录云账号"
        logoutLabel="退出云账号"
        onChanged={onChanged}
      />
    </span>
  );
}

/** Independent Web session lock, shown only when a Web password is enabled. */
export function WebLockButton() {
  const session = useSession();
  const notify = useNotify();
  const [busy, setBusy] = useState(false);
  if (!session.passwordEnabled) return null;
  async function lock() {
    if (busy) return;
    setBusy(true);
    try {
      await session.logoutWeb();
    } catch {
      notify("锁定失败，请重试");
      setBusy(false);
    }
  }
  return (
    <button type="button" disabled={busy} onClick={() => void lock()}>
      锁定
    </button>
  );
}
