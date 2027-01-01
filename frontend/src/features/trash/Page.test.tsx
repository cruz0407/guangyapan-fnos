import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, screen, waitFor } from "@testing-library/react";
import TrashPage from "./Page";
import { json, mockFetch, renderWithClient } from "../files/test-helpers";

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

const TRASH_PAYLOAD = {
  list: [
    {
      fileId: "t1",
      fileName: "one.txt",
      resType: 1,
      fileSize: 12,
      utime: 100,
      leftTime: 172800,
    },
    {
      fileId: "t2",
      fileName: "<b>two</b>.mp4",
      resType: 1,
      fileSize: 2048,
      utime: 200,
      leftTime: 60,
    },
    {
      fileId: "t3",
      fileName: "Folder",
      resType: 2,
      fileSize: 0,
      utime: 300,
    },
  ],
  total: 3,
};

describe("TrashPage listing and selection", () => {
  it("renders counts, retention, escaped names, search filter and selection toolbar", async () => {
    mockFetch((record) => {
      if (record.path === "/api/trash?page=0&pageSize=200")
        return json(TRASH_PAYLOAD);
      return undefined;
    });
    renderWithClient(<TrashPage />);
    await waitFor(() => expect(screen.getByTitle("one.txt")).toBeTruthy());
    expect(screen.getByRole("heading", { name: "回收站" })).toBeTruthy();
    expect(screen.getByText("2 天")).toBeTruthy();
    expect(screen.getByText("1 天")).toBeTruthy();
    expect(screen.getAllByText("--").length).toBeGreaterThanOrEqual(2);
    expect(document.querySelector("b")).toBeNull();
    expect(screen.getByTitle("<b>two</b>.mp4")).toBeTruthy();

    const restoreBtn = screen.getByRole("button", { name: "还原选中项 0" });
    const deleteBtn = screen.getByRole("button", { name: "彻底删除 0" });
    expect((restoreBtn as HTMLButtonElement).disabled).toBe(true);
    expect((deleteBtn as HTMLButtonElement).disabled).toBe(true);

    fireEvent.change(screen.getByLabelText("搜索回收站文件"), {
      target: { value: "two" },
    });
    expect(screen.queryByTitle("one.txt")).toBeNull();
    expect(screen.getByTitle("<b>two</b>.mp4")).toBeTruthy();
    expect(screen.getByText("共 3 项 (总共 3 项)")).toBeTruthy();

    fireEvent.click(
      screen.getByRole("checkbox", { name: "全选当前回收站列表" }),
    );
    expect(screen.getByText("已选中 1 项")).toBeTruthy();
    expect(
      (
        screen.getByRole("button", {
          name: "还原选中项 1",
        }) as HTMLButtonElement
      ).disabled,
    ).toBe(false);

    fireEvent.change(screen.getByLabelText("搜索回收站文件"), {
      target: { value: "zzz" },
    });
    expect(screen.getByText(/未找到匹配「zzz」的项目/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "清除搜索" }));
    expect(screen.getByTitle("one.txt")).toBeTruthy();
  });

  it("shows load failure with retry and handles empty trash clear no-op", async () => {
    let attempts = 0;
    mockFetch((record) => {
      if (record.path === "/api/trash?page=0&pageSize=200") {
        attempts += 1;
        if (attempts === 1) return json({ error: "网络错误" }, 500);
        return json({ list: [], total: 0 });
      }
      return undefined;
    });
    renderWithClient(<TrashPage />);
    await waitFor(() =>
      expect(screen.getByText("加载回收站失败")).toBeTruthy(),
    );
    fireEvent.click(screen.getByRole("button", { name: "重试" }));
    await waitFor(() =>
      expect(screen.getByText("回收站空空如也")).toBeTruthy(),
    );
    fireEvent.click(screen.getByRole("button", { name: "清空回收站" }));
    expect(screen.getByText("回收站当前已为空，无需清空")).toBeTruthy();
    expect(screen.queryByRole("heading", { name: "清空回收站" })).toBeNull();
  });
});

