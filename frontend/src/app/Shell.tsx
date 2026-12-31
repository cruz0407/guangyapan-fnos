import { lazy, Suspense, useState, useEffect } from "react";
import {
  HashRouter,
  NavLink,
  Route,
  Routes,
  Navigate,
  useLocation,
  useNavigate,
} from "react-router";
import { AccountMenu, WebLockButton } from "../features/account/AccountMenu";
import { useFileActions } from "../features/files/actions";
import { StrmQuickEntry } from "../features/strm/QuickEntry";
import { Notifications } from "../shared/ui";
import { FeatureBridge, usePickNasFolder } from "./FeatureBridge";
import { useSession } from "./SessionGate";
import { TransferSummary } from "./TransferSummary";
import { useTransferActiveCount } from "./transferBadge";
import styles from "./shell.module.css";

const Files = lazy(() => import("../features/files/Page"));
const Transfers = lazy(() => import("../features/transfers/Page"));
const Cloud = lazy(() => import("../features/cloud/Page"));
const Strm = lazy(() => import("../features/strm/Page"));
const Logs = lazy(() => import("../features/logs/Page"));
const Trash = lazy(() => import("../features/trash/Page"));
const Settings = lazy(() => import("../features/settings/Page"));

const views = [
  ["files", "文件"],
  ["transfers", "传输"],
  ["offline", "云添加"],
  ["strm", "STRM"],
  ["logs", "日志"],
  ["trash", "回收站"],
  ["settings", "设置"],
] as const;

function CloudRoute() {
  const actions = useFileActions();
  return (
    <Cloud
      onDownloadToNas={(fileId, fileName) => {
        void actions.download?.(
          [{ fileId, fileName, resType: 1, fileSize: 0 }],
          { parentId: "", path: "全部文件" },
        );
      }}
    />
  );
}

function StrmRoute() {
  const pickNasFolder = usePickNasFolder();
  return (
    <Strm
      onBrowseOutputDir={(current) =>
        pickNasFolder("选择 STRM 输出目录", current)
      }
    />
  );
}

function SettingsRoute() {
  const session = useSession();
  const pickNasFolder = usePickNasFolder();
  return (
    <Settings
      onPickFolder={(current) => pickNasFolder("选择 NAS 下载目录", current)}
      onPasswordEnabledChange={session.updatePasswordEnabled}
    />
  );
}

function initialTheme() {
  try {
    if (localStorage.getItem("gyp_theme") === "light") return "light";
  } catch {
    /* embedded host */
  }
  return "dark";
}
function Theme() {
  const [theme, setTheme] = useState(initialTheme);
  useEffect(() => {
    document.documentElement.dataset.theme = theme;
    try {
      localStorage.setItem("gyp_theme", theme);
    } catch {
      /* memory only */
    }
  }, [theme]);
  return (
    <button
      type="button"
      onClick={() => setTheme(theme === "dark" ? "light" : "dark")}
    >
      {theme === "dark" ? "浅色" : "深色"}
    </button>
  );
}

function ShellLayout() {
  const navigate = useNavigate();
  const location = useLocation();
  const activeTransfers = useTransferActiveCount();
  return (
    <div className={styles.shell}>
      <header className={styles.header}>
        <a href="/legacy/" className={styles.brand}>
          <img src="/icon.png" alt="" width="32" height="32" />
          返回旧版入口
        </a>
        <TransferSummary transfersRoute={location.pathname === "/transfers"} />
        <StrmQuickEntry
          label="快捷 STRM"
          autoFetch={false}
          onOpen={() => navigate("/strm")}
        />
        <Theme />
        <AccountMenu />
        <WebLockButton />
      </header>
      <nav className={styles.nav} aria-label="主导航">
        {views.map(([path, label]) => (
          <NavLink key={path} to={`/${path}`}>
            {label}
            {path === "transfers" && activeTransfers > 0 ? (
              <span className={styles.navBadge}>
                <span aria-hidden="true">{activeTransfers}</span>
                <span className={styles.srOnly}>
                  {`，${activeTransfers} 个进行中任务`}
                </span>
              </span>
            ) : null}
          </NavLink>
        ))}
      </nav>
      <main className={styles.content}>
        <Suspense fallback={<p role="status">加载中…</p>}>
          <Routes>
            <Route path="files" element={<Files />} />
            <Route path="transfers" element={<Transfers />} />
            <Route path="offline" element={<CloudRoute />} />
            <Route path="strm" element={<StrmRoute />} />
            <Route path="logs" element={<Logs />} />
            <Route path="trash" element={<Trash />} />
            <Route path="settings" element={<SettingsRoute />} />
            <Route path="*" element={<Navigate to="/files" replace />} />
          </Routes>
        </Suspense>
      </main>
    </div>
  );
}

export function Shell() {
  return (
    <Notifications>
      <HashRouter>
        <FeatureBridge>
          <ShellLayout />
        </FeatureBridge>
      </HashRouter>
    </Notifications>
  );
}
