import { describe, expect, it } from "vitest";
import {
  buildGeneralPatch,
  buildTransferPatch,
  decodeSettings,
  decodeSettingsSave,
  formValuesKey,
  formatDownloadConnections,
  formatTransferLimit,
  mergeSettings,
  patchIsEmpty,
  toFormValues,
  transferLimitStatusText,
  type Settings,
} from "./model";

export const sampleSettings: Settings = {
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
  web_password_enabled: false,
  config_path: "/vol1/@appdata/guangyapan/config.json",
  version: "1.9.9",
  github_url: "https://github.com/cruz0407/guangyapan-fnos",
};

describe("settings decoding", () => {
  it("decodes the settings payload and defaults diagnostics to off", () => {
    const decoded = decodeSettings({
      download_dir: "/downloads",
      max_concurrent_downloads: 4,
      file_page_size: 50,
      download_limit_kbps: 0,
      upload_limit_kbps: 0,
      download_buffer_kb: 512,
      download_connections: 0,
      max_concurrent_uploads: 2,
      download_diagnostics_enabled: true,
      web_password_enabled: true,
      version: "1.3.42",
      github_url: "https://github.com/cruz0407/guangyapan-fnos",
    });
    expect(decoded.max_concurrent_downloads).toBe(4);
    expect(decoded.download_diagnostics_enabled).toBe(true);
    expect(decoded.web_password_enabled).toBe(true);
    expect(decoded.version).toBe("1.3.42");

    const defaults = decodeSettings({
      download_dir: "/downloads",
      max_concurrent_downloads: 3,
      file_page_size: 20,
      download_limit_kbps: 0,
      upload_limit_kbps: 0,
      download_buffer_kb: 512,
      download_connections: 0,
    });
    expect(defaults.download_diagnostics_enabled).toBe(false);
    expect(defaults.max_concurrent_uploads).toBe(2);
    expect(defaults.web_password_enabled).toBe(false);
    expect(defaults.version).toBe("");

    expect(() => decodeSettings(null)).toThrow("设置响应格式异常");
    expect(() =>
      decodeSettings({
        download_dir: 1,
        max_concurrent_downloads: 3,
      }),
    ).toThrow("设置响应格式异常");
    expect(() =>
      decodeSettings({
        download_dir: "/x",
        max_concurrent_downloads: "3",
        file_page_size: 20,
        download_limit_kbps: 0,
        upload_limit_kbps: 0,
        download_buffer_kb: 512,
        download_connections: 0,
      }),
    ).toThrow("设置响应格式异常");
  });

  it("validates save responses and merges only returned fields with the patch", () => {
    const saved = decodeSettingsSave({
      success: true,
      download_dir: "/downloads",
      max_concurrent_downloads: 3,
      file_page_size: 20,
      download_limit_kbps: 0,
      upload_limit_kbps: 50,
      download_buffer_kb: 1024,
      download_connections: 0,
      download_diagnostics_enabled: false,
    });
    expect(saved.download_limit_kbps).toBe(0);
    expect(saved.download_diagnostics_enabled).toBe(false);
    expect(() => decodeSettingsSave({ success: false })).toThrow(
      "保存设置响应格式异常",
    );
    expect(() =>
      decodeSettingsSave({ success: true, file_page_size: "20" }),
    ).toThrow("保存设置响应格式异常");

    const merged = mergeSettings(sampleSettings, saved, {
      download_limit_kbps: 0,
      download_buffer_kb: 1024,
    });
    expect(merged.download_limit_kbps).toBe(0);
    expect(merged.upload_limit_kbps).toBe(50);
    expect(merged.version).toBe("1.9.9");
    expect(merged.web_password_enabled).toBe(false);
  });
});

