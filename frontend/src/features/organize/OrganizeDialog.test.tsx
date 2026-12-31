import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, screen, waitFor } from "@testing-library/react";
import { OrganizeDialog } from "./OrganizeDialog";
import type { OrganizeFile } from "./model";
import { json, mockFetch, renderWithClient } from "../files/test-helpers";

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

const files: OrganizeFile[] = [
  { fileId: "a", fileName: "one.mp4", resType: 1 },
  { fileId: "b", fileName: "dir", resType: 2 },
];

describe("OrganizeDialog rename and detail", () => {
  it("submits only changed names after confirmation and renders partial failures safely", async () => {
    const records = mockFetch((record) => {
      if (record.path === "/api/files/rename") {
        return json({
          success: false,
          results: [
            { fileId: "a", state: "completed", name: "new.mp4" },
            { fileId: "b", state: "failed", error: "<unsafe>" },
          ],
        });
      }
      return undefined;
    }).records;
    const onClose = vi.fn();
    const onChanged = vi.fn();
    renderWithClient(
      <OrganizeDialog files={files} onClose={onClose} onChanged={onChanged} />,
    );
    const first = screen.getByLabelText("新名称：one.mp4") as HTMLInputElement;
    const second = screen.getByLabelText("新名称：dir") as HTMLInputElement;
    expect(first.value).toBe("one.mp4");
    fireEvent.change(first, { target: { value: "new.mp4" } });
    // no changes for second item
    expect(
      screen.getByText(
        "重命名只提交已修改的名称。复制和详情使用原文件，不保存名称修改。",
      ),
    ).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: "确认重命名" }));
    expect(screen.getByRole("heading", { name: "确认重命名" })).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "取消" }));
    expect(screen.getByText("已取消，未提交重命名。")).toBeTruthy();
    expect(records.filter((r) => r.path === "/api/files/rename")).toHaveLength(
      0,
    );

    fireEvent.click(screen.getByRole("button", { name: "确认重命名" }));
    fireEvent.click(screen.getByRole("button", { name: "确认重命名" }));
    await waitFor(() => expect(document.body.textContent).toContain("已完成"));
    expect(document.body.textContent).toContain("失败");
    expect(document.body.textContent).toContain("<unsafe>");
    expect(document.querySelector("unsafe")).toBeNull();
    const call = records.find((r) => r.path === "/api/files/rename");
    expect(call?.body).toEqual({
      items: [{ fileId: "a", newName: "new.mp4" }],
    });
    expect(onChanged).toHaveBeenCalledTimes(1);
    void second;
  });

  it("validates invalid names locally without sending a request", async () => {
    const records = mockFetch(() => undefined).records;
    renderWithClient(
      <OrganizeDialog files={files} onClose={vi.fn()} onChanged={vi.fn()} />,
    );
    fireEvent.change(screen.getByLabelText("新名称：one.mp4"), {
      target: { value: "bad/name" },
    });
    fireEvent.click(screen.getByRole("button", { name: "确认重命名" }));
    expect(screen.getByText(/Windows 禁用字符/)).toBeTruthy();
    expect(records).toHaveLength(0);
  });

  it("renders detail fields as text and stops a pending detail request", async () => {
    const records = mockFetch((record) => {
      if (record.path === "/api/files/detail") {
        return json({
          success: true,
          results: [
            {
              fileId: "b",
              state: "completed",
              fileInfo: {
                fileName: "<unsafe>",
                fileId: "b",
                resType: 2,
              },
              sizeInfo: { size: 12, subFileCount: 2 },
            },
          ],
        });
      }
      return undefined;
    }).records;
    const onChanged = vi.fn();
    const { unmount } = renderWithClient(
      <OrganizeDialog files={files} onClose={vi.fn()} onChanged={onChanged} />,
    );
    fireEvent.click(screen.getByRole("button", { name: "查看详情" }));
    await waitFor(() =>
      expect(document.body.textContent).toContain("<unsafe>"),
    );
    expect(document.body.textContent).toContain("12.00 B（12 字节）");
    expect(document.querySelector("unsafe")).toBeNull();
    expect(records.find((r) => r.path === "/api/files/detail")?.body).toEqual({
      fileIds: ["a", "b"],
    });
    expect(onChanged).not.toHaveBeenCalled();
    unmount();

    mockFetch((record) => {
      if (record.path === "/api/files/detail") {
        return new Promise<Response>((_, reject) => {
          record.signal?.addEventListener("abort", () => {
            reject(new DOMException("aborted", "AbortError"));
          });
        });
      }
      return undefined;
    });
    renderWithClient(
      <OrganizeDialog files={files} onClose={vi.fn()} onChanged={vi.fn()} />,
    );
    fireEvent.click(screen.getByRole("button", { name: "查看详情" }));
    await waitFor(() =>
      expect(screen.getByRole("button", { name: "停止等待" })).toBeTruthy(),
    );
    fireEvent.click(screen.getByRole("button", { name: "停止等待" }));
    await waitFor(() =>
      expect(screen.getByText("已停止读取详情。")).toBeTruthy(),
    );
  });
});

