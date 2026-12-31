import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, screen, waitFor } from "@testing-library/react";
import { ShareDialog } from "./ShareDialog";
import { json, mockFetch, renderWithClient } from "../files/test-helpers";

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  Reflect.deleteProperty(navigator, "clipboard");
});

const MOCK_URL = "https://www.guangyapan.com/s/mock";

describe("ShareDialog create", () => {
  it("validates custom code, creates a share, copies safely and hides inputs", async () => {
    const records = mockFetch((record) => {
      if (record.path === "/api/share/create") {
        return json({ title: "My Share", shareUrl: MOCK_URL });
      }
      return undefined;
    }).records;
    const onClose = vi.fn();
    renderWithClient(
      <ShareDialog mode="create" selectedIds={["file-a"]} onClose={onClose} />,
    );
    expect(
      screen.getByRole("heading", { name: "创建分享（1 项）" }),
    ).toBeTruthy();
    fireEvent.change(screen.getByLabelText("分享标题"), {
      target: { value: "My Share" },
    });
    fireEvent.change(screen.getByLabelText("提取方式"), {
      target: { value: "2" },
    });
    fireEvent.change(screen.getByLabelText("自定义提取码"), {
      target: { value: "-" },
    });
    fireEvent.click(screen.getByRole("button", { name: "生成分享链接" }));
    expect(screen.getByText(/4 位英文字母或数字/)).toBeTruthy();
    expect(records).toHaveLength(0);

    fireEvent.change(screen.getByLabelText("提取方式"), {
      target: { value: "0" },
    });
    expect(screen.queryByLabelText("自定义提取码")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "生成分享链接" }));
    await waitFor(() => expect(screen.getByLabelText("分享信息")).toBeTruthy());
    expect(records.find((r) => r.path === "/api/share/create")?.body).toEqual({
      remote_ids: ["file-a"],
      share_type: 0,
      download_type: 1,
      validity_seconds: 0,
      title: "My Share",
    });
    expect(
      (screen.getByLabelText("分享信息") as HTMLTextAreaElement).value,
    ).toBe(`My Share\n${MOCK_URL}`);
    expect(screen.queryByLabelText("分享标题")).toBeNull();

    const writeText = vi.fn().mockRejectedValue(new Error("blocked"));
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText },
    });
    fireEvent.click(screen.getByRole("button", { name: "复制分享信息" }));
    await waitFor(() =>
      expect(screen.getByText("已选中，请手动复制。")).toBeTruthy(),
    );
    expect(writeText).toHaveBeenCalled();
    writeText.mockResolvedValue(undefined);
    fireEvent.click(screen.getByRole("button", { name: "复制分享信息" }));
    await waitFor(() =>
      expect(screen.getByText("已复制分享信息。")).toBeTruthy(),
    );
    fireEvent.click(screen.getAllByRole("button", { name: "关闭" }).pop()!);
    expect(onClose).toHaveBeenCalled();
  });

  it("rejects invalid selected id counts before rendering the form", () => {
    renderWithClient(
      <ShareDialog mode="create" selectedIds={[]} onClose={vi.fn()} />,
    );
    expect(screen.getByRole("alert").textContent).toContain(
      "请选择 1 至 100 个文件或文件夹",
    );
    expect(screen.queryByLabelText("分享标题")).toBeNull();
  });
});

