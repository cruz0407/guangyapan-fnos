import { useEffect, useRef, useState } from "react";
import { useSession } from "../../app/SessionGate";
import { Dialog, useNotify } from "../../shared/ui";
import { logoutCloud } from "./api";
import { useFileActions } from "../files/actions";
import { requestLoginPrompt } from "../../app/loginPrompt";
import { LoginDialog } from "./LoginDialog";
import { useAccountProfile, useCloudAccountChanged } from "./hooks";
import { isLoggedInProfile } from "./model";

function readAssets(assets: unknown): {
  used: number;
  total: number;
  vipStatus: number;
  vipExpire: number;
} {
  if (typeof assets !== "object" || assets === null)
    return { used: 0, total: 0, vipStatus: 0, vipExpire: 0 };
  const record = assets as Record<string, unknown>;
  const num = (value: unknown) =>
    typeof value === "number" && Number.isFinite(value) ? value : 0;
  return {
    used: num(record.usedSpaceSize),
    total: num(record.totalSpaceSize),
    vipStatus: num(record.vipStatus),
    vipExpire: num(record.vipExpireTime),
  };
}

/** Legacy `initUser` vip label: 普通用户 / 会员已生效 / VIP (YYYY-MM-DD). */
function vipLabel(assets: ReturnType<typeof readAssets>): string {
  if (assets.vipStatus !== 2) return "普通用户";
  if (!assets.vipExpire) return "会员已生效";
  const date = new Date(assets.vipExpire * 1000);
  const month = String(date.getMonth() + 1).padStart(2, "0");
  const day = String(date.getDate()).padStart(2, "0");
  return `VIP (${date.getFullYear()}-${month}-${day})`;
}

/**
 * Legacy header account capsule (`#userCardBox`) with the hover/click
 * dropdown (`#accountDropdown`). Logged out dispatches only to the login
 * dialog; logged in opens the explicit logout confirmation. Web access
 * lock/logout stays an independent control on the settings page.
 */
