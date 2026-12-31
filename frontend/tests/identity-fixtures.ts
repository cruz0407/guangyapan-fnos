/**
 * Synthetic Playwright fixtures for business line D (account, settings,
 * integrations, updates). The integrator can install these against the Rust
 * embedded `/next/` entry after Shell routes render the feature pages.
 *
 * No real cloud, account, NAS or update service is contacted; every payload
 * below is synthetic and contains no real credentials or package fingerprints.
 */
import type { Page, Route } from "@playwright/test";

export const IDENTITY_VIEWPORTS = [320, 375, 430, 768, 1024, 1440] as const;

export interface IdentityFixtureState {
  webPasswordEnabled: boolean;
  loggedIn: boolean;
  settings: {
    download_dir: string;
    max_concurrent_downloads: number;
    max_concurrent_uploads: number;
    file_page_size: number;
    download_limit_kbps: number;
    upload_limit_kbps: number;
    download_buffer_kb: number;
    download_connections: number;
    download_diagnostics_enabled: boolean;
    use_aria2: boolean;
    web_password_enabled: boolean;
    config_path: string;
    version: string;
    github_url: string;
  };
  integrationEnabled: boolean;
  requests: Array<Record<string, unknown>>;
  clients: Array<Record<string, unknown>>;
  versionCheck: Record<string, unknown>;
  updateStatus: Record<string, unknown>;
  devicePolls: number;
  calls: string[];
}

export const SYNTHETIC_IDENTITY = {
  fingerprint: "sha256:0123456789abcdef0123456789abcdef",
  releaseUrl: "https://github.com/cruz0407/guangyapan-fnos/releases",
  currentVersion: "1.3.42",
  nextVersion: "1.10.0",
};

export function createIdentityState(
  overrides: Partial<IdentityFixtureState> = {},
): IdentityFixtureState {
  return {
    webPasswordEnabled: true,
    loggedIn: false,
    settings: {
      download_dir: "/vol1/1000/downloads",
      max_concurrent_downloads: 3,
      max_concurrent_uploads: 2,
      file_page_size: 20,
      download_limit_kbps: 100,
      upload_limit_kbps: 50,
      download_buffer_kb: 512,
      download_connections: 2,
      download_diagnostics_enabled: false,
      use_aria2: false,
      web_password_enabled: true,
      config_path: "/vol1/@appdata/guangyapan/config.json",
      version: SYNTHETIC_IDENTITY.currentVersion,
      github_url: "https://github.com/cruz0407/guangyapan-fnos",
    },
    integrationEnabled: false,
    requests: [],
    clients: [],
    versionCheck: {
      current_version: SYNTHETIC_IDENTITY.currentVersion,
      latest_version: SYNTHETIC_IDENTITY.currentVersion,
      has_update: false,
      release_url: SYNTHETIC_IDENTITY.releaseUrl,
      release_title: "",
      release_notes: "",
      published_at: "",
      error: null,
    },
    updateStatus: {
      ok: true,
      supported: true,
      support_reason: "",
      fallback_manual: false,
      release_url: SYNTHETIC_IDENTITY.releaseUrl,
      stage: "idle",
      progress: 0,
      message: "尚未开始更新",
      needs_confirmation: false,
      fingerprint: "",
      target_version: "",
      current_version: SYNTHETIC_IDENTITY.currentVersion,
      package_sha256: "",
      error: "",
      active: false,
      stale: false,
      can_retry: true,
    },
    devicePolls: 0,
    calls: [],
    ...overrides,
  };
}

function settingsPostPayload(settings: IdentityFixtureState["settings"]) {
  return {
    success: true,
    download_dir: settings.download_dir,
    max_concurrent_downloads: settings.max_concurrent_downloads,
    file_page_size: settings.file_page_size,
    download_limit_kbps: settings.download_limit_kbps,
    upload_limit_kbps: settings.upload_limit_kbps,
    download_buffer_kb: settings.download_buffer_kb,
    download_connections: settings.download_connections,
    download_diagnostics_enabled: settings.download_diagnostics_enabled,
  };
}

async function installOne(
  page: Page,
  state: IdentityFixtureState,
  pattern: string,
  handler: (route: Route, url: URL) => Promise<void> | void,
) {
  await page.route(pattern, async (route) => {
    const request = route.request();
    const url = new URL(request.url());
    state.calls.push(`${request.method()} ${url.pathname}`);
    await handler(route, url);
  });
}

/**
 * Installs loopback-only synthetic routes for the D feature APIs. Call alongside
 * the existing external-origin blocker in `tests/embedded.spec.ts`.
 */
