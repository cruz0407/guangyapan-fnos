import { describe, expect, it } from "vitest";
import {
  buildCreateBody,
  buildListRequest,
  buildRefBody,
  buildSaveBody,
  mergeShareItems,
  parseCreateResult,
  parseSaveReceipt,
  parseShareItems,
  parseTaskStatus,
  shareInfoText,
  validateShareIds,
} from "./model";

describe("share request builders", () => {
  it("builds create bodies with omitted optionals and validates ranges", () => {
    const ok = buildCreateBody(["a"], {
      title: "  My share  ",
      shareType: 0,
      code: "",
      validitySeconds: "60",
      guestDownload: true,
    });
    expect(ok.body).toEqual({
      remote_ids: ["a"],
      share_type: 0,
      download_type: 0,
      validity_seconds: 60,
      title: "My share",
    });
    const defaultBody = buildCreateBody(["a", "b"], {
      title: "",
      shareType: 1,
      code: "",
      validitySeconds: "0",
      guestDownload: false,
    });
    expect(defaultBody.body).toEqual({
      remote_ids: ["a", "b"],
      share_type: 1,
      download_type: 1,
      validity_seconds: 0,
    });
    expect("code" in (defaultBody.body ?? {})).toBe(false);
    expect(
      buildCreateBody(["a"], {
        title: "",
        shareType: 2,
        code: "-abc",
        validitySeconds: "0",
        guestDownload: false,
      }).error,
    ).toContain("4 位英文字母或数字");
    expect(
      buildCreateBody(["a"], {
        title: "",
        shareType: 0,
        code: "",
        validitySeconds: "1.5",
        guestDownload: false,
      }).error,
    ).toContain("有效期");
    expect(
      buildCreateBody(["a"], {
        title: "",
        shareType: 0,
        code: "",
        validitySeconds: "0",
        guestDownload: false,
      }).body,
    ).toBeTruthy();
    expect(validateShareIds([])).not.toBeNull();
    expect(validateShareIds(["a", "a"])).not.toBeNull();
    expect(
      validateShareIds(Array.from({ length: 101 }, (_, i) => `i${i}`)),
    ).not.toBeNull();
  });

  it("builds ref, list and save bodies without null fields", () => {
    expect(buildRefBody("  ", "").error).toBe("请粘贴光鸭分享链接。");
    const ref = buildRefBody(" https://www.guangyapan.com/s/x ", " abcd ");
    expect(ref.ref).toEqual({
      share_url: "https://www.guangyapan.com/s/x",
      code: "abcd",
    });
    const roots = buildListRequest(ref.ref!, "  ", 0);
    expect(roots.action).toBe("roots");
    expect(roots.body).toEqual({
      share_url: "https://www.guangyapan.com/s/x",
      code: "abcd",
    });
    const search = buildListRequest(ref.ref!, "  movie ", 2);
    expect(search.action).toBe("search");
    expect(search.body).toEqual({
      share_url: "https://www.guangyapan.com/s/x",
      code: "abcd",
      keyword: "movie",
      page: 2,
      page_size: 100,
    });
    expect(buildSaveBody(ref.ref!, ["a"], "").body).toEqual({
      share_url: "https://www.guangyapan.com/s/x",
      code: "abcd",
      remote_ids: ["a"],
      target_parent_id: "",
    });
    expect(buildSaveBody(ref.ref!, ["a"], "bad*").error).toBe("目标目录无效");
    expect(buildSaveBody(ref.ref!, [], "").error).not.toBeNull();
  });
});

describe("share response validation", () => {
  it("parses create results and formats share info", () => {
    expect(
      parseCreateResult({
        title: "file",
        shareUrl: "https://www.guangyapan.com/s/mock",
        code: "ab12",
      }),
    ).toEqual({
      title: "file",
      shareUrl: "https://www.guangyapan.com/s/mock",
      code: "ab12",
    });
    expect(shareInfoText({ title: "file", shareUrl: "https://x/s/1" })).toBe(
      "file\nhttps://x/s/1",
    );
    expect(
      shareInfoText({
        title: "file",
        shareUrl: "https://x/s/1",
        code: "ab12",
      }),
    ).toBe("file\nhttps://x/s/1\n提取码：ab12");
    expect(() => parseCreateResult({ title: "x" })).toThrow("分享响应格式异常");
  });

  it("maps share items, paging flags and receipt states strictly", () => {
    const page = parseShareItems({
      items: [
        { id: "a", name: "<img src=x>", type: "file", size: 12 },
        { id: "d", name: "Folder", type: "directory", size: 0 },
      ],
      page: 1,
      has_more: true,
    });
    expect(page).toEqual({
      items: [
        { id: "a", name: "<img src=x>", isDir: false, size: 12 },
        { id: "d", name: "Folder", isDir: true, size: 0 },
      ],
      page: 1,
      hasMore: true,
    });
    expect(
      mergeShareItems(page.items, [
        { id: "a", name: "dup", isDir: false, size: 1 },
        { id: "b", name: "new", isDir: false, size: 2 },
      ]).map((item) => item.id),
    ).toEqual(["a", "d", "b"]);
    expect(
      parseSaveReceipt({ task_id: "receipt", state: "SUBMITTED", count: 2 }),
    ).toEqual({ taskId: "receipt", state: "SUBMITTED", count: 2 });
    expect(() =>
      parseSaveReceipt({ task_id: "receipt", state: "RUNNING" }),
    ).toThrow("转存提交响应异常");
    expect(parseTaskStatus({ task_id: "t", state: "COMPLETED" })).toEqual({
      taskId: "t",
      state: "COMPLETED",
    });
    expect(() => parseTaskStatus({ task_id: "t", state: "BOGUS" })).toThrow(
      "转存状态响应异常",
    );
    expect(() => parseShareItems({ items: [{ id: "", name: "x" }] })).toThrow(
      "分享内容响应格式异常",
    );
  });
});
