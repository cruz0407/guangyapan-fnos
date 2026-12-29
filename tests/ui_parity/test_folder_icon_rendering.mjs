// D31/D57 regression: every folder/directory item rendered by the embedded page
// must use the fixed inline Material Symbols Rounded Filled SVG folder icon
// (`.folder-icon`) instead of the 📁/📂 emoji, whose look depends on the
// client/system emoji font. File-type emojis, row/card click handlers,
// selection checkboxes, folder tree collapse arrows, path display and the D27
// account-dropdown binding must stay intact.
//
// Isolated: only the real embedded HTML/JS from assets/web/index.html runs
// against a minimal DOM stub with synthetic API payloads. No server, network,
// cloud, NAS or real account is touched.
//
// Run: node tests/ui_parity/test_folder_icon_rendering.mjs

import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import vm from "node:vm";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const htmlPath = path.resolve(here, "../../assets/web/index.html");
const html = fs.readFileSync(htmlPath, "utf8");

// Official Google Material Symbols Rounded Filled paths (Apache-2.0).
const MATERIAL_FOLDER_PATH =
  "M140-160q-24 0-42-18.5T80-220v-520q0-23 18-41.5t42-18.5h256q12 0 23.5 5t19.5 13l42 42h339q23 0 41.5 18.5T880-680v460q0 23-18.5 41.5T820-160H140Z";
const MATERIAL_CREATE_FOLDER_PATH =
  "M140-160q-24 0-42-18.5T80-220v-520q0-23 18-41.5t42-18.5h256q12.44 0 23.72 5t19.37 13.09L481-740h339q23 0 41.5 18.5T880-680v460q0 23-18.5 41.5T820-160H140Zm410-250v60q0 12.75 8.68 21.37 8.67 8.63 21.5 8.63 12.82 0 21.32-8.63 8.5-8.62 8.5-21.37v-60h60q12.75 0 21.38-8.68 8.62-8.67 8.62-21.5 0-12.82-8.62-21.32-8.63-8.5-21.38-8.5h-60v-60q0-12.75-8.68-21.38-8.67-8.62-21.5-8.62-12.82 0-21.32 8.62-8.5 8.63-8.5 21.38v60h-60q-12.75 0-21.37 8.68-8.63 8.67-8.63 21.5 0 12.82 8.63 21.32 8.62 8.5 21.37 8.5h60Z";

