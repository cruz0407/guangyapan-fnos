// D69 regression: files page performs debounced server-side full-disk search
// (/api/files/search) with type filter, load-more paging, race protection and
// clear-restores-directory, and the settings account card shows complete
// account rights (space/upload traffic/high-speed download traffic/membership/
// capabilities) with unknown values shown as 未提供 instead of 0.
//
// Isolated: reads real embedded HTML/JS from assets/web/index.html and runs the
// real functions in a vm with minimal DOM/fetch stubs and synthetic payloads.
// No server, network, cloud, NAS or real account is touched.
//
// Run: node tests/ui_parity/test_d69_search_account_rights.mjs

import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import vm from "node:vm";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const htmlPath = path.resolve(here, "../../assets/web/index.html");
const html = fs.readFileSync(htmlPath, "utf8");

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

function makeElement(tag = "div") {
  const classes = new Set();
  const el = {
    tagName: tag.toUpperCase(),
    id: "",
    className: "",
    _innerHTML: "",
    _innerText: "",
    value: "",
    checked: false,
    disabled: false,
    style: {},
    dataset: {},
    children: [],
  };
  Object.defineProperty(el, "innerHTML", {
    get() { return this._innerHTML; },
    set(v) { this._innerHTML = String(v); },
  });
  Object.defineProperty(el, "innerText", {
    get() { return this._innerText; },
    set(v) { this._innerText = String(v); },
  });
  el.classList = {
    add(c) { classes.add(c); },
    remove(c) { classes.delete(c); },
    toggle(c, force) {
      const next = force === undefined ? !classes.has(c) : !!force;
      if (next) classes.add(c);
      else classes.delete(c);
      return next;
    },
    contains(c) { return classes.has(c); },
  };
  el.setAttribute = () => {};
  el.getAttribute = () => null;
  el.appendChild = (child) => { el.children.push(child); return child; };
  el.removeChild = (child) => {
    const idx = el.children.indexOf(child);
    if (idx !== -1) el.children.splice(idx, 1);
    return child;
  };
  el.querySelector = () => null;
  el.querySelectorAll = () => [];
  return el;
}

