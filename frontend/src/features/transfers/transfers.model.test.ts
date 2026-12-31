import { describe, expect, it } from "vitest";
import { formatBytes, formatTransferLimit } from "./format";
import {
  activeDownloads,
  batchSummary,
  clampConcurrency,
  clearCompletedMessage,
  defaultDeleteFileChecked,
  diskSpaceStatus,
  doneDownloads,
  downloadRowView,
  evaluateTransferAction,
  fileDeleteOutcomeNote,
  isBatchOrFolder,
  normalizeDownloadConnections,
  normalizeDownloadItems,
  parseDownloadBufferKbInput,
  parseDownloadConnectionsInput,
  parseDownloadsSnapshot,
  parseTransferSettings,
  parseTransferSummary,
  type DownloadTask,
} from "./model";

const task = (overrides: Partial<DownloadTask> = {}): DownloadTask => ({
  taskId: "a",
  fileName: "movie.mkv",
  status: "downloading",
  percent: 42,
  speed: "8.0 MB/s",
  downloaded: "5.14 GB",
  total: "10.0 GB",
  eta: "1 分 20 秒",
  path: "/vol1/1000/下载/movie.mkv",
  error: "",
  seq: 1,
  fileSize: 1000,
  startTime: 1,
  finishTime: null,
  ...overrides,
});

describe("format helpers", () => {
  it("formats transfer limit units consistently", () => {
    expect(formatTransferLimit(0)).toBe("不限速");
    expect(formatTransferLimit(-5)).toBe("不限速");
    expect(formatTransferLimit(512)).toBe("512 KB/s");
    expect(formatTransferLimit(1024)).toBe("1 MB/s");
    expect(formatTransferLimit(50000)).toBe("48.8 MB/s");
  });

  it("formats sizes like the legacy UI", () => {
    expect(formatBytes(0)).toBe("0 B");
    expect(formatBytes(Number.NaN)).toBe("--");
    expect(formatBytes(1024)).toBe("1.00 KB");
  });
});

describe("settings normalization", () => {
  it("clamps concurrency to 1..16 with a default of 3", () => {
    expect(clampConcurrency("")).toBe(3);
    expect(clampConcurrency("abc")).toBe(3);
    expect(clampConcurrency("0")).toBe(1);
    expect(clampConcurrency("99")).toBe(16);
    expect(clampConcurrency(8)).toBe(8);
  });

  it("validates buffer and connection inputs", () => {
    expect(parseDownloadBufferKbInput("512")).toEqual({
      ok: true,
      value: 512,
      error: "",
    });
    expect(parseDownloadBufferKbInput("").ok).toBe(false);
    expect(parseDownloadBufferKbInput("12").error).toContain("64-8192");
    expect(parseDownloadConnectionsInput("")).toEqual({
      ok: true,
      value: 0,
      error: "",
    });
    expect(parseDownloadConnectionsInput("17").ok).toBe(false);
    expect(normalizeDownloadConnections("abc")).toBe(0);
    expect(normalizeDownloadConnections(99)).toBe(16);
  });

  it("parses settings and treats diagnostics as off by default", () => {
    const parsed = parseTransferSettings({
      download_dir: "/downloads",
      max_concurrent_downloads: 99,
      download_limit_kbps: 50000,
      upload_limit_kbps: -3,
      download_buffer_kb: "512",
      download_connections: 4,
    });
    expect(parsed.download_dir).toBe("/downloads");
    expect(parsed.max_concurrent_downloads).toBe(16);
    expect(parsed.download_limit_kbps).toBe(50000);
    expect(parsed.upload_limit_kbps).toBe(0);
    expect(parsed.download_diagnostics_enabled).toBe(false);
    expect(
      parseTransferSettings({ download_diagnostics_enabled: true })
        .download_diagnostics_enabled,
    ).toBe(true);
    expect(
      parseTransferSettings({ download_diagnostics_enabled: "yes" })
        .download_diagnostics_enabled,
    ).toBe(false);
  });
});