export function UserCapsule() {
  const profileQuery = useAccountProfile();
  const onChanged = useCloudAccountChanged();
  const notify = useNotify();
  const fileActions = useFileActions();
  const [loginOpen, setLoginOpen] = useState(false);
  const [confirmOpen, setConfirmOpen] = useState(false);
  const [loggingOut, setLoggingOut] = useState(false);
  const [logoutError, setLogoutError] = useState("");
  const [menuOpen, setMenuOpen] = useState(false);
  const busyRef = useRef(false);
  const aliveRef = useRef(true);

  useEffect(() => {
    aliveRef.current = true;
    return () => {
      aliveRef.current = false;
    };
  }, []);

  const profile = profileQuery.data ?? null;
  const loggedIn = isLoggedInProfile(profile);
  const name = profileQuery.isPending
    ? "连接中..."
    : loggedIn
      ? profile?.name || profile?.nickname || ""
      : "未登录";
  const avatar = profileQuery.isPending
    ? "🦆"
    : loggedIn
      ? name.substring(0, 1).toUpperCase()
      : "👤";
  const assets = readAssets(profile?.assets);
  const vip = profileQuery.isPending
    ? ""
    : loggedIn
      ? vipLabel(assets)
      : "请登录后使用";

  async function confirmLogout() {
    if (busyRef.current) return;
    busyRef.current = true;
    setLoggingOut(true);
    setLogoutError("");
    try {
      await logoutCloud();
      if (!aliveRef.current) return;
      notify("已成功退出登录");
      setConfirmOpen(false);
      setLoggingOut(false);
      busyRef.current = false;
      onChanged();
      // Legacy confirmLogout re-opens the login dialog after a successful
      // logout; the private tree remounts on the new identity generation.
      if (fileActions.openLogin) {
        fileActions.openLogin();
        requestLoginPrompt();
      }
    } catch (error) {
      if (!aliveRef.current) return;
      const message =
        error instanceof Error && error.message ? error.message : "请重试";
      setLogoutError(`退出失败: ${message}`);
      setLoggingOut(false);
      busyRef.current = false;
    }
  }

  function handleCapsuleAction() {
    if (loggedIn) {
      setLogoutError("");
      setConfirmOpen(true);
    } else {
      setLoginOpen(true);
    }
  }

  if (profileQuery.error)
    return (
      <span role="alert" className="account-read-error">
        <span>读取账号失败</span>
        <button
          className="btn-secondary"
          type="button"
          aria-label="重试账号查询"
          title="读取账号失败，点击重试"
          onClick={() => void profileQuery.refetch({ cancelRefetch: false })}
        >
          重试账号
        </button>
      </span>
    );
  return (
    <>
      <div
        className="user-profile-capsule"
        id="userCardBox"
        onClick={handleCapsuleAction}
        onBlur={(event) => {
          const next = event.relatedTarget;
          if (
            next &&
            !event.currentTarget.contains(next) &&
            !loginOpen &&
            !confirmOpen
          )
            setMenuOpen(false);
        }}
        onKeyDown={(event) => {
          if (event.key === "Escape") setMenuOpen(false);
        }}
      >
        <button
          type="button"
          id="mobileAccountToggle"
          aria-label="账号操作"
          aria-controls="accountDropdown"
          aria-expanded={menuOpen}
          onClick={(event) => {
            event.stopPropagation();
            if (!loggedIn) {
              handleCapsuleAction();
              return;
            }
            setMenuOpen((open) => !open);
          }}
        />
        <div className="user-avatar-circle" id="userAvatarText">
          {avatar}
        </div>
        <span className="user-name-label" id="userNameText">
          {name}
        </span>
        {vip && (
          <span className="vip-tag" id="userVipText">
            {vip}
          </span>
        )}
        <div
          className="user-dropdown-menu"
          id="accountDropdown"
          onClick={(event) => event.stopPropagation()}
        >
          <div
            className="user-dropdown-item"
            style={{
              fontWeight: 600,
              borderBottom: "1px solid var(--border-subtle)",
              marginBottom: 4,
            }}
          >
            <span>🦆 个人空间</span>
          </div>
          <button
            type="button"
            className="user-dropdown-item"
            onClick={() => {
              setMenuOpen(false);
              setLoginOpen(true);
            }}
          >
            <span>🔄 切换/重新登录</span>
          </button>
          <button
            type="button"
            className="user-dropdown-item danger"
            id="userActionBtn"
            aria-label={loggedIn ? "退出云账号" : "登录云账号"}
            onClick={(event) => {
              event.stopPropagation();
              handleCapsuleAction();
            }}
          >
            <span>{loggedIn ? "🚪 退出登录" : "🔑 登录"}</span>
          </button>
        </div>
      </div>
      {loginOpen && (
        <LoginDialog
          onClose={() => setLoginOpen(false)}
          onLoggedIn={() => {
            onChanged();
          }}
        />
      )}
      {confirmOpen && (
        <Dialog
          title="退出云账号？"
          onClose={() => {
            if (!loggingOut) setConfirmOpen(false);
          }}
          busy={loggingOut}
          width="440px"
          action={
            <button
              type="button"
              className="btn-danger"
              disabled={loggingOut}
              onClick={() => void confirmLogout()}
            >
              {loggingOut ? "正在退出…" : "确认退出"}
            </button>
          }
        >
          <p>确定要退出当前光鸭网盘账号吗？退出后将无法浏览和下载网盘文件。</p>
          {logoutError && (
            <p role="alert" className="legacy-error">
              {logoutError}
            </p>
          )}
        </Dialog>
      )}
    </>
  );
}

/** Legacy export name kept for existing component/integration tests. */
export function AccountMenu() {
  return <UserCapsule />;
}

/** Independent Web session lock (legacy settings `lockWebSessionBtn`). */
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
    <button
      type="button"
      className="btn-secondary btn-sm"
      disabled={busy}
      onClick={() => void lock()}
    >
      🔒 锁定当前会话
    </button>
  );
}
