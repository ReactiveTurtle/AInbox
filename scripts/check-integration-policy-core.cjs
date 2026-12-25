// Real Angular/HTTP/SQLite/production source; ONLY native ctx and secret store are stubs.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const net = require('node:net');
const { pathToFileURL } = require('node:url');
if (!process.env.BOY_SCOUT_VERIFY_SESSION) throw new Error('Official verification required');
const [modulePath, origin, grantFile, output] = process.argv.slice(2);
const { chromium } = require(modulePath);
const redact = value => String(value).replace(/ainbox_[a-f0-9]{64}/g, '[REDACTED]');
const cleanupError = error => ({
  code: String(error.code ?? error.name ?? 'Error'),
  message: redact(error.message ?? error).split(/\r?\n/, 1)[0].replace(/(?:https?|wss?):\/\/\S+/gi, '[REDACTED URL]').replace(/Bearer\s+\S+/gi, 'Bearer [REDACTED]').replace(/--.*$/, '[REDACTED arguments]').slice(0, 800)
});
// Referenced timers keep Node alive through teardown; every race timer is cleared.
async function awaitCleanupUntil(promise, deadline) {
  let timer;
  try {
    return await Promise.race([promise, new Promise(resolve => { timer = setTimeout(() => resolve({ outcome: 'timeout', at: new Date().toISOString() }), Math.max(0, deadline - Date.now())); })]);
  } finally { clearTimeout(timer); }
}
async function closeOwnedBrowser(server, owner, cancelled) {
  const started = Date.now(), closeDeadline = started + (cancelled ? 4500 : 10000), deadline = started + (cancelled ? 6000 : 15000);
  const child = server.process();
  const state = () => ({ pid: child.pid, observation: child.exitCode !== null || child.signalCode !== null ? 'owned-child-exited' : 'owned-child-exit-not-yet-observed', exitCode: child.exitCode, signalCode: child.signalCode });
  const diagnostic = { owner, startedAt: new Date(started).toISOString(), budgetMs: deadline - started, before: state(), errors: [] };
  // Exactly one close call. Retain its full settlement, even after the initial race.
  const closing = Promise.resolve().then(() => server.close()).then(
    () => (diagnostic.closeSettlement = { outcome: 'resolved', at: new Date().toISOString() }),
    error => (diagnostic.closeSettlement = { outcome: 'rejected', at: new Date().toISOString(), error: cleanupError(error) })
  );
  try {
    diagnostic.initialWait = await awaitCleanupUntil(closing, Math.min(started + 5000, closeDeadline));
    diagnostic.afterInitialWait = state();
    if (child.exitCode === null && child.signalCode === null) {
      diagnostic.killStartedAt = new Date().toISOString();
      const killing = Promise.resolve().then(() => server.kill()).then(
        () => ({ outcome: 'resolved', at: new Date().toISOString() }),
        error => ({ outcome: 'rejected', at: new Date().toISOString(), error: cleanupError(error) })
      );
      diagnostic.killWait = await awaitCleanupUntil(killing, closeDeadline);
      if (diagnostic.killWait.outcome !== 'resolved') diagnostic.errors.push(diagnostic.killWait.error ?? { code: 'OwnedBrowserKillTimeout', message: 'Owned browser kill did not settle within cleanup budget' });
    }
    diagnostic.closeWait = await awaitCleanupUntil(closing, closeDeadline);
    if (diagnostic.closeWait.outcome !== 'resolved') diagnostic.errors.push(diagnostic.closeWait.error ?? { code: 'OwnedBrowserCloseTimeout', message: 'Original owned browser close promise did not settle within cleanup budget' });
    if (!owner?.privateProfileFromSpawnArgs || owner.browserPid !== child.pid) {
      diagnostic.errors.push({ code: 'OwnedProfileNotCaptured', message: 'Exact private profile ownership was not captured from this launched child' });
    } else {
      diagnostic.profileWaitStartedAt = new Date().toISOString();
      while (fs.existsSync(owner.profile) && Date.now() < deadline) await new Promise(resolve => setTimeout(resolve, Math.min(50, Math.max(1, deadline - Date.now()))));
      diagnostic.profileRemoved = !fs.existsSync(owner.profile);
      if (!diagnostic.profileRemoved) diagnostic.errors.push({ code: 'OwnedProfileRemovalTimeout', message: 'Exact captured owned profile still exists at cleanup deadline' });
    }
  } catch (error) { diagnostic.errors.push(cleanupError(error)); }
  diagnostic.after = state();
  diagnostic.chromeExited = child.exitCode !== null || child.signalCode !== null;
  if (!diagnostic.chromeExited) diagnostic.errors.push({ code: 'OwnedChromeExitNotObserved', message: 'Owned Chrome child exit was not observed at cleanup completion' });
  diagnostic.profileRemoved ??= false;
  diagnostic.finishedAt = new Date().toISOString();
  diagnostic.elapsedMs = Date.now() - started;
  return diagnostic;
}
// Same cooperative stdin cancellation and exact owned Chrome lifecycle as core UI harness.
(async () => {
  let browserServer, launching, profile, browserOwner, source, stream, stage = 'prepare', passed = false;
  let chromeExited = false, profileRemoved = false, cancelled = false;
  const abort = new AbortController(), checks = [], operations = [], policies = [], reads = [], errors = [], external = [], policyRequests = [];
  const cancellation = new Promise((_, reject) => {
    const cancel = () => { cancelled = true; abort.abort(); reject(new Error('Owned scenario cancelled')); };
    process.stdin.once('data', cancel); process.stdin.once('end', cancel); process.stdin.once('error', cancel); process.stdin.resume();
  });
  const until = async predicate => {
    const deadline = Date.now() + 12000;
    while (!await predicate()) {
      abort.signal.throwIfAborted();
      if (Date.now() > deadline) throw new Error(`Condition timeout at ${stage}`);
      await new Promise(resolve => setTimeout(resolve, 25));
    }
  };
  let token; // Never leaves this Node fixture's memory.
  const get = async endpoint => {
    const response = await fetch(`${origin}${endpoint}`, { redirect: 'manual', headers: { authorization: `Bearer ${token}` }, signal: AbortSignal.any([abort.signal, AbortSignal.timeout(5000)]) });
    operations.push({ role: 'source-fixture', method: 'GET', path: endpoint, status: response.status });
    assert.equal(response.status, 200, `source-fixture GET ${endpoint}`);
    return response.json();
  };
  try {
    await Promise.race([cancellation, (async () => {
      const { startCompletionSource } = await import('../integrations/opencode/src/completion-source.mjs');
      const { sessionInfo } = await import('../integrations/opencode/tests/fixtures/session-info.mjs');
      // One probe only. If ownership races, start fails; never retry unknown enrollment.
      const reserve = net.createServer();
      await new Promise((resolve, reject) => { reserve.once('error', reject); reserve.listen(0, '127.0.0.1', resolve); });
      const port = reserve.address().port;
      await new Promise(resolve => reserve.close(resolve));
      const records = new Map(), queue = []; let waiting, previous, closed = false;
      stream = {
        push(event) { assert.equal(closed, false); return new Promise(processed => { const entry = { event, processed }; if (waiting) { const take = waiting; waiting = undefined; take(entry); } else queue.push(entry); }); },
        close() { closed = true; previous?.(); previous = undefined; waiting?.(null); waiting = undefined; for (const entry of queue.splice(0)) entry.processed(); },
        [Symbol.asyncIterator]() { return this; },
        async next() { previous?.(); previous = undefined; if (closed) return { done: true }; const entry = queue.shift() ?? await new Promise(resolve => { waiting = resolve; }); if (!entry) return { done: true }; previous = entry.processed; return { value: entry.event, done: false }; },
        async return() { this.close(); return { done: true }; }
      };
      const messages = new Map();
      const ctx = {
        app: { version: '2.2.7' },
        location: { directory: path.resolve(output, 'native-location'), workspaceID: 'work_policy', project: { id: 'project_policy' } },
        options: { enabled: true, profileId: 'native-policy', providerPort: port, sessions: ['ses_root', 'ses_child'], coreBaseUrl: `${origin}/`, retryIntervalMs: 1000 },
         storage: { async get(key) { return structuredClone(records.get(key)); }, async set(key, value) { records.set(key, structuredClone(value)); },
           async scan({prefix}) { return {entries:[...records].filter(([key])=>key.startsWith(prefix)).map(([key,value])=>({key,value:structuredClone(value)}))}; } },
        session: {
          async get({ sessionID }, { signal }) { assert.equal(signal.aborted, false); assert.ok(ctx.options.sessions.includes(sessionID)); return sessionInfo(sessionID, ctx.location, 'project_policy', sessionID === 'ses_child' ? { parentID: 'ses_root' } : {}); },
          message: { async get({ sessionID, messageID }, { signal }) { assert.equal(signal.aborted, false); assert.ok(ctx.options.sessions.includes(sessionID)); reads.push({ sessionID, messageID }); assert.ok(messages.has(messageID)); return structuredClone(messages.get(messageID)); } }
        },
        event: { subscribe({ signal }) { signal.addEventListener('abort', () => stream.close(), { once: true }); return stream; } }
      };
      stage = 'real-registration';
      source = await startCompletionSource(ctx, { openQuestions: async () => ({ listPending: async () => [], getForm: async () => { throw new Error('Unexpected native form fixture'); } }), openSecrets: async () => ({ async read() { return token ?? null; }, async write(value) { assert.equal(token, undefined); token = value; } }), report: code => checks.push(`source-diagnostic:${code}`) });
      await source.idle();
      assert.match(token, /^ainbox_[a-f0-9]{64}$/);
      const current = async () => { const p = await get('/v1/integrations/current'); policies.push({ id: p.id, includeChildSessions: p.includeChildSessions, enabledSinceMillis: p.enabledSinceMillis }); return p; };
      const initial = await current(); assert.equal(initial.includeChildSessions, false); assert.equal(initial.enabledSinceMillis, null);
      const history = async () => (await get('/v1/inbox?includeInactive=true')).items;
      const execute = async (sessionID, messageID, seq, text) => {
        const completed = Date.now();
        messages.set(messageID, { id: messageID, type: 'assistant', finish: 'stop', time: { created: completed - 1, completed }, content: [{ type: 'reasoning', text: 'PRIVATE_REASONING' }, { type: 'text', text }] });
        for (const [type, offset, extra] of [['session.execution.started', 0, {}], ['session.step.ended', 1, { assistantMessageID: messageID, finish: 'stop' }], ['session.execution.succeeded', 2, {}]]) {
          await stream.push({ id: `evt_${messageID}_${seq + offset}`, type, durable: { aggregateID: sessionID, seq: seq + offset }, location: { directory: ctx.location.directory, workspaceID: ctx.location.workspaceID }, data: { sessionID, ...extra } });
        }
        await source.idle(); return completed;
      };
      stage = 'off-old-child-and-independent-root';
      const oldCompleted = await execute('ses_child', 'msg_old', 1, 'OLD CHILD MUST NEVER PUBLISH');
      assert.equal((await source.status()).pendingReads, 1);
      assert.equal(reads.length, 0); assert.equal((await history()).length, 0);
      const rootText = 'Independent root while OFF 😀\nFull final root text.';
      await execute('ses_root', 'msg_root', 1, rootText);
      await until(async () => (await history()).length === 1);
      assert.equal((await history())[0].message, rootText);
      assert.equal((await source.status()).pendingReads, 1);
      checks.push('OFF retains old child pending and publishes independent selected root');

      stage = 'visible-protected-file-owner-unlock';
      launching = chromium.launchServer({ channel: 'chrome', headless: false, args: ['--start-maximized'] });
      browserServer = await launching;
      profile = browserServer.process().spawnargs.find(arg => arg.startsWith('--user-data-dir='))?.slice(16);
      browserOwner = { capturedAt: new Date().toISOString(), nodePid: process.pid, browserPid: browserServer.process().pid, profile, profileArgumentCount: browserServer.process().spawnargs.filter(arg => arg.startsWith('--user-data-dir=')).length, launch: 'own launchServer; channel chrome; no supplied profile' };
      browserOwner.privateProfileFromSpawnArgs = browserOwner.profileArgumentCount === 1 && !!profile && path.isAbsolute(profile) && /^playwright_chromiumdev_profile-/.test(path.basename(profile));
      fs.writeFileSync(path.join(output, 'policy-browser-owner.json'), JSON.stringify(browserOwner, null, 2));
      abort.signal.throwIfAborted();
      const browser = await chromium.connect(browserServer.wsEndpoint());
      const context = await browser.newContext({ viewport: null });
      await context.route('**/*', route => { const url = route.request().url(); if (url === pathToFileURL(grantFile).href || new URL(url).origin === origin) return route.continue(); external.push('blocked'); return route.abort(); });
      const page = await context.newPage(); page.setDefaultTimeout(15000);
      page.on('pageerror', () => errors.push('pageerror'));
      const writes = [];
      page.on('request', request => {
        const url = new URL(request.url());
        if (url.origin === origin && request.method() === 'PUT' && url.pathname.endsWith('/notification-policy'))
          policyRequests.push({ method: request.method(), path: url.pathname });
      });
      page.on('response', response => {
        const req = response.request(), url = new URL(response.url());
        if (url.origin === origin && url.pathname.startsWith('/admin/')) operations.push({ role: 'browser-owner', method: req.method(), path: url.pathname, status: response.status() });
        if (req.method() === 'PUT' && url.pathname.endsWith('/notification-policy')) writes.push({ path: url.pathname, status: response.status() });
      });
      await page.goto(`${origin}/?view=consumers`);
      await page.getByRole('heading', { name: 'Личные данные защищены' }).waitFor();
      await page.goto(pathToFileURL(grantFile).href); fs.unlinkSync(grantFile);
      const section = page.locator('section[aria-labelledby="integration-policy-heading"]');
      const card = section.locator(`[data-integration-id="${initial.id}"]`);
      const box = card.getByRole('checkbox', { name: 'Уведомлять о будущих завершениях субагентов', exact: true });
      await box.waitFor(); assert.equal(await section.locator('article').count(), 1); assert.equal(await box.isChecked(), false);
      await page.screenshot({ path: path.join(output, 'native-policy-off.png'), fullPage: true });
      const change = async (enabled, revision) => {
        const n = writes.length;
        assert.equal(policyRequests.length, n);
        assert.equal(await box.isChecked(), !enabled);
        // Angular keeps the old committed value until ACK; setChecked requires an
        // immediate DOM flip and would fail before the real PUT response arrives.
        await box.click();
        await until(async () => policyRequests.length === n + 1 && writes.length === n + 1 && await box.isEnabled() && await box.isChecked() === enabled);
        assert.deepEqual(policyRequests[n], { method: 'PUT', path: `/admin/integrations/${initial.id}/notification-policy` });
        assert.deepEqual(writes[n], { path: `/admin/integrations/${initial.id}/notification-policy`, status: 200 });
        // Owner response readback via browser cookie only; no source bearer enters browser.
        const rows = await page.evaluate(async () => { const r = await fetch('/admin/integrations'); if (r.status !== 200) throw new Error('Owner readback failed'); return r.json(); });
        assert.equal(rows.length, 1); assert.equal(rows[0].revision, revision); assert.equal(rows[0].includeChildSessions, enabled);
        return current();
      };
      stage = 'UI-on-strict-no-backlog';
      const enabled = await change(true, 1);
      assert.equal(enabled.includeChildSessions, true); assert.ok(enabled.enabledSinceMillis > oldCompleted);
      await until(async () => { await source.idle(); return (await source.status()).pendingReads === 0; });
      assert.ok(reads.some(r => r.messageID === 'msg_old'));
      assert.equal((await history()).length, 1);
      checks.push('real owner UI ON committed revision 1; authenticated source policy read retires pre-cutoff child without publish');
      stage = 'future-same-child-published-once';
      await until(() => Date.now() > enabled.enabledSinceMillis);
      const childText = 'Eligible future child 😀\n' + 'Full text, never truncated. '.repeat(200);
      const newCompleted = await execute('ses_child', 'msg_new', 4, childText);
      assert.ok(newCompleted > enabled.enabledSinceMillis);
      await until(async () => (await history()).length === 2);
      const items = await history();
      assert.equal(items.filter(i => i.message === childText).length, 1);
      assert.equal(items.filter(i => i.message === rootText).length, 1);
      assert.ok(items.every(i => !i.message.includes('PRIVATE_REASONING') && !i.message.includes('OLD CHILD')));
      checks.push('same selected child after cutoff publishes one full final text through production publisher into real SQLite');
      stage = 'UI-off-reenable-no-history-release';
      const off = await change(false, 2); assert.equal(off.enabledSinceMillis, null);
      const again = await change(true, 3); assert.ok(again.enabledSinceMillis > enabled.enabledSinceMillis);
      await until(async () => { await source.idle(); const s = await source.status(); return s.pendingReads === 0 && s.pendingEvents === 0; });
      assert.equal((await history()).length, 2);
      assert.equal(writes.length, 3);
      assert.equal(policyRequests.length, 3);
      assert.equal(await page.evaluate(() => localStorage.length + sessionStorage.length), 0);
      assert.deepEqual(errors, []); assert.deepEqual(external, []);
      assert.ok(!JSON.stringify([...records]).includes(token));
      assert.ok(!JSON.stringify([...records]).includes('PRIVATE_REASONING'));
      await page.screenshot({ path: path.join(output, 'native-policy-final.png'), fullPage: true });
      checks.push('UI OFF/re-enable revisions 2/3 preserve two history admissions; no old completion released; one source only');
      fs.writeFileSync(path.join(output, 'completion-times.json'), JSON.stringify({ oldCompleted, firstCutoff: enabled.enabledSinceMillis, newCompleted, secondCutoff: again.enabledSinceMillis }, null, 2));
      passed = true;
    })()]);
  } catch (error) {
    fs.writeFileSync(path.join(output, 'policy-browser-failure.json'), JSON.stringify({ stage, error: redact(error.message), code: error.code ?? error.name }, null, 2)); process.exitCode = 1;
  } finally {
    // Close source listener, timer and public subscription before browser teardown.
    abort.abort();
    try { await source?.close(); stream?.close(); } catch { passed = false; process.exitCode = 1; }
    process.stdin.destroy();
    let cleanup = { owner: browserOwner, startedAt: new Date().toISOString(), errors: [] };
    try {
      if (!browserServer && launching) browserServer = await launching;
      if (browserServer) {
        cleanup = await closeOwnedBrowser(browserServer, browserOwner, cancelled);
        chromeExited = cleanup.chromeExited;
        profileRemoved = cleanup.profileRemoved;
      } else {
        cleanup.errors.push({ code: 'OwnedBrowserNotCreated', message: 'No owned browser server was created' });
      }
    } catch (error) { cleanup.errors.push(cleanupError(error)); }
    cleanup.finishedAt ??= new Date().toISOString();
    if (cleanup.errors.length) { passed = false; process.exitCode = 1; }
    fs.writeFileSync(path.join(output, 'policy-browser-cleanup.json'), JSON.stringify(cleanup, null, 2));
    if (!chromeExited || !profileRemoved) { passed = false; process.exitCode = 1; }
    fs.writeFileSync(path.join(output, 'policy-browser-receipt.json'), JSON.stringify({ status: passed ? 'passed' : 'failed', stage, cancelled, chromeExited, profileRemoved, nodePid: process.pid, browserPid: browserServer?.process().pid, checks, operations, policies, reads, errors, external, policyRequests, chrome: true, headless: false, viewport: null, maximized: true, scope: 'real Angular/Rust API/SQLite/production plugin JS; STUB native public 2.2.7 context + memory secrets; NOT installed loader/native stream/Windows credentials/personal Inbox' }, null, 2));
  }
})().catch(error => { console.error(redact(error.message)); process.exitCode = 1; });