describe("downloads snapshot parsing and views", () => {
  it("parses a summary with a downloads map and rejects malformed payloads", () => {
    const snapshot = parseDownloadsSnapshot({
      downloadSpeed: "18.8 MB/s",
      uploadSpeed: "0 KB/s",
      etaText: "剩余 1.10 GB · 预计 59 秒",
      downloads: {
        a: {
          fileName: "a.mkv",
          status: "downloading",
          percent: 150,
          speed: "18.8 MB/s",
          downloaded: "1.0 GB",
          total: "2.0 GB",
          eta: "59 秒",
          path: "/x/a.mkv",
          seq: 2,
          speedBytes: 999,
          smoothedSpeedBytes: 1,
        },
        b: null,
      },
    });
    expect(snapshot.summary.downloadSpeed).toBe("18.8 MB/s");
    expect(snapshot.downloads).toHaveLength(1);
    expect(snapshot.downloads[0]?.taskId).toBe("a");
    expect(snapshot.downloads[0]?.percent).toBe(100);
    expect(snapshot.downloads[0]?.path).toBe("/x/a.mkv");
    expect(() => parseDownloadsSnapshot({ downloadSpeed: "1" })).toThrow(
      "格式异常",
    );
    expect(() =>
      parseDownloadsSnapshot({
        downloadSpeed: "1",
        uploadSpeed: "0",
        etaText: "x",
      }),
    ).toThrow("下载快照缺少任务列表");
    expect(() => parseTransferSummary({ downloadSpeed: "1" })).toThrow();
  });

  it("sorts active tasks: running first, pending FIFO, paused last", () => {
    const list = [
      task({ taskId: "paused", status: "paused", seq: 1 }),
      task({ taskId: "pending2", status: "pending", seq: 3 }),
      task({ taskId: "down", status: "downloading", seq: 9 }),
      task({ taskId: "pending1", status: "pending", seq: 2 }),
      task({ taskId: "done", status: "completed", seq: 5 }),
      task({ taskId: "getting", status: "getting_url", seq: 4 }),
    ];
    expect(activeDownloads(list).map((t) => t.taskId)).toEqual([
      "getting",
      "down",
      "pending1",
      "pending2",
      "paused",
    ]);
    expect(doneDownloads(list).map((t) => t.taskId)).toEqual(["done"]);
  });

  it("never shows live speed or ETA for paused/terminal rows", () => {
    const downloading = downloadRowView(task(), "1");
    expect(downloading.statusText).toBe("下载中");
    expect(downloading.showSpeed).toBe(true);
    expect(downloading.showEta).toBe(true);
    expect(downloading.canPause).toBe(true);
    expect(downloading.canResume).toBe(false);

    const pending = downloadRowView(
      task({ status: "pending", speed: "排队等待中", eta: "--" }),
      "3",
    );
    expect(pending.statusText).toBe("排队中 (#3)");
    expect(pending.showSpeed).toBe(false);
    expect(pending.showEta).toBe(false);
    expect(pending.canPause).toBe(true);

    const getting = downloadRowView(task({ status: "getting_url" }));
    expect(getting.statusText).toBe("获取直链中");
    expect(getting.canPause).toBe(true);

    const paused = downloadRowView(
      task({ status: "paused", speed: "已暂停", eta: "--" }),
    );
    expect(paused.statusText).toBe("已暂停");
    expect(paused.showSpeed).toBe(false);
    expect(paused.showEta).toBe(false);
    expect(paused.canResume).toBe(true);
    expect(paused.canPause).toBe(false);
    expect(paused.canCancel).toBe(true);

    const done = downloadRowView(
      task({ status: "completed", percent: 100, speed: "完成", eta: "--" }),
    );
    expect(done.statusText).toBe("已完成");
    expect(done.showSpeed).toBe(false);
    expect(done.showEta).toBe(false);
    expect(done.percent).toBe(100);
    expect(done.canDelete).toBe(true);
    expect(done.canRetry).toBe(false);

    const failed = downloadRowView(
      task({ status: "failed", error: "连接被重置" }),
    );
    expect(failed.statusText).toBe("下载失败");
    expect(failed.errorText).toBe("连接被重置");
    expect(failed.canRetry).toBe(true);
    expect(failed.canCancel).toBe(false);

    const cancelled = downloadRowView(task({ status: "cancelled" }));
    expect(cancelled.statusText).toBe("已取消");
    expect(cancelled.canRetry).toBe(true);
    expect(cancelled.canCancel).toBe(false);
  });
});