function createRuntime() {
  const elements = new Map();
  const timers = new Map();
  let timerSeq = 0;
  const tabs = ["all", "recent", "video", "img", "doc", "audio", "installer"].map((cat) => {
    const el = makeElement("div");
    el.dataset.cat = cat;
    el.classList.add("cat-tab-item");
    return el;
  });
  const getEl = (id) => {
    if (!elements.has(id)) {
      const el = makeElement("div");
      el.id = id;
      elements.set(id, el);
    }
    return elements.get(id);
  };
  const calls = { fetch: [], alerts: [], toasts: [], navigations: [], modals: [] };
  const sandbox = {
    console,
    document: {
      getElementById: (id) => getEl(id),
      createElement: (tag) => makeElement(tag),
      querySelectorAll: (sel) => (sel === ".cat-tab-item" ? tabs : []),
      querySelector: () => null,
      addEventListener: () => {},
    },
    window: {
      addEventListener: () => {},
      location: { protocol: "http:", hostname: "192.168.1.10", port: "8999", origin: "http://192.168.1.10:8999" },
    },
    formatBytes: (bytes) => `${Number(bytes) || 0} B`,
    formatDate: (ts) => `date:${ts || 0}`,
    isVideoFile: (name) => /\.(mp4|mkv|mov|avi)$/i.test(String(name || "")),
    renderFilePaginationBar: () => {},
    updateBatchSelectionUI: () => {},
    getTotalFilePages: () => {
      if (!sandbox.filePageSize || sandbox.filePageSize <= 0) return 1;
      return Math.max(1, Math.ceil(sandbox.currentFilteredFiles.length / sandbox.filePageSize));
    },
    showToast: (msg) => calls.toasts.push(String(msg)),
    alert: (msg) => calls.alerts.push(String(msg)),
    confirm: () => true,
    openLoginModal: () => calls.modals.push("loginModal"),
    navigateTo: (id, name) => calls.navigations.push(`nav:${id}:${name}`),
    promptStartDownload: () => {},
    promptMoveItem: () => {},
    openQuickStrmModal: () => {},
    copyLink: () => {},
    refreshStrmQuickActionVisibility: undefined,
    FOLDER_ICON_SVG: (html.match(/const FOLDER_ICON_SVG = '([^']*)';/) || [])[1] || "",
    URLSearchParams,
    AbortController,
    setTimeout: (fn, ms) => {
      const id = ++timerSeq;
      timers.set(id, { fn, ms });
      return id;
    },
    clearTimeout: (id) => {
      timers.delete(id);
    },
    Date,
    String,
    Number,
    Array,
    Object,
    Map,
    Set,
    Math,
    JSON,
    parseInt,
    isNaN,
    encodeURIComponent,
    Promise,
    fetch: async (url, opts) => {
      calls.fetch.push({ url: String(url), opts: opts || {} });
      const handler = sandbox.__fetchHandler;
      if (!handler) return { ok: true, status: 200, json: async () => ({}) };
      return handler(String(url), opts || {});
    },
  };
  Object.assign(sandbox, {
    currentView: "files",
    currentParentId: "root-dir",
    breadcrumbStack: [{ id: "root-dir", name: "网盘文件" }],
    isLoggedIn: true,
    currentRawFiles: [],
    activeCategory: "all",
    searchQuery: "",
    currentViewMode: "list",
    selectedFileIds: new Set(),
    currentFilteredFiles: [],
    currentPageFiles: [],
    filePageSize: 20,
    currentFilePage: 1,
    VIDEO_EXTS: ["mp4", "mkv", "mov", "avi"],
    IMG_EXTS: ["jpg", "jpeg", "png"],
    DOC_EXTS: ["pdf", "doc", "txt"],
    AUDIO_EXTS: ["mp3", "flac"],
    INSTALL_EXTS: ["apk", "exe"],
    fileSearchSeq: 0,
    fileSearchAbort: null,
    fileSearchDebounceTimer: null,
    fileSearchActive: false,
    fileSearchPage: 0,
    fileSearchHasMore: false,
    fileSearchTotal: null,
    fileSearchKeyword: "",
    fileSearchTypes: [],
    fileSearchLoading: false,
    fileSearchError: "",
    fileSearchPageSize: 50,
    FILE_SEARCH_TYPE_LABELS: { "1": "图片", "2": "视频", "3": "音频", "4": "文档", "5": "压缩包", "6": "字幕", "7": "字体", "8": "安装包", "9": "种子", "10": "代码", "11": "其他" },
  });
  const source = [
    "escapeHtml",
    "escapeJsAttr",
    "getFileIcon",
    "getFolderIcon",
    "setTextIfChanged",
    "setHtmlIfChanged",
    "incrementalSignature",
    "incrementalNodeKey",
    "incrementalRemoveNode",
    "incrementalKeyedPatch",
    "syncCategoryBarUI",
    "switchCategory",
    "isFileSelected",
    "fileDisplayNameHtml",
    "buildFileRowHtml",
    "syncFileRowSelection",
    "buildFileGridCardHtml",
    "applyFileGridCard",
    "syncFileSelectionPass",
    "syncFileSelectionPass",
    "normalizeSearchItem",
    "clearFileSearchState",
    "syncFileSearchUI",
    "handleSearch",
    "handleFileSearchTypeChange",
    "loadMoreFileSearch",
    "runFileSearch",
    "renderFileList",
    "loadFiles",
    "isRightsReportedValue",
    "formatRightsBytes",
    "formatAccountRightValue",
    "renderAccountRights",
    "refreshAccountRights",
  ]
    .filter((name, idx, arr) => arr.indexOf(name) === idx)
    .map(functionSource)
    .join("\n");
  vm.createContext(sandbox);
  vm.runInContext(source, sandbox);
  return { sandbox, getEl, calls, timers };
}

async function flush() {
  for (let i = 0; i < 12; i += 1) await Promise.resolve();
  await new Promise((resolve) => setImmediate(resolve));
}

