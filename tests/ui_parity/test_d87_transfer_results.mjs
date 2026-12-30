import fs from 'node:fs';
import vm from 'node:vm';
import assert from 'node:assert/strict';

const html = fs.readFileSync(new URL('../../assets/web/index.html', import.meta.url), 'utf8');
const code = html.slice(html.indexOf('async function cancelTransfer('),
  html.indexOf('// ================= VIEW: OFFLINE TASKS'));

async function run(action, status, data, expected = false) {
  const messages = [];
  let refreshed = false;
  const context = {
    showToast: m => messages.push(m), alert: m => messages.push(m),
    loadTransfers: () => { refreshed = true; }, closeModal() {},
    document: { getElementById: () => ({ checked: true }) },
    fetch: async (url, options) => {
      if (action === 'cancelTransfer') {
        assert.equal(url, '/api/transfers/cancel');
        assert.equal(JSON.parse(options.body).reportResult, true);
      }
      if (!status) throw new Error('network');
      return { ok: status === 200, status, json: async () => data };
    }
  };
  const id = action === 'clear' ? '__ALL_DONE__' : 'a';
  const method = ['clear', 'delete'].includes(action) ? 'confirmDeleteTransfer' : action;
  await vm.runInNewContext(`${code}\npendingDeleteTransferId='${id}';${method}('a')`, context);
  assert.equal(messages.length, 1);
  assert.equal(/^(已|任务已)/.test(messages[0]), expected, `${action}/${status}: ${messages}`);
  assert.ok(refreshed);
  return messages[0];
}

const success = { success: true, deleted: true, cleared: 1, cancelled: 1 };
for (const action of ['cancelTransfer', 'retryTransfer', 'cancelAllTransfers', 'clear', 'delete']) {
  for (const status of [0, 400, 401, 500]) await run(action, status, success);
  await run(action, 200, { success: false });
  await run(action, 200, null);
  await run(action, 200, success, true);
}
for (const action of ['clear', 'delete', 'cancelAllTransfers', 'cancelTransfer']) {
  await run(action, 200, { success: true, deleted: false, cleared: 0, cancelled: 0 });
}
assert.doesNotMatch(await run('delete', 200, { ...success, fileDeleted: false }, true), /及 NAS/);
assert.match(await run('delete', 200, { ...success, fileDeleted: true }, true), /及 NAS/);
assert.match(await run('delete', 200, { ...success, fileDeleted: true, fileDeleteStatus: 'deleted' }, true), /及 NAS 本地文件$/);
assert.match(await run('delete', 200, { ...success, fileDeleted: true, fileDeleteStatus: 'cleaned' }, true), /临时文件已清理/);
const skipped = await run('delete', 200, { ...success, fileDeleted: false, fileDeleteStatus: 'skipped', fileDeleteReason: '目标文件已被修改或替换，无法确认归属，未删除' }, true);
assert.match(skipped, /未删除.*原因.*修改或替换/);
assert.doesNotMatch(skipped, /及 NAS/);
assert.match(await run('delete', 200, { ...success, fileDeleted: false, fileDeleteStatus: 'none', fileDeleteReason: '未发现可删除的本地文件' }, true), /未发现可删除的本地文件/);
assert.match(await run('delete', 200, { ...success, fileDeleted: true, fileDeleteStatus: 'partial', fileDeleteReason: '目标路径存在既有文件，未删除' }, true), /部分.*原因/);
assert.match(await run('delete', 200, { ...success, fileDeleted: false, fileDeleteStatus: 'failed', fileDeleteReason: '权限不足' }, true), /删除失败.*权限不足/);
assert.match(await run('clear', 200, { ...success, cleared: 3, filesDeleted: 2 }, true), /2 个/);
assert.match(await run('clear', 200, { ...success, cleared: 2, filesDeleted: 1, fileDeleteStatus: 'partial', fileDeleteReason: '缺少已交付文件校验凭据' }, true), /1 个.*校验凭据/);
console.log('D87 transfer results OK');