describe("delete outcome wording contract (D87)", () => {
  it("defaults the checkbox: completed unchecked, unfinished checked", () => {
    expect(defaultDeleteFileChecked("completed")).toBe(false);
    expect(defaultDeleteFileChecked("failed")).toBe(true);
    expect(defaultDeleteFileChecked("cancelled")).toBe(true);
    expect(defaultDeleteFileChecked("paused")).toBe(true);
    expect(defaultDeleteFileChecked("downloading")).toBe(true);
    expect(defaultDeleteFileChecked("pending")).toBe(true);
  });

  it("distinguishes every fileDeleteStatus and never claims disk deletion without evidence", () => {
    const base = { success: true, deleted: true, cleared: 1, cancelled: 1 };
    expect(fileDeleteOutcomeNote(base, false)).toBe("");
    expect(
      fileDeleteOutcomeNote({ ...base, fileDeleted: false }, true),
    ).not.toContain("及 NAS");
    expect(fileDeleteOutcomeNote({ ...base, fileDeleted: true }, true)).toBe(
      "及 NAS 本地文件",
    );
    expect(
      fileDeleteOutcomeNote(
        { ...base, fileDeleted: true, fileDeleteStatus: "deleted" },
        true,
      ),
    ).toBe("及 NAS 本地文件");
    expect(
      fileDeleteOutcomeNote(
        { ...base, filesDeleted: 2, fileDeleteStatus: "deleted" },
        true,
      ),
    ).toBe("及 NAS 本地文件（2 个）");
    expect(
      fileDeleteOutcomeNote(
        { ...base, fileDeleted: true, fileDeleteStatus: "cleaned" },
        true,
      ),
    ).toContain("本地临时文件已清理");
    expect(
      fileDeleteOutcomeNote(
        {
          ...base,
          fileDeleted: false,
          fileDeleteStatus: "skipped",
          fileDeleteReason: "目标文件已被修改或替换，无法确认归属，未删除",
        },
        true,
      ),
    ).toBe(
      "，本地文件未删除（原因：目标文件已被修改或替换，无法确认归属，未删除）",
    );
    expect(
      fileDeleteOutcomeNote(
        {
          ...base,
          fileDeleted: false,
          fileDeleteStatus: "none",
          fileDeleteReason: "未发现可删除的本地文件",
        },
        true,
      ),
    ).toBe("，未发现可删除的本地文件");
    expect(
      fileDeleteOutcomeNote(
        {
          ...base,
          fileDeleted: true,
          fileDeleteStatus: "partial",
          fileDeleteReason: "目标路径存在既有文件，未删除",
        },
        true,
      ),
    ).toBe("，部分本地文件未删除（原因：目标路径存在既有文件，未删除）");
    expect(
      fileDeleteOutcomeNote(
        {
          ...base,
          fileDeleted: false,
          fileDeleteStatus: "failed",
          fileDeleteReason: "权限不足",
        },
        true,
      ),
    ).toBe("，本地文件删除失败（原因：权限不足）");
    expect(
      fileDeleteOutcomeNote(
        {
          ...base,
          fileDelete: { status: "none", reason: "嵌套原因" },
        },
        true,
      ),
    ).toContain("嵌套原因");
  });

  it("separates clearing records from deleting files", () => {
    const base = { success: true, cleared: 3 };
    expect(clearCompletedMessage(base, false)).toBe("已清空 3 条历史记录");
    expect(clearCompletedMessage({ ...base, filesDeleted: 2 }, true)).toBe(
      "已清空 3 条历史记录，实际删除 2 个本地文件",
    );
    const partial = clearCompletedMessage(
      {
        ...base,
        cleared: 2,
        filesDeleted: 1,
        fileDeleteStatus: "partial",
        fileDeleteReason: "缺少已交付文件校验凭据",
      },
      true,
    );
    expect(partial).toContain("1 个");
    expect(partial).toContain("校验凭据");
    expect(partial).not.toContain("及 NAS");
    expect(
      clearCompletedMessage({ ...base, cleared: 2, filesDeleted: 0 }, true),
    ).toContain("未发现可删除的本地文件");
  });

  it("evaluates action responses by HTTP-independent business fields", () => {
    expect(
      evaluateTransferAction("cancel", { success: true, cancelled: 1 }),
    ).toEqual({ ok: true, message: "任务已取消" });
    for (const payload of [
      { success: false },
      { success: true, cancelled: 0 },
      null,
    ]) {
      const result = evaluateTransferAction("cancel", payload);
      expect(result.ok).toBe(false);
      expect(result.message).not.toMatch(/^(已|任务已)/);
    }
    expect(evaluateTransferAction("retry", { success: true }).message).toBe(
      "已重新加入下载队列",
    );
    expect(evaluateTransferAction("retry", { success: false }).ok).toBe(false);
    expect(
      evaluateTransferAction("cancel-all", { success: true, cancelled: 3 })
        .message,
    ).toBe("已取消 3 个任务");
    expect(
      evaluateTransferAction("cancel-all", { success: true, cancelled: 0 }).ok,
    ).toBe(false);
    expect(
      evaluateTransferAction("delete", {
        success: true,
        deleted: false,
      }).ok,
    ).toBe(false);
    expect(
      evaluateTransferAction(
        "delete",
        {
          success: true,
          deleted: true,
          fileDeleted: true,
          fileDeleteStatus: "deleted",
        },
        { deleteFile: true },
      ),
    ).toEqual({
      ok: true,
      message: "已删除下载任务及 NAS 本地文件",
    });
    expect(
      evaluateTransferAction("clear-completed", {
        success: true,
        cleared: 0,
      }).ok,
    ).toBe(false);
    expect(evaluateTransferAction("pause", { success: false })).toEqual({
      ok: false,
      message: "无法暂停该任务",
    });
    expect(evaluateTransferAction("resume", { success: true })).toEqual({
      ok: true,
      message: "已继续下载任务",
    });
  });
});

