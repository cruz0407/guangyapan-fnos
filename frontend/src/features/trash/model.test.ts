import { describe, expect, it } from "vitest";
import { filterTrash, leftDaysText, parseTrashList } from "./model";

describe("trash model", () => {
  it("decodes trash items with legacy fields and aliases", () => {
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
        {
          ID: "1985040382926712915",
          NAME: "big.mp4",
          Type: "file",
          Size: "2048",
          Update_Time: "300",
          Left_Time: "86400",
        },
        { id: 7, name: "numeric-id.txt", size: 5, utime: 1 },
      ],
      total: 4,
    });
    expect(payload.total).toBe(4);
    expect(payload.list[0]).toMatchObject({
      fileId: "t1",
      fileName: "<unsafe>.txt",
      resType: 1,
      fileSize: 12,
      utime: 100,
      leftTime: 172800,
    });
    expect(payload.list[1]).toMatchObject({ leftTime: 0, resType: 2 });
    expect(payload.list[2]).toMatchObject({
      fileId: "1985040382926712915",
      fileName: "big.mp4",
      resType: 1,
      fileSize: 2048,
      utime: 300,
      leftTime: 86400,
    });
    expect(payload.list[3]).toMatchObject({
      fileId: "7",
      fileName: "numeric-id.txt",
      fileSize: 5,
      utime: 1,
    });
  });

  it("treats missing, null, nested or non-array lists as an empty trash", () => {
    for (const payload of [
      {},
      { list: null },
      { list: "bad" },
      { data: null },
      { data: {} },
      { list: [], total: 0 },
    ]) {
      expect(parseTrashList(payload)).toEqual({ list: [], total: 0 });
    }
    expect(parseTrashList({ list: null, total: "3" }).total).toBe(3);
    expect(parseTrashList({ list: [], total: -4 }).total).toBe(0);
  });

  it("accepts nested data.list responses and missing or string totals", () => {
    const nested = parseTrashList({
      data: {
        list: [{ id: "n1", name: "nested.txt", resType: 1 }],
        total: "2",
      },
    });
    expect(nested.list.map((item) => item.fileId)).toEqual(["n1"]);
    expect(nested.total).toBe(2);
    const dataArray = parseTrashList({
      data: [{ fileId: "a1", fileName: "array.txt" }],
    });
    expect(dataArray.list.map((item) => item.fileId)).toEqual(["a1"]);
    expect(dataArray.total).toBe(1);
    const noTotal = parseTrashList({
      list: [
        { fileId: "a", fileName: "a" },
        { fileId: "b", fileName: "b" },
      ],
    });
    expect(noTotal.total).toBe(2);
    expect(parseTrashList([])).toEqual({ list: [], total: 0 });
    expect(() => parseTrashList("bad")).toThrow("回收站数据格式异常");
    expect(() => parseTrashList(null)).toThrow("回收站数据格式异常");
  });

  it("skips malformed items without dropping valid rows", () => {
    const payload = parseTrashList({
      list: [
        { fileName: "no-id" },
        null,
        "junk",
        { id: "ok", name: "keep.txt", resType: 2 },
      ],
      total: 4,
    });
    expect(payload.list.map((item) => item.fileId)).toEqual(["ok"]);
    expect(payload.list[0]).toMatchObject({
      fileName: "keep.txt",
      resType: 2,
      leftTime: 0,
    });
    expect(payload.total).toBe(4);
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
