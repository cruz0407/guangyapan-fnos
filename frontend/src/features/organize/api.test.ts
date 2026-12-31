import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup } from "@testing-library/react";
import { json, mockFetch } from "../files/test-helpers";
import {
  OrganizeUnconfirmedError,
  copyFiles,
  fetchCopyStatus,
  fetchFileDetails,
  renameFiles,
} from "./api";

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe("organize api adapter", () => {
  it("treats a top-level success:false partial result as a valid response", async () => {
    mockFetch((record) => {
      if (record.path === "/api/files/rename") {
        return json({
          success: false,
          results: [
            { fileId: "a", state: "completed", name: "new.mp4" },
            { fileId: "b", state: "failed", error: "目标冲突" },
          ],
        });
      }
      return undefined;
    });
    const result = await renameFiles([
      { fileId: "a", newName: "new.mp4" },
      { fileId: "b", newName: "dir2" },
    ]);
    expect(result).toEqual({
      ok: true,
      success: false,
      results: [
        { fileId: "a", state: "completed", name: "new.mp4" },
        { fileId: "b", state: "failed", error: "目标冲突" },
      ],
    });
  });

  it("returns a rejected message for 400/401/403 input or auth failures", async () => {
    mockFetch((record) => {
      if (record.path === "/api/files/copy")
        return json(
          { error: "参数无效：请提供 1–50 个不重复的文件 ID 和完整参数" },
          400,
        );
      if (record.path === "/api/files/detail")
        return json({ error: "请先登录光鸭网盘" }, 403);
      return undefined;
    });
    expect(await copyFiles(["a"], "dest")).toEqual({
      ok: false,
      error: "参数无效：请提供 1–50 个不重复的文件 ID 和完整参数",
    });
    expect(await fetchFileDetails(["a"])).toEqual({
      ok: false,
      error: "请先登录光鸭网盘",
    });
  });

  it("marks 5xx, malformed payloads and network failures as unconfirmed", async () => {
    mockFetch((record) => {
      if (record.path === "/api/files/copy")
        return json({ error: "云端临时故障" }, 500);
      if (record.path === "/api/files/detail")
        return json({ success: true, results: [] });
      return undefined;
    });
    await expect(copyFiles(["a"], "")).rejects.toBeInstanceOf(
      OrganizeUnconfirmedError,
    );
    await expect(fetchFileDetails(["a"])).rejects.toBeInstanceOf(
      OrganizeUnconfirmedError,
    );
    vi.stubGlobal(
      "fetch",
      vi.fn(async () => {
        throw new TypeError("network down");
      }),
    );
    await expect(fetchCopyStatus("job")).rejects.toBeInstanceOf(
      OrganizeUnconfirmedError,
    );
  });

  it("keeps unknown copy statuses as unconfirmed rows instead of failures", async () => {
    mockFetch((record) => {
      if (record.path === "/api/files/copy-status") {
        expect(record.body).toEqual({ taskId: "job" });
        return json({
          success: false,
          results: [
            {
              taskId: "job",
              state: "unknown",
              code: "RESULT_UNKNOWN",
              error: "状态未确认，云端可能仍在执行，请稍后查询",
            },
          ],
        });
      }
      return undefined;
    });
    const result = await fetchCopyStatus("job");
    expect(result.ok).toBe(true);
    if (result.ok) {
      expect(result.results[0]).toMatchObject({
        taskId: "job",
        state: "unknown",
        code: "RESULT_UNKNOWN",
      });
    }
  });
});
