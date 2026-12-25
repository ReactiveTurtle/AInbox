// Authenticated local status GETs. Only exact configured credentials, kept in memory, never printed.
const { DatabaseSync } = require('node:sqlite');
const path = require('node:path');
const http = require('node:http');
const https = require('node:https');
const assert = require('node:assert/strict');
const { AsyncEntry } = require('../integrations/opencode/node_modules/@napi-rs/keyring');
if (!process.env.BOY_SCOUT_VERIFY_SESSION) throw new Error('Use invoke-verify.ps1');
async function get(origin, pathname, headers, body) {
  assert.ok(['http://127.0.0.1:5223', 'http://127.0.0.1:5220', 'https://api.telegram.org'].includes(origin));
  return new Promise((resolve, reject) => {
    const data = body === undefined ? undefined : JSON.stringify(body);
    const transport = origin.startsWith('https:') ? https : http;
    const request = transport.request(`${origin}${pathname}`, { method: body === undefined ? 'GET' : 'POST', agent: false,
      headers: { ...headers, ...(data === undefined ? {} : { 'content-type': 'application/json', 'content-length': Buffer.byteLength(data) }) } }, response => {
      if (response.statusCode !== 200) { response.resume(); resolve({ status: response.statusCode, value: null }); return; }
      let size = 0; const chunks = [];
      response.on('data', chunk => { size += chunk.length; if (size > 1024 * 1024) response.destroy(); else chunks.push(chunk); });
      response.on('error', reject);
      response.on('end', () => { try { resolve({ status: response.statusCode, value: JSON.parse(Buffer.concat(chunks).toString('utf8')) }); } catch { reject(new Error('Invalid status')); } });
    });
    request.setTimeout(5000, () => request.destroy(new Error('Local GET timeout')));
    request.on('error', reject); request.end(data);
  });
}
(async () => {
  const app = path.resolve(process.argv[2]);
  const db = new DatabaseSync(path.join(app, 'telegram/state/telegram-setup.sqlite3'), { readOnly: true, timeout: 5000 });
  let binding;
  try {
    assert.equal(db.prepare('PRAGMA application_id').get().application_id, 0x54475331);
    binding = db.prepare("SELECT json_extract(body,'$.profile') AS profile,json_extract(body,'$.controlOrigin') AS origin,json_extract(body,'$.origin') AS coreOrigin,json_extract(body,'$.registration.id') AS consumerId,json_extract(body,'$.bot.id') AS botId FROM setup WHERE id=1").get();
  } finally { db.close(); }
  assert.match(binding.profile, /^[a-f0-9]{64}$/i);
  assert.equal(binding.origin, 'http://127.0.0.1:5223');
  const entry = new AsyncEntry('AInbox Telegram Consumer', `v1/${binding.profile}/control`);
  const key = await entry.getPassword();
  assert.match(key, /^ainbox_control_[a-f0-9]{64}$/i);
  const control = await get(binding.origin, '/control/v1/status', { authorization: `Bearer ${key}`, 'x-ainbox-control-instance': binding.profile });
  assert.equal(control.status, 200);
  const value = control.value;
  assert.equal(value.instanceId, binding.profile);
  const result = { status: 'read-only-authenticated-control', worker: value.worker,
    registration: value.setup?.registration, recipientConfirmed: !!value.setup?.recipient,
    deliveryEnabled: value.setup?.delivery?.enabled, repliesEnabled: value.setup?.delivery?.repliesEnabled,
    workingWrites: 0, botCalls: 0, secretValuesReturned: false };
  if (process.argv.includes('--consumer')) {
    assert.equal(binding.coreOrigin, 'http://127.0.0.1:5220/');
    const consumerKey = await new AsyncEntry('AInbox Telegram Consumer', `v1/${binding.profile}/consumer`).getPassword();
    assert.match(consumerKey, /^ainbox_[a-f0-9]{64}$/i);
    const identity = await get(binding.coreOrigin.slice(0, -1), '/v1/consumers/current', { authorization: `Bearer ${consumerKey}` });
    result.consumer = { httpStatus: identity.status, identityMatches: identity.value?.id === binding.consumerId,
      revoked: identity.value ? identity.value.revokedAtMillis !== null : null };
  }
  if (process.argv.includes('--bot')) {
    const botKey = await new AsyncEntry('AInbox Telegram Consumer', `v1/${binding.profile}/bot`).getPassword();
    assert.match(botKey, /^\d+:[A-Za-z0-9_-]+$/);
    const identity = await get('https://api.telegram.org', `/bot${botKey}/getMe`, {}, {});
    result.bot = { httpStatus: identity.status, ok: identity.value?.ok === true,
      identityMatches: identity.value?.result?.id === binding.botId, isBot: identity.value?.result?.is_bot === true };
    result.botCalls = 1; result.messageSends = 0; result.updatesPolled = 0;
  }
  console.log(JSON.stringify(result));
})().catch(() => { console.error('Control status unavailable; credentials and diagnostics redacted'); process.exitCode = 1; });