describe("TrashPage tolerant payloads", () => {
  it("shows the normal empty state for missing, null or nested empty lists", async () => {
    for (const payload of [{}, { list: null }, { data: { list: [] } }]) {
      mockFetch((record) => {
        if (record.path === "/api/trash?page=0&pageSize=200")
          return json(payload);
        return undefined;
      });
      const view = renderWithClient(<TrashPage />);
      await waitFor(() =>
        expect(screen.getByText("回收站空空如也")).toBeTruthy(),
      );
      expect(screen.queryByText("回收站数据格式异常")).toBeNull();
      expect(screen.queryByText("加载回收站失败")).toBeNull();
      expect(screen.getByText("共 0 项 (总共 0 项)")).toBeTruthy();
      view.unmount();
      vi.unstubAllGlobals();
    }
  });

  it("keeps valid items from nested data.list and skips one malformed item", async () => {
    mockFetch((record) => {
      if (record.path === "/api/trash?page=0&pageSize=200")
        return json({
          data: {
            list: [
              { fileName: "no-id" },
              null,
              {
                id: "big-1985040382926712915",
                name: "keep.mp4",
                type: 1,
                size: "2048",
                utime: 100,
                leftTime: 172800,
              },
            ],
            total: "3",
          },
        });
      if (record.path === "/api/trash/restore")
        return json({ status: "success", result: {} });
      return undefined;
    });
    renderWithClient(<TrashPage />);
    await waitFor(() => expect(screen.getByTitle("keep.mp4")).toBeTruthy());
    expect(screen.getByText("2 天")).toBeTruthy();
    expect(screen.queryByText("回收站数据格式异常")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "还原 keep.mp4" }));
    await waitFor(() => expect(screen.queryByTitle("keep.mp4")).toBeNull());
    expect(screen.getByText("回收站空空如也")).toBeTruthy();
  });

  it("keeps HTTP 500 as a retryable load failure", async () => {
    mockFetch((record) => {
      if (record.path === "/api/trash?page=0&pageSize=200")
        return json({ error: "云端故障", list: [], total: 0 }, 500);
      return undefined;
    });
    renderWithClient(<TrashPage />);
    await waitFor(() =>
      expect(screen.getByText("加载回收站失败")).toBeTruthy(),
    );
    expect(screen.getByText("云端故障")).toBeTruthy();
    expect(screen.getByRole("button", { name: "重试" })).toBeTruthy();
    expect(screen.queryByText("回收站空空如也")).toBeNull();
    expect(screen.getByText("回收站加载失败")).toBeTruthy();
  });
});