function runPendingTimers(timers) {
  const pending = Array.from(timers.values());
  timers.clear();
  for (const { fn } of pending) fn();
}

function jsonResponse(payload, status = 200) {
  return { ok: status >= 200 && status < 300, status, json: async () => payload };
}

function searchItem(extra = {}) {
  return {
    id: "f-1",
    name: "Movie.mp4",
    type: "file",
    size: 1024,
    parent_id: "root-dir",
    fileId: "f-1",
    fileName: "Movie.mp4",
    resType: 1,
    fileSize: 1024,
    parentId: "root-dir",
    ...extra,
  };
}

const results = [];
async function check(name, fn) {
  try {
    await fn();
    results.push({ name, ok: true });
    console.log(`ok - ${name}`);
  } catch (error) {
    results.push({ name, ok: false });
    console.error(`FAIL - ${name}: ${error.stack || error.message}`);
  }
}

await check("markup: search box, type filter, load-more bar and rights fields exist", () => {
  assert.match(html, /id="fileSearchInput"[^>]*oninput="handleSearch\(this\.value\)"/);
  const typeSelect = html.match(/<select[^>]*id="fileSearchTypeSelect"[\s\S]*?<\/select>/);
  assert.ok(typeSelect, "missing #fileSearchTypeSelect");
  for (let i = 1; i <= 11; i += 1) {
    assert.ok(typeSelect[0].includes(`value="${i}"`), `missing file type option ${i}`);
  }
  assert.ok(html.includes('id="fileSearchLoadMoreBar"'));
  assert.ok(html.includes('id="fileSearchLoadMoreBtn"'));
  assert.ok(html.includes('onclick="loadMoreFileSearch()"'));
  for (const id of [
    "settingAccountRightsStatus",
    "accountRightsSpace",
    "accountRightsUploadTraffic",
    "accountRightsHighSpeedTraffic",
    "accountRightsMembership",
    "accountRightsCapabilities",
    "settingRefreshRightsBtn",
  ]) {
    assert.ok(html.includes(`id="${id}"`), `missing rights element ${id}`);
  }
  assert.ok(html.includes('fetch(\'/api/account/rights\')'), "rights refresh must call /api/account/rights");
});

await check("search: debounced full-disk API call with no parentId and UI field mapping", async () => {
  const { sandbox, getEl, calls, timers } = createRuntime();
  getEl("fileSearchInput").value = "movie";
  getEl("fileSearchTypeSelect").value = "";
  sandbox.__fetchHandler = async (url) => {
    if (url.startsWith("/api/files/search?")) {
      return jsonResponse({
        keyword: "movie",
        items: [searchItem()],
        page: 0,
        page_size: 50,
        total: 1,
        has_more: false,
      });
    }
    return jsonResponse({ list: [] });
  };
  sandbox.handleSearch("movie");
  assert.equal(calls.fetch.length, 0, "must wait for debounce before fetching");
  assert.equal(timers.size, 1, "debounce timer scheduled");
  runPendingTimers(timers);
  await flush();
  assert.equal(calls.fetch.length, 1, "one server search request");
  const url = calls.fetch[0].url;
  assert.ok(url.startsWith("/api/files/search?"), url);
  assert.ok(url.includes("keyword=movie"), url);
  assert.ok(url.includes("page=0"), url);
  assert.ok(url.includes("pageSize=50"), url);
  assert.ok(!url.includes("parentId="), "default search must be full disk (no parentId)");
  assert.equal(sandbox.fileSearchActive, true);
  assert.equal(sandbox.currentRawFiles.length, 1);
  assert.equal(sandbox.currentRawFiles[0].fileId, "f-1");
  assert.equal(sandbox.currentRawFiles[0].fileName, "Movie.mp4");
  assert.equal(sandbox.currentRawFiles[0].resType, 1);
  assert.equal(sandbox.currentRawFiles[0].fileSize, 1024);
  assert.equal(getEl("fileSearchLoadMoreBar").style.display, "flex");
  assert.equal(getEl("filePaginationBar").style.display, "none");
});

