// Real embedded functions, synthetic DOM and fetch only.
import assert from 'node:assert/strict';
import fs from 'node:fs';
import vm from 'node:vm';
const html = fs.readFileSync(new URL('../../assets/web/index.html', import.meta.url), 'utf8');
assert.match(html, /id="batchOrganizeBtn"/);
assert.equal(html.match(/onclick="[^"]*openFileOrganizer\(this.dataset.fileid\)/g)?.length, 2);
const source = html.slice(html.indexOf('// FILE ORGANIZER START'), html.indexOf('// FILE ORGANIZER END'));
const nodes = new Map();
const el = id => {
  if (!nodes.has(id)) nodes.set(id, {id, style: {}, open:false, showModal(){ this.open=true; }, close(){this.open=false;}, focus(){}});
  return nodes.get(id);
};
const calls = [];
const replies = [];
let refresh = 0;
const ctx = vm.createContext({AbortController,document:{getElementById:el},currentView:'files',currentParentId:'',
  fileSearchActive:false, currentRawFiles:[{fileId:'a',fileName:'<unsafe>'},{fileId:'b',fileName:'dir'}],
  selectedFileIds:new Set(['a','b']), isFileSelected:id=>ctx.selectedFileIds.has(id),
  escapeHtml:s=>String(s).replaceAll('<','&lt;'), formatDate:s=>String(s),formatBytes:s=>`${s} B`,
  loadFiles:()=>refresh++, runFileSearch:()=>refresh++, renderFileList:()=>{}, showToast:()=>{},
  alert:()=>{},confirm:()=>true, setTimeout:f=>f(), queueMicrotask,
  cloudTreeData:{}, cloudFolderParents:{}, cloudTreeExpanded:{},
  openCloudFolderPickerModal:cb=>{ctx.pick=cb;},
  fetch:async (path,opts)=>{calls.push([path,JSON.parse(opts.body)]);const results = replies.shift();return {ok:true,json:async()=>({results})};}});
vm.runInContext(source,ctx);
ctx.openFileOrganizer();
assert.equal(el('fileOrganizer').open,true);
assert.equal(calls.length,0);
assert.ok(!el('organizeItems').innerHTML.includes('<unsafe>'));
el('organizeName0').value='new';el('organizeName1').value='dir';
ctx.confirm=()=>false;
await ctx.renameOrganizedFiles();
assert.equal(calls.length,0);
ctx.confirm=()=>true;
replies.push([{fileId:'a',name:'new',state:'completed'}]);
await ctx.renameOrganizedFiles();
assert.deepEqual(calls.shift(),['/api/files/rename',{items:[{fileId:'a',newName:'new'}]}]);
assert.equal(refresh,1);
ctx.openFileOrganizer('b');
replies.push([{fileId:'b',state:'completed',fileInfo:{fileName:'<unsafe>',fileId:'b',resType:2},sizeInfo:{size:12,subFileCount:2}}]);
await ctx.showOrganizedDetails();
assert.deepEqual(calls.shift(),['/api/files/detail',{fileIds:['b']}]);
assert.ok(!el('organizeItems').innerHTML.includes('<unsafe>'));
assert.match(el('organizeItems').innerHTML,/12 B/);
ctx.openFileOrganizer('b');
ctx.chooseCopyTarget();
assert.equal(calls.length,0);
replies.push([{fileId:'b',state:'submitted',taskId:'job'}],[{taskId:'job',state:'running'}],[{taskId:'job',state:'completed'}]);
await ctx.pick('dest','target');
assert.deepEqual(calls,[['/api/files/copy',{fileIds:['b'],targetParentId:'dest'}],['/api/files/copy-status',{taskId:'job'}],['/api/files/copy-status',{taskId:'job'}]]);
assert.equal(refresh,2);
assert.match(el('organizeItems').innerHTML,/已完成/);
// Stop during a poll delay. A stale timer must not query, even after resume.
calls.length = 0;
ctx.openFileOrganizer('a');
ctx.chooseCopyTarget();
let wake;
ctx.setTimeout = f => { wake = f; };
replies.push([{fileId:'a',state:'submitted',taskId:'second'}]);
const inflight = ctx.pick('','root');
await new Promise(resolve => setImmediate(resolve));
ctx.closeFileOrganizer();
assert.equal(el('organizeResume').hidden,false);
assert.match(el('organizeStatus').textContent,/不会取消/);
ctx.setTimeout = f=>f();
replies.push([{taskId:'second',state:'unknown',error:'<unsafe>'}]);
await ctx.trackOrganizedCopies();
wake(); await inflight;
assert.equal(el('organizeResume').hidden,false);
assert.ok(!el('organizeItems').innerHTML.includes('<unsafe>'));
replies.push([{taskId:'second',state:'failed',error:'冲突',code:'COPY_FAILED'}]);
await ctx.trackOrganizedCopies();
assert.match(el('organizeItems').innerHTML,/冲突/);
assert.equal(calls.length,3);
assert.equal(calls.filter(([path])=>path.endsWith('/copy')).length,1);
ctx.closeFileOrganizer();
assert.equal(el('fileOrganizer').open,false);
ctx.openFileOrganizer('a');
ctx.fetch = (_path,opts)=>new Promise((_,reject)=>opts.signal.addEventListener('abort',()=>reject(new Error('abort'))));
const reading = ctx.showOrganizedDetails();
ctx.closeFileOrganizer();
await reading;
assert.match(el('organizeStatus').textContent,/已停止/);
ctx.closeFileOrganizer();
assert.match(html,/cloud-tree-node [^>]*tabindex="0"/);
assert.match(html,/cloud-tree-node [^>]*onkeydown=/);
console.log('File organizer: selection, confirmation, escaped detail, async copy, stop/resume and refresh passed');
