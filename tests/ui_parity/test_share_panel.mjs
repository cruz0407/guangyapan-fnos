// Same isolated, offline Chrome harness as test_mobile_layout.mjs. No account or NAS.
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { existsSync, mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { setTimeout as wait } from 'node:timers/promises';

const bin = process.env.CHROME_BIN || ['C:/Program Files/Google/Chrome/Application/chrome.exe', '/usr/bin/google-chrome', '/usr/bin/chromium'].find(p => existsSync(p));
if (!bin) { console.log('Set CHROME_BIN to run share panel checks'); process.exit(0); }
const profile = mkdtempSync(join(tmpdir(), 'gyp-share-'));
const chrome = spawn(bin, ['--headless=new', '--no-first-run', '--disable-background-networking', '--disable-extensions', '--remote-debugging-port=0', `--user-data-dir=${profile}`, 'about:blank'], {stdio:'ignore'});
let socket;
try {
  const portFile = join(profile,'DevToolsActivePort');
  for (let i=0; i<150 && !existsSync(portFile); i++) await wait(100);
  const port = Number(readFileSync(portFile,'utf8').split('\n')[0]);
  const tabs = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
  socket = new WebSocket(tabs.find(t=>t.type==='page').webSocketDebuggerUrl);
  await once(socket, 'open');
  let seq = 0;
  async function send(method, params={}) {
    const id = ++seq;
    return new Promise((resolve, reject) => {
      socket.onmessage = ({data}) => {
        const reply = JSON.parse(data);
        if (reply.id === id) reply.error ? reject(Error(reply.error.message)) : resolve(reply.result);
      };
      socket.send(JSON.stringify({id,method,params}));
    });
  }
  async function js(expression) {
    const r = await send('Runtime.evaluate',{expression,returnByValue:true,awaitPromise:true});
    if (r.exceptionDetails) throw Error(r.exceptionDetails.exception?.description || r.exceptionDetails.text);
    return r.result.value;
  }
  const html = readFileSync(new URL('../../assets/web/index.html',import.meta.url),'utf8')
    .replace('    bootstrapApp();','    ensureAccessibleFormLabels();').replace(/<script src=.*?<\/script>/,'');
  await send('Network.enable');
  await send('Network.setBlockedURLs',{urls:['http://*','https://*']});
  await send('Emulation.setDeviceMetricsOverride',{width:320,height:568,mobile:true,deviceScaleFactor:2});
  await js(`window.fetch=()=>new Promise(()=>{});window.setInterval=()=>0; document.write(${JSON.stringify(html)}); document.close()`);
  await js(`
    const calls = [], pending = [];
    const mockUrl = 'https://www.guangyapan.com/s/mock';
    window.fetch = async (url, opts) => {
      const action = url.split('/').pop();
      const body = JSON.parse(opts.body);
      calls.push({action,body,method:opts.method});
      const response = data => ({ok:!data.error,json:async()=>data});
      if (action==='create') return response({title:'file',shareUrl:mockUrl});
      if (body.keyword==='delay') return new Promise(resolve=>pending.push(()=>resolve(response({items:[]}))));
      if (action==='search' || action==='roots') return response({page:body.page||0, has_more:!body.page, items:[{id:'item'+(body.page||0), name:'<img src=x onerror=alert(1)>'}]});
      if (action==='save') return response({task_id:'receipt',state:'SUBMITTED'});
      if (action==='status') return response(calls.filter(c=>c.action==='status').length===1 ? {error:'暂无法查询'} : {state:'COMPLETED'});
      throw Error('Unexpected request');
    };
    function fits() {
      const modal = shareModal.querySelector('.modal'), rect = modal.getBoundingClientRect();
      return rect.top>=0 && rect.bottom<=innerHeight+1 && modal.clientWidth>=modal.scrollWidth-1;
    }
    selectedFileIds.add('file');updateBatchSelectionUI();
  `);
  assert.equal(await js(`createShareBtn.click(); shareModal.contains(document.activeElement) && fits()`),true);
  assert.equal(await js(`shareKind.value='2';sharePanel.kind();shareCustom.value='-';sharePanel.create();calls.length`),0);
  assert.equal(await js(`shareKind.value='0';sharePanel.kind();sharePanel.create().then(()=>shareOutput.value==='file\\n'+mockUrl)`),true);
  assert.equal(await js(`closeModal('shareModal');!document.querySelector('#shareOutput')`),true);
  await js(`document.querySelector('[onclick="sharePanel.open(false)"]').click(); shareUrlInput.value=mockUrl;shareKeyword.value='query';sharePanel.list(false)`);
  assert.equal(await js(`fits() && !shareItems.querySelector('img') && !shareMore.hidden`),true);
  await js(`shareItems.querySelector('input').click();sharePanel.list(true)`);
  assert.equal(await js(`shareItems.querySelectorAll('input').length`),2);
  await js(`sharePanel.selectAll();openCloudFolderPickerModal=cb=>cb('folder','目录');sharePanel.pick();Promise.all([sharePanel.save(),sharePanel.save()])`);
  assert.deepEqual(await js(`calls.filter(c=>c.action==='save')`),[{action:'save',method:'POST',body:{share_url:'https://www.guangyapan.com/s/mock',remote_ids:['item0','item1'],target_parent_id:'folder'}}]);
  for (let i=0; i<60 && await js('shareResume.hidden'); i++) await wait(50);
  assert.equal(await js(`!shareResume.hidden && shareInputs.disabled`),true);
  assert.equal(await js(`sharePanel.poll().then(()=>shareNotice.textContent.includes('转存完成'))`),true);
  assert.equal(await js(`calls.filter(c=>c.action==='save').length`),1);
  await js(`closeModal('shareModal');sharePanel.open(false);shareUrlInput.value=mockUrl;shareKeyword.value='delay';const late = sharePanel.list(false);closeModal('shareModal');sharePanel.open(false);pending.pop()();late`);
  assert.equal(await js(`shareUrlInput.value==='' && !shareItems.children.length && !shareInputs.disabled`),true);
  assert.equal(await js(`document.dispatchEvent(new KeyboardEvent('keydown',{key:'Escape',bubbles:true}));!document.querySelector('#shareModal')`),true);
  console.log('ok - mobile create, search paging, selection, no duplicate save, status retry, close and late replies');
} finally {
  // Let Chrome flush its profile and release child process locks on Windows.
  if (socket?.readyState===WebSocket.OPEN) {
    socket.send(JSON.stringify({id:0,method:'Browser.close'}));
  }
  socket?.close();
  const stopped=()=>chrome.exitCode!==null || chrome.signalCode!==null;
  for (let i=0; i<50 && !stopped(); i++) await wait(100);
  if (!stopped()) {
    const exited=once(chrome,'exit');
    chrome.kill(); await exited;
  }
  rmSync(profile,{recursive:true,force:true,maxRetries:20,retryDelay:100});
}
