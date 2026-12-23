// Pure policy checks only. No browser, HTTP, storage or real credentials.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');
const ts = require('../web/node_modules/typescript');
if (!process.env.BOY_SCOUT_VERIFY_SESSION) throw new Error('Use invoke-verify.ps1');
const source = fs.readFileSync(path.join(__dirname, '../web/src/app/owner-session-policy.ts'), 'utf8');
const output = ts.transpileModule(source, { compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 } }).outputText;
const sandbox = { module: { exports: {} }, URL, Date, TextEncoder };
sandbox.exports = sandbox.module.exports;
vm.runInNewContext(output, sandbox, { filename: 'owner-session-policy.js' });
const policy = sandbox.module.exports;
const origin = 'http://127.0.0.1:5220';
const token = 'ainbox_' + 'a'.repeat(64); // Fixture only; never output a real token.
const now = 100000;
const receipt = { sessionToken: token, expiresAtMillis: now + 1000 };
const checks = [];
function check(name, run) { run(); checks.push(name); }
check('same exact origin admin only', () => {
  assert.ok(policy.ownerAdminUrl('/admin/inbox?limit=10', origin));
  assert.ok(policy.ownerAdminUrl(origin + '/admin/auth/login', origin));
});
check('no external, protocol, port or v1 leakage', () => {
  for (const url of ['/v1/inbox', '/admin/../v1/inbox', 'http://127.0.0.1:5221/admin/session', 'https://127.0.0.1:5220/admin/session', '//evil.example/admin/session', 'http://x@127.0.0.1:5220/admin/session']) assert.equal(policy.ownerAdminUrl(url, origin), null);
});
check('exact token and receipt format', () => {
  assert.ok(policy.validOwnerReceipt(receipt, now));
  for (const value of [{ ...receipt, sessionToken: 'invalid' }, { ...receipt, extra: true }, { ...receipt, expiresAtMillis: now + .5 }, { ...receipt, expiresAtMillis: now }, { ...receipt, expiresAtMillis: now + 13 * 60 * 60_000 }]) assert.equal(policy.validOwnerReceipt(value, now), false);
});
check('case is preserved and surrounding whitespace is rejected', () => {
  assert.ok(policy.validOwnerCredentials('Owner', 'fixture password'));
  assert.ok(policy.validOwnerCredentials('owner', 'fixture password'));
  assert.equal(policy.validOwnerCredentials(' Owner', 'fixture password'), false);
  assert.equal(policy.validOwnerCredentials('Own\ner', 'fixture password'), false);
});
check('Unicode character and byte bounds; no password trim', () => {
  assert.ok(policy.validOwnerCredentials('Владелец', '😀'.repeat(128)));
  assert.ok(policy.validOwnerCredentials('Owner', ' '.repeat(12)));
  assert.equal(policy.validOwnerCredentials('Owner', 'x'.repeat(11)), false);
  assert.equal(policy.validOwnerCredentials('Owner', '😀'.repeat(129)), false);
});
check('password validation returns specific issues without changing Unicode bounds', () => {
  assert.equal(policy.ownerPasswordIssue(''), 'required');
  assert.equal(policy.ownerPasswordIssue('x'.repeat(11)), 'short');
  assert.equal(policy.ownerPasswordIssue('x'.repeat(129)), 'long');
  for (const password of ['x'.repeat(12), 'x'.repeat(128), '😀'.repeat(128), ' '.repeat(12)])
    assert.equal(policy.ownerPasswordIssue(password), null);
});
console.log(`Owner auth policy: ${checks.length} checks passed`);
