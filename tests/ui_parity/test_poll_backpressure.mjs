// Isolated virtual-time transport. Execute the shipped functions, not a copy of their logic.
import fs from 'node:fs';
import assert from 'node:assert/strict';
import vm from 'node:vm';
const html = fs.readFileSync(new URL('../../assets/web/index.html', import.meta.url),'utf8');
function source(name) {
  const match=html.match(new RegExp(`^    (?:async )?function ${name}\\([^]*?^    }`, 'm'));
  assert.ok(match,name);
  return match[0];
}
for (const count of [1,10,50]) {
  const pages = Array.from({length: count}, () => {
    const timers=new Map(), requests=new Map();
    let id=0, renders=0, clouds=0;
    const ctx=vm.createContext({
      currentView:'offline', currentTransferType:'download', document:{hidden:false,getElementById:()=>null},
      isWebAuthLocked:false, hasBootstrappedData:true, transferPollSeq:0, allOfflineTasks:[], AbortController,
      renderGlobalSpeed:()=>renders++, updateOfflineSummary(){}, renderOfflineTasks:()=>clouds++,
      setTimeout(fn,delay) {timers.set(++id,{fn,delay});return id;}, clearTimeout(key){timers.delete(key);},
      fetch(url){ const key=url.includes('summary')?'header':'cloud'; assert.ok(!requests.has(key),`overlapping ${key}`);return new Promise(resolve=>requests.set(key,resolve)); }
    });
    vm.runInContext(['updateGlobalSpeed','loadCloudTasks'].map(source).join('\n'),ctx);
    ctx.updateGlobalSpeed();ctx.loadCloudTasks();
    return {ctx,timers,requests,stats:()=>[renders,clouds]};
  });
  for(const {ctx,requests,stats,timers} of pages) {
    // A 2s response spans the old 1.2s tick; 6s spans the old cloud tick.
    const first=[...requests.values()];
    const late=[ctx.updateGlobalSpeed(),ctx.loadCloudTasks()];
    assert.equal(requests.size,2);
    assert.deepEqual([...requests.values()], first);
    for(const resolve of first) resolve({ok:true,json:async()=>({list:[{taskId:'a'}],activeCount:2})});
    requests.clear();
    await Promise.all(late); await new Promise(r=>setImmediate(r));
    assert.deepEqual(stats(),[1,1]);
    vm.runInContext(source('installTransferPolling')+'\ninstallTransferPolling();',ctx);
    for(const timer of [...timers.values()]) timer.fn();
    assert.equal(requests.size,2);
    ctx.document.hidden=true;
    ctx.resetTransferPolling();
    for(const resolve of requests.values()) resolve({ok:true,json:async()=>({list:[]})});
    requests.clear();
    await new Promise(r=>setImmediate(r));
    assert.deepEqual(stats(),[1,1]);
    assert.equal(timers.size,0);
  }
  console.log(`pages=${count} peak/endpoint=1, delayed results rendered, hidden stopped`);
}
