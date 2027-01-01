import { useEffect, useRef, useState } from "react";
import { Dialog, useNotify } from "../../shared/ui";
import { logoutCloud } from "./api";
import { useFileActions } from "../files/actions";
import { requestLoginPrompt } from "../../app/loginPrompt";
import { LoginDialog } from "./LoginDialog";

export interface AccountControlsProps {
  loggedIn: boolean;
  loginLabel?: string;
  switchLabel?: string;
  logoutLabel?: string;
  onChanged?: () => void;
}

/** Cloud login/logout controls shared by the header menu and settings card. */
export function AccountControls({
  loggedIn,
  loginLabel = "登录云账号",
  switchLabel = "切换/重新登录",
  logoutLabel = "退出云账号",
  onChanged,
}: AccountControlsProps) {
  const notify = useNotify();
  const fileActions = useFileActions();
  const [loginOpen, setLoginOpen] = useState(false);
  const [confirmOpen, setConfirmOpen] = useState(false);
  const [loggingOut, setLoggingOut] = useState(false);
  const [logoutError, setLogoutError] = useState("");
  const busyRef = useRef(false);
  const aliveRef = useRef(true);

  useEffect(() => {
    aliveRef.current = true;
    return () => {
      aliveRef.current = false;
    };
  }, []);

  async function handleConfirmLogout() {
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
      onChanged?.();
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

  return (
    <div className="legacy-row">
      {loggedIn ? (
        <>
          <button
            type="button"
            className="btn-secondary btn-sm"
            onClick={() => setLoginOpen(true)}
          >
            {switchLabel}
          </button>
          <button
            type="button"
            className="btn-secondary btn-sm"
            onClick={() => {
              setLogoutError("");
              setConfirmOpen(true);
            }}
          >
            {logoutLabel}
          </button>
        </>
      ) : (
        <button
          type="button"
          className="btn-primary btn-sm"
          onClick={() => setLoginOpen(true)}
        >
          {loginLabel}
        </button>
      )}
      {loginOpen && (
        <LoginDialog
          onClose={() => setLoginOpen(false)}
          onLoggedIn={() => {
            onChanged?.();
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
              onClick={() => void handleConfirmLogout()}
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
    </div>
  );
}