describe("download item helpers", () => {
  it("normalizes items and detects batch/folder", () => {
    const items = normalizeDownloadItems([
      { fileId: "1", fileName: " a.mkv ", resType: 1, fileSize: 10 },
      { fileId: "", fileName: "bad", resType: 1, fileSize: 0 },
      { fileId: "2", fileName: "dir", resType: 2, fileSize: 0 },
    ]);
    expect(items).toHaveLength(2);
    expect(items[0]?.fileName).toBe("a.mkv");
    expect(isBatchOrFolder(items)).toBe(true);
    expect(
      isBatchOrFolder([
        { fileId: "1", fileName: "a.mkv", resType: 1, fileSize: 1 },
      ]),
    ).toBe(false);
    const summary = batchSummary(items);
    expect(summary.text).toContain("1 个文件");
    expect(summary.text).toContain("1 个文件夹");
    expect(summary.text).toContain("10.00 B");
    const space = diskSpaceStatus(1000, 100, 500);
    expect(space.insufficient).toBe(true);
    expect(diskSpaceStatus(1000, 900, 500).insufficient).toBe(false);
    expect(diskSpaceStatus(0, 0, 500).insufficient).toBe(false);
  });
});

describe("transfer batch action acknowledgement", () => {
  it("requires explicit success===true for cancel-all and clear-completed counts", () => {
    for (const payload of [
      { cancelled: 2 },
      { cancelled: 2, success: false },
      { cancelled: "2" },
    ]) {
      const result = evaluateTransferAction("cancel-all", payload);
      expect(result.ok).toBe(false);
    }
    for (const payload of [
      { cleared: 2 },
      { cleared: 2, success: false },
      { cleared: "2" },
    ]) {
      const result = evaluateTransferAction("clear-completed", payload);
      expect(result.ok).toBe(false);
    }
    expect(
      evaluateTransferAction("cancel-all", { success: true, cancelled: 2 }),
    ).toEqual({ ok: true, message: "已取消 2 个任务" });
    expect(
      evaluateTransferAction("clear-completed", {
        success: true,
        cleared: 2,
      }).ok,
    ).toBe(true);
  });
});