await check("search: rapid typing coalesces into a single debounced request", async () => {
  const { sandbox, getEl, calls, timers } = createRuntime();
  sandbox.__fetchHandler = async () => jsonResponse({ items: [], page: 0, page_size: 50, total: 0, has_more: false });
  getEl("fileSearchInput").value = "m";
  sandbox.handleSearch("m");
  getEl("fileSearchInput").value = "mo";
  sandbox.handleSearch("mo");
  getEl("fileSearchInput").value = "movie";
  sandbox.handleSearch("movie");
  assert.equal(timers.size, 1, "previous debounce timer cleared");
  runPendingTimers(timers);
  await flush();
  assert.equal(calls.fetch.length, 1);
  assert.ok(calls.fetch[0].url.includes("keyword=movie"), calls.fetch[0].url);
});

await check("search: file type filter sends fileTypes and directory results map to resType=2", async () => {
  const { sandbox, getEl, calls, timers } = createRuntime();
  getEl("fileSearchInput").value = "movies";
  getEl("fileSearchTypeSelect").value = "2";
  sandbox.__fetchHandler = async () => jsonResponse({
    items: [searchItem({ id: "d-1", fileId: "d-1", name: "Movies", fileName: "Movies", type: "directory", resType: 2, size: 0, fileSize: 0 })],
    page: 0,
    page_size: 50,
    total: 1,
    has_more: false,
  });
  sandbox.handleFileSearchTypeChange();
  runPendingTimers(timers);
  await flush();
  assert.equal(calls.fetch.length, 1);
  assert.ok(calls.fetch[0].url.includes("fileTypes=2"), calls.fetch[0].url);
  assert.equal(sandbox.currentRawFiles[0].resType, 2);
  assert.equal(sandbox.currentRawFiles[0].fileId, "d-1");
});

await check("search: stale response from an older request cannot overwrite newer results", async () => {
  const { sandbox, getEl, calls, timers } = createRuntime();
  let releaseFirst;
  let requestNo = 0;
  sandbox.__fetchHandler = () => {
    requestNo += 1;
    if (requestNo === 1) {
      return new Promise((resolve) => {
        releaseFirst = () => resolve(jsonResponse({ items: [searchItem({ id: "old", fileId: "old", fileName: "old.mp4" })], page: 0, page_size: 50, total: 1, has_more: false }));
      });
    }
    return Promise.resolve(jsonResponse({ items: [searchItem({ id: "new", fileId: "new", fileName: "new.mp4" })], page: 0, page_size: 50, total: 1, has_more: false }));
  };
  getEl("fileSearchInput").value = "old";
  sandbox.handleSearch("old");
  runPendingTimers(timers);
  await flush();
  assert.equal(calls.fetch.length, 1);
  getEl("fileSearchInput").value = "new";
  sandbox.handleSearch("new");
  runPendingTimers(timers);
  await flush();
  assert.equal(calls.fetch.length, 2);
  assert.equal(sandbox.currentRawFiles[0].fileId, "new");
  releaseFirst();
  await flush();
  assert.equal(sandbox.currentRawFiles.length, 1, "stale response must be ignored");
  assert.equal(sandbox.currentRawFiles[0].fileId, "new");
  assert.equal(calls.fetch[0].opts.signal.aborted, true, "older request must be aborted");
});

await check("search: load more requests the next page and appends deduplicated results", async () => {
  const { sandbox, getEl, calls, timers } = createRuntime();
  let page = 0;
  sandbox.__fetchHandler = async (url) => {
    if (url.includes("page=0")) {
      return jsonResponse({ items: [searchItem({ id: "a", fileId: "a", fileName: "a.mp4" })], page: 0, page_size: 50, total: 2, has_more: true });
    }
    page = 1;
    return jsonResponse({ items: [searchItem({ id: "a", fileId: "a", fileName: "a.mp4" }), searchItem({ id: "b", fileId: "b", fileName: "b.mp4" })], page: 1, page_size: 50, total: 2, has_more: false });
  };
  getEl("fileSearchInput").value = "a";
  sandbox.handleSearch("a");
  runPendingTimers(timers);
  await flush();
  assert.equal(sandbox.currentRawFiles.length, 1);
  assert.equal(sandbox.fileSearchHasMore, true);
  assert.equal(getEl("fileSearchLoadMoreBtn").style.display, "inline-flex");
  await sandbox.loadMoreFileSearch();
  await flush();
  assert.equal(page, 1);
  assert.ok(calls.fetch[1].url.includes("page=1"), calls.fetch[1].url);
  assert.equal(sandbox.currentRawFiles.length, 2, "duplicate id must not be appended twice");
  assert.equal(sandbox.fileSearchHasMore, false);
  assert.equal(getEl("fileSearchLoadMoreBtn").style.display, "none");
});

