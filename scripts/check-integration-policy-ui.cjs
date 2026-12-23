// Freshly staged Angular + disposable HTTP fixture, NOT native Rust/Windows auth/plugin proof.
// Run via invoke-verify.ps1: node scripts/check-integration-policy-ui.cjs <installed-playwright>
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const http = require('node:http');
const { randomUUID } = require('node:crypto');
if (!process.env.BOY_SCOUT_VERIFY_SESSION) throw new Error('Run through invoke-verify.ps1.');
const { chromium } = require(process.argv[2]);

(async () => {
  const project = path.resolve(__dirname, '..');
  const root = path.resolve(process.argv[3] ?? path.join(project, 'web/dist/integration-policy-verify/browser'));
  assert.ok(fs.existsSync(path.join(root, 'index.html')));
  const output = path.join(project, 'artifacts/itr034-ui-review/runs', randomUUID());
  fs.mkdirSync(output, { recursive: true });
  const name = 'Источник <img src=x onerror="window.injected=true">';
  const rows = [1, 2].map(id => ({ id, name, includeChildSessions: false, revision: 0 }));
  const completion = {enabled:true,revision:0,enabledSinceMillis:0};
  const token = `ainbox_${'a'.repeat(64)}`; // Synthetic fixture only. Never persist in artifacts.
  const clients = [], writes = [], requests = [], checks = [], external = [], errors = [], logs = [];
  let origin, page, browserServer, browserPid, stage = 'prepare', unlocked = false;
  let nextPut = '', listOverride, listStatus = 200, releasePut, releaseList, holdList = false, denySession = 0, failSession = false, consumerListStatus = 200;
  let fixtureFailure;
  const server = http.createServer(async (req, res) => {
    try {
      const url = new URL(req.url, 'http://127.0.0.1');
      requests.push(`${req.method} ${url.pathname}`);
      const json = (status, data) => {
        if (res.destroyed || res.writableEnded) return;
        res.writeHead(status, { 'content-type': 'application/json', 'cache-control': 'no-store' });
        res.end(JSON.stringify(data));
      };
      if (url.pathname === '/health' && req.method === 'GET') return json(200, { status: 'ok' });
      if (url.pathname.startsWith('/admin/')) {
        if (!unlocked) return json(401, {});
        assert.equal(req.headers.cookie, 'owner=synthetic-fixture');
        if (req.method === 'GET') {
          if (url.pathname === '/admin/session') {
            if (failSession) { failSession = false; return json(503, {}); }
            if (denySession) { const status = denySession; denySession = 0; unlocked = false; return json(status, {}); }
            res.writeHead(204); return res.end();
          }
          if (url.pathname === '/admin/consumer-inboxes') return json(200, [{ inbox: 'fixture_inbox', sources: [{ id: 1, name: 'Fixture' }] }]);
          if (url.pathname === '/admin/consumers') return json(consumerListStatus, clients);
          if (url.pathname === '/admin/producers') return json(200, []);
          if (url.pathname === '/admin/completion-policy') return json(200, completion);
          if (url.pathname === '/admin/integrations') {
            const snapshot = structuredClone(listOverride === undefined ? rows : listOverride);
            if (holdList) { holdList = false; releaseList = () => json(listStatus, snapshot); return; }
            return json(listStatus, snapshot);
          }
          return json(404, {});
        }
        assert.equal(req.headers.origin, origin);
        assert.equal(req.headers.host, new URL(origin).host);
        assert.equal(req.headers['x-ainbox-admin'], '1');
        let body = '';
        for await (const chunk of req) body += chunk;
        const draft = JSON.parse(body);
        if (req.method === 'POST' && url.pathname === '/admin/lock') {
          unlocked = false; res.writeHead(204); return res.end();
        }
        if (req.method === 'POST' && url.pathname === '/admin/consumers') {
          const client = { id: clients.length + 10, name: draft.name, grants: draft.grants, createdAtMillis: Date.now(), revokedAtMillis: null };
          clients.push(client);
          return json(201, { id: client.id, token });
        }
        const match = url.pathname.match(/^\/admin\/integrations\/(\d+)\/notification-policy$/);
        assert.ok(match && req.method === 'PUT', 'Unexpected admin mutation');
        assert.deepEqual(Object.keys(draft).sort(), ['expectedRevision', 'includeChildSessions']);
        assert.equal(typeof draft.includeChildSessions, 'boolean');
        const id = Number(match[1]);
        const row = rows.find(row => row.id === id);
        assert.ok(row);
        assert.equal(draft.expectedRevision, row.revision);
        assert.notEqual(draft.includeChildSessions, row.includeChildSessions);
        writes.push({ id, ...draft });
        const mode = nextPut; nextPut = '';
        if (mode === '401' || mode === '403') { unlocked = false; return json(Number(mode), {}); }
        if (mode === 'revoked') { rows.splice(rows.indexOf(row), 1); return json(404, {}); }
        if (mode === 'conflict') { row.revision++; row.includeChildSessions = draft.includeChildSessions; return json(409, {}); }
        row.revision++; row.includeChildSessions = draft.includeChildSessions;
        const saved = structuredClone(row);
        if (mode === 'hold') { releasePut = () => json(200, saved); return; }
        if (mode === 'drop') {
          // Start the response before cutting it: a pre-header socket close permits Chrome's
          // transparent transport retry of PUT, which is not an Angular retry.
          res.writeHead(200, { 'content-type': 'application/json', 'content-length': '10000' });
          res.write('{"id":', () => res.destroy());
          return;
        }
        if (mode.startsWith('bad:')) {
          const bad = mode.slice(4);
          if (bad === 'id') saved.id = 999;
          if (bad === 'target') saved.includeChildSessions = !saved.includeChildSessions;
          if (bad === 'revision') saved.revision++;
          if (bad === 'name') saved.name = '';
          if (bad === 'extra') saved.callbackUrl = 'http://invalid.example';
          return json(200, saved);
        }
        return json(200, saved);
      }
      const relative = url.pathname === '/' ? 'index.html' : url.pathname.replace(/^\/ui-assets\//, '');
      const file = path.resolve(root, relative);
      if (!file.startsWith(root + path.sep) || !fs.existsSync(file) || !fs.statSync(file).isFile()) { res.writeHead(404); return res.end(); }
      const type = { '.html': 'text/html; charset=utf-8', '.js': 'application/javascript', '.css': 'text/css' }[path.extname(file)] || 'application/octet-stream';
      res.writeHead(200, { 'content-type': type, 'cache-control': 'no-store', 'content-security-policy': "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; connect-src 'self'; img-src 'self' data:" });
      fs.createReadStream(file).pipe(res);
    } catch (error) {
      fixtureFailure = error;
      if (!res.headersSent) res.writeHead(500);
      res.end();
    }
  });
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
  origin = `http://127.0.0.1:${server.address().port}`;
  const until = async (condition) => {
    const deadline = Date.now() + 10000;
    while (!await condition()) {
      if (Date.now() >= deadline) throw new Error(`Timed out at ${stage}`);
      await new Promise(resolve => setTimeout(resolve, 25));
    }
    if (fixtureFailure) throw fixtureFailure;
  };
  const listGets = () => requests.filter(r => r === 'GET /admin/integrations').length;
  let result;
  try {
    stage = 'launch';
    browserServer = await chromium.launchServer({ channel: 'chrome', headless: false, args: ['--start-maximized'] });
    browserPid = browserServer.process().pid;
    const browser = await chromium.connect(browserServer.wsEndpoint());
    const context = await browser.newContext({ viewport: null });
    await context.addCookies([{ name: 'owner', value: 'synthetic-fixture', url: origin, httpOnly: true, sameSite: 'Strict' }]);
    await context.route('**/*', route => {
      if (new URL(route.request().url()).origin !== origin) { external.push('blocked'); return route.abort(); }
      return route.continue();
    });
    page = await context.newPage();
    page.setDefaultTimeout(10000);
    page.on('pageerror', () => errors.push('pageerror'));
    page.on('console', message => logs.push(message.text()));
    const section = page.locator('section[aria-labelledby="integration-policy-heading"]');
    const card = id => section.locator(`[data-integration-id="${id}"]`);
    const box = id => card(id).getByRole('checkbox', { name: 'Уведомлять о будущих завершениях субагентов', exact: true });
    // Let Angular render the loading transition before accepting any old, still-enabled DOM.
    const render = () => page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
    const refresh = async () => { await section.getByRole('button', { name: 'Обновить настройки', exact: true }).click(); await render(); };
    const ready = async () => { await render(); await until(async () => await box(1).count() === 1 && await box(1).isEnabled()); };
    const unlock = async () => {
      unlocked = true;
      await page.getByRole('button', { name: 'Проверить разрешение', exact: true }).click();
      await page.getByText('Настройки уведомлений источников', { exact: true }).click();
      await ready();
    };
    const screenshot = file => page.screenshot({ path: path.join(output, file), fullPage: true, mask: [page.locator('#new-consumer-key')] });
    const change = async (id, mode = '') => {
      const before = writes.length, gets = listGets(), old = rows.find(r => r.id === id).includeChildSessions;
      nextPut = mode;
      await box(id).click();
      await until(() => writes.length === before + 1);
      if (mode === 'hold') return;
      await until(async () => await box(id).count() === 1 && await box(id).isEnabled() && await box(id).isChecked() !== old);
      assert.equal(writes.length, before + 1);
      assert.equal(listGets(), gets + (mode ? 1 : 0));
    };
    stage = 'locked-no-early-policy-read';
    await page.goto(`${origin}/?view=consumers`);
    await page.getByRole('heading', { name: 'Личные данные защищены' }).waitFor();
    assert.equal(listGets(), 0); assert.equal(await section.count(), 0);
    checks.push(stage);
    stage = 'default-off-literal-names';
    await unlock();
    assert.equal(await section.locator('article[data-integration-id]').count(), 2);
    for (const id of [1, 2]) {
      assert.equal(await box(id).isChecked(), false);
      assert.equal(await card(id).getByRole('heading').innerText(), name);
      await card(id).getByText(`Источник №${id}`, { exact: true }).waitFor();
    }
    assert.equal(await page.evaluate(() => window.injected), undefined);
    assert.equal(await section.locator('img,script').count(), 0);
    await screenshot('default-off.png');
    checks.push(stage);
    stage = 'held-ack-not-optimistic-exact-one-put';
    await change(1, 'hold');
    await until(() => !!releasePut);
    assert.equal(await box(1).isChecked(), false);
    assert.equal(await box(1).isDisabled(), true);
    await card(1).getByRole('status').filter({ hasText: 'Сохраняем…' }).waitFor();
    assert.deepEqual(writes[0], { id: 1, includeChildSessions: true, expectedRevision: 0 });
    releasePut(); releasePut = undefined;
    await ready(); assert.equal(await box(1).isChecked(), true);
    assert.equal(await box(2).isChecked(), false);
    checks.push(stage);
    stage = 'off-refresh-resume-new-source-isolated';
    await change(1);
    await refresh(); await ready(); assert.equal(await box(1).isChecked(), false);
    await change(1);
    await refresh(); await ready(); assert.equal(await box(1).isChecked(), true);
    rows.push({ id: 3, name: 'Новый источник', includeChildSessions: false, revision: 0 });
    await refresh(); await ready();
    assert.equal(await box(3).isChecked(), false);
    await change(2); assert.equal(await box(1).isChecked(), true);
    assert.equal(await box(3).isChecked(), false);
    checks.push(stage);
    stage = 'failed-session-refresh-no-stale-policy';
    const beforeSessionFailure = listGets();
    failSession = true;
    await page.getByRole('button', { name: 'Обновить список', exact: true }).click();
    await page.getByRole('heading', { name: 'Личные данные защищены' }).waitFor();
    await page.getByRole('alert').filter({ hasText: 'Локальное разрешение недоступно' }).waitFor();
    assert.equal(await section.count(), 0);
    assert.equal(await page.locator('#new-consumer-key,[data-client-id]').count(), 0);
    assert.equal(listGets(), beforeSessionFailure);
    await unlock();
    checks.push(stage);
    stage = 'consumer-list-error-does-not-block-policy';
    consumerListStatus = 503;
    await page.getByRole('button', { name: 'Обновить список', exact: true }).click(); await ready();
    await page.getByRole('alert').filter({ hasText: 'Это не пустой список' }).waitFor();
    await change(2);
    consumerListStatus = 200;
    await page.getByRole('button', { name: 'Обновить список', exact: true }).click(); await ready();
    checks.push(stage);
    for (const mode of ['conflict', 'drop', 'bad:id', 'bad:target', 'bad:revision', 'bad:name', 'bad:extra']) {
      stage = `reconcile-${mode}`;
      await change(1, mode);
      await section.getByRole('status').filter({ hasText: 'Повторной отправки нет' }).waitFor();
      checks.push(stage);
    }
    stage = 'revoked-404-reconcile-removes';
    const beforeRevoked = writes.length, beforeRevokedGets = listGets();
    nextPut = 'revoked'; await box(3).click();
    await until(async () => await card(3).count() === 0 && await box(1).isEnabled());
    assert.equal(writes.length, beforeRevoked + 1); assert.equal(listGets(), beforeRevokedGets + 1);
    checks.push(stage);
    const valid = structuredClone(rows[0]);
    const malformed = [null, {}, [valid, valid], [{ ...valid, id: 0 }], [{ ...valid, id: 1.5 }],
      [{ ...valid, id: Number.MAX_SAFE_INTEGER + 1 }], [{ ...valid, name: ' ' }],
      [{ ...valid, name: null }], [{ ...valid, includeChildSessions: 0 }],
      [{ ...valid, revision: -1 }], [{ ...valid, revision: 0.5 }],
      [{ ...valid, revision: Number.MAX_SAFE_INTEGER + 1 }], [{ ...valid, callbackUrl: origin }],
      [{ id: 1, name: 'missing', revision: 0 }]];
    for (let i = 0; i < malformed.length; i++) {
      stage = `malformed-list-${i}`;
      listOverride = malformed[i]; await refresh();
      await section.getByRole('alert').filter({ hasText: 'Это не выключенная настройка' }).waitFor();
      assert.equal(await section.locator('article').count(), 0);
      assert.equal(await section.getByText('Нет активных подключений/источников.', { exact: true }).count(), 0);
      assert.equal(await page.getByLabel('Название приложения', { exact: true }).isEnabled(), true);
    }
    checks.push('strict-list-validation-14-cases-no-false-off-or-empty');
    stage = 'endpoint-404-keys-independent';
    listOverride = undefined; listStatus = 404; await refresh();
    await section.getByRole('alert').filter({ hasText: 'Старый API не используется' }).waitFor();
    assert.equal(await section.locator('article').count(), 0);
    await page.getByLabel('Название приложения', { exact: true }).fill('Синтетический потребитель');
    await page.getByRole('checkbox', { name: 'Читать inbox fixture_inbox', exact: true }).check();
    await page.getByRole('button', { name: 'Создать ключ', exact: true }).click();
    await page.getByRole('heading', { name: 'Сохраните новый ключ', exact: true }).waitFor();
    assert.equal(await page.locator('#new-consumer-key').inputValue(), token);
    await until(async () => await section.getByRole('button').isEnabled());
    await screenshot('unavailable-keys-usable-masked.png');
    checks.push(stage);
    listStatus = 200; await refresh(); await ready();
    stage = '401-policy-hides-keys-and-sources';
    nextPut = '401'; await box(1).click();
    await page.getByRole('heading', { name: 'Личные данные защищены' }).waitFor();
    assert.equal(await section.count(), 0); assert.equal(await page.locator('#new-consumer-key').count(), 0);
    assert.equal(await page.locator('[data-client-id]').count(), 0);
    checks.push(stage);
    await unlock();
    stage = '403-policy-hides-all';
    nextPut = '403'; await box(1).click();
    await page.getByRole('heading', { name: 'Личные данные защищены' }).waitFor();
    assert.equal(await section.count(), 0); assert.equal(await page.locator('[data-client-id]').count(), 0);
    checks.push(stage);
    await unlock();
    for (const status of [401, 403]) {
      stage = `late-ack-after-session-${status}`;
      await change(1, 'hold'); await until(() => !!releasePut);
      denySession = status;
      await page.evaluate(() => window.dispatchEvent(new Event('focus')));
      await page.getByRole('heading', { name: 'Личные данные защищены' }).waitFor();
      const late = page.waitForResponse(r => r.url().endsWith('/notification-policy'));
      releasePut(); releasePut = undefined; await late;
      await page.waitForTimeout(100);
      assert.equal(await section.count(), 0);
      assert.equal(await page.locator('#new-consumer-key,[data-client-id]').count(), 0);
      checks.push(stage);
      await unlock();
    }
    stage = 'late-ack-after-explicit-lock';
    await change(1, 'hold'); await until(() => !!releasePut);
    await page.getByRole('button', { name: 'Заблокировать доступ', exact: true }).click();
    await page.getByRole('heading', { name: 'Личные данные защищены' }).waitFor();
    const lateAck = page.waitForResponse(r => r.url().endsWith('/notification-policy'));
    releasePut(); releasePut = undefined; await lateAck;
    await page.waitForTimeout(100);
    assert.equal(await section.count(), 0); assert.equal(await page.locator('[data-client-id]').count(), 0);
    checks.push(stage);
    await unlock();
    stage = 'late-list-after-lock';
    holdList = true; await refresh(); await until(() => !!releaseList);
    await page.getByRole('button', { name: 'Заблокировать доступ', exact: true }).click();
    await page.getByRole('heading', { name: 'Личные данные защищены' }).waitFor();
    const lateList = page.waitForResponse(r => r.url().endsWith('/admin/integrations'));
    releaseList(); releaseList = undefined; await lateList;
    await page.waitForTimeout(100);
    assert.equal(await section.count(), 0);
    checks.push(stage);
    await unlock();
    stage = 'privacy-and-clean-console';
    assert.equal(await page.evaluate(() => localStorage.length + sessionStorage.length), 0);
    assert.ok(!page.url().includes(token) && logs.every(log => !log.includes(token)));
    assert.deepEqual(external, []); assert.deepEqual(errors, []);
    assert.ok(!requests.some(r => /telegram|\/v1\/|source-policy/.test(r)));
    assert.equal(await page.evaluate(() => document.documentElement.scrollWidth > innerWidth + 1), false);
    assert.equal(await page.locator('#new-consumer-key').count(), 0);
    await screenshot('policy-final.png');
    checks.push(stage);
    result = { status: 'passed', scope: 'Angular staged build + HTTP fixture ONLY; NOT native Rust/Windows auth/plugin E2E', checks, writes, requests,
      browser: 'Google Chrome', headless: false, maximized: true, viewport: null, browserPid, session: process.env.BOY_SCOUT_VERIFY_SESSION };
    console.log(`PASS ${checks.length} policy HTTP/Chrome checks; receipt ${path.join(output, 'receipt.json')}`);
  } catch (error) {
    result = { status: 'failed', stage, checks, writes, requests, browserPid,
      diagnostic: String(error.stack ?? error).replace(/ainbox_[a-f0-9]{64}/g, '[REDACTED]').slice(0, 2400) };
    console.error(`FAIL at ${stage}; redacted receipt ${path.join(output, 'receipt.json')}`);
    process.exitCode = 1;
  } finally {
    releasePut?.(); releaseList?.();
    try {
      if (browserServer) {
        const owned = browserServer.process();
        const deadline = new Promise(resolve => { const timer = setTimeout(() => resolve(false), 5000); timer.unref(); });
        if (!await Promise.race([browserServer.close().then(() => true, () => false), deadline])) {
          if (owned.exitCode === null && owned.signalCode === null) {
            // Same public owned-tree/profile helper as the existing native UI harness.
            await Promise.race([browserServer.kill(), new Promise((_, reject) => { const timer = setTimeout(() => reject(new Error('Owned Chrome cleanup failed')), 5000); timer.unref(); })]);
          }
        }
        result.chromeExited = owned.exitCode !== null || owned.signalCode !== null;
        assert.ok(result.chromeExited, 'Owned Chrome exit not confirmed');
      }
      result.cleanup = 'owned Chrome closed';
    } catch (error) {
      result.cleanup = `not confirmed for owned PID ${browserPid}: ${error.name}`;
      process.exitCode = 1;
    } finally {
      await new Promise(resolve => { server.close(resolve); server.closeAllConnections(); });
      result.httpCleanup = 'own listener closed';
      result.exit = process.exitCode ?? 0;
      result.checkedAt = new Date().toISOString();
      fs.writeFileSync(path.join(output, 'receipt.json'), JSON.stringify(result, null, 2));
    }
  }
})().catch(error => { console.error(`Policy fixture failed before scenario (${error.name}); no backend tested.`); process.exitCode = 1; });