describe("ShareDialog receive listing", () => {
  it("loads roots/search pages, escapes names, dedupes, resets on input change and picks destination", async () => {
    const records = mockFetch((record) => {
      if (record.path === "/api/share/roots") {
        return json({
          items: [
            {
              id: "item0",
              name: "<img src=x onerror=alert(1)>",
              type: "file",
              size: 1,
            },
          ],
          page: 0,
          has_more: false,
        });
      }
      if (record.path === "/api/share/search") {
        const body = record.body as { page: number };
        if (body.page === 0) {
          return json({
            items: [
              { id: "item0", name: "item0.mp4", type: "file", size: 1 },
              { id: "item1", name: "item1.mp4", type: "file", size: 2 },
            ],
            page: 0,
            has_more: true,
          });
        }
        return json({
          items: [
            { id: "item0", name: "item0.mp4", type: "file", size: 1 },
            { id: "item1", name: "item1.mp4", type: "file", size: 2 },
            { id: "item2", name: "item2.mp4", type: "file", size: 3 },
          ],
          page: 1,
          has_more: false,
        });
      }
      if (record.path.startsWith("/api/files?parentId=")) {
        return json({
          list: [{ fileId: "folder-1", fileName: "Folder", resType: 2 }],
          total: 1,
        });
      }
      return undefined;
    }).records;
    renderWithClient(<ShareDialog mode="receive" onClose={vi.fn()} />);
    fireEvent.change(screen.getByLabelText("光鸭分享链接"), {
      target: { value: ` ${MOCK_URL} ` },
    });
    fireEvent.click(screen.getByRole("button", { name: "查看 / 搜索" }));
    await waitFor(() =>
      expect(
        screen.getByText(/已显示 1 项，请勾选要转存的内容。/),
      ).toBeTruthy(),
    );
    expect(records.find((r) => r.path === "/api/share/roots")?.body).toEqual({
      share_url: MOCK_URL,
    });
    expect(screen.getByLabelText("<img src=x onerror=alert(1)>")).toBeTruthy();
    expect(document.querySelector("dialog img")).toBeNull();

    // keyword change resets rows and selection
    fireEvent.change(screen.getByLabelText("分享内搜索"), {
      target: { value: "query" },
    });
    expect(screen.queryByLabelText("<img src=x onerror=alert(1)>")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "查看 / 搜索" }));
    await waitFor(() =>
      expect(screen.getByLabelText("item0.mp4")).toBeTruthy(),
    );
    expect(
      records.filter((r) => r.path === "/api/share/search")[0]?.body,
    ).toEqual({
      share_url: MOCK_URL,
      keyword: "query",
      page: 0,
      page_size: 100,
    });
    fireEvent.click(screen.getByLabelText("item0.mp4"));
    expect(
      screen.getByRole("button", { name: "转存所选（1/100）" }),
    ).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "加载更多" }));
    await waitFor(() =>
      expect(screen.getByLabelText("item2.mp4")).toBeTruthy(),
    );
    expect(
      (screen.getByLabelText("item0.mp4") as HTMLInputElement).checked,
    ).toBe(true);
    expect(
      records.filter((r) => r.path === "/api/share/search")[1]?.body,
    ).toEqual({
      share_url: MOCK_URL,
      keyword: "query",
      page: 1,
      page_size: 100,
    });
    expect(screen.queryByRole("button", { name: "加载更多" })).toBeNull();

    // changing the code resets the loaded list and selection
    fireEvent.change(screen.getByLabelText("提取码（可选）"), {
      target: { value: "abcd" },
    });
    expect(screen.queryByLabelText("item0.mp4")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "查看 / 搜索" }));
    await waitFor(() =>
      expect(screen.getByLabelText("item0.mp4")).toBeTruthy(),
    );
    expect(
      records.filter((r) => r.path === "/api/share/search")[2]?.body,
    ).toEqual({
      share_url: MOCK_URL,
      code: "abcd",
      keyword: "query",
      page: 0,
      page_size: 100,
    });

    // destination picker updates the save target
    fireEvent.click(screen.getByRole("button", { name: /转存到：全部文件/ }));
    await waitFor(() =>
      expect(screen.getByRole("treeitem", { name: "Folder" })).toBeTruthy(),
    );
    fireEvent.click(screen.getByRole("treeitem", { name: "Folder" }));
    fireEvent.click(screen.getByRole("button", { name: "确定选择该目录" }));
    expect(
      screen.getByRole("button", { name: "转存到：全部文件/Folder（更改）" }),
    ).toBeTruthy();
  });

  it("caps selection at 100 items", async () => {
    mockFetch((record) => {
      if (record.path === "/api/share/search") {
        return json({
          items: Array.from({ length: 101 }, (_, index) => ({
            id: `i${index}`,
            name: `file${index}.mp4`,
            type: "file",
            size: 1,
          })),
          page: 0,
          has_more: false,
        });
      }
      return undefined;
    });
    renderWithClient(<ShareDialog mode="receive" onClose={vi.fn()} />);
    fireEvent.change(screen.getByLabelText("光鸭分享链接"), {
      target: { value: MOCK_URL },
    });
    fireEvent.change(screen.getByLabelText("分享内搜索"), {
      target: { value: "many" },
    });
    fireEvent.click(screen.getByRole("button", { name: "查看 / 搜索" }));
    await waitFor(() =>
      expect(screen.getByLabelText("file100.mp4")).toBeTruthy(),
    );
    fireEvent.click(screen.getByRole("button", { name: "全选 / 取消全选" }));
    expect(
      screen.getByRole("button", { name: "转存所选（100/100）" }),
    ).toBeTruthy();
    expect(screen.getByText("已选择前 100 项，请确认勾选范围。")).toBeTruthy();
    fireEvent.click(screen.getByLabelText("file100.mp4"));
    expect(
      (screen.getByLabelText("file100.mp4") as HTMLInputElement).checked,
    ).toBe(false);
    expect(screen.getByText("一次最多转存 100 项。")).toBeTruthy();
  });
});