describe("OrganizeDialog copy tracking", () => {
  function copyHandler(statuses: string[]) {
    let statusIndex = 0;
    return mockFetch((record) => {
      if (record.path.startsWith("/api/files?parentId=")) {
        return json({
          list: [{ fileId: "dest", fileName: "Dest", resType: 2 }],
          total: 1,
        });
      }
      if (record.path === "/api/files/copy") {
        return json({
          success: true,
          results: [
            {
              fileId: "a",
              state: "submitted",
              taskId: "job",
              parentId: "dest",
            },
          ],
        });
      }
      if (record.path === "/api/files/copy-status") {
        const state = statuses[Math.min(statusIndex, statuses.length - 1)];
        statusIndex += 1;
        return json({
          success: true,
          results: [{ taskId: "job", state }],
        });
      }
      return undefined;
    }).records;
  }

  it("confirms copy target, stops local polling, resumes and never duplicates the write", async () => {
    const records = copyHandler(["running", "completed"]);
    const onChanged = vi.fn();
    renderWithClient(
      <OrganizeDialog
        files={[files[0]!]}
        onClose={vi.fn()}
        onChanged={onChanged}
      />,
    );
    fireEvent.click(screen.getByRole("button", { name: "复制到…" }));
    await waitFor(() =>
      expect(screen.getByRole("treeitem", { name: "Dest" })).toBeTruthy(),
    );
    fireEvent.click(screen.getByRole("treeitem", { name: "Dest" }));
    fireEvent.click(screen.getByRole("button", { name: "确定选择该目录" }));
    expect(screen.getByRole("heading", { name: "确认复制" })).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "取消" }));
    expect(screen.getByText("已取消，未提交复制。")).toBeTruthy();
    expect(records.filter((r) => r.path === "/api/files/copy")).toHaveLength(0);

    fireEvent.click(screen.getByRole("button", { name: "复制到…" }));
    await waitFor(() =>
      expect(screen.getByRole("treeitem", { name: "Dest" })).toBeTruthy(),
    );
    fireEvent.click(screen.getByRole("treeitem", { name: "Dest" }));
    fireEvent.click(screen.getByRole("button", { name: "确定选择该目录" }));
    fireEvent.click(screen.getByRole("button", { name: "确认复制" }));

    await waitFor(() => expect(document.body.textContent).toContain("复制中"), {
      timeout: 3000,
    });
    expect(records.find((r) => r.path === "/api/files/copy")?.body).toEqual({
      fileIds: ["a"],
      targetParentId: "dest",
    });
    expect(
      records.filter((r) => r.path === "/api/files/copy-status"),
    ).toHaveLength(1);

    fireEvent.click(screen.getByRole("button", { name: "停止查询" }));
    expect(
      screen.getByText(
        "已停止本地查询，云端复制不会取消。可继续查询或记录任务 ID 后关闭。",
      ),
    ).toBeTruthy();
    expect(screen.getByRole("button", { name: "继续查询" })).toBeTruthy();
    await new Promise((resolve) => setTimeout(resolve, 1200));
    expect(
      records.filter((r) => r.path === "/api/files/copy-status"),
    ).toHaveLength(1);

    fireEvent.click(screen.getByRole("button", { name: "继续查询" }));
    await waitFor(
      () =>
        expect(
          screen.getByText("复制查询结束，请核对各项结果及目标目录。"),
        ).toBeTruthy(),
      { timeout: 3000 },
    );
    expect(document.body.textContent).toContain("已完成");
    expect(records.filter((r) => r.path === "/api/files/copy")).toHaveLength(1);
    expect(
      records.filter((r) => r.path === "/api/files/copy-status"),
    ).toHaveLength(2);
    expect(onChanged).toHaveBeenCalled();
  });

  it("pauses on an unconfirmed status, keeps the error as text and allows resume", async () => {
    let statusCalls = 0;
    mockFetch((record) => {
      if (record.path.startsWith("/api/files?parentId=")) {
        return json({
          list: [{ fileId: "dest", fileName: "Dest", resType: 2 }],
          total: 1,
        });
      }
      if (record.path === "/api/files/copy") {
        return json({
          success: true,
          results: [{ fileId: "a", state: "submitted", taskId: "job" }],
        });
      }
      if (record.path === "/api/files/copy-status") {
        statusCalls += 1;
        return json({
          success: false,
          results: [
            {
              taskId: "job",
              state: "unknown",
              code: "RESULT_UNKNOWN",
              error: "<unsafe>",
            },
          ],
        });
      }
      return undefined;
    });
    renderWithClient(
      <OrganizeDialog
        files={[files[0]!]}
        onClose={vi.fn()}
        onChanged={vi.fn()}
      />,
    );
    fireEvent.click(screen.getByRole("button", { name: "复制到…" }));
    await waitFor(() =>
      expect(screen.getByRole("treeitem", { name: "Dest" })).toBeTruthy(),
    );
    fireEvent.click(screen.getByRole("treeitem", { name: "Dest" }));
    fireEvent.click(screen.getByRole("button", { name: "确定选择该目录" }));
    fireEvent.click(screen.getByRole("button", { name: "确认复制" }));
    await waitFor(
      () =>
        expect(
          screen.getByText(
            "仍有未确认任务，云端可能继续执行。可继续查询，请勿重复提交。",
          ),
        ).toBeTruthy(),
      { timeout: 3000 },
    );
    expect(document.body.textContent).toContain("<unsafe>");
    expect(document.querySelector("unsafe")).toBeNull();
    expect(screen.getByRole("button", { name: "继续查询" })).toBeTruthy();
    expect(statusCalls).toBe(1);
  });
});
