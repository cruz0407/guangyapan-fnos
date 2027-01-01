import { expect, type Locator, type Page } from "@playwright/test";

export function canonical(text: string) {
  return text
    .replace(/\p{Extended_Pictographic}|\uFE0F/gu, "")
    .replace(/\s+/g, " ")
    .replaceAll("网盘文件", "全部文件")
    .trim();
}

export async function settle(page: Page) {
  await page.waitForLoadState("load");
  await page.evaluate(async () => {
    await document.fonts.ready;
    await new Promise((resolve) =>
      requestAnimationFrame(() => requestAnimationFrame(resolve)),
    );
    await Promise.allSettled(
      document
        .getAnimations()
        .filter((a) => a.effect?.getComputedTiming().iterations !== Infinity)
        .map((a) => a.finished),
    );
  });
}

// Count rendered nodes, not unique names. Do not trust hidden/aria-hidden if
// the stylesheet actually rendered the control (e.g. login panels).
export async function snapshot(root: Locator) {
  const data = await root.evaluate((scope) => {
    const visible = (el: Element) =>
      el.checkVisibility({ checkOpacity: true, checkVisibilityCSS: true }) &&
      el.getBoundingClientRect().width > 0 &&
      el.getBoundingClientRect().height > 0;
    const clipped: string[] = [];
    const containers =
      "#fileTableContainer,#fileGridContainer,.table-container,.file-toolbar,.toolbar-left,.toolbar-right,.modal,.modal-body,.modal-footer,.modal-header,.transfer-toolbar,.trash-toolbar";
    for (const el of [scope, ...scope.querySelectorAll(containers)]) {
      if (!visible(el)) continue;
      const box = el.getBoundingClientRect();
      if (
        el.scrollWidth > el.clientWidth ||
        box.left < -0.5 ||
        box.right > innerWidth + 0.5
      )
        clipped.push(
          `${el.id || el.className}: ${el.scrollWidth}/${el.clientWidth} [${box.left},${box.right}]`,
        );
    }
    const controls = [];
    for (const el of scope.querySelectorAll<HTMLElement>(
      "button,[role=button],a,[role=tab],input,select,textarea,[role=treeitem],.cloud-tree-node,#uploadNasEmptyCard,#folderUploadNasEmptyCard,#nasFilePickerList .fs-folder-left[onclick],#folderPickerList .fs-folder-left[onclick]",
    )) {
      if (!visible(el)) continue;
      const rect = el.getBoundingClientRect();
      const area = el.closest(
        "#nav-rail,#top-header,.file-toolbar,.cat-bar,#fileTableContainer,#filePaginationBar",
      );
      const region =
        area && scope.contains(area)
          ? area.id || area.classList.item(0) || ""
          : "";
      let name =
        el.innerText.trim() || el.getAttribute("aria-label") || el.title;
      let kind = "button";
      const file = el
        .closest("tr")
        ?.querySelector<HTMLElement>(".file-name-text")?.title;
      if (file && name === "移动到网盘其它目录") name += `：${file}`;
      if (
        el.matches(
          "#nasFilePickerList .fs-folder-left,#folderPickerList .fs-folder-left",
        )
      )
        name = el.querySelector<HTMLElement>("[title]")!.title;
      // Legacy folder selection uses two identical 选择 buttons; require both
      // names, not just the repeated verb, in the corresponding React rows.
      if (name === "选择" && el.closest(".fs-folder-item"))
        name = `选择 ${el.closest(".fs-folder-item")!.querySelector<HTMLElement>(".fs-folder-left [title]")!.title}`;
      if (el.classList.contains("rail-btn")) name = el.title;
      if (el.classList.contains("brand-full-logo"))
        name = el.getAttribute("aria-label")!;
      if (el.matches(".cloud-tree-node,[role=treeitem]")) {
        kind = "tree";
        name =
          el.getAttribute("aria-label") || name.replace(/[▼▶✓]/g, "").trim();
      }
      if (el instanceof HTMLInputElement || el instanceof HTMLTextAreaElement) {
        kind = el.type;
        name = el.placeholder || el.getAttribute("aria-label") || "";
        if (el.closest("[aria-labelledby=loginModalTitle], [role=tabpanel]"))
          name = el.getAttribute("aria-label") || name;
        if (el.matches("#dl-confirm-target,#dl-confirm-concurrent"))
          name = el.labels![0]!.innerText.replace(/^选择 |：$/g, "");
        if (
          el instanceof HTMLInputElement &&
          ["checkbox", "radio"].includes(el.type)
        )
          kind += `=${el.checked}`;
      }
      if (el instanceof HTMLSelectElement) {
        kind = "select";
        name = JSON.stringify([
          el.selectedIndex,
          Array.from(el.options, (o) => [o.text, o.disabled]),
        ]);
      }
      if (el.matches("a:not(.rail-btn,.brand-full-logo,.rail-brand-logo)"))
        kind = "link";
      const disabled = el.matches(":disabled,[aria-disabled=true]");
      const parent = el.closest(containers);
      if (parent) {
        const box = parent.getBoundingClientRect();
        if (
          rect.left < box.left - 1 ||
          rect.right > box.right + 1 ||
          rect.left < 0 ||
          rect.right > innerWidth
        )
          clipped.push(
            `${name}: ${rect.left}-${rect.right} in ${box.left}-${box.right}`,
          );
      }
      controls.push({
        region: file ? `${region}/${file}` : region,
        kind,
        name,
        disabled,
        x: Math.round(rect.x),
        y: Math.round(rect.y),
        w: Math.round(rect.width),
        h: Math.round(rect.height),
      });
    }
    return { controls, clipped };
  });
  return {
    ...data,
    controls: data.controls.map((c) => ({
      ...c,
      key: `${c.region}/${c.disabled ? "disabled " : ""}${c.kind}:${canonical(c.name)}`,
    })),
  };
}

