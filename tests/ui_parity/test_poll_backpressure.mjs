// Isolated virtual-time transport. Execute the shipped functions rather than a copy.
import fs from 'node:fs';
import assert from 'node:assert/strict';
import vm from 'node:vm';

const html = fs.readFileSync(new URL('../../assets/web/index.html', import.meta.url), 'utf8');
function source(name) {
  const match = html.match(new RegExp(`^    (?:async )?function ${name}\\([^]*?^    }`, 'm'));
  assert.ok(match, name);
  return match[0];
}

function page() {
  const timers = new Map(), requests = new Map();
  const renders = [0, 0];
  let seq = 0, now = 0;
  const ctx = vm.createContext({
    currentView: 'offline', currentTransferType: 'download',
    document: {hidden: false, getElementById: () => null},
    isWebAuthLocked: false, hasBootstrappedData: true, transferPollSeq: 0,
    allOfflineTasks: [], AbortController,
    renderGlobalSpeed: () => renders[0]++, updateOfflineSummary() {},
    renderOfflineTasks: () => renders[1]++,
    setTimeout(fn, delay) { timers.set(++seq, {fn, due: now + delay}); return seq; },
    clearTimeout(key) { timers.delete(key); },
    fetch(url) {
      const header = url.includes('summary');
      const key = header ? 'header' : 'cloud';
      assert.ok(!requests.has(key), `overlapping ${key}`);
      // Deliberately ignore AbortSignal: late responses must fail the generation check.
      return new Promise(resolve => {
        requests.set(key, now);
        ctx.setTimeout(() => {
          requests.delete(key);
          resolve({ok: true, json: async () => ({list: [{taskId: 'a'}], activeCount: 2})});
        }, header ? 2000 : 6000);
      });
    }
  });
  vm.runInContext(['updateGlobalSpeed', 'loadCloudTasks', 'offlineTaskNumber', 'offlineTaskIdOf', 'normalizeOfflineTask', 'offlineTaskListOf', 'offlineLoadErrorState', 'installTransferPolling'].map(source).join('\n')
    + '\nMath.random = () => 0.5; installTransferPolling();', ctx);
  async function advance(until) {
    for (;;) {
      const [key, next] = [...timers].sort((a, b) => a[1].due - b[1].due)[0] || [];
      if (!next || next.due > until) break;
      timers.delete(key);
      now = next.due;
      next.fn();
      await new Promise(r => setImmediate(r));
    }
    now = until;
  }
  return async () => {
    ctx.updateGlobalSpeed(); ctx.loadCloudTasks();
    await advance(1200);
    ctx.updateGlobalSpeed(); ctx.loadCloudTasks();
    assert.equal(requests.size, 2);
    await advance(2000);
    assert.deepEqual(renders, [1, 0]);
    await advance(5000);
    ctx.loadCloudTasks();
    assert.equal(requests.get('cloud'), 0);
    await advance(6000);
    assert.deepEqual(renders, [2, 1]);
    await advance(11600);
    assert.equal(requests.size, 2);
    const before = [...renders];
    ctx.currentView = 'files'; ctx.resetTransferPolling();
    ctx.document.hidden = true; ctx.resetTransferPolling();
    await advance(60000);
    assert.deepEqual(renders, before);
    assert.equal(timers.size, 0);
    assert.equal(requests.size, 0);
    ctx.document.hidden = false; ctx.resetTransferPolling();
    await advance(62000);
    ctx.isWebAuthLocked = true; ctx.resetTransferPolling();
    await advance(90000);
    assert.equal(timers.size, 0);
    assert.deepEqual(renders, before);
  };
}
for (const count of [1, 10, 50]) {
  await Promise.all(Array.from({length: count}, () => page()()));
  console.log(`pages=${count} peak/endpoint=1, delays=2s/6s, hidden and locked stopped`);
}
