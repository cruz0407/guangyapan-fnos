import { describe, expect, it } from "vitest";
import {
  batchProgress,
  classifyUploadTasks,
  collectBrowserFolder,
  dedupeBrowserFiles,
  isBrowserFileCancelledError,
  localizeUploadStageText,
  nasFolderSelection,
  parseBrowserFileUploadResult,
  parseBrowserFolderFinish,
  parseBrowserFolderInit,
  parseManualNasPaths,
  parseUploadStartResponse,
  parseUploadStatus,
  parseUploadTasks,
  singleBrowserPollProgress,
  singleBrowserProgress,
  uploadBatchSummary,
  uploadRowView,
  type UploadTask,
} from "./model";

function fileWithPath(name: string, size: number, relPath: string): File {
  const file = new File([new Uint8Array(size)], name, {
    type: "application/octet-stream",
    lastModified: size,
  });
  Object.defineProperty(file, "webkitRelativePath", {
    configurable: true,
    value: relPath,
  });
  return file;
}

const baseTask = (overrides: Partial<UploadTask> = {}): UploadTask => ({
  id: "t1",
  taskType: "file",
  name: "a.mp4",
  fileName: "a.mp4",
  source: "",
  status: "uploading",
  percent: 30,
  overallPercent: 30,
  uploadedBytes: 5,
  fileSize: 10,
  totalBytes: 10,
  finishedBytes: 0,
  totalFiles: 0,
  finishedFiles: 0,
  skippedFiles: 0,
  failedFiles: 0,
  currentFile: "",
  currentFilePercent: 0,
  speed: "1.0 MB/s",
  eta: "10 秒",
  stageText: "上传中",
  isInstant: false,
  error: "",
  startTime: 1,
  finishTime: 0,
  errors: [],
  ...overrides,
});

describe("upload stage localization", () => {
  it("maps raw cloud failures to Chinese and hides raw English", () => {
    const token = localizeUploadStageText(
      "❌ 上传失败: Failed to get upload token: code 1: request rejected",
    );
    expect(token).toContain("获取上传凭证失败");
    expect(token).not.toMatch(/request rejected|Failed to get/i);
    expect(
      localizeUploadStageText("Upload verification failed: bad hash"),
    ).toContain("云端文件校验未通过");
    expect(
      localizeUploadStageText("uploaded file size does not match source"),
    ).toContain("上传文件大小与源文件不一致");
    expect(localizeUploadStageText("remote name conflict: a.mp4")).toContain(
      "目标目录已存在同名文件或目录",
    );
    expect(
      localizeUploadStageText("physical transport not configured"),
    ).toContain("当前环境不支持实体上传");
    expect(
      localizeUploadStageText("timed out polling upload completion"),
    ).toContain("等待云端确认超时");
    expect(localizeUploadStageText("token denied")).toContain("云端请求被拒绝");
    expect(
      localizeUploadStageText("HTTP 500 Error calling cloud API"),
    ).toContain("云服务暂时不可用");
    expect(localizeUploadStageText("cloud request failed")).toContain(
      "云服务暂时不可用",
    );
    expect(localizeUploadStageText("some raw english cloud failure")).toBe(
      "上传失败，请稍后重试",
    );
    expect(localizeUploadStageText("任务已被用户取消")).toBe(
      "任务已被用户取消",
    );
  });
});

