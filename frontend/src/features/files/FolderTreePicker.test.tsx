import { afterEach, describe, expect, it, vi } from "vitest";
import {
  cleanup,
  fireEvent,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { FolderTreePicker } from "./FolderTreePicker";
import { json, mockFetch, renderWithClient } from "./test-helpers";

afterEach(() => {
  cleanup();
});

const created: {
  fileId: string;
  fileName: string;
  resType: number;
  parentId: string;
}[] = [];

function treeHandler(record: { path: string; method: string; body: unknown }) {
  if (record.path.startsWith("/api/files?parentId=")) {
    const parent = new URL(record.path, "http://localhost").searchParams.get(
      "parentId",
    );
    if (parent === "")
      return json({
        list: [
          { fileId: "safe", fileName: "保险箱", resType: 2 },
          { fileId: "d1", fileName: "Movies", resType: 2 },
          { fileId: "f1", fileName: "a.mp4", resType: 1 },
          ...created.filter((item) => item.parentId === ""),
        ],
        total: 3 + created.length,
      });
    if (parent === "d1")
      return json({
        list: [{ fileId: "d2", fileName: "Season1", resType: 2 }],
        total: 1,
      });
    return json({ list: [], total: 0 });
  }
  if (record.path === "/api/create-folder") {
    const body = record.body as { name: string; parentId: string };
    created.push({
      fileId: `new-${body.name}`,
      fileName: body.name,
      resType: 2,
      parentId: body.parentId,
    });
    return json({
      msg: "success",
      code: 0,
      data: { fileId: `new-${body.name}` },
    });
  }
  return undefined;
}

describe("FolderTreePicker", () => {
  it("renders folders only, expands with keyboard, computes paths and returns ancestors", async () => {
    mockFetch(treeHandler);
    const onSelect = vi.fn();
    renderWithClient(
      <FolderTreePicker onSelect={onSelect} onClose={vi.fn()} />,
    );
    await waitFor(() =>
      expect(screen.getByRole("treeitem", { name: "Movies" })).toBeTruthy(),
    );
    expect(screen.queryByRole("treeitem", { name: "保险箱" })).toBeNull();
    expect(screen.queryByRole("treeitem", { name: "a.mp4" })).toBeNull();

    const movies = screen.getByRole("treeitem", { name: "Movies" });
    fireEvent.keyDown(movies, { key: "ArrowRight" });
    await waitFor(() =>
      expect(screen.getByRole("treeitem", { name: "Season1" })).toBeTruthy(),
    );
    fireEvent.click(screen.getByRole("treeitem", { name: "Season1" }));
    expect(screen.getByText("当前选择：")).toBeTruthy();
    expect(screen.getByText("全部文件/Movies/Season1")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "确定" }));
    expect(onSelect).toHaveBeenCalledWith({
      id: "d2",
      path: "全部文件/Movies/Season1",
      ancestors: ["d2", "d1"],
    });
  });

  it("supports keyboard selection and left-arrow parent navigation", async () => {
    mockFetch(treeHandler);
    const onSelect = vi.fn();
    renderWithClient(
      <FolderTreePicker onSelect={onSelect} onClose={vi.fn()} />,
    );
    await waitFor(() =>
      expect(screen.getByRole("treeitem", { name: "Movies" })).toBeTruthy(),
    );
    const movies = screen.getByRole("treeitem", { name: "Movies" });
    fireEvent.keyDown(movies, { key: "Enter" });
    expect(movies.getAttribute("aria-selected")).toBe("true");
    await waitFor(() =>
      expect(screen.getByRole("treeitem", { name: "Season1" })).toBeTruthy(),
    );
    const season = screen.getByRole("treeitem", { name: "Season1" });
    fireEvent.keyDown(season, { key: "ArrowLeft" });
    expect(movies.getAttribute("aria-selected")).toBe("true");
  });

  it("validates folder creation and selects the created folder", async () => {
    mockFetch(treeHandler);
    renderWithClient(<FolderTreePicker onSelect={vi.fn()} onClose={vi.fn()} />);
    await waitFor(() =>
      expect(screen.getByRole("treeitem", { name: "Movies" })).toBeTruthy(),
    );
    fireEvent.click(screen.getByRole("button", { name: "新建文件夹" }));
    const createDialog = await screen.findByRole("dialog", {
      name: "新建网盘文件夹",
    });
    fireEvent.click(within(createDialog).getByRole("button", { name: "确定" }));
    expect(screen.getByText("文件夹名称不能为空")).toBeTruthy();
    fireEvent.change(screen.getByLabelText("文件夹名称"), {
      target: { value: "Anime" },
    });
    fireEvent.click(within(createDialog).getByRole("button", { name: "确定" }));
    await waitFor(() =>
      expect(screen.getByRole("treeitem", { name: "Anime" })).toBeTruthy(),
    );
    expect(screen.getByText("全部文件/Anime")).toBeTruthy();
  });

  it("cancels without selecting and calls onClose", async () => {
    mockFetch(treeHandler);
    const onSelect = vi.fn();
    const onClose = vi.fn();
    renderWithClient(
      <FolderTreePicker onSelect={onSelect} onClose={onClose} />,
    );
    await waitFor(() =>
      expect(screen.getByRole("treeitem", { name: "Movies" })).toBeTruthy(),
    );
    fireEvent.click(screen.getByRole("button", { name: "取消" }));
    expect(onClose).toHaveBeenCalled();
    expect(onSelect).not.toHaveBeenCalled();
  });
});