function assertMaterialFolderIcon(markup, label, expectedPath = MATERIAL_FOLDER_PATH) {
  const match = markup.match(/<svg class="folder-icon"[\s\S]*?<\/svg>/);
  assert.ok(match, `${label}: missing inline .folder-icon SVG`);
  const svg = match[0];
  assert.ok(svg.includes('viewBox="0 -960 960 960"'), `${label}: viewBox must be 0 -960 960 960`);
  assert.ok(svg.includes('width="1em"') && svg.includes('height="1em"'), `${label}: 1em sizing`);
  assert.ok(svg.includes('aria-hidden="true"') && svg.includes('focusable="false"'), `${label}: decorative attributes`);
  assert.ok(svg.includes('fill="currentColor"'), `${label}: fill must follow CSS currentColor`);
  assert.ok(svg.includes(`d="${expectedPath}"`), `${label}: official Material Symbols path expected`);
  assert.ok(!svg.includes("#E0A100") && !svg.includes("#FFC83D"), `${label}: old dual-color fills must be gone`);
  assert.ok(!svg.includes("M3 6.5A2.5"), `${label}: old folder path must be gone`);
  assert.ok(!/https?:\/\//.test(svg), `${label}: folder icon must not use network resources`);
  return svg;
}

function tagFor(id) {
  const match = html.match(new RegExp(`<[^>]*\\bid="${id}"[^>]*>`));
  return match ? match[0] : "";
}

function functionSource(name) {
  const needle = `function ${name}(`;
  const index = html.indexOf(needle);
  assert.notEqual(index, -1, `missing JS function ${name}`);
  const asyncPrefix = html.slice(Math.max(0, index - 6), index) === "async " ? 6 : 0;
  const start = index - asyncPrefix;
  const open = html.indexOf("{", index);
  let depth = 0;
  for (let i = open; i < html.length; i += 1) {
    if (html[i] === "{") depth += 1;
    else if (html[i] === "}") {
      depth -= 1;
      if (depth === 0) return html.slice(start, i + 1);
    }
  }
  throw new Error(`unterminated JS function ${name}`);
}

const folderIconConstant = (() => {
  const line = html.split("\n").find((l) => l.includes("const FOLDER_ICON_SVG ="));
  assert.ok(line, "missing FOLDER_ICON_SVG constant");
  return line.trim();
})();

function makeElement(tag = "div") {
  const classes = new Set();
  const el = {
    tagName: tag.toUpperCase(),
    id: "",
    className: "",
    innerHTML: "",
    innerText: "",
    value: "",
    checked: false,
    style: {},
    dataset: {},
    children: [],
    parentNode: null,
    classList: {
      add(c) { classes.add(c); },
      remove(c) { classes.delete(c); },
      toggle(c, force) {
        const next = force === undefined ? !classes.has(c) : !!force;
        if (next) classes.add(c);
        else classes.delete(c);
        return next;
      },
      contains(c) { return classes.has(c); },
    },
    appendChild(child) {
      if (child.parentNode && child.parentNode.removeChild) child.parentNode.removeChild(child);
      child.parentNode = this;
      this.children.push(child);
      return child;
    },
    insertBefore(child, ref) {
      const idx = this.children.indexOf(ref);
      if (child.parentNode && child.parentNode.removeChild) child.parentNode.removeChild(child);
      child.parentNode = this;
      if (idx === -1) this.children.push(child);
      else this.children.splice(idx, 0, child);
      return child;
    },
    removeChild(child) {
      const idx = this.children.indexOf(child);
      if (idx !== -1) this.children.splice(idx, 1);
      child.parentNode = null;
      return child;
    },
    querySelector() {
      return null;
    },
    querySelectorAll() {
      return [];
    },
  };
  return el;
}

function createRuntime() {
  const elements = new Map();
  const getEl = (id) => {
    if (!elements.has(id)) {
      const el = makeElement("div");
      el.id = id;
      elements.set(id, el);
    }
    return elements.get(id);
  };
  const clicks = { renderFilePaginationBar: 0, updateBatchSelectionUI: 0 };
  const sandbox = {
    document: {
      getElementById: (id) => getEl(id),
      createElement: (tag) => makeElement(tag),
      querySelectorAll: () => [],
      querySelector: () => null,
    },
    console,
    formatBytes: (bytes) => `${Number(bytes) || 0} B`,
    formatDate: (ts) => `date:${ts || 0}`,
    isVideoFile: (name) => /\.(mp4|mkv|mov|avi)$/i.test(String(name || "")),
    getTotalFilePages: () => 1,
    renderFilePaginationBar: () => {
      clicks.renderFilePaginationBar += 1;
    },
    updateBatchSelectionUI: () => {
      clicks.updateBatchSelectionUI += 1;
    },
    fetch: async () => ({ ok: true, json: async () => ({}) }),
  };

  const source = [
    folderIconConstant,
    "var currentRawFiles = [];",
    "var activeCategory = 'all';",
    "var searchQuery = '';",
    "var currentViewMode = 'list';",
    "const VIDEO_EXTS = ['mp4','mkv','avi','mov','wmv','flv','webm','ts','m4v','rmvb','iso'];",
    "const IMG_EXTS = ['jpg','jpeg','png','gif','webp','bmp','svg'];",
    "const DOC_EXTS = ['pdf','doc','docx','xls','xlsx','ppt','pptx','txt','md'];",
    "const AUDIO_EXTS = ['mp3','flac','wav','aac','ogg','m4a','ape'];",
    "const INSTALL_EXTS = ['apk','exe','msi','dmg','pkg'];",
    "var selectedFileIds = new Set();",
    "var currentFilteredFiles = [];",
    "var currentPageFiles = [];",
    "var filePageSize = 20;",
    "var currentFilePage = 1;",
    "var currentRawTrash = [];",
    "var selectedTrashIds = new Set();",
    "var trashSearchQuery = '';",
    "var cloudTreeData = {};",
    "var cloudTreeExpanded = {};",
    "var cloudTreeSelectedId = '';",
    "var folderPickerPath = '';",
    "var folderPickerSelectedPath = '';",
    "var nasFilePickerCurrentPath = '';",
    "var nasFilePickerCurrentFiles = [];",
    "var nasFilePickerSelectedFiles = new Map();",
    "var uploadTasksMap = {};",
    "var currentUploadTransferTab = 'active';",
    ...[
      "getFileIcon",
      "getFolderIcon",
      "escapeHtml",
      "escapeJsAttr",
      "setTextIfChanged",
      "setHtmlIfChanged",
      "incrementalSignature",
      "incrementalNodeKey",
      "incrementalRemoveNode",
      "incrementalKeyedPatch",
      "isFileSelected",
      "fileDisplayNameHtml",
      "buildFileRowHtml",
      "syncFileRowSelection",
      "buildFileGridCardHtml",
      "applyFileGridCard",
      "syncFileSelectionPass",
      "renderFileList",
      "buildTrashRowHtml",
      "isTrashItemSelected",
      "syncTrashRowSelection",
      "updateTrashSelectAllState",
      "renderTrashList",
      "renderCloudFolderTree",
      "renderTreeChildrenHtml",
      "renderUploadTransfers",
      "updateTransferRow",
      "buildUploadCardHtml",
      "updateFolderPickerBreadcrumbs",
      "loadFolderPickerList",
      "updateNasFilePickerBreadcrumbs",
      "loadNasFilePickerList",
    ].map(functionSource),
  ].join("\n");

  vm.createContext(sandbox);
  vm.runInContext(source, sandbox);
  return { sandbox, getEl, calls: clicks };
}

const results = [];
async function check(name, fn) {
  try {
    await fn();
    results.push({ name, ok: true });
    console.log(`ok - ${name}`);
  } catch (error) {
    results.push({ name, ok: false });
    console.error(`FAIL - ${name}: ${error.message}`);
  }
}

await check("markup: folder icon is Material Symbols Rounded Filled inline SVG with 1em CSS sizing", () => {
  const allIcons = [...html.matchAll(/<svg class="folder-icon"[\s\S]*?<\/svg>/g)].map((m) => m[0]);
  assert.ok(allIcons.length >= 20, `expected >=20 inline folder icons, got ${allIcons.length}`);
  for (const svg of allIcons) {
    const isCreate = svg.includes(`d="${MATERIAL_CREATE_FOLDER_PATH}"`);
    assertMaterialFolderIcon(svg, "inline folder icon", isCreate ? MATERIAL_CREATE_FOLDER_PATH : MATERIAL_FOLDER_PATH);
  }
  assert.equal(
    allIcons.filter((svg) => svg.includes(`d="${MATERIAL_FOLDER_PATH}"`)).length,
    allIcons.length - 3,
    "only the 新建文件夹 controls may use create_new_folder-fill",
  );
  assert.equal(
    allIcons.filter((svg) => svg.includes(`d="${MATERIAL_CREATE_FOLDER_PATH}"`)).length,
    3,
    "two 新建文件夹 buttons + the 新建网盘文件夹 modal title must use create_new_folder-fill",
  );
  const cssMatch = html.match(/\.folder-icon\s*\{[^}]*\}/);
  assert.ok(cssMatch, "missing .folder-icon CSS rule");
  assert.ok(cssMatch[0].includes("width: 1em;"));
  assert.ok(cssMatch[0].includes("height: 1em;"));
  assert.ok(cssMatch[0].includes("flex-shrink: 0;"));
  assert.ok(cssMatch[0].includes("color: #D99400;"), "light theme folder color must be #D99400");
  assert.ok(cssMatch[0].includes("fill: currentColor;"), "folder icon fill must use currentColor");
  const darkCss = html.match(/body\[data-theme="dark"\]\s+\.folder-icon\s*\{[^}]*\}/);
  assert.ok(darkCss, "missing dark-theme .folder-icon color rule");
  assert.ok(darkCss[0].includes("color: #FFC83D;"), "dark theme folder color must be #FFC83D");
  // Old dual-color SVG / path / visible folder emoji must be fully gone.
  assert.ok(!html.includes("#E0A100"), "old light fill color still present");
  assert.ok(!html.includes("#B37E00"), "old create-folder plus color still present");
  assert.ok(!html.includes("M3 6.5A2.5"), "old folder path still present");
  assert.ok(!html.includes("📂"), "visible folder emoji 📂 must not remain");
  // 📁 survives only in legacy folder-name prefix parsing, never in markup.
  const legacy = html.split("\n").filter((line) => line.includes("📁"));
  assert.equal(legacy.length, 2, `unexpected 📁 lines: ${legacy.join(" | ")}`);
  assert.ok(legacy.every((line) => line.includes("cleanName")));
  // Attribution comment for the Google Material Symbols (Apache-2.0) artwork.
  assert.ok(
    html.includes("Google Material Symbols Rounded (Apache-2.0)"),
    "missing Material Symbols attribution comment",
  );
  // Other icons and the D27 bindings are untouched.
  for (const emoji of ["🎬", "🎵", "📦", "📝", "📄"]) {
    assert.ok(html.includes(emoji), `missing preserved file icon ${emoji}`);
  }
  assert.equal(tagFor("userActionBtn").includes('onclick="handleUserAction()"'), true);
  assert.equal((html.match(/onclick="confirmLogout\(\)"/g) ?? []).length, 1);
  // handleUserAction is bound on the capsule plus the D27 dropdown row.
  assert.equal((html.match(/onclick="handleUserAction\(\)"/g) ?? []).length, 2);
  // New folder controls: Material Symbols Rounded create_new_folder-fill.
  const buttons = [
    ...html.matchAll(/<button[^>]*onclick="promptCreateFolder(?:InTree)?\(\)"[\s\S]*?<\/button>/g),
  ].map((m) => m[0]);
  assert.equal(buttons.length, 2, "expected toolbar + cloud tree 新建文件夹 buttons");
  for (const button of buttons) {
    assertMaterialFolderIcon(button, "新建文件夹 button", MATERIAL_CREATE_FOLDER_PATH);
    assert.ok(button.includes("新建文件夹"));
  }
  const modalHeader = html.match(/<div style="display: flex; align-items: center; gap: 8px; font-weight: 700; font-size: 15px; color: var\(--brand\);">[\s\S]*?<\/div>/);
  assert.ok(modalHeader, "missing 新建网盘文件夹 modal header");
  assertMaterialFolderIcon(modalHeader[0], "新建网盘文件夹 modal title", MATERIAL_CREATE_FOLDER_PATH);
  assert.ok(modalHeader[0].includes("新建网盘文件夹"));
  assert.ok(!/<line\s+x1="12"\s+y1="11"/.test(html), "old stroked plus SVG must be gone");
  assert.ok(!html.includes("M22 19a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5"), "old stroked folder path must be gone");
});

