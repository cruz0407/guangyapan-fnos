import { lazy, Suspense, useState, useEffect, useCallback } from "react";
import {
  HashRouter,
  NavLink,
  Route,
  Routes,
  Navigate,
  useLocation,
  useNavigate,
} from "react-router";
import { useQueryClient } from "@tanstack/react-query";
import { UserCapsule } from "../features/account/AccountMenu";
import { useFileActions } from "../features/files/actions";
import { Notifications } from "../shared/ui";
import { sharedPollGroup } from "../shared/pollGroup";
import { FeatureBridge, usePickNasFolder } from "./FeatureBridge";
import { useSession } from "./SessionGate";
import { TransferSummary } from "./TransferSummary";
import { useTransferActiveCount } from "./transferBadge";
import { useShellBadges } from "./shellBadges";
import {
  BrandWordmark,
  DuckLogo,
  RailCloudIcon,
  RailHomeIcon,
  RailLogsIcon,
  RailSettingsIcon,
  RailStrmIcon,
  RailTransferIcon,
  RailTrashIcon,
  RefreshIcon,
  StorageCloudIcon,
} from "./legacyIcons";
import { useAccount } from "./SessionGate";
import { formatBytes } from "../features/files/model";

const Files = lazy(() => import("../features/files/Page"));
const Transfers = lazy(() => import("../features/transfers/Page"));
const Cloud = lazy(() => import("../features/cloud/Page"));
const Strm = lazy(() => import("../features/strm/Page"));
const Logs = lazy(() => import("../features/logs/Page"));
const Trash = lazy(() => import("../features/trash/Page"));
const Settings = lazy(() => import("../features/settings/Page"));

/**
 * Legacy dock entries kept in the exact legacy order, labels, aria labels,
 * titles and action icons (see assets/web/index.html `#nav-rail`).
 */
const railViews = [
  {
    path: "files",
    label: "首页",
    aria: "全部文件",
    title: "全部文件",
    icon: <RailHomeIcon />,
  },
  {
    path: "offline",
    label: "云添加",
    aria: "云添加 / 离线任务",
    title: "云添加 / 离线任务",
    icon: <RailCloudIcon />,
  },
  {
    path: "transfers",
    label: "传输",
    aria: "传输与下载任务",
    title: "传输与下载任务",
    icon: <RailTransferIcon />,
  },
  {
    path: "strm",
    label: "STRM",
    aria: "STRM 影视库与 302 播放网关",
    title: "STRM 影视库与 302 播放网关",
    icon: <RailStrmIcon />,
  },
  {
    path: "logs",
    label: "日志",
    aria: "系统运行日志",
    title: "系统运行日志",
    icon: <RailLogsIcon />,
  },
  {
    path: "trash",
    label: "回收站",
    aria: "回收站",
    title: "回收站",
    icon: <RailTrashIcon />,
  },
  {
    path: "settings",
    label: "设置",
    aria: "设置",
    title: "设置",
    icon: <RailSettingsIcon />,
  },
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
        pickNasFolder("选择 NAS 目录 / 文件夹", current)
      }
    />
  );
}

function SettingsRoute() {
  const session = useSession();
  const pickNasFolder = usePickNasFolder();
  return (
    <Settings
      onPickFolder={(current) =>
        pickNasFolder("选择 NAS 目录 / 文件夹", current)
      }
      onPasswordEnabledChange={session.updatePasswordEnabled}
    />
  );
}

function initialTheme(): "light" | "dark" {
  try {
    if (localStorage.getItem("gyp_theme") === "light") return "light";
  } catch {
    /* embedded host */
  }
  return "dark";
}

/** Theme state shared by the dock button and the mobile header button. */
function useTheme() {
  const [theme, setTheme] = useState<"light" | "dark">(initialTheme);
  useEffect(() => {
    document.body.setAttribute("data-theme", theme);
    document.documentElement.dataset.theme = theme;
    try {
      localStorage.setItem("gyp_theme", theme);
    } catch {
      /* memory only */
    }
  }, [theme]);
  const toggle = useCallback(
    () => setTheme((current) => (current === "light" ? "dark" : "light")),
    [],
  );
  return { theme, toggle };
}

function themeLabels(theme: "light" | "dark") {
  return theme === "light"
    ? { glyph: "🌙", label: "切换为夜间模式" }
    : { glyph: "☀️", label: "切换为日间模式" };
}

function HeaderLeft({ transfersRoute }: { transfersRoute: boolean }) {
  const navigate = useNavigate();
  return (
    <div className="header-left">
      <a
        className="brand-full-logo"
        href="#/files"
        aria-label="光鸭网盘首页"
        title="光鸭网盘"
        onClick={(event) => {
          event.preventDefault();
          navigate("/files");
        }}
      >
        <BrandWordmark />
        <span className="fnos-badge">fnOS</span>
      </a>
      <TransferSummary transfersRoute={transfersRoute} />
    </div>
  );
}

