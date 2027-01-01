import { afterEach, expect, it, vi } from "vitest";
import { api } from "../api/transport";
import { parseFileList, parseSearchPage } from "./files/model";
import { decodeTaskList } from "./cloud/model";
import { parseShareItems } from "./share/model";
import { decodeLogPage } from "./logs/model";
import { parseUploadTasks } from "./uploads/model";
import { decodeClientsList } from "./integrations/model";
import { parseDownloadsSnapshot } from "./transfers/model";
const id = "1985040382926712915";
const request = { keyword: "demo", page: 0, pageSize: 50 };
const row = {
  file_id: id,
  file_name: "demo",
  res_type: 2,
  parent_id: "p",
  file_size: "12",
};
for (const empty of [{}, { list: null }, { data: null }, { items: null }])
  it(`empty collections ${JSON.stringify(empty)}`, () => {
    expect(parseFileList(empty).list).toEqual([]);
    expect(parseSearchPage(empty, request).items).toEqual([]);
    expect(decodeTaskList(empty).tasks).toEqual([]);
    expect(parseShareItems(empty).items).toEqual([]);
  });
it("retains usable files and search pagination in wrapped mixed lists", () => {
  const payload = {
    data: { items: [null, {}, row], total: "4", has_more: true },
  };
  expect(parseFileList(payload)).toMatchObject({
    list: [{ fileId: id, fileSize: 12, resType: 2 }],
    total: 4,
  });
  expect(parseSearchPage(payload, request)).toMatchObject({
    items: [{ fileId: id }],
    total: 4,
    hasMore: true,
  });
  expect(
    parseFileList([
      { id: "ok", name: "test" },
      { id: Number(id), name: "rounded" },
    ]).list,
  ).toHaveLength(1);
});
it("keeps wrapped cloud tasks and counts", () => {
  expect(
    decodeTaskList({
      data: { tasks: [null, { task_id: id }], statusCounts: [2] },
    }),
  ).toMatchObject({ tasks: [{ taskId: id }], skipped: 1, statusCounts: [2] });
});
it("keeps valid shares without making invalid identifiers selectable", () => {
  expect(
    parseShareItems({ data: { list: [{}, null, { id, name: "demo" }] } }).items,
  ).toMatchObject([{ id }]);
});
it("keeps valid log rows and requires a trusted cursor", () => {
  expect(
    decodeLogPage({ max_id: 4, logs: [null, { id: 4, message: "test" }] }).logs,
  ).toEqual([{ id: 4, message: "test" }]);
  expect(() => decodeLogPage({ logs: [] })).toThrow();
});
it("skips invalid upload rows and accepts an explicit empty download map", () => {
  expect(
    parseUploadTasks({ bad: null, good: { fileName: "demo" } }),
  ).toMatchObject([{ id: "good" }]);
  expect(
    parseDownloadsSnapshot({
      downloadSpeed: "0",
      uploadSpeed: "0",
      etaText: "--",
      downloads: null,
    }).downloads,
  ).toEqual([]);
});
it("keeps valid authorization records when a sibling has an invalid id", () => {
  const client = {
    client_id: "ok",
    client_name: "demo",
    client_version: "1",
    source_ip: "127.0.0.1",
    approved_dir: "/safe",
  };
  expect(
    decodeClientsList({ clients: [null, { client_id: 42 }, client] }),
  ).toMatchObject([{ client_id: "ok" }]);
});
afterEach(() => {
  vi.unstubAllGlobals();
  vi.useRealTimers();
});
it("limits null JSON compatibility to successful collection reads", async () => {
  vi.stubGlobal("fetch", async () => Response.json(null));
  await expect(api("/api/files?parentId=p")).resolves.toEqual({});
  await expect(api("/api/user")).rejects.toThrow();
  await expect(api("/api/files", { method: "POST" })).rejects.toThrow();
});
for (const status of [200, 401, 500])
  it(`does not mask malformed HTTP ${status}`, async () => {
    vi.stubGlobal("fetch", async () => new Response("<html>", { status }));
    await expect(api("/api/files")).rejects.toThrow();
  });
it("bounds stalled page reads even when the host ignores abort", async () => {
  vi.useFakeTimers();
  let signal: AbortSignal | undefined;
  vi.stubGlobal("fetch", (_: URL, init: RequestInit) => {
    signal = init.signal!;
    return new Promise(() => {});
  });
  const result = api("/api/files").catch((error: Error) => error.message);
  await vi.advanceTimersByTimeAsync(31000);
  expect(signal?.aborted).toBe(true);
  expect(await result).toContain("超时");
});