export async function installIdentityFixtures(
  page: Page,
  state: IdentityFixtureState = createIdentityState(),
): Promise<IdentityFixtureState> {
  const json = (body: unknown, status = 200) => ({ status, json: body });

  await installOne(page, state, "**/api/web-auth/status", (route) =>
    route.fulfill(
      json({ enabled: state.webPasswordEnabled, authenticated: true }),
    ),
  );
  await installOne(page, state, "**/api/web-auth/logout", (route) =>
    route.fulfill(json({ success: true })),
  );
  await installOne(page, state, "**/api/web-auth/password", async (route) => {
    const body = route.request().postDataJSON() as {
      current_password?: string;
      new_password?: string;
    };
    state.webPasswordEnabled = Boolean(body.new_password);
    state.settings.web_password_enabled = state.webPasswordEnabled;
    await route.fulfill(
      json({
        success: true,
        enabled: state.webPasswordEnabled,
        session_token: state.webPasswordEnabled
          ? "synthetic-session-token"
          : "",
      }),
    );
  });
  await installOne(page, state, "**/api/account/identity-generation", (route) =>
    route.fulfill(
      json({
        generation: state.loggedIn
          ? "synthetic-identity-logged-in"
          : "synthetic-identity-logged-out",
      }),
    ),
  );
  await installOne(page, state, "**/api/user", (route) =>
    route.fulfill(
      json(
        state.loggedIn
          ? {
              is_logged_in: true,
              name: "合成用户",
              nickname: "合成用户",
              rights: {
                status: "ok",
                reported: true,
                space: {
                  reported: true,
                  total: "1073741824",
                  used: "1048576",
                  remaining: "1072693248",
                },
                membership: {
                  reported: true,
                  active: true,
                  expire_time: 1767225600,
                },
              },
            }
          : { is_logged_in: false, name: "未登录", nickname: "未登录" },
      ),
    ),
  );
  await installOne(page, state, "**/api/account/rights", (route) =>
    route.fulfill(
      json({
        status: "partial",
        reported: true,
        space: {
          reported: true,
          total: "1073741824",
          used: "1048576",
          remaining: "1072693248",
        },
        upload_traffic: { reported: false, total: 0 },
        high_speed_download_traffic: null,
        membership: { reported: true, active: false, status: 0 },
        capabilities: { reported: true, upload: true, share: false },
      }),
    ),
  );
  await installOne(page, state, "**/api/auth/device-code", (route) =>
    route.fulfill(
      json({
        device_code: "synthetic-device-code",
        verification_uri_complete: "https://example.invalid/login/device",
        interval: 2,
      }),
    ),
  );
  await installOne(page, state, "**/api/auth/poll-login", (route) => {
    state.devicePolls += 1;
    if (state.devicePolls === 1) {
      state.loggedIn = true;
      return route.fulfill(
        json({ status: "success", user: { name: "合成用户" } }),
      );
    }
    return route.fulfill(json({ status: "pending" }));
  });
  await installOne(page, state, "**/api/auth/send-sms", (route) =>
    route.fulfill(
      json({
        status: "success",
        verification_id: "synthetic-verification-id",
        is_user: true,
      }),
    ),
  );
  await installOne(page, state, "**/api/auth/sms-login", (route) => {
    state.loggedIn = true;
    return route.fulfill(
      json({ status: "success", user: { name: "合成用户" } }),
    );
  });
  await installOne(page, state, "**/api/auth/token-login", (route) => {
    state.loggedIn = true;
    return route.fulfill(
      json({ status: "success", user: { name: "合成用户" } }),
    );
  });
  await installOne(page, state, "**/api/auth/logout", (route) => {
    state.loggedIn = false;
    return route.fulfill(json({ code: 0, msg: "已退出登录" }));
  });
  await installOne(page, state, "**/api/settings", async (route) => {
    if (route.request().method() === "POST") {
      const patch = route.request().postDataJSON() as Record<string, unknown>;
      state.settings = {
        ...state.settings,
        ...patch,
      } as IdentityFixtureState["settings"];
      return route.fulfill(json(settingsPostPayload(state.settings)));
    }
    return route.fulfill(json(state.settings));
  });
  await installOne(page, state, "**/api/integration-config", async (route) => {
    if (route.request().method() === "POST") {
      const body = route.request().postDataJSON() as { enabled?: boolean };
      state.integrationEnabled = body.enabled === true;
      return route.fulfill(
        json({ success: true, enabled: state.integrationEnabled }),
      );
    }
    return route.fulfill(json({ enabled: state.integrationEnabled }));
  });
  await installOne(page, state, "**/api/integration/pair/requests", (route) =>
    route.fulfill(json({ requests: state.requests })),
  );
  await installOne(page, state, "**/api/integration/clients", (route) =>
    route.fulfill(json({ clients: state.clients })),
  );
  await installOne(
    page,
    state,
    "**/api/integration/pair/requests/*/approve",
    (route) =>
      route.fulfill(
        json({ status: "approved", approved_dir: "/vol1/1000/media" }),
      ),
  );
  await installOne(
    page,
    state,
    "**/api/integration/pair/requests/*/reject",
    (route) => route.fulfill(json({ status: "rejected" })),
  );
  await installOne(page, state, "**/api/integration/clients/*", (route) =>
    route.fulfill(json({ success: true, revoked: true })),
  );
  await installOne(page, state, "**/api/version/check*", (route) =>
    route.fulfill(json(state.versionCheck)),
  );
  await installOne(page, state, "**/api/update/status", (route) =>
    route.fulfill(json(state.updateStatus)),
  );
  await installOne(page, state, "**/api/update/start", (route) => {
    state.updateStatus = {
      ...state.updateStatus,
      stage: "downloading",
      progress: 35,
      message: "正在下载更新包...",
      target_version: SYNTHETIC_IDENTITY.nextVersion,
      active: true,
    };
    return route.fulfill(
      json({
        ok: true,
        stage: "checking",
        target_version: SYNTHETIC_IDENTITY.nextVersion,
        current_version: SYNTHETIC_IDENTITY.currentVersion,
      }),
    );
  });
  await installOne(page, state, "**/api/update/confirm", (route) => {
    state.updateStatus = {
      ...state.updateStatus,
      stage: "installing",
      progress: 80,
      message: "正在安装更新...",
      needs_confirmation: false,
      fingerprint: "",
      active: true,
    };
    return route.fulfill(
      json({
        ok: true,
        stage: "installing",
        target_version: SYNTHETIC_IDENTITY.nextVersion,
      }),
    );
  });
  return state;
}
