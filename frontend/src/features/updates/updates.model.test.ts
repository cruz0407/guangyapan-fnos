import { describe, expect, it } from "vitest";
import { ApiError } from "../../api/transport";
import { describeUpdateActionError } from "./api";
import {
  DEFAULT_RELEASE_URL,
  DEFAULT_REPO_URL,
  decodeUpdateConfirm,
  decodeUpdateStart,
  decodeUpdateStatus,
  decodeVersionCheck,
  displayedUpdateMessage,
  getWebAccessInfo,
  isUpdateActive,
  isUpdateLocked,
  needsFingerprintConfirmation,
  releasesUrlForRepo,
  sanitizeReleaseUrl,
  sanitizeRepoUrl,
  updateStageLabel,
} from "./model";

describe("update model decoding", () => {
  it("decodes version payloads including GitHub failure hints", () => {
    const ok = decodeVersionCheck({
      current_version: "1.3.42",
      latest_version: "1.10.0",
      has_update: true,
      release_url:
        "https://github.com/cruz0407/guangyapan-fnos/releases/tag/v1.10.0",
      release_title: "Release 1.10.0",
      release_notes: "notes",
      published_at: "2025-01-01T00:00:00Z",
      error: null,
    });
    expect(ok.has_update).toBe(true);
    expect(ok.latest_version).toBe("1.10.0");
    expect(ok.error).toBe("");

    const failed = decodeVersionCheck({
      current_version: "1.3.42",
      latest_version: "1.3.42",
      has_update: false,
      release_url: "https://github.com/cruz0407/guangyapan-fnos/releases",
      error: "无法连接 GitHub API",
      error_hint: "请直接访问 GitHub Releases 页面查看最新发布包",
    });
    expect(failed.error).toBe("无法连接 GitHub API");
    expect(failed.error_hint).toContain("GitHub Releases");

    expect(() =>
      decodeVersionCheck({ current_version: "", has_update: false }),
    ).toThrow("版本信息格式异常");
    expect(() =>
      decodeVersionCheck({ current_version: "1", has_update: "yes" }),
    ).toThrow("版本信息格式异常");
    expect(() =>
      decodeVersionCheck({ current_version: "1", has_update: false, error: 1 }),
    ).toThrow("版本信息格式异常");
  });

  it("decodes update status with defaults, error fields and progress clamp", () => {
    const status = decodeUpdateStatus({
      ok: true,
      supported: true,
      stage: "failed",
      progress: 120,
      message: "更新失败",
      error: "SHA256 校验失败",
      target_version: "1.10.0",
      current_version: "1.3.42",
      active: false,
      stale: false,
      can_retry: true,
      blocked_reason: "",
    });
    expect(status.stage).toBe("failed");
    expect(status.progress).toBe(100);
    expect(status.error).toBe("SHA256 校验失败");
    expect(status.active).toBe(false);
    expect(status.can_retry).toBe(true);

    const minimal = decodeUpdateStatus({});
    expect(minimal).toMatchObject({
      supported: true,
      stage: "idle",
      progress: 0,
      needs_confirmation: false,
      active: undefined,
      stale: false,
    });
    expect(minimal.active).toBeUndefined();

    expect(() => decodeUpdateStatus({ ok: false })).toThrow("更新状态格式异常");
    expect(() => decodeUpdateStatus({ stage: 2 })).toThrow("更新状态格式异常");
    expect(() => decodeUpdateStatus({ progress: "35" })).toThrow(
      "更新状态格式异常",
    );
    expect(() => decodeUpdateStatus({ active: "yes" })).toThrow(
      "更新状态格式异常",
    );
  });

  it("decodes start and confirm results and rejects malformed success payloads", () => {
    expect(
      decodeUpdateStart({
        ok: true,
        stage: "checking",
        target_version: "1.10.0",
        current_version: "1.3.42",
      }),
    ).toEqual({
      ok: true,
      stage: "checking",
      target_version: "1.10.0",
      current_version: "1.3.42",
    });
    expect(() => decodeUpdateStart({ ok: false })).toThrow(
      "启动应用内更新失败",
    );
    expect(
      decodeUpdateConfirm({
        ok: true,
        stage: "installing",
        target_version: "1.10.0",
      }),
    ).toEqual({ ok: true, stage: "installing", target_version: "1.10.0" });
    expect(() => decodeUpdateConfirm({ ok: false })).toThrow("确认更新失败");
  });
});