describe("upload row view", () => {
  it("renders a running folder row with counts, current file and cancel action", () => {
    const view = uploadRowView(
      baseTask({
        taskType: "folder",
        name: "剧集目录",
        source: "nas",
        status: "uploading",
        overallPercent: 25,
        finishedFiles: 1,
        totalFiles: 4,
        finishedBytes: 10,
        totalBytes: 40,
        skippedFiles: 2,
        failedFiles: 1,
        currentFile: "EP01.mkv",
        speed: "2.0 MB/s",
      }),
    );
    expect(view.statusKey).toBe("uploading");
    expect(view.statusText).toBe("传输中");
    expect(view.badge).toBe("active");
    expect(view.title).toBe("剧集目录");
    expect(view.sourceBadge).toBe("🖥️ NAS 磁盘");
    expect(view.isFolder).toBe(true);
    expect(view.pct).toBe(25);
    expect(view.pctLabel).toBe("25%");
    expect(view.pctWidth).toBe(25);
    expect(view.currentFile).toBe("EP01.mkv");
    expect(view.infoText).toContain("已同步: 1 / 4 文件");
    expect(view.infoText).toContain("秒传跳过: 2");
    expect(view.infoText).toContain("失败: 1");
    expect(view.showSpeed).toBe(true);
    expect(view.canCancel).toBe(true);
  });

  it("localizes failed uploads, hides speed and keeps the dash percentage", () => {
    const view = uploadRowView(
      baseTask({
        status: "failed",
        stageText:
          "❌ 上传失败: Failed to get upload token: code 1: request rejected",
      }),
    );
    expect(view.statusKey).toBe("failed");
    expect(view.statusText).toBe("失败");
    expect(view.badge).toBe("danger");
    expect(view.pct).toBe(0);
    expect(view.pctLabel).toBe("—");
    expect(view.pctWidth).toBe(0);
    expect(view.stageText).toContain("获取上传凭证失败");
    expect(view.stageText).not.toContain("request rejected");
    expect(view.showSpeed).toBe(false);
    expect(view.canCancel).toBe(false);
    expect(view.showMetaPlaceholder).toBe(true);
  });

  it("shows completed and cancelled states without cancel actions", () => {
    const done = uploadRowView(
      baseTask({
        status: "completed",
        percent: 100,
        fileSize: 20,
        uploadedBytes: 20,
      }),
    );
    expect(done.statusKey).toBe("completed");
    expect(done.statusText).toBe("已完成");
    expect(done.pctLabel).toBe("100%");
    expect(done.canCancel).toBe(false);
    expect(done.showSpeed).toBe(false);

    const cancelled = uploadRowView(baseTask({ status: "cancelled" }));
    expect(cancelled.statusKey).toBe("cancelled");
    expect(cancelled.statusText).toBe("已取消");
    expect(cancelled.badge).toBe("dim");
    expect(cancelled.pctLabel).toBe("—");
    expect(cancelled.canCancel).toBe(false);

    const partial = uploadRowView(baseTask({ status: "partially_failed" }));
    expect(partial.statusText).toBe("部分成功");
    expect(partial.badge).toBe("warning");

    const pending = uploadRowView(
      baseTask({ status: "pending", speed: "0 KB/s", eta: "--" }),
    );
    expect(pending.statusText).toBe("排队中");
    expect(pending.showSpeed).toBe(false);
    expect(pending.showEta).toBe(false);
    expect(pending.canCancel).toBe(true);
  });
});