describe("ShareDialog restore save and status", () => {
  function receiveSaveHandler(statusResponses: Response[]) {
    let saveResolve: (() => void) | null = null;
    let statusIndex = 0;
    const records = mockFetch((record) => {
      if (record.path === "/api/share/roots") {
        return json({
          items: [{ id: "item0", name: "item0.mp4", type: "file", size: 1 }],
          page: 0,
          has_more: false,
        });
      }
      if (record.path.startsWith("/api/files?parentId=")) {
        return json({
          list: [{ fileId: "dest", fileName: "Dest", resType: 2 }],
          total: 1,
        });
      }
      if (record.path === "/api/share/save") {
        return new Promise<Response>((resolve) => {
          saveResolve = () =>
            resolve(json({ task_id: "receipt", state: "SUBMITTED", count: 1 }));
        });
      }
      if (record.path === "/api/share/status") {
        const response =
          statusResponses[Math.min(statusIndex, statusResponses.length - 1)];
        statusIndex += 1;
        return response;
      }
      return undefined;
    }).records;
    return {
      records,
      resolveSave: () => saveResolve?.(),
    };
  }

  it("prevents duplicate saves, retries status manually and reports completion", async () => {
    const handler = receiveSaveHandler([
      json(
        {
          code: "REMOTE_TASK_STATUS_UNAVAILABLE",
          error: "暂时无法确认转存结果，请继续查询原任务",
          retryable: true,
        },
        502,
      ),
      json({ task_id: "receipt", state: "COMPLETED" }),
    ]);
    const onSaved = vi.fn();
    renderWithClient(
      <ShareDialog
        mode="receive"
        defaultTarget={{ id: "", path: "全部文件" }}
        onClose={vi.fn()}
        onSaved={onSaved}
      />,
    );
    fireEvent.change(screen.getByLabelText("光鸭分享链接"), {
      target: { value: MOCK_URL },
    });
    fireEvent.click(screen.getByRole("button", { name: "查看 / 搜索" }));
    await waitFor(() =>
      expect(screen.getByLabelText("item0.mp4")).toBeTruthy(),
    );
    fireEvent.click(screen.getByLabelText("item0.mp4"));

    fireEvent.click(screen.getByRole("button", { name: /转存到：全部文件/ }));
    await waitFor(() =>
      expect(screen.getByRole("treeitem", { name: "Dest" })).toBeTruthy(),
    );
    fireEvent.click(screen.getByRole("treeitem", { name: "Dest" }));
    fireEvent.click(screen.getByRole("button", { name: "确定选择该目录" }));

    const saveButton = screen.getByRole("button", {
      name: "转存所选（1/100）",
    });
    fireEvent.click(saveButton);
    fireEvent.click(saveButton);
    await waitFor(() =>
      expect(
        handler.records.filter((r) => r.path === "/api/share/save"),
      ).toHaveLength(1),
    );
    expect(
      handler.records.find((r) => r.path === "/api/share/save")?.body,
    ).toEqual({
      share_url: MOCK_URL,
      remote_ids: ["item0"],
      target_parent_id: "dest",
    });
    handler.resolveSave();
    await waitFor(() =>
      expect(
        screen.getByText("云端正在转存（任务 receipt）。关闭仅停止本地查询。"),
      ).toBeTruthy(),
    );
    expect(
      (
        screen
          .getByLabelText("item0.mp4")
          .closest("fieldset") as HTMLFieldSetElement
      ).disabled,
    ).toBe(true);

    await waitFor(
      () =>
        expect(document.body.textContent).toContain(
          "暂时无法确认转存结果，请继续查询原任务（任务 receipt，请勿重复转存）",
        ),
      { timeout: 3000 },
    );
    expect(screen.getByRole("button", { name: "继续查询原任务" })).toBeTruthy();
    expect(
      (
        screen
          .getByLabelText("item0.mp4")
          .closest("fieldset") as HTMLFieldSetElement
      ).disabled,
    ).toBe(true);

    fireEvent.click(screen.getByRole("button", { name: "继续查询原任务" }));
    await waitFor(
      () =>
        expect(
          screen.getByText("转存完成，已保存到：全部文件/Dest"),
        ).toBeTruthy(),
      { timeout: 3000 },
    );
    expect(onSaved).toHaveBeenCalledWith("dest");
    expect(
      handler.records.filter((r) => r.path === "/api/share/save"),
    ).toHaveLength(1);
    expect(
      handler.records.filter((r) => r.path === "/api/share/status"),
    ).toHaveLength(2);
  });

  it("locks inputs and does not allow resubmission after an unconfirmed write", async () => {
    const records = mockFetch((record) => {
      if (record.path === "/api/share/roots") {
        return json({
          items: [{ id: "item0", name: "item0.mp4", type: "file", size: 1 }],
          page: 0,
          has_more: false,
        });
      }
      if (record.path === "/api/share/save") {
        return json(
          {
            code: "REMOTE_RESULT_UNKNOWN",
            error: "提交结果未确认，云端可能已执行，请先核对，勿重复提交",
            retryable: false,
          },
          502,
        );
      }
      return undefined;
    }).records;
    renderWithClient(<ShareDialog mode="receive" onClose={vi.fn()} />);
    fireEvent.change(screen.getByLabelText("光鸭分享链接"), {
      target: { value: MOCK_URL },
    });
    fireEvent.click(screen.getByRole("button", { name: "查看 / 搜索" }));
    await waitFor(() =>
      expect(screen.getByLabelText("item0.mp4")).toBeTruthy(),
    );
    fireEvent.click(screen.getByLabelText("item0.mp4"));
    fireEvent.click(screen.getByRole("button", { name: "转存所选（1/100）" }));
    await waitFor(() =>
      expect(document.body.textContent).toContain(
        "提交结果未确认，云端可能已执行，请先核对，勿重复提交",
      ),
    );
    expect(records.filter((r) => r.path === "/api/share/save")).toHaveLength(1);
    expect(
      (
        screen
          .getByLabelText("item0.mp4")
          .closest("fieldset") as HTMLFieldSetElement
      ).disabled,
    ).toBe(true);
    expect(screen.queryByRole("button", { name: "继续查询原任务" })).toBeNull();
  });

  it("aborts late list replies, stops local waiting on close and never saves twice", async () => {
    const pending: { resolve?: (response: Response) => void } = {};
    mockFetch((record) => {
      if (record.path === "/api/share/roots") {
        return new Promise<Response>((resolve) => {
          pending.resolve = resolve;
        });
      }
      return undefined;
    });
    const onClose = vi.fn();
    const { unmount } = renderWithClient(
      <ShareDialog mode="receive" onClose={onClose} />,
    );
    fireEvent.change(screen.getByLabelText("光鸭分享链接"), {
      target: { value: MOCK_URL },
    });
    fireEvent.click(screen.getByRole("button", { name: "查看 / 搜索" }));
    await waitFor(() => expect(pending.resolve).toBeTruthy());
    const radio = screen.getByLabelText("光鸭分享链接") as HTMLInputElement;
    fireEvent.click(screen.getAllByRole("button", { name: "关闭" }).pop()!);
    expect(onClose).toHaveBeenCalled();
    expect(radio.disabled).toBe(false);
    pending.resolve?.(
      json({
        items: [{ id: "late", name: "late.mp4", type: "file", size: 1 }],
        page: 0,
        has_more: false,
      }),
    );
    await new Promise((resolve) => setTimeout(resolve, 20));
    unmount();

    // Close while a save write is in flight shows a conservative notice and aborts.
    let saveSignal: AbortSignal | null | undefined;
    mockFetch((record) => {
      if (record.path === "/api/share/roots") {
        return json({
          items: [{ id: "item0", name: "item0.mp4", type: "file", size: 1 }],
          page: 0,
          has_more: false,
        });
      }
      if (record.path === "/api/share/save") {
        saveSignal = record.signal;
        return new Promise<Response>(() => {});
      }
      return undefined;
    });
    const onClose2 = vi.fn();
    renderWithClient(<ShareDialog mode="receive" onClose={onClose2} />);
    fireEvent.change(screen.getByLabelText("光鸭分享链接"), {
      target: { value: MOCK_URL },
    });
    fireEvent.click(screen.getByRole("button", { name: "查看 / 搜索" }));
    await waitFor(() =>
      expect(screen.getByLabelText("item0.mp4")).toBeTruthy(),
    );
    fireEvent.click(screen.getByLabelText("item0.mp4"));
    fireEvent.click(screen.getByRole("button", { name: "转存所选（1/100）" }));
    await waitFor(() => expect(saveSignal).toBeTruthy());
    fireEvent.click(screen.getAllByRole("button", { name: "关闭" }).pop()!);
    expect(onClose2).toHaveBeenCalled();
    expect(saveSignal?.aborted).toBe(true);
    expect(document.body.textContent).toContain(
      "已停止本地等待，云端可能继续执行。请先核对结果，勿重复提交。",
    );
  });
});