type Snapshot = Awaited<ReturnType<typeof snapshot>>;
// Exact React-only controls and renamed legacy fields. Each entry is required
// once in its own view/dialog, never a list of labels to ignore. Disabled root
// navigation and empty selections must stay disabled. Login has no exceptions.
const additions: Record<string, string[]> = {
  files: ["/link:全选本页 (4项)"],
  settings: ["/button:切换/重新登录", "/link:GitHub 官方发布源:"],
  organize: ["/button:×"],
  "transfer-limit": ["/checkbox=false:开启下载详情诊断日志"],
};
const equivalents: Record<string, Record<string, string>> = {
  transfers: { "/number:": "/number:同时下载任务上限" },
  settings: { "/checkbox=false:": "/checkbox=false:启用联动接口" },
  upload: {
    "/text:或输入 NAS 绝对路径 (支持逗号分隔多个，如 /path/to/data/movie1.mkv, /path/to/data/movie2.mkv)":
      "/text:或输入 NAS 绝对路径 (支持逗号分隔多个，如 /path/a.mkv, /path/b.mkv)",
  },
  organize: { "/text:": "/text:新名称：a.mp4" },
  share: { "/text:": "/text:提取码（可选）" },
  "quick-strm": {
    "/text:quickStrmOutputDirInput": "/text:/vol1/1000/光鸭网盘/STRM影视库",
  },
  "folder-picker": { "/button:上一级": "/disabled button:上一级" },
  "nas-file-picker": {
    "/button:全选本目录": "/disabled button:全选本目录",
    "/button:清空": "/disabled button:清空",
  },
  "upload-target-tree": { "/button:确定": "/button:确定选择该目录" },
};
export function compare(name: string, old: Snapshot, next: Snapshot) {
  const failures = next.clipped.map((s) => `clipped ${s}`);
  const unmatched = [...next.controls];
  for (const control of old.controls) {
    const expected = equivalents[name]?.[control.key] ?? control.key;
    const index = unmatched.findIndex((n) => n.key === expected);
    if (index < 0) {
      failures.push(`missing ${control.key}`);
      continue;
    }
    const match = unmatched.splice(index, 1)[0]!;
    if (["nav-rail", "file-toolbar", "cat-bar"].includes(control.region))
      for (const k of ["x", "y", "w", "h"] as const)
        if (Math.abs(match[k] - control[k]) > 8)
          failures.push(`${control.key}.${k} ${control[k]}→${match[k]}`);
  }
  for (const key of additions[name] ?? []) {
    const i = unmatched.findIndex((c) => c.key === key);
    if (i < 0) failures.push(`missing ${key}`);
    else unmatched.splice(i, 1);
  }
  for (const control of unmatched) failures.push(`extra ${control.key}`);
  return failures.map((f) => `${name}: ${f}`);
}

export async function dialogSnapshot(dialog: Locator, path: string) {
  const page = dialog.page();
  await expect(dialog).toBeVisible();
  await page.waitForTimeout(600);
  await settle(page);
  const title = await dialog.evaluate((el) => {
    const id = el.getAttribute("aria-labelledby");
    const h = id
      ? document.getElementById(id)
      : el.querySelector<HTMLElement>(".modal-title,h2,header strong");
    return h?.checkVisibility({ checkOpacity: true, checkVisibilityCSS: true })
      ? h.innerText
      : "";
  });
  expect(canonical(title), path).not.toBe("");
  const result = await snapshot(dialog);
  await page.screenshot({ path, animations: "disabled" });
  return { ...result, title: canonical(title) };
}