describe("upload task parsing and classification", () => {
  it("parses maps, fills missing ids from keys and rejects malformed payloads", () => {
    const tasks = parseUploadTasks({
      u1: {
        fileName: "a.mp4",
        status: "uploading",
        percent: 30,
        uploadedBytes: 3,
        fileSize: 10,
      },
      f1: {
        id: "f1",
        type: "folder",
        source: "browser",
        name: "目录",
        status: "running",
        overallPercent: 60,
        totalFiles: 2,
        finishedFiles: 1,
      },
    });
    expect(tasks).toHaveLength(2);
    expect(tasks[0]?.id).toBe("u1");
    expect(tasks[0]?.taskType).toBe("file");
    expect(tasks[0]?.fileName).toBe("a.mp4");
    expect(tasks[1]?.taskType).toBe("folder");
    expect(tasks[1]?.overallPercent).toBe(60);
    expect(tasks[1]?.source).toBe("browser");
    expect(() => parseUploadTasks(null)).toThrow("上传任务格式异常");
    expect(() => parseUploadTasks({ bad: "x" })).toThrow("上传任务格式异常");
  });

  it("classifies active and done tasks with legacy sorting", () => {
    const tasks = [
      baseTask({ id: "a", status: "running", startTime: 20 }),
      baseTask({ id: "b", status: "pending", startTime: 10 }),
      baseTask({ id: "c", status: "completed", startTime: 1, finishTime: 100 }),
      baseTask({ id: "d", status: "failed", startTime: 2, finishTime: 200 }),
      baseTask({ id: "e", status: "scanning", startTime: 5 }),
      baseTask({ id: "f", status: "cancelled", startTime: 3, finishTime: 50 }),
      baseTask({ id: "g", status: "unknown" }),
    ];
    const { active, done } = classifyUploadTasks(tasks);
    expect(active.map((t) => t.id)).toEqual(["e", "b", "a"]);
    expect(done.map((t) => t.id)).toEqual(["d", "c", "f"]);
  });

  it("parses upload status for files and folders and rejects missing status", () => {
    const file = parseUploadStatus({
      id: "up1",
      status: "running",
      percent: 40,
      uploadedBytes: 4,
      fileSize: 10,
      stageText: "校验中",
      isInstant: true,
    });
    expect(file.taskType).toBe("file");
    expect(file.percent).toBe(40);
    expect(file.isInstant).toBe(true);
    const folder = parseUploadStatus({
      id: "fup1",
      type: "folder",
      status: "running",
      overallPercent: 55,
      totalFiles: 4,
      finishedFiles: 2,
      finishedBytes: 20,
      totalBytes: 100,
      currentFile: "EP01.mkv",
      currentFilePercent: 30,
      stageText: "传输中",
    });
    expect(folder.taskType).toBe("folder");
    expect(folder.overallPercent).toBe(55);
    expect(folder.finishedFiles).toBe(2);
    expect(folder.currentFile).toBe("EP01.mkv");
    expect(() => parseUploadStatus({ id: "x" })).toThrow("上传状态格式异常");
  });

  it("parses upload start, browser folder init/finish and browser file results", () => {
    const multi = parseUploadStartResponse({
      status: "started",
      count: 2,
      uploadIds: ["u1", "u2"],
      warnings: ["NAS 文件不存在: /x"],
    });
    expect(multi.count).toBe(2);
    expect(multi.uploadIds).toEqual(["u1", "u2"]);
    expect(multi.warnings).toHaveLength(1);
    const single = parseUploadStartResponse({
      status: "started",
      uploadId: "u1",
    });
    expect(single.count).toBe(1);
    expect(single.uploadId).toBe("u1");
    expect(() => parseUploadStartResponse(null)).toThrow();

    const init = parseBrowserFolderInit({
      uploadId: "fup1",
      dirMap: { "": "root", sub: "dir1", bad: 5 },
      skipList: ["skip.txt", 1],
    });
    expect(init.uploadId).toBe("fup1");
    expect(init.dirMap).toEqual({ "": "root", sub: "dir1" });
    expect(init.skipList).toEqual(["skip.txt"]);
    expect(() => parseBrowserFolderInit({})).toThrow("未返回任务编号");

    expect(parseBrowserFolderFinish({ ok: true, status: "completed" })).toEqual(
      {
        ok: true,
        status: "completed",
      },
    );
    expect(
      parseBrowserFileUploadResult({
        ok: true,
        fileName: "a.txt",
        relPath: "sub/a.txt",
      }),
    ).toEqual({
      ok: true,
      cancelled: false,
      fileName: "a.txt",
      relPath: "sub/a.txt",
    });
    expect(
      isBrowserFileCancelledError(
        Object.assign(new Error("x"), { payload: { cancelled: true } }),
      ),
    ).toBe(true);
    expect(
      isBrowserFileCancelledError(new DOMException("aborted", "AbortError")),
    ).toBe(true);
    expect(isBrowserFileCancelledError(new Error("other"))).toBe(false);
  });
});