describe("update state helpers and URLs", () => {
  it("maps stage labels and active/stale/confirmation semantics", () => {
    expect(updateStageLabel("checking")).toBe("🔍 正在检查新版本");
    expect(updateStageLabel("downloading")).toBe("⬇️ 正在下载更新包");
    expect(updateStageLabel("verifying")).toBe("🔐 正在校验安装包");
    expect(updateStageLabel("staging")).toBe("📦 正在暂存到应用中心");
    expect(updateStageLabel("awaiting_confirmation")).toBe(
      "⚠️ 等待确认未签名安装包",
    );
    expect(updateStageLabel("installing")).toBe("⚙️ 正在安装更新");
    expect(updateStageLabel("restarting")).toBe("🔄 正在完成安装/等待应用重启");
    expect(updateStageLabel("success")).toBe("✅ 更新完成");
    expect(updateStageLabel("unknown")).toBe("⚠️ 需前往应用中心确认");
    expect(updateStageLabel("unsupported")).toBe(
      "ℹ️ 当前环境不支持应用内自动更新",
    );
    expect(updateStageLabel("failed")).toBe("❌ 更新失败");
    expect(updateStageLabel("weird")).toBe("准备更新");

    const base = decodeUpdateStatus({
      stage: "downloading",
      active: undefined,
    });
    expect(isUpdateActive(base)).toBe(true);
    const stale = decodeUpdateStatus({
      stage: "downloading",
      active: false,
      stale: true,
      can_retry: true,
    });
    expect(isUpdateActive(stale)).toBe(false);
    expect(isUpdateLocked(stale)).toBe(false);
    expect(
      isUpdateActive(decodeUpdateStatus({ stage: "idle", active: true })),
    ).toBe(true);
    expect(
      isUpdateLocked(decodeUpdateStatus({ stage: "unknown", active: false })),
    ).toBe(true);
    expect(
      needsFingerprintConfirmation(
        decodeUpdateStatus({
          stage: "awaiting_confirmation",
          needs_confirmation: true,
          fingerprint: "abc",
        }),
      ),
    ).toBe(true);
    expect(
      needsFingerprintConfirmation(
        decodeUpdateStatus({
          stage: "awaiting_confirmation",
          needs_confirmation: true,
        }),
      ),
    ).toBe(false);
  });

  it("derives displayed update messages and sanitizes external URLs", () => {
    const normal = decodeUpdateStatus({
      stage: "downloading",
      message: "正在下载",
      progress: 30,
    });
    expect(displayedUpdateMessage(normal)).toBe("正在下载");
    const errorOverride = decodeUpdateStatus({
      stage: "failed",
      message: "更新失败",
      error: "校验失败",
      progress: 20,
    });
    expect(displayedUpdateMessage(errorOverride)).toBe("校验失败");
    const unsupported = decodeUpdateStatus({
      stage: "unsupported",
      supported: false,
      support_reason: "未检测到 fnOS 应用中心服务",
      message: "other",
    });
    expect(displayedUpdateMessage(unsupported)).toBe(
      "未检测到 fnOS 应用中心服务",
    );
    expect(
      displayedUpdateMessage(
        decodeUpdateStatus({ stage: "success", progress: 100 }),
      ),
    ).toBe("更新完成，请重新加载页面或等待应用重启");

    expect(
      sanitizeReleaseUrl(
        "https://github.com/cruz0407/guangyapan-fnos/releases",
        DEFAULT_RELEASE_URL,
      ),
    ).toBe("https://github.com/cruz0407/guangyapan-fnos/releases");
    expect(
      sanitizeReleaseUrl("http://github.com/x/releases", DEFAULT_RELEASE_URL),
    ).toBe(DEFAULT_RELEASE_URL);
    expect(
      sanitizeReleaseUrl("https://evil.invalid/releases", DEFAULT_RELEASE_URL),
    ).toBe(DEFAULT_RELEASE_URL);
    expect(sanitizeReleaseUrl("javascript:alert(1)", DEFAULT_RELEASE_URL)).toBe(
      DEFAULT_RELEASE_URL,
    );
    expect(sanitizeReleaseUrl("", DEFAULT_RELEASE_URL)).toBe(
      DEFAULT_RELEASE_URL,
    );
    expect(
      sanitizeRepoUrl("https://github.com/cruz0407/guangyapan-fnos/"),
    ).toBe("https://github.com/cruz0407/guangyapan-fnos");
    expect(sanitizeRepoUrl("https://evil.invalid/repo")).toBe(DEFAULT_REPO_URL);
    expect(sanitizeRepoUrl(undefined)).toBe(DEFAULT_REPO_URL);
    expect(
      releasesUrlForRepo("https://github.com/cruz0407/guangyapan-fnos/"),
    ).toBe("https://github.com/cruz0407/guangyapan-fnos/releases");
  });

  it("derives web access info from the current location", () => {
    expect(
      getWebAccessInfo({
        origin: "http://192.168.5.250:8999",
        protocol: "http:",
        hostname: "192.168.5.250",
        port: "8999",
      }),
    ).toEqual({
      protocol: "http:",
      hostname: "192.168.5.250",
      port: "8999",
      explicitPort: "8999",
      origin: "http://192.168.5.250:8999",
    });
    expect(
      getWebAccessInfo({
        origin: "http://nas.local",
        protocol: "http:",
        hostname: "nas.local",
        port: "",
      }).port,
    ).toBe("80");
    expect(
      getWebAccessInfo({
        origin: "https://nas.local",
        protocol: "https:",
        hostname: "nas.local",
        port: "",
      }).port,
    ).toBe("443");
    expect(
      getWebAccessInfo({ origin: "null", protocol: "", hostname: "", port: "" })
        .origin,
    ).toBe("http://127.0.0.1");
  });

  it("extracts update action failure payloads while marking network failures", () => {
    const apiFailure = describeUpdateActionError(
      new ApiError("当前环境缺少 systemd-run", 400, {
        error: "当前环境缺少 systemd-run",
        unsupported: true,
        fallback_manual: true,
        release_url: "https://github.com/cruz0407/guangyapan-fnos/releases",
      }),
      "fallback",
    );
    expect(apiFailure).toEqual({
      message: "当前环境缺少 systemd-run",
      unsupported: true,
      fallbackManual: true,
      blocked: false,
      releaseUrl: "https://github.com/cruz0407/guangyapan-fnos/releases",
      network: false,
    });
    const blocked = describeUpdateActionError(
      new ApiError("更新任务正在进行中", 409, {
        error: "更新任务正在进行中",
        blocked: true,
      }),
      "fallback",
    );
    expect(blocked.blocked).toBe(true);
    const network = describeUpdateActionError(
      new Error("network down"),
      "启动应用内更新失败",
    );
    expect(network.network).toBe(true);
    expect(network.message).toBe("network down");
    expect(network.fallbackManual).toBe(false);
  });
});
