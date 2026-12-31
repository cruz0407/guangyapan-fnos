import { describe, expect, it } from "vitest";
import {
  clampPageSize,
  filterFiles,
  formatBytes,
  mergeSearchItems,
  pageWindow,
  paginate,
  parseCapacity,
  parseFileList,
  parseSearchPage,
  splitDisplayName,
  validateFileName,
  validateFolderName,
  type FileItem,
} from "./model";
import { normalizeTextPreview, deleteSucceeded } from "./api";

function file(extra: Partial<FileItem> = {}): FileItem {
  return {
    fileId: "f1",
    fileName: "a.mp4",
    resType: 1,
    fileSize: 1024,
    parentId: "",
    utime: 100,
    ctime: 100,
    ...extra,
  };
}

describe("file response decoding", () => {
  it("accepts the list payload and normalizes optional fields", () => {
    const page = parseFileList({
      list: [
        { fileId: "a", fileName: "a.mp4", resType: 1, fileSize: "10" },
        { fileId: 2, fileName: "dir", resType: 2 },
      ],
      total: 2,
    });
    expect(page.total).toBe(2);
    expect(page.list[0]).toMatchObject({
      fileId: "a",
      fileName: "a.mp4",
      resType: 1,
      fileSize: 10,
      parentId: "",
      utime: 0,
    });
    expect(page.list[1]?.fileId).toBe("2");
    expect(page.list[1]?.resType).toBe(2);
  });

  it("rejects malformed list payloads instead of rendering blanks", () => {
    expect(() => parseFileList({ list: "nope" })).toThrow("目录数据格式异常");
    expect(() => parseFileList({ list: [{ fileName: "no-id" }] })).toThrow(
      "目录数据格式异常",
    );
    expect(() =>
      parseFileList({ list: [{ fileId: "a", fileName: "" }] }),
    ).toThrow("目录数据格式异常");
  });

  it("maps search aliases, nullable total and has_more", () => {
    const page = parseSearchPage(
      {
        keyword: "movie",
        items: [
          {
            id: "s1",
            name: "Movie.mp4",
            type: "file",
            size: 2048,
            parent_id: "p1",
            fileId: "s1",
            fileName: "Movie.mp4",
            resType: 1,
            fileSize: 2048,
          },
          {
            id: "d1",
            name: "Movies",
            type: "directory",
            size: 0,
            parent_id: "",
          },
        ],
        page: 1,
        page_size: 50,
        total: null,
        has_more: true,
      },
      { keyword: "movie", page: 1, pageSize: 50 },
    );
    expect(page.total).toBeNull();
    expect(page.hasMore).toBe(true);
    expect(page.items[0]).toMatchObject({
      fileId: "s1",
      fileName: "Movie.mp4",
      resType: 1,
      fileSize: 2048,
      parentId: "p1",
    });
    expect(page.items[1]?.resType).toBe(2);
    expect(page.items[1]?.fileId).toBe("d1");
  });

  it("rejects malformed search pages", () => {
    expect(() =>
      parseSearchPage(
        { items: [{ name: "missing id" }] },
        {
          keyword: "x",
          page: 0,
          pageSize: 50,
        },
      ),
    ).toThrow("搜索数据格式异常");
    expect(() =>
      parseSearchPage(
        { items: [], total: "bad" },
        {
          keyword: "x",
          page: 0,
          pageSize: 50,
        },
      ),
    ).toThrow("搜索数据格式异常");
  });

  it("merges load-more pages without duplicating ids", () => {
    const merged = mergeSearchItems(
      [file({ fileId: "a" }), file({ fileId: "b" })],
      [file({ fileId: "b" }), file({ fileId: "c" })],
    );
    expect(merged.map((item) => item.fileId)).toEqual(["a", "b", "c"]);
  });
});