describe("settings dirty patch building", () => {
  it("submits only changed general fields and distinguishes zero from unchanged", () => {
    const form = toFormValues(sampleSettings);
    expect(formValuesKey(form)).toContain("20");
    const unchanged = buildGeneralPatch(form, sampleSettings);
    expect(unchanged.ok && patchIsEmpty(unchanged.patch)).toBe(true);

    const pathOnly = buildGeneralPatch(
      { ...form, downloadDir: "  /vol1/1000/new  " },
      sampleSettings,
    );
    expect(pathOnly).toEqual({
      ok: true,
      patch: { download_dir: "/vol1/1000/new" },
      normalized: {
        downloadDir: "/vol1/1000/new",
        maxConcurrentDownloads: 3,
        filePageSize: 20,
      },
    });

    const zeroPage = buildGeneralPatch(
      { ...form, filePageSize: "0" },
      sampleSettings,
    );
    expect(zeroPage.ok && zeroPage.patch).toEqual({ file_page_size: 0 });
    const zeroUnchanged = buildGeneralPatch(
      { ...form, filePageSize: "0" },
      { ...sampleSettings, file_page_size: 0 },
    );
    expect(zeroUnchanged.ok && patchIsEmpty(zeroUnchanged.patch)).toBe(true);

    const clamped = buildGeneralPatch(
      { ...form, maxConcurrentDownloads: "99", filePageSize: "-3" },
      sampleSettings,
    );
    expect(clamped.ok && clamped.patch).toEqual({
      max_concurrent_downloads: 16,
    });
    const emptyPath = buildGeneralPatch(
      { ...form, downloadDir: "   " },
      sampleSettings,
    );
    expect(emptyPath).toEqual({
      ok: false,
      field: "downloadDir",
      message: "下载目录路径不能为空，请输入 NAS 本地文件夹路径",
    });
  });

  it("submits zero and false-capable numeric changes only when changed", () => {
    const form = toFormValues(sampleSettings);
    const limits = buildTransferPatch(
      {
        ...form,
        downloadLimitKbps: "0",
        uploadLimitKbps: "50",
        downloadBufferKb: "1024",
        downloadConnections: "0",
      },
      sampleSettings,
    );
    expect(limits).toEqual({
      ok: true,
      patch: {
        download_limit_kbps: 0,
        download_buffer_kb: 1024,
        download_connections: 0,
      },
      normalized: {
        downloadLimitKbps: 0,
        uploadLimitKbps: 50,
        downloadBufferKb: 1024,
        downloadConnections: 0,
      },
    });
    expect(buildTransferPatch(form, sampleSettings)).toMatchObject({
      patch: {},
    });

    const connectionsEmpty = buildTransferPatch(
      { ...form, downloadConnections: "" },
      { ...sampleSettings, download_connections: 0 },
    );
    expect(connectionsEmpty.ok && patchIsEmpty(connectionsEmpty.patch)).toBe(
      true,
    );
  });

  it("rejects invalid buffer and connection inputs without producing a patch", () => {
    const form = toFormValues(sampleSettings);
    expect(
      buildTransferPatch({ ...form, downloadBufferKb: "abc" }, sampleSettings),
    ).toEqual({
      ok: false,
      field: "buffer",
      message: "下载缓冲上限必须为 64-8192 之间的整数 (KB)",
    });
    expect(
      buildTransferPatch({ ...form, downloadBufferKb: "32" }, sampleSettings),
    ).toEqual({
      ok: false,
      field: "buffer",
      message: "下载缓冲上限范围 64-8192 KB，当前输入 32 KB",
    });
    expect(
      buildTransferPatch(
        { ...form, downloadConnections: "4x" },
        sampleSettings,
      ),
    ).toEqual({
      ok: false,
      field: "connections",
      message: "下载连接数必须为 0-16 之间的整数（0 自动）",
    });
    expect(
      buildTransferPatch(
        { ...form, downloadConnections: "20" },
        sampleSettings,
      ),
    ).toEqual({
      ok: false,
      field: "connections",
      message: "下载连接数范围 0-16，当前输入 20",
    });
  });

  it("formats transfer limits, connections and the live status line", () => {
    expect(formatTransferLimit(0)).toBe("不限速");
    expect(formatTransferLimit(512)).toBe("512 KB/s");
    expect(formatTransferLimit(1024)).toBe("1 MB/s");
    expect(formatTransferLimit(1536)).toBe("1.5 MB/s");
    expect(formatTransferLimit(-1)).toBe("不限速");
    expect(formatDownloadConnections(0)).toBe("自动");
    expect(formatDownloadConnections(4)).toBe("4");
    expect(formatDownloadConnections(99)).toBe("16");
    expect(transferLimitStatusText(sampleSettings)).toBe(
      "当前：下载 100 KB/s · 上传 50 KB/s · 缓冲 512 KB · 连接 2",
    );
  });
});