function StorageCapsule() {
  const account = useAccount();
  const data = account.data as
    | {
        is_logged_in?: boolean;
        assets?: { usedSpaceSize?: number; totalSpaceSize?: number };
      }
    | undefined;
  const loggedIn = data?.is_logged_in !== false && Boolean(data?.assets);
  const used = data?.assets?.usedSpaceSize || 0;
  const total = data?.assets?.totalSpaceSize || 0;
  const quota = loggedIn
    ? `${formatBytes(used)} / ${formatBytes(total)}`
    : "-- / --";
  const pct =
    total > 0 ? Math.min(100, Math.max(0.5, (used / total) * 100)) : 0;
  return (
    <div className="storage-capsule" title="云盘存储空间">
      <StorageCloudIcon />
      <span id="quotaText">{quota}</span>
      <div className="storage-bar-wrap">
        <div
          className="storage-bar-fill"
          id="quotaFillBar"
          style={{ width: `${pct.toFixed(1)}%` }}
        />
      </div>
    </div>
  );
}

function ShellLayout() {
  const location = useLocation();
  const queryClient = useQueryClient();
  const { theme, toggle } = useTheme();
  const activeTransfers = useTransferActiveCount();
  const badges = useShellBadges();
  const themeInfo = themeLabels(theme);

  function refreshCurrentView() {
    sharedPollGroup.triggerAll();
    void queryClient.invalidateQueries();
  }

  const badgeFor = (path: string) => {
    if (path === "transfers" && activeTransfers > 0)
      return (
        <span className="rail-badge" id="activeDlBadge">
          <span aria-hidden="true">{activeTransfers}</span>
        </span>
      );
    if (path === "offline" && badges.cloudActive > 0)
      return (
        <span className="rail-badge" id="cloudTaskBadge">
          {badges.cloudActive}
        </span>
      );
    if (path === "strm")
      return (
        <span
          className="rail-badge dot"
          id="strmRunningBadge"
          style={{ display: badges.strmRunning ? "inline-flex" : "none" }}
          aria-hidden="true"
        />
      );
    if (path === "logs")
      return (
        <span
          className="rail-badge dot"
          id="logErrorBadge"
          style={{ display: "none", background: "#ef4444" }}
          aria-hidden="true"
        />
      );
    if (path === "settings")
      return (
        <span
          className="rail-badge dot"
          id="settingsUpdateBadge"
          style={{ display: badges.updateAvailable ? "inline-flex" : "none" }}
          aria-hidden="true"
        />
      );
    return null;
  };

  return (
    <div id="app-container">
      <nav id="nav-rail" aria-label="主导航">
        <div className="rail-top">
          <NavLink
            to="/files"
            className="rail-brand-logo"
            aria-label="光鸭网盘首页"
            title="光鸭网盘"
          >
            <DuckLogo />
          </NavLink>
        </div>
        <div className="rail-menu">
          {railViews.map((view) => (
            <NavLink
              key={view.path}
              to={`/${view.path}`}
              className={({ isActive }) =>
                `rail-btn${isActive ? " active" : ""}`
              }
              aria-label={
                view.path === "transfers" && activeTransfers > 0
                  ? `${view.aria}，${activeTransfers} 个进行中任务`
                  : view.aria
              }
              title={view.title}
            >
              <div className="rail-btn-icon">{view.icon}</div>
              <span className="rail-btn-label">{view.label}</span>
              {badgeFor(view.path)}
            </NavLink>
          ))}
        </div>
        <div className="rail-bottom">
          <button
            type="button"
            className="rail-theme-btn"
            id="themeToggleBtn"
            title={themeInfo.label}
            aria-label={themeInfo.label}
            onClick={toggle}
          >
            {themeInfo.glyph}
          </button>
        </div>
      </nav>
      <div id="main-wrapper">
        <header id="top-header">
          <HeaderLeft transfersRoute={location.pathname === "/transfers"} />
          <div
            className="header-center"
            id="headerCenterSpacer"
            aria-hidden="true"
          />
          <div className="header-right">
            <StorageCapsule />
            <UserCapsule />
            <button
              type="button"
              className="btn-icon mobile-theme-toggle"
              id="mobileThemeToggleBtn"
              title={themeInfo.label}
              aria-label={themeInfo.label}
              onClick={toggle}
            >
              {themeInfo.glyph}
            </button>
            <button
              type="button"
              className="btn-icon"
              onClick={refreshCurrentView}
              title="刷新当前页面"
              aria-label="刷新当前页面"
            >
              <RefreshIcon />
            </button>
          </div>
        </header>
        <div id="view-container">
          <Suspense
            fallback={
              <div className="content-view active" role="status">
                <div className="official-card">
                  <p style={{ padding: 24 }}>加载中…</p>
                </div>
              </div>
            }
          >
            <Routes>
              <Route
                path="files"
                element={
                  <div className="content-view active" id="view-files">
                    <Files />
                  </div>
                }
              />
              <Route
                path="transfers"
                element={
                  <div className="content-view active" id="view-transfers">
                    <Transfers />
                  </div>
                }
              />
              <Route
                path="offline"
                element={
                  <div className="content-view active" id="view-offline">
                    <CloudRoute />
                  </div>
                }
              />
              <Route
                path="strm"
                element={
                  <div className="content-view active" id="view-strm">
                    <StrmRoute />
                  </div>
                }
              />
              <Route
                path="logs"
                element={
                  <div className="content-view active" id="view-logs">
                    <Logs />
                  </div>
                }
              />
              <Route
                path="trash"
                element={
                  <div className="content-view active" id="view-trash">
                    <Trash />
                  </div>
                }
              />
              <Route
                path="settings"
                element={
                  <div className="content-view active" id="view-settings">
                    <SettingsRoute />
                  </div>
                }
              />
              <Route path="*" element={<Navigate to="/files" replace />} />
            </Routes>
          </Suspense>
        </div>
      </div>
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