await check("table view: folder rows use .folder-icon, files keep emoji, click/select intact", () => {
  const { sandbox, getEl, calls } = createRuntime();
  sandbox.currentViewMode = "list";
  sandbox.currentRawFiles = [
    { fileId: "folder-1", fileName: "影视库", resType: 2, fileSize: 0 },
    { fileId: "file-1", fileName: "movie.mp4", resType: 1, fileSize: 1024 },
  ];
  vm.runInContext("renderFileList()", sandbox);
  assert.equal(calls.renderFilePaginationBar, 1);
  assert.equal(calls.updateBatchSelectionUI, 1);
  const rows = getEl("fileTableBody").children;
  assert.equal(rows.length, 2);
  const [folderRow, fileRow] = rows;
  assert.ok(folderRow.innerHTML.includes('<span class="file-icon"><svg class="folder-icon"'));
  assertMaterialFolderIcon(folderRow.innerHTML, "table folder row");
  assert.ok(!folderRow.innerHTML.includes("📁"));
  assert.ok(folderRow.innerHTML.includes("navigateTo('folder-1', '影视库')"));
  assert.ok(folderRow.innerHTML.includes('class="table-file-cb" data-fileid="folder-1"'));
  assert.ok(folderRow.innerHTML.includes("openQuickStrmModal('folder-1', '影视库', true)"));
  assert.ok(folderRow.innerHTML.includes('<td class="col-size">--</td>'));
  assert.ok(fileRow.innerHTML.includes("🎬"));
  assert.ok(!fileRow.innerHTML.includes("folder-icon"));
  assert.ok(fileRow.innerHTML.includes("promptStartDownload('file-1', 'movie.mp4', 1, 1024)"));
  assert.ok(fileRow.innerHTML.includes('class="table-file-cb" data-fileid="file-1"'));
});

