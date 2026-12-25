// Explicit owner-approved recovery through the existing control API, not a journal reset.
const { DatabaseSync } = require('node:sqlite');
const { AsyncEntry } = require('../integrations/opencode/node_modules/@napi-rs/keyring');
const http = require('node:http');
const fs = require('node:fs');
const path = require('node:path');
const assert = require('node:assert/strict');
if (!process.env.BOY_SCOUT_VERIFY_SESSION || !process.argv.includes('--apply')) throw new Error('Use invoke-verify.ps1 and explicit --apply');
const app = path.resolve(process.argv[2]), output = path.resolve(process.argv[3]);
assert.ok(output.startsWith(path.resolve(__dirname, '../artifacts/telegram-question-runtime') + path.sep));
fs.mkdirSync(output, { recursive: false });
const receipt = { status: 'started', requestStarted: false, processRestarts: 0, journalReset: false, manualAnswerReplay: false };
const save = () => fs.writeFileSync(path.join(output, 'receipt.json'), JSON.stringify(receipt, null, 2));
save();
function state() {
  const db = new DatabaseSync(path.join(app, 'telegram/state/telegram-consumer.sqlite3'), { readOnly: true, timeout: 5000 });
  try {
    assert.equal(db.prepare('PRAGMA application_id').get().application_id, 0x54474331);
    return db.prepare('SELECT enabled,replies_enabled,cutoff,replies_since,reply_offset FROM adapter').get();
  } finally { db.close(); }
}
(async () => {
  const db = new DatabaseSync(path.join(app, 'telegram/state/telegram-setup.sqlite3'), { readOnly: true, timeout: 5000 });
  let binding;
  try {
    assert.equal(db.prepare('PRAGMA application_id').get().application_id, 0x54475331);
    binding = db.prepare("SELECT json_extract(body,'$.profile') AS profile,json_extract(body,'$.controlOrigin') AS origin FROM setup WHERE id=1").get();
  } finally { db.close(); }
  assert.match(binding.profile, /^[a-f0-9]{64}$/i); assert.equal(binding.origin, 'http://127.0.0.1:5223');
  const key = await new AsyncEntry('AInbox Telegram Consumer', `v1/${binding.profile}/control`).getPassword();
  assert.match(key, /^ainbox_control_[a-f0-9]{64}$/i);
  const request = (method, endpoint, body) => new Promise((resolve, reject) => {
    const data = body === undefined ? undefined : JSON.stringify(body);
    const req = http.request(`${binding.origin}${endpoint}`, { method, agent: false, headers: {
      authorization: `Bearer ${key}`, 'x-ainbox-control-instance': binding.profile,
      ...(data === undefined ? {} : { 'content-type': 'application/json', 'content-length': Buffer.byteLength(data) }),
    } }, response => {
      if (response.statusCode !== 200) { response.resume(); reject(new Error('Control operation refused')); return; }
      const chunks = []; let size = 0;
      response.on('data', chunk => { size += chunk.length; if (size > 1024 * 1024) response.destroy(); else chunks.push(chunk); });
      response.on('error', reject);
      response.on('end', () => { try { resolve(JSON.parse(Buffer.concat(chunks).toString('utf8'))); } catch { reject(new Error('Invalid control result')); } });
    });
    req.setTimeout(60_000, () => req.destroy(new Error('Control timeout'))); req.on('error', reject); req.end(data);
  });
  const before = await request('GET', '/control/v1/status');
  assert.equal(before.instanceId, binding.profile);
  assert.equal(before.setup.delivery.enabled, true); assert.equal(before.setup.delivery.repliesEnabled, true);
  if (before.worker?.active === true) { receipt.status = 'already-running-no-write'; save(); return; }
  assert.deepEqual(before.worker, { active: false, lastError: 'unauthorized' });
  const stored = state(); assert.equal(stored.enabled, 1); assert.equal(stored.replies_enabled, 1);
  receipt.requestStarted = true; receipt.operation = 'PUT existing replies=true'; receipt.before = stored; save();
  const result = await request('PUT', '/control/v1/replies', { enabled: true });
  assert.equal(result.delivery.enabled, true); assert.equal(result.delivery.repliesEnabled, true);
  const after = state();
  for (const field of ['enabled', 'replies_enabled', 'cutoff', 'replies_since']) assert.equal(after[field], stored[field]);
  assert.ok(after.reply_offset >= stored.reply_offset);
  const observed = await request('GET', '/control/v1/status');
  assert.equal(observed.instanceId, binding.profile);
  receipt.after = after; receipt.worker = observed.worker;
  receipt.status = observed.worker?.active === true ? 'resume-accepted-worker-active' : 'resume-accepted-worker-not-active';
  save(); console.log(JSON.stringify({ status: receipt.status, worker: receipt.worker, settingsPreserved: true, processRestarts: 0, journalReset: false, evidence: output }));
})().catch(() => {
  receipt.status = 'failed-or-unknown-do-not-repeat'; save();
  console.error('Worker recovery not confirmed; inspect saved outcome/status without repeating PUT'); process.exitCode = 1;
});