describe("file filtering, paging and presentation", () => {
  it("filters categories and sorts recent by newest timestamp", () => {
    const files = [
      file({ fileId: "v1", fileName: "a.MP4", utime: 10 }),
      file({ fileId: "v2", fileName: "b.mkv", utime: 30 }),
      file({ fileId: "i1", fileName: "c.png", utime: 20 }),
      file({ fileId: "d1", fileName: "folder.mp4", resType: 2, utime: 99 }),
    ];
    expect(filterFiles(files, "video").map((f) => f.fileId)).toEqual([
      "v1",
      "v2",
    ]);
    expect(filterFiles(files, "img").map((f) => f.fileId)).toEqual(["i1"]);
    expect(filterFiles(files, "recent").map((f) => f.fileId)).toEqual([
      "d1",
      "v2",
      "i1",
      "v1",
    ]);
    expect(filterFiles(files, "all", "B.M").map((f) => f.fileId)).toEqual([
      "v2",
    ]);
  });

  it("clamps page size and paginates with an all-items mode", () => {
    expect(clampPageSize("10")).toBe(10);
    expect(clampPageSize("0")).toBe(0);
    expect(clampPageSize("99999")).toBe(5000);
    expect(clampPageSize("oops")).toBe(20);
    expect(clampPageSize(-5)).toBe(20);
    const items = Array.from({ length: 25 }, (_, i) => i);
    const paged = paginate(items, 2, 10);
    expect(paged.page).toBe(2);
    expect(paged.pageCount).toBe(3);
    expect(paged.pageFiles).toEqual(items.slice(10, 20));
    expect(paged.startIdx).toBe(11);
    expect(paged.endIdx).toBe(20);
    const all = paginate(items, 9, 0);
    expect(all.page).toBe(1);
    expect(all.pageFiles).toHaveLength(25);
    expect(paginate(items, 99, 10).page).toBe(3);
    expect(pageWindow(6, 10)).toEqual([4, 5, 6, 7, 8]);
  });

  it("formats sizes, names and capacity without inventing values", () => {
    expect(formatBytes(0)).toBe("0 B");
    expect(formatBytes(1024)).toBe("1.00 KB");
    expect(formatBytes(null)).toBe("--");
    expect(splitDisplayName("movie.mp4", 1)).toEqual({
      stem: "movie",
      ext: ".mp4",
    });
    expect(splitDisplayName("folder.mp4", 2)).toEqual({
      stem: "folder.mp4",
      ext: "",
    });
    expect(
      parseCapacity({
        is_logged_in: true,
        assets: { usedSpaceSize: 100, totalSpaceSize: 400, vipStatus: 2 },
      }),
    ).toMatchObject({ loggedIn: true, used: 100, total: 400, vipStatus: 2 });
    expect(parseCapacity({ is_logged_in: false })).toMatchObject({
      loggedIn: false,
      used: null,
      total: null,
    });
    expect(
      parseCapacity({
        is_logged_in: true,
        rights: { space: { used: "10", total: "20" } },
      }),
    ).toMatchObject({ used: 10, total: 20 });
  });

  it("validates folder and Windows file names", () => {
    expect(validateFolderName("  ")).toBe("文件夹名称不能为空");
    expect(validateFolderName('a/b:c*d?"e<f>g|h\\i')).toContain("不能包含字符");
    expect(validateFolderName("valid-folder")).toBeNull();
    expect(validateFileName("valid.mp4")).toBeNull();
    expect(validateFileName("CON.txt")).not.toBeNull();
    expect(validateFileName("lpt1")).not.toBeNull();
    expect(validateFileName("a:b")).not.toBeNull();
    expect(validateFileName("trailing.")).not.toBeNull();
    expect(validateFileName("a".repeat(256))).not.toBeNull();
  });
});

describe("text preview and delete adapters", () => {
  it("normalizes single and batch text preview results", () => {
    const single = normalizeTextPreview(
      {
        artifact_id: "a",
        name: "a.txt",
        content: "<script>x</script>",
        content_trust: "untrusted",
        bytes: 4,
        sha256: "x",
      },
      false,
    );
    expect(single.items).toEqual([
      {
        ok: true,
        name: "a.txt",
        bytes: 4,
        content: "<script>x</script>",
      },
    ]);
    const batch = normalizeTextPreview(
      {
        items: [
          {
            state: "SUCCEEDED",
            content_trust: "untrusted",
            result: { name: "a.txt", bytes: 1, content: "a" },
          },
          { state: "FAILED", code: "NOT_A_TEXT_FILE", message: "二进制" },
        ],
      },
      true,
    );
    expect(batch.items).toEqual([
      { ok: true, name: "a.txt", bytes: 1, content: "a" },
      { ok: false, code: "NOT_A_TEXT_FILE", message: "二进制" },
    ]);
    expect(() =>
      normalizeTextPreview(
        { items: [{ state: "SUCCEEDED", result: {} }] },
        true,
      ),
    ).toThrow("文本预览响应格式异常");
  });

  it("treats only explicit success payloads as deleted", () => {
    expect(deleteSucceeded({ status: "success", msg: "删除成功" })).toBe(true);
    expect(deleteSucceeded({ code: 0 })).toBe(true);
    expect(deleteSucceeded({ status: "success", code: 159 })).toBe(false);
    expect(deleteSucceeded({ status: "failed" })).toBe(false);
    expect(deleteSucceeded({ success: false })).toBe(false);
  });
});