await check("grid view: folder cards use .folder-icon, files keep emoji and card click", () => {
  const { sandbox, getEl } = createRuntime();
  const actions = [];
  sandbox.navigateTo = (id, name) => actions.push(`nav:${id}:${name}`);
  sandbox.promptStartDownload = (id, name, resType, size) =>
    actions.push(`dl:${id}:${name}:${resType}:${size}`);
  sandbox.currentViewMode = "grid";
  sandbox.currentRawFiles = [
    { fileId: "folder-2", fileName: "纪录片", resType: 2, fileSize: 0 },
    { fileId: "file-2", fileName: "clip.mp4", resType: 1, fileSize: 2048 },
  ];
  vm.runInContext("renderFileList()", sandbox);
  const cards = getEl("fileGridContainer").children;
  assert.equal(cards.length, 2);
  const [folderCard, fileCard] = cards;
  assert.ok(folderCard.innerHTML.includes('<svg class="folder-icon"'));
  assertMaterialFolderIcon(folderCard.innerHTML, "grid folder card");
  assert.ok(!folderCard.innerHTML.includes("📁"));
  assert.ok(folderCard.innerHTML.includes(">文件夹<"));
  assert.ok(folderCard.innerHTML.includes("table-file-cb"));
  assert.equal(typeof folderCard.onclick, "function");
  assert.ok(fileCard.innerHTML.includes("🎬"));
  assert.ok(!fileCard.innerHTML.includes("folder-icon"));
  folderCard.onclick();
  fileCard.onclick();
  assert.deepEqual(actions, ["nav:folder-2:纪录片", "dl:file-2:clip.mp4:1:2048"]);
});