await check("search: clearing the keyword aborts search and restores the current directory view", async () => {
  const { sandbox, getEl, calls, timers } = createRuntime();
  sandbox.__fetchHandler = async (url) => {
    if (url.startsWith("/api/files/search?")) {
      return jsonResponse({ items: [searchItem()], page: 0, page_size: 50, total: 1, has_more: true });
    }
    if (url.startsWith("/api/files?parentId=")) {
      return jsonResponse({ list: [{ fileId: "dir-1", fileName: "DirFile.mp4", resType: 1, fileSize: 5 }], total: 1 });
    }
    return jsonResponse({});
  };
  getEl("fileSearchInput").value = "movie";
  sandbox.handleSearch("movie");
  runPendingTimers(timers);
  await flush();
  assert.equal(sandbox.fileSearchActive, true);
  getEl("fileSearchInput").value = "";
  sandbox.handleSearch("");
  await flush();
  assert.equal(sandbox.fileSearchActive, false);
  assert.equal(sandbox.searchQuery, "");
  assert.equal(getEl("fileSearchLoadMoreBar").style.display, "none");
  assert.equal(getEl("filePaginationBar").style.display, "");
  const dirCall = calls.fetch.find((call) => call.url.startsWith("/api/files?parentId="));
  assert.ok(dirCall, "clearing search must reload the current directory");
  assert.ok(dirCall.url.includes(encodeURIComponent("root-dir")) || dirCall.url.includes("root-dir"), dirCall.url);
  assert.equal(sandbox.currentRawFiles[0].fileId, "dir-1");
});

await check("search: error and expired-login states are surfaced instead of stale rows", async () => {
  {
    const { sandbox, getEl, timers } = createRuntime();
    sandbox.__fetchHandler = async () => jsonResponse({ error: "云端请求失败" }, 500);
    getEl("fileSearchInput").value = "x";
    sandbox.handleSearch("x");
    runPendingTimers(timers);
    await flush();
    assert.ok(getEl("fileTableBody").innerHTML.includes("搜索失败"), getEl("fileTableBody").innerHTML);
    assert.ok(getEl("fileTableBody").innerHTML.includes("云端请求失败"));
    assert.equal(sandbox.fileSearchLoading, false);
  }
  {
    const { sandbox, getEl, calls, timers } = createRuntime();
    sandbox.__fetchHandler = async () => jsonResponse({ error: "登录状态已失效，请重新登录", code: 401 }, 401);
    getEl("fileSearchInput").value = "x";
    sandbox.handleSearch("x");
    runPendingTimers(timers);
    await flush();
    assert.ok(getEl("fileTableBody").innerHTML.includes("立即扫码登录"));
    assert.equal(sandbox.fileSearchActive, false);
    assert.equal(sandbox.currentRawFiles.length, 0);
    assert.equal(calls.modals.length, 0, "login prompt is a button, not auto-modal");
  }
});

