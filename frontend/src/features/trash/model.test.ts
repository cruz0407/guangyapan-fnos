import { describe, expect, it } from "vitest";
import { filterTrash, leftDaysText, parseTrashList } from "./model";

describe("trash model", () => {
  it("decodes trash items and rejects malformed payloads", () => {
    const payload = parseTrashList({
      list: [
        {
          fileId: "t1",
          fileName: "<unsafe>.txt",
          resType: 1,
          fileSize: "12",
          utime: 100,
          leftTime: 172800,
        },
        { fileId: "t2", fileName: "dir", resType: 2 },
      ],
      total: 2,
    });
    expect(payload.total).toBe(2);
    expect(payload.list[0]).toMatchObject({
      fileId: "t1",
      fileName: "<unsafe>.txt",
      resType: 1,
      fileSize: 12,
      leftTime: 172800,
    });
    expect(payload.list[1]).toMatchObject({ leftTime: 0, resType: 2 });
    expect(() => parseTrashList({ list: "bad" })).toThrow("回收站数据格式异常");
    expect(() => parseTrashList({ list: [{ fileName: "no-id" }] })).toThrow(
      "回收站数据格式异常",
    );
  });

  it("filters names and formats remaining retention days", () => {
    const items = parseTrashList({
      list: [
        { fileId: "t1", fileName: "Movie.MP4", resType: 1 },
        { fileId: "t2", fileName: "notes.txt", resType: 1 },
      ],
    }).list;
    expect(filterTrash(items, "movie").map((item) => item.fileId)).toEqual([
      "t1",
    ]);
    expect(filterTrash(items, "  ").map((item) => item.fileId)).toEqual([
      "t1",
      "t2",
    ]);
    expect(leftDaysText(0)).toBe("--");
    expect(leftDaysText(172800)).toBe("2 天");
    expect(leftDaysText(60)).toBe("1 天");
    expect(leftDaysText(1)).toBe("1 天");
  });
});