describe("TrashPage optimistic mutations", () => {
  it("rolls back a failed restore/delete with exact selection and keeps untouched rows", async () => {
    let restoreCalls = 0;
    let deleteCalls = 0;
    mockFetch((record) => {
      if (record.path === "/api/trash?page=0&pageSize=200")
        return json(TRASH_PAYLOAD);
      if (record.path === "/api/trash/restore") {
        restoreCalls += 1;
        return json({ error: "云端拒绝" }, 500);
      }
      if (record.path === "/api/trash/delete") {
        deleteCalls += 1;
        if (deleteCalls === 1) return json({ error: "云端拒绝删除" }, 500);
        return json({ status: "success", result: {} });
      }
      return undefined;
    });
    renderWithClient(<TrashPage />);
    await waitFor(() => expect(screen.getByTitle("one.txt")).toBeTruthy());
    await waitFor(() =>
      expect(screen.getByTitle("<b>two</b>.mp4")).toBeTruthy(),
    );
    const survivor = screen.getByTitle("<b>two</b>.mp4").closest("tr");
    fireEvent.click(
      screen.getByRole("checkbox", { name: "选择 <b>two</b>.mp4" }),
    );
    expect(screen.getByText("已选中 1 项")).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: "还原 one.txt" }));
    await waitFor(() =>
      expect(screen.getAllByText(/还原失败：云端拒绝/).length).toBeGreaterThan(
        0,
      ),
    );
    expect(restoreCalls).toBe(1);
    expect(screen.getByTitle("one.txt")).toBeTruthy();
    expect(
      (
        screen.getByRole("checkbox", {
          name: "选择 <b>two</b>.mp4",
        }) as HTMLInputElement
      ).checked,
    ).toBe(true);
    expect(screen.getByTitle("<b>two</b>.mp4").closest("tr")).toBe(survivor);

    // single delete confirm cancel sends nothing
    fireEvent.click(screen.getByRole("button", { name: "彻底删除 one.txt" }));
    expect(screen.getByRole("heading", { name: "彻底删除" })).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "取消" }));
    expect(deleteCalls).toBe(0);

    // failed single delete restores the row
    fireEvent.click(screen.getByRole("button", { name: "彻底删除 one.txt" }));
    fireEvent.click(screen.getByRole("button", { name: "彻底删除" }));
    await waitFor(() =>
      expect(
        screen.getAllByText(/彻底删除失败：云端拒绝删除/).length,
      ).toBeGreaterThan(0),
    );
    expect(deleteCalls).toBe(1);
    expect(screen.getByTitle("one.txt")).toBeTruthy();

    // successful single delete removes only that row and keeps the surviving node
    fireEvent.click(screen.getByRole("button", { name: "彻底删除 one.txt" }));
    fireEvent.click(screen.getByRole("button", { name: "彻底删除" }));
    await waitFor(() => expect(screen.queryByTitle("one.txt")).toBeNull());
    expect(deleteCalls).toBe(2);
    expect(screen.getByTitle("<b>two</b>.mp4").closest("tr")).toBe(survivor);
  });

  it("confirms batch restore/delete and clear, rolls back clear failure, then clears to empty", async () => {
    let clearCalls = 0;
    mockFetch((record) => {
      if (record.path === "/api/trash?page=0&pageSize=200")
        return json(TRASH_PAYLOAD);
      if (record.path === "/api/trash/restore")
        return json({ status: "success", result: {} });
      if (record.path === "/api/trash/delete")
        return json({ status: "success", result: {} });
      if (record.path === "/api/trash/clear") {
        clearCalls += 1;
        if (clearCalls === 1) return json({ error: "云端拒绝清空" }, 500);
        return json({ status: "success", result: {} });
      }
      return undefined;
    });
    renderWithClient(<TrashPage />);
    await waitFor(() => expect(screen.getByTitle("one.txt")).toBeTruthy());
    fireEvent.click(
      screen.getByRole("checkbox", { name: "全选当前回收站列表" }),
    );
    expect(screen.getByText("已选中 3 项")).toBeTruthy();

    // batch restore cancel does nothing
    fireEvent.click(screen.getByRole("button", { name: "还原选中项 3" }));
    expect(screen.getByRole("heading", { name: "还原选中项" })).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "取消" }));

    // clear failure restores the whole list and selection
    fireEvent.click(screen.getByRole("button", { name: "清空回收站" }));
    expect(screen.getByRole("heading", { name: "清空回收站" })).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "确认清空" }));
    await waitFor(() =>
      expect(
        screen.getAllByText(/清空回收站失败：云端拒绝清空/).length,
      ).toBeGreaterThan(0),
    );
    expect(clearCalls).toBe(1);
    expect(screen.getByTitle("one.txt")).toBeTruthy();
    expect(screen.getByText("已选中 3 项")).toBeTruthy();

    // clear success empties the list
    fireEvent.click(screen.getByRole("button", { name: "清空回收站" }));
    fireEvent.click(screen.getByRole("button", { name: "确认清空" }));
    await waitFor(() =>
      expect(screen.getByText("回收站空空如也")).toBeTruthy(),
    );
    expect(clearCalls).toBe(2);
    expect(screen.queryByTitle("one.txt")).toBeNull();

    // refresh restores server list, batch restore success removes selected rows
    fireEvent.click(screen.getByRole("button", { name: "刷新" }));
    await waitFor(() => expect(screen.getByTitle("one.txt")).toBeTruthy());
    fireEvent.click(screen.getByRole("checkbox", { name: "选择 one.txt" }));
    fireEvent.click(screen.getByRole("button", { name: "还原选中项 1" }));
    fireEvent.click(screen.getByRole("button", { name: "确认还原" }));
    await waitFor(() => expect(screen.queryByTitle("one.txt")).toBeNull());
  });
});
