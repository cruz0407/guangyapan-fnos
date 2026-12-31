import { describe, expect, it } from "vitest";
import {
  conflictsWithTarget,
  formatOrganizeDetail,
  parseOrganizeResponse,
  pendingCopy,
  prepareRenameItems,
  type OrganizeFile,
} from "./model";

const files: OrganizeFile[] = [
  { fileId: "a", fileName: "one.mp4", resType: 1 },
  { fileId: "b", fileName: "dir", resType: 2 },
];

describe("organize model", () => {
  it("validates changed names and only submits changed items", () => {
    expect(prepareRenameItems(files, ["one.mp4", "dir"]).error).toBe(
      "请先修改名称",
    );
    expect(prepareRenameItems(files, ["new.mp4", "dir"]).items).toEqual([
      { fileId: "a", newName: "new.mp4" },
    ]);
    expect(prepareRenameItems(files, ["bad/name", "dir"]).error).toContain(
      "Windows 禁用字符",
    );
    expect(prepareRenameItems(files, ["CON", "dir"]).error).toContain("保留名");
  });

  it("parses per-item partial failures and detail metadata", () => {
    const parsed = parseOrganizeResponse({
      success: false,
      results: [
        {
          fileId: "b",
          state: "completed",
          fileInfo: {
            fileId: "b",
            fileName: "<unsafe>",
            resType: 2,
            fileName2: "hidden",
          },
          sizeInfo: { size: 12, subFileCount: 2 },
          videoResource: [
            {
              info: {
                resolution: { width: 1920, height: 1080 },
                duration: 12,
                videoCodec: "h264",
                url: "https://secret",
              },
            },
          ],
        },
        {
          fileId: "a",
          state: "failed",
          code: "REMOTE_TARGET_CONFLICT",
          error: "冲突",
        },
      ],
    });
    expect(parsed.success).toBe(false);
    expect(parsed.results[1]).toMatchObject({
      fileId: "a",
      state: "failed",
      code: "REMOTE_TARGET_CONFLICT",
      error: "冲突",
    });
    const detail = formatOrganizeDetail(parsed.results[0]!);
    expect(detail).toContainEqual({ label: "名称", value: "<unsafe>" });
    expect(detail).toContainEqual({
      label: "大小",
      value: "12.00 B（12 字节）",
    });
    expect(detail).toContainEqual({
      label: "分辨率",
      value: "1920 × 1080",
    });
    expect(detail.some((field) => field.label === "文件分类")).toBe(false);
    expect(detail.some((field) => field.value.includes("secret"))).toBe(false);
  });

  it("rejects malformed organize responses", () => {
    expect(() => parseOrganizeResponse({ results: [] })).toThrow(
      "整理响应格式异常",
    );
    expect(() =>
      parseOrganizeResponse({ results: [{ state: "bogus" }] }),
    ).toThrow("整理响应格式异常");
    expect(() => parseOrganizeResponse({ ok: true })).toThrow(
      "整理响应格式异常",
    );
  });

  it("checks copy self/descendant targets and pending states", () => {
    expect(
      conflictsWithTarget(["a"], {
        id: "dest",
        ancestors: ["dest", "a", ""],
      }),
    ).toBe(true);
    expect(
      conflictsWithTarget(["a"], { id: "dest", ancestors: ["dest", ""] }),
    ).toBe(false);
    expect(conflictsWithTarget(["a"], { id: "", ancestors: [] })).toBe(false);
    const pending = parseOrganizeResponse({
      success: true,
      results: [{ fileId: "a", state: "submitted", taskId: "job" }],
    }).results[0]!;
    expect(pendingCopy(pending)).toBe(true);
    expect(pendingCopy({ ...pending, state: "completed" })).toBe(false);
    expect(pendingCopy({ fileId: "a", state: "submitted" })).toBe(false);
  });
});