await check("trash list: folder rows use .folder-icon and files keep emoji", () => {
  const { sandbox, getEl } = createRuntime();
  sandbox.currentRawTrash = [
    { fileId: "trash-folder", fileName: "旧资料", resType: 2, fileSize: 0, leftTime: 86400 },
    { fileId: "trash-file", fileName: "report.pdf", resType: 1, fileSize: 512, leftTime: 0 },
  ];
  vm.runInContext("renderTrashList()", sandbox);
  const rows = getEl("trashTableBody").children;
  assert.equal(rows.length, 2);
  const [folderRow, fileRow] = rows;
  assert.ok(folderRow.innerHTML.includes('<span class="file-icon"><svg class="folder-icon"'));
  assertMaterialFolderIcon(folderRow.innerHTML, "trash folder row");
  assert.ok(!folderRow.innerHTML.includes("📁"));
  assert.ok(folderRow.innerHTML.includes("restoreSingleTrash('trash-folder', '旧资料')"));
  assert.ok(fileRow.innerHTML.includes("📝"));
  assert.ok(!fileRow.innerHTML.includes("folder-icon"));
});

await check("cloud folder tree: every node uses .folder-icon, arrows/selection unchanged", () => {
  const { sandbox, getEl } = createRuntime();
  sandbox.cloudTreeData = {
    "": [{ fileId: "tree-1", fileName: "电影", resType: 2 }],
    "tree-1": [{ fileId: "tree-2", fileName: "动作片", resType: 2 }],
  };
  sandbox.cloudTreeExpanded = { "": true, "tree-1": true };
  vm.runInContext("renderCloudFolderTree()", sandbox);
  const tree = getEl("cloudFolderTreeContainer").innerHTML;
  assert.ok(!tree.includes("📁"));
  const icons = tree.match(/<span class="cloud-tree-icon"><svg class="folder-icon"[\s\S]*?<\/svg>/g) ?? [];
  assert.equal(icons.length, 3, "root + 2 child nodes must all use the SVG icon");
  for (const icon of icons) assertMaterialFolderIcon(icon, "cloud tree node");
  assert.ok(tree.includes("全部文件"));
  assert.ok(tree.includes("▼"), "expanded collapse arrow must be preserved");
  assert.ok(tree.includes("selectCloudTreeNode('tree-1', '电影', event)"));
  assert.ok(tree.includes("toggleCloudTreeNode('tree-1', event)"));
  assert.ok(tree.includes('class="cloud-tree-node selected"'), "root selection state preserved");
});