await check("rights: complete values render space/traffic/membership/capabilities without precision loss", () => {
  const { sandbox, getEl } = createRuntime();
  sandbox.renderAccountRights({
    status: "ok",
    reported: true,
    space: { reported: true, total: "20000000000000000000", used: "1048576", remaining: "19999999999895147744" },
    upload_traffic: { reported: true, total: "1073741824", used: "1048576", remaining: "1072693248" },
    high_speed_download_traffic: { reported: true, total: "1048576", remaining: "1048576" },
    membership: { reported: true, active: true, status: 2, expire_time: 1767225600 },
    capabilities: { reported: true, upload: true, share: false },
  });
  assert.equal(getEl("settingAccountRightsStatus").innerText, "权益信息：已同步");
  const spaceText = getEl("accountRightsSpace").innerText;
  assert.ok(spaceText.includes("总量 20000000000000000000 B"), spaceText);
  assert.ok(spaceText.includes("已用 1048576 B"), spaceText);
  assert.ok(spaceText.includes("剩余 19999999999895147744 B"), spaceText);
  assert.ok(getEl("accountRightsUploadTraffic").innerText.includes("1073741824 B"));
  assert.ok(getEl("accountRightsHighSpeedTraffic").innerText.includes("1048576 B"));
  assert.ok(getEl("accountRightsMembership").innerText.includes("会员已生效"));
  const cap = getEl("accountRightsCapabilities").innerText;
  assert.ok(cap.includes("upload: 支持"), cap);
  assert.ok(cap.includes("share: 不支持"), cap);
});

await check("rights: null/reported=false/partial/unauthorized values render 未提供 instead of 0", () => {
  const { sandbox, getEl } = createRuntime();
  sandbox.renderAccountRights({
    status: "ok",
    reported: false,
    space: null,
    upload_traffic: { reported: false, total: 0 },
    high_speed_download_traffic: null,
    membership: null,
    capabilities: { reported: null, total: 0 },
  });
  assert.equal(getEl("settingAccountRightsStatus").innerText, "权益信息：云端未提供权益数据");
  for (const id of [
    "accountRightsSpace",
    "accountRightsUploadTraffic",
    "accountRightsHighSpeedTraffic",
    "accountRightsMembership",
    "accountRightsCapabilities",
  ]) {
    assert.equal(getEl(id).innerText, "未提供", id);
  }

  sandbox.renderAccountRights({
    status: "partial",
    reported: true,
    space: { reported: true, total: "1000", used: "250", remaining: "750" },
    upload_traffic: null,
    high_speed_download_traffic: null,
    membership: null,
    capabilities: null,
  });
  assert.equal(getEl("settingAccountRightsStatus").innerText, "权益信息：部分接口暂不可用，未知项显示为未提供");
  assert.ok(getEl("accountRightsSpace").innerText.includes("1000 B"));
  assert.equal(getEl("accountRightsUploadTraffic").innerText, "未提供");

  sandbox.renderAccountRights({ status: "unauthorized", reported: false, error: "登录状态已失效" });
  assert.equal(getEl("settingAccountRightsStatus").innerText, "权益信息：登录状态已失效，请重新登录");
  assert.equal(getEl("accountRightsSpace").innerText, "未提供");
});

await check("rights: refresh calls /api/account/rights and handles 401 without fabricating values", async () => {
  const { sandbox, getEl, calls } = createRuntime();
  sandbox.__fetchHandler = async (url) => {
    if (url === "/api/account/rights") {
      return jsonResponse({ status: "ok", reported: true, space: { total: "2048", used: "1024" }, membership: { active: true } });
    }
    return jsonResponse({});
  };
  await sandbox.refreshAccountRights();
  assert.equal(calls.fetch[0].url, "/api/account/rights");
  assert.ok(getEl("accountRightsSpace").innerText.includes("2048 B"));
  assert.ok(getEl("accountRightsMembership").innerText.includes("会员已生效"));

  sandbox.__fetchHandler = async () => jsonResponse({ error: "需要验证 Web 访问密码" }, 401);
  await sandbox.refreshAccountRights();
  assert.equal(getEl("settingAccountRightsStatus").innerText, "权益信息：未登录，无法获取");
  assert.equal(getEl("accountRightsSpace").innerText, "未提供");
  assert.equal(getEl("accountRightsMembership").innerText, "未提供");
});

const failed = results.filter((result) => !result.ok);
console.log(`\n${results.length - failed.length}/${results.length} checks passed`);
if (failed.length > 0) process.exit(1);
