// D31 regression: every folder/directory item rendered by the embedded page
// must use the fixed inline yellow SVG folder icon (`.folder-icon`) instead of
// the 📁 emoji, whose look depends on the client/system emoji font. File-type
// emojis, row/card click handlers, selection checkboxes, folder tree collapse
// arrows, path display and the D27 account-dropdown binding must stay intact.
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

await check("markup: folder icon is fixed inline yellow SVG with 1em CSS sizing", () => {
  const folderIcon = html.match(/<svg class="folder-icon"[\s\S]*?<\/svg>/);
  assert.ok(folderIcon, "missing inline folder SVG markup");
  assert.ok(folderIcon[0].includes('fill="#E0A100"'));
  assert.ok(folderIcon[0].includes('fill="#FFC83D"'));
  assert.ok(folderIcon[0].includes('width="1em"'));
  assert.ok(folderIcon[0].includes('height="1em"'));
  assert.ok(!/https?:\/\//.test(folderIcon[0]), "folder icon must not use network resources");
  const cssMatch = html.match(/\.folder-icon\s*\{[^}]*\}/);
  assert.ok(cssMatch, "missing .folder-icon CSS rule");
  assert.ok(cssMatch[0].includes("width: 1em;"));
  assert.ok(cssMatch[0].includes("height: 1em;"));
  assert.ok(cssMatch[0].includes("flex-shrink: 0;"));
  // 📁 survives only in legacy folder-name prefix parsing, never in markup.
  const legacy = html.split("\n").filter((line) => line.includes("📁"));
  assert.equal(legacy.length, 2, `unexpected 📁 lines: ${legacy.join(" | ")}`);
  assert.ok(legacy.every((line) => line.includes("cleanName")));
  // Other icons and the D27 bindings are untouched.
  for (const emoji of ["🎬", "🎵", "📦", "📝", "📄"]) {
    assert.ok(html.includes(emoji), `missing preserved file icon ${emoji}`);
  }
  assert.equal(tagFor("userActionBtn").includes('onclick="handleUserAction()"'), true);
  assert.equal((html.match(/onclick="confirmLogout\(\)"/g) ?? []).length, 1);
  // handleUserAction is bound on the capsule plus the D27 dropdown row.
  assert.equal((html.match(/onclick="handleUserAction\(\)"/g) ?? []).length, 2);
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
  const icons = tree.match(/<span class="cloud-tree-icon"><svg class="folder-icon"/g) ?? [];
  assert.equal(icons.length, 3, "root + 2 child nodes must all use the SVG icon");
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
  assert.ok(!folderCard.innerHTML.includes("📁"));
  assert.ok(folderCard.innerHTML.includes("🖥️ NAS 磁盘"));
  assert.ok(fileCard.innerHTML.includes("🎬"));
  assert.ok(!fileCard.innerHTML.includes("folder-icon"));
});

const failed = results.filter((result) => !result.ok);
console.log(`\n${results.length - failed.length}/${results.length} checks passed`);
if (failed.length > 0) process.exit(1);