await check("NAS folder picker: folders use .folder-icon, volumes stay emoji, paths/names intact", async () => {
  const { sandbox, getEl } = createRuntime();
  sandbox.fetch = async () => ({
    ok: true,
    json: async () => ({
      currentPath: "/vol1",
      folders: [
        { name: "📁 影视剧", path: "/vol1/影视剧", is_volume: false, is_share: true },
        { name: "存储空间 1", path: "/vol1", is_volume: true, is_share: false },
      ],
    }),
  });
  await vm.runInContext("loadFolderPickerList('/vol1')", sandbox);
  const items = getEl("folderPickerList").children;
  assert.equal(items.length, 2);
  const [folderItem, volumeItem] = items;
  assert.ok(folderItem.innerHTML.includes('<span style="font-size: 16px; flex-shrink: 0;"><svg class="folder-icon"'));
  assertMaterialFolderIcon(folderItem.innerHTML, "NAS folder picker folder");
  assert.ok(!folderItem.innerHTML.includes("📁"));
  assert.ok(folderItem.innerHTML.includes("title=\"影视剧\""), "legacy 📁 prefix still stripped from name");
  assert.ok(folderItem.innerHTML.includes("font-weight: 600"), "share styling preserved");
  assert.ok(folderItem.innerHTML.includes("selectFolderPickerItem('/vol1/影视剧')"));
  assert.ok(volumeItem.innerHTML.includes("💽"));
  assert.ok(!volumeItem.innerHTML.includes("folder-icon"));
  assert.equal(getEl("folderPickerCurrentPath").value, "/vol1");
  assert.equal(getEl("folderPickerFooterPath").innerText, "/vol1");
  assert.ok(getEl("folderPickerBreadcrumbs").innerHTML.includes("根目录"));
});

await check("NAS file picker: folder rows use .folder-icon, file rows keep emoji", async () => {
  const { sandbox, getEl } = createRuntime();
  sandbox.fetch = async () => ({
    ok: true,
    json: async () => ({
      folders: [{ name: "下载", path: "/vol1/下载", is_volume: false }],
      files: [{ name: "notes.txt", path: "/vol1/notes.txt", size: 10 }],
    }),
  });
  await vm.runInContext("loadNasFilePickerList('/vol1')", sandbox);
  const items = getEl("nasFilePickerList").children;
  assert.equal(items.length, 2);
  const [folderItem, fileItem] = items;
  assert.ok(folderItem.innerHTML.includes('<svg class="folder-icon"'));
  assertMaterialFolderIcon(folderItem.innerHTML, "NAS file picker folder");
  assert.ok(!folderItem.innerHTML.includes("📁"));
  assert.ok(folderItem.innerHTML.includes('title="下载"'));
  assert.ok(fileItem.innerHTML.includes("📝"));
  assert.ok(!fileItem.innerHTML.includes("folder-icon"));
});

await check("upload transfer list: folder tasks use .folder-icon, file tasks keep emoji", () => {
  const { sandbox, getEl } = createRuntime();
  sandbox.currentUploadTransferTab = "active";
  sandbox.uploadTasksMap = {
    up1: {
      id: "up1",
      taskType: "folder",
      name: "整目录上传",
      source: "nas",
      status: "uploading",
      overallPercent: 40,
      finishedFiles: 2,
      totalFiles: 5,
      finishedBytes: 10,
      totalBytes: 50,
    },
    up2: {
      id: "up2",
      taskType: "file",
      fileName: "movie.mp4",
      status: "uploading",
      uploadedBytes: 5,
      fileSize: 10,
    },
  };
  vm.runInContext("renderUploadTransfers()", sandbox);
  const cards = getEl("uploadTransfersListContainer").children;
  assert.equal(cards.length, 2);
  const [folderCard, fileCard] = cards;
  assert.ok(folderCard.innerHTML.includes('<span style="font-size: 22px; flex-shrink: 0;"><svg class="folder-icon"'));
  assertMaterialFolderIcon(folderCard.innerHTML, "upload folder task");
  assert.ok(!folderCard.innerHTML.includes("📁"));
  assert.ok(folderCard.innerHTML.includes("🖥️ NAS 磁盘"));
  assert.ok(fileCard.innerHTML.includes("🎬"));
  assert.ok(!fileCard.innerHTML.includes("folder-icon"));
});

const failed = results.filter((result) => !result.ok);
console.log(`\n${results.length - failed.length}/${results.length} checks passed`);
if (failed.length > 0) process.exit(1);
