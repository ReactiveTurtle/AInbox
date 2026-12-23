// Frontend-only verification: copied retained SQLite core, never the installed process/DB.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const net = require('node:net');
const { spawn } = require('node:child_process');
const { createHash } = require('node:crypto');
const { once } = require('node:events');
if (!process.env.BOY_SCOUT_VERIFY_SESSION) throw new Error('Use invoke-verify.ps1');
const [modulePath, ui, output] = process.argv.slice(2);
const root = path.resolve(__dirname, '..');
const candidate = path.join(root, 'artifacts/owner-auth/ITR093-auth-faults/39505439ca9a4eb09e4b129e74c202b1/default-candidate/ainbox.exe');
const expected = '35293d071b89b292dc96c1ba68ccea1e13b47d9cb84990122ae1aebff24e8056';
const hash = file => createHash('sha256').update(fs.readFileSync(file)).digest('hex');
const delay = ms => new Promise(resolve => setTimeout(resolve, ms));
const children = [];
const receipt = { status: 'failed', scope: 'copied retained core + fresh SQLite + new Angular; no installed lifecycle or data', stages: [], cleanup: [] };
async function port() {
  const listener = net.createServer();
  await new Promise((resolve, reject) => { listener.once('error', reject); listener.listen(0, '127.0.0.1', resolve); });
  const value = listener.address().port;
  await new Promise(resolve => listener.close(resolve));
  return value;
}
async function core(name) {
  const directory = path.join(output, name);
  fs.mkdirSync(directory);
  const exe = path.join(directory, 'ainbox.exe');
  fs.copyFileSync(candidate, exe);
  assert.equal(hash(exe), expected);
  const address = `127.0.0.1:${await port()}`;
  const env = { ...process.env };
  for (const key of Object.keys(env)) if (/^(AINBOX_|CARGO_)/.test(key)) delete env[key];
  env.AINBOX_UI_DIR = ui;
  env.AINBOX_LOG_DIRECTORY = path.join(directory, 'logs');
  const child = spawn(exe, ['serve-core', address], { cwd: directory, env, windowsHide: true, stdio: 'ignore' });
  children.push({ child, role: name });
  await once(child, 'spawn');
  const origin = `http://${address}`;
  const deadline = Date.now() + 20000;
  while (Date.now() < deadline) {
    assert.equal(child.exitCode, null, 'own core exited before readiness');
    assert.equal(child.signalCode, null, 'own core terminated before readiness');
    try { if ((await fetch(origin + '/health', { signal: AbortSignal.timeout(1000) })).status === 200) {
      receipt.stages.push({ role: name, pid: child.pid, origin, executableSha256: expected });
      return origin;
    } } catch { /* bounded own-fixture readiness only */ }
    await delay(100);
  }
  throw new Error('Own copied core readiness exceeded 20 seconds');
}
async function stop(owned) {
  const { child, role } = owned;
  if (child.exitCode === null && child.signalCode === null) {
    const exited = once(child, 'exit');
    if (role === 'browser-checker') child.stdin.write('cancel\n');
    else child.kill();
    const done = await Promise.race([exited.then(() => true), delay(7000).then(() => false)]);
    if (!done) {
      // Only this still-live Child handle's process tree, never process-name cleanup.
      const killer = spawn('taskkill.exe', ['/PID', String(child.pid), '/T', '/F'], { windowsHide: true, stdio: 'ignore' });
      await once(killer, 'exit');
      await exited;
    }
  }
  assert.ok(child.exitCode !== null || child.signalCode !== null, 'own child not reaped');
  receipt.cleanup.push({ role, pid: child.pid, exited: true });
}
async function checker(script, args, folder) {
  const directory = path.join(output, folder);
  fs.mkdirSync(directory);
  const log = fs.openSync(path.join(directory, 'checker.log'), 'wx');
  let child;
  try {
    child = spawn(process.execPath, [path.join(root, 'scripts', script), modulePath, ...args, directory], { cwd: root, windowsHide: true, stdio: ['pipe', log, log] });
  } finally { fs.closeSync(log); }
  const owned = { child, role: 'browser-checker' };
  children.push(owned);
  const exited = once(child, 'exit');
  let timer;
  try {
    const result = await Promise.race([exited, new Promise((_, reject) => { timer = setTimeout(() => reject(new Error(`${script} exceeded 180 seconds`)), 180000); })]);
    assert.equal(result[0], 0, `${script} failed; see its redacted receipt`);
  } finally { clearTimeout(timer); }
  const report = JSON.parse(fs.readFileSync(path.join(directory, folder === 'runtime' ? 'browser-receipt.json' : 'fault-browser-receipt.json')));
  assert.equal(report.status, 'passed');
  assert.equal(report.chromeExited, true);
  assert.equal(report.profileRemoved, true);
  receipt.stages.push({ role: folder, status: 'passed', chromeExited: true, profileRemoved: true });
}
(async () => {
  try {
    assert.equal(hash(candidate), expected);
    assert.ok(fs.existsSync(path.join(ui, 'index.html')));
    const origin = await core('core');
    const second = await core('second-core');
    await checker('check-owner-auth-runtime.cjs', [origin, second], 'runtime');
    await checker('check-owner-auth-faults.cjs', [ui], 'faults');
    receipt.status = 'passed';
  } catch (error) {
    receipt.error = String(error.message).replace(/ainbox_[a-f0-9]{64}/g, '[REDACTED]');
    process.exitCode = 1;
  } finally {
    for (const owned of children.reverse()) {
      try { await stop(owned); }
      catch { receipt.status = 'failed'; receipt.cleanupError = 'Could not confirm own process cleanup'; process.exitCode = 1; }
    }
    fs.writeFileSync(path.join(output, 'runtime-receipt.json'), JSON.stringify(receipt, null, 2));
    console.log(JSON.stringify({ status: receipt.status, evidence: output, installedTouched: false }));
  }
})().catch(() => { console.error('Auth screen fixture setup failed'); process.exitCode = 1; });