describe("browser folder collection", () => {
  it("extracts relative paths and directories while filtering ignored entries", () => {
    const data = collectBrowserFolder([
      fileWithPath("a.txt", 10, "root/sub/a.txt"),
      fileWithPath("b.txt", 20, "root/sub/deep/b.txt"),
      fileWithPath("c.txt", 5, "root/c.txt"),
      fileWithPath(".DS_Store", 1, "root/.DS_Store"),
      fileWithPath("x.jpg", 1, "root/@eaDir/x.jpg"),
      fileWithPath("._a", 1, "root/sub/._a"),
      fileWithPath("tmp", 1, "root/.upload_tmp_abc"),
    ]);
    expect(data).not.toBeNull();
    expect(data?.folderName).toBe("root");
    expect(data?.totalFiles).toBe(3);
    expect(data?.totalBytes).toBe(35);
    expect(data?.directories).toEqual(["sub", "sub/deep"]);
    expect(data?.files.map((f) => f.relPath)).toEqual([
      "sub/a.txt",
      "sub/deep/b.txt",
      "c.txt",
    ]);
    expect(data?.files[0]?.dir).toBe("sub");
    expect(data?.files[2]?.dir).toBe("");
    expect(
      collectBrowserFolder([
        fileWithPath(".DS_Store", 1, "root/.DS_Store"),
        fileWithPath("x", 1, "root/@eaDir/x"),
      ]),
    ).toBeNull();
  });

  it("dedupes browser files by name, size and lastModified", () => {
    const a = new File(["123"], "a.txt", { lastModified: 1 });
    const b = new File(["123"], "a.txt", { lastModified: 1 });
    const c = new File(["1234"], "a.txt", { lastModified: 1 });
    expect(dedupeBrowserFiles([a, b, c])).toHaveLength(2);
  });

  it("parses manual NAS paths and normalizes folder paths", () => {
    const files = parseManualNasPaths(
      "/vol1/a.mkv, /vol1/b b.mkv;\n/vol2/c.txt",
    );
    expect(files).toHaveLength(3);
    expect(files[1]).toEqual({
      path: "/vol1/b b.mkv",
      name: "b b.mkv",
      size: 0,
    });
    expect(nasFolderSelection("/vol1/MyProject///")).toEqual({
      path: "/vol1/MyProject",
      name: "MyProject",
    });
    expect(nasFolderSelection("   ")).toBeNull();
  });
});

describe("progress and batch helpers", () => {
  it("maps single browser upload progress and poll progress", () => {
    expect(singleBrowserProgress(50, 100)).toBe(25);
    expect(singleBrowserProgress(100, 100)).toBe(50);
    expect(singleBrowserProgress(0, 0)).toBe(0);
    expect(singleBrowserPollProgress(0)).toBe(50);
    expect(singleBrowserPollProgress(100)).toBe(99);
    expect(singleBrowserPollProgress(400)).toBe(99);
  });

  it("maps batch progress across sequential files", () => {
    expect(batchProgress(0, 2, 0)).toBe(0);
    expect(batchProgress(0, 2, 0.5)).toBe(25);
    expect(batchProgress(1, 2, 0)).toBe(50);
    expect(batchProgress(1, 2, 1)).toBe(100);
    expect(batchProgress(0, 0, 1)).toBe(0);
  });

  it("summarizes batch outcomes and warnings", () => {
    expect(
      uploadBatchSummary({ successCount: 2, failCount: 0, failures: [] }),
    ).toContain("全部 2 个文件已送达 NAS");
    expect(
      uploadBatchSummary({
        successCount: 1,
        failCount: 1,
        failures: [{ name: "b", message: "失败" }],
      }),
    ).toBe("⚠️ 传输完成: 成功 1 个，失败 1 个");
  });
});
