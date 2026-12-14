// Real visible Chrome + disposable HTTP fixture. NOT a Rust/auth/SQLite runtime test.
// Usage: node scripts/check-consumer-access.cjs <installed-playwright-module>
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const http = require('node:http');
const { randomUUID, randomBytes } = require('node:crypto');
if (!process.env.BOY_SCOUT_VERIFY_SESSION) throw new Error('Run through invoke-verify.ps1.');
const { chromium } = require(process.argv[2]);
const disableGpu = process.argv[3] === '--disable-gpu';

(async () => {
  const projectRoot = path.resolve(__dirname, '..');
  const root = path.join(projectRoot, 'web/dist/consumer-access-verify/browser');
  assert.ok(fs.existsSync(path.join(root, 'index.html')));
  const output = path.join(projectRoot, 'artifacts/consumer-access-ui', randomUUID());
  fs.mkdirSync(output, { recursive: true });
  let browser, browserServer, page, stage = 'prepare', unlocked = false, failList = false, dropCreate = false, holdCreate = false, releaseCreation;
  let browserPid;
  let posts = 0, nextId = 1;
  const creationIds = new Set();
  const creationRequests = [];
  const clients = [], writes = [], requested = [], logs = [], checks = [], tokens = [];
  const inboxes = [
    { inbox: 'integration_one', sources: [{ id: 1, name: 'Одинаковое имя <script>window.injected=true</script>' }, { id: 2, name: 'Второй источник общего inbox' }] },
    { inbox: 'integration_two', sources: [{ id: 3, name: 'Одинаковое имя' }] },
  ];
  let origin;
  const server = http.createServer(async (req, res) => {
    try {
      const url = new URL(req.url, 'http://127.0.0.1');
      requested.push(url.pathname);
      const json = (status, data) => { if (res.writableEnded || res.destroyed) return; res.writeHead(status, { 'content-type': 'application/json', 'cache-control': 'no-store' }); res.end(JSON.stringify(data)); };
      if (url.pathname.startsWith('/admin/')) {
        if (!unlocked) return json(401, {});
        if (req.method === 'GET') {
          if (url.pathname === '/admin/session') { res.writeHead(204); return res.end(); }
          if (failList) return json(503, {});
          if (url.pathname === '/admin/consumer-inboxes') return json(200, inboxes);
          if (url.pathname === '/admin/consumers') return json(200, clients);
          return json(404, {});
        }
        assert.equal(req.headers.origin, origin);
        assert.equal(req.headers['x-ainbox-admin'], '1');
        writes.push({ method: req.method, path: url.pathname });
        let body = '';
        for await (const chunk of req) body += chunk;
        const draft = body ? JSON.parse(body) : {};
        if (req.method === 'POST' && url.pathname === '/admin/lock') { unlocked = false; res.writeHead(204); return res.end(); }
        if (req.method === 'POST' && url.pathname === '/admin/consumers') {
          posts++;
          const requestId = req.headers['idempotency-key'];
          assert.match(requestId ?? '', /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/);
          creationRequests.push({ requestId, name: draft.name });
          if (creationIds.has(requestId)) return json(409, { error: 'creation_already_admitted' });
          creationIds.add(requestId);
          const item = { id: nextId++, name: draft.name, createdAtMillis: Date.now(), revokedAtMillis: null, grants: draft.grants };
          clients.push(item);
          const token = `ainbox_${randomBytes(32).toString('hex')}`;
          tokens.push(token);
          if (dropCreate) { dropCreate = false; return res.destroy(); }
          if (holdCreate) { holdCreate = false; releaseCreation = () => json(201, { id: item.id, token }); return; }
          return json(201, { id: item.id, token });
        }
        const match = url.pathname.match(/^\/admin\/consumers\/(\d+)\/(grants|revoke)$/);
        const client = match && clients.find(c => c.id === Number(match[1]));
        if (client && match[2] === 'grants' && req.method === 'PUT') {
          client.grants = draft.grants; res.writeHead(204); return res.end();
        }
        if (client && match[2] === 'revoke' && req.method === 'POST') {
          client.revokedAtMillis ??= Date.now(); res.writeHead(204); return res.end();
        }
        return json(404, {});
      }
      const relative = url.pathname === '/' ? 'index.html' : url.pathname.replace(/^\/ui-assets\//, '');
      const file = path.resolve(root, relative);
      if (!file.startsWith(root + path.sep) || !fs.existsSync(file) || !fs.statSync(file).isFile()) { res.writeHead(404); return res.end(); }
      const type = { '.html': 'text/html; charset=utf-8', '.js': 'application/javascript', '.css': 'text/css' }[path.extname(file)] || 'application/octet-stream';
      res.writeHead(200, { 'content-type': type, 'cache-control': 'no-store', 'content-security-policy': "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; connect-src 'self'; img-src 'self' data:" });
      fs.createReadStream(file).pipe(res);
    } catch { res.writeHead(500); res.end(); }
  });
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
  origin = `http://127.0.0.1:${server.address().port}`;
  try {
    stage = 'chrome-launch';
    browserServer = await chromium.launchServer({ channel: 'chrome', headless: false,
      args: ['--start-maximized', ...(disableGpu ? ['--disable-gpu'] : [])] });
    browserPid = browserServer.process().pid;
    browser = await chromium.connect(browserServer.wsEndpoint());
    const context = await browser.newContext({ viewport: null });
    const external = [], errors = [];
    await context.route('**/*', route => {
      if (new URL(route.request().url()).origin !== origin) { external.push('blocked'); return route.abort(); }
      return route.continue();
    });
    page = await context.newPage();
    page.setDefaultTimeout(10000);
    page.on('pageerror', () => errors.push('pageerror'));
    page.on('console', message => logs.push(message.text()));
    const card = id => page.locator(`article[data-client-id="${id}"]`);
    const secretAbsent = async () => { await page.locator('#new-consumer-key').waitFor({ state: 'detached' }); assert.equal(await page.locator('#new-consumer-key').count(), 0); };
    const ready = async () => page.getByRole('button', { name: 'Обновить список', exact: true }).waitFor();
    const choose = page.getByRole('checkbox', { name: 'Читать inbox integration_one', exact: true });
    const mark = page.getByRole('checkbox', { name: 'Отмечать прочитанным inbox integration_one', exact: true });

    stage = 'locked';
    await page.goto(`${origin}/?view=consumers`);
    await page.getByRole('heading', { name: 'Личные данные защищены' }).waitFor();
    await secretAbsent(); assert.equal(writes.length, 0);
    assert.ok(!requested.includes('/admin/telegram'));
    checks.push('dedicated screen starts locked and does not use legacy Telegram auth');

    stage = 'create';
    unlocked = true;
    await page.getByRole('button', { name: 'Проверить разрешение', exact: true }).click();
    await ready();
    assert.equal(await choose.isChecked(), false); assert.equal(await mark.isEnabled(), false);
    await page.getByLabel('Название приложения', { exact: true }).fill('Канал для теста');
    await choose.check(); await mark.check();
    await page.getByRole('button', { name: 'Создать ключ', exact: true }).click();
    await page.getByRole('heading', { name: 'Сохраните новый ключ', exact: true }).waitFor();
    assert.ok(await page.locator('#new-consumer-key').inputValue() === tokens[0]);
    assert.deepEqual(clients[0].grants, [{ inbox: 'integration_one', canMarkRead: true }]);
    assert.equal(posts, 1);
    assert.equal(await page.evaluate(() => window.injected), undefined);
    assert.equal(await page.evaluate(() => localStorage.length + sessionStorage.length), 0);
    assert.ok(!tokens.some(token => page.url().includes(token) || logs.some(log => log.includes(token))));
    checks.push('explicit exact inbox/mark-read selection; one-time secret only in memory/DOM; source text escaped');
    await page.getByRole('button', { name: 'Я сохранил ключ — скрыть', exact: true }).click();
    await secretAbsent();
    stage = 'reload-secret-absence';
    await page.reload(); await ready(); await card(1).waitFor(); await secretAbsent();
    assert.equal(posts, 1);
    checks.push('refresh never retrieves or reissues a secret');

    stage = 'edit';
    await card(1).getByRole('button', { name: 'Изменить права', exact: true }).click();
    await page.getByRole('heading', { name: 'Изменить права потребителя №1', exact: true }).waitFor();
    await page.waitForFunction(() => document.querySelector('[aria-label="Отмечать прочитанным inbox integration_one"]')?.checked === true);
    await mark.uncheck();
    await page.getByRole('button', { name: 'Сохранить права', exact: true }).click();
    await page.getByRole('status').filter({ hasText: 'Права сохранены' }).waitFor();
    await page.waitForFunction(() => document.querySelectorAll('article.client').length === 1);
    assert.deepEqual(clients[0].grants, [{ inbox: 'integration_one', canMarkRead: false }]);
    await card(1).getByRole('button', { name: 'Изменить права', exact: true }).click();
    await page.getByRole('heading', { name: 'Изменить права потребителя №1', exact: true }).waitFor();
    await page.waitForFunction(() => document.querySelector('[aria-label="Читать inbox integration_one"]')?.checked === true);
    await choose.uncheck();
    await page.getByRole('button', { name: 'Сохранить права', exact: true }).click();
    await card(1).getByText('Нет доступа ни к одному inbox.', { exact: true }).waitFor();
    assert.deepEqual(clients[0].grants, []); assert.equal(posts, 1);
    checks.push('editing removes mark-read or all grants without changing/reissuing key');

    stage = 'revoke';
    await card(1).getByRole('button', { name: 'Отозвать доступ', exact: true }).click();
    assert.equal(clients[0].revokedAtMillis, null);
    await card(1).getByRole('button', { name: 'Не отзывать', exact: true }).click();
    assert.equal(clients[0].revokedAtMillis, null);
    await card(1).getByRole('button', { name: 'Отозвать доступ', exact: true }).click();
    await card(1).getByRole('button', { name: 'Подтвердить отзыв', exact: true }).click();
    await card(1).getByText('Отозван', { exact: true }).waitFor();
    assert.equal(await card(1).getByRole('button', { name: 'Изменить права', exact: true }).count(), 0);
    checks.push('explicit revoke confirmation and revoked state; no restore action');

    stage = 'unknown-create';
    dropCreate = true;
    await page.getByLabel('Название приложения', { exact: true }).fill('Потерянный receipt');
    await choose.check();
    await page.getByRole('button', { name: 'Создать ключ', exact: true }).click();
    await page.getByRole('heading', { name: 'Проверьте результат создания', exact: true }).waitFor();
    await card(2).waitFor();
    const afterLostReceipt = posts;
    assert.equal(clients.length, 2);
    assert.equal(new Set(creationRequests.filter(r => r.name === 'Потерянный receipt').map(r => r.requestId)).size, 1);
    await secretAbsent();
    assert.equal(await page.getByRole('button', { name: 'Создать ключ', exact: true }).isEnabled(), false);
    await page.getByRole('button', { name: 'Обновить список', exact: true }).click();
    assert.equal(posts, afterLostReceipt);
    await card(2).getByRole('button', { name: 'Отозвать доступ', exact: true }).click();
    await card(2).getByRole('button', { name: 'Подтвердить отзыв', exact: true }).click();
    await card(2).getByText('Отозван', { exact: true }).waitFor();
    await page.getByRole('button', { name: 'Я проверил список — разрешить новое создание', exact: true }).click();
    checks.push('lost HTTP receipt/repeated operation ID creates one client; 409/unknown has no secret or automatic new ID; orphan can be revoked');

    stage = 'list-outage';
    failList = true;
    await page.getByRole('button', { name: 'Обновить список', exact: true }).click();
    await page.getByRole('alert').filter({ hasText: 'Это не пустой список' }).waitFor();
    assert.equal(await page.locator('article.client').count(), 0);
    assert.equal(await page.getByRole('button', { name: 'Создать ключ', exact: true }).isEnabled(), false);
    failList = false;
    await page.getByRole('button', { name: 'Обновить список', exact: true }).click();
    await card(2).waitFor();
    checks.push('HTTP outage hides stale list and disables mutations; explicit refresh recovers');

    stage = 'late-create-after-lock';
    holdCreate = true;
    await page.getByLabel('Название приложения', { exact: true }).fill('Поздний ответ');
    await choose.check();
    const admission = new Promise(resolve => page.once('request', request => resolve(request)));
    await page.getByRole('button', { name: 'Создать ключ', exact: true }).click();
    await admission;
    const deadline = Date.now() + 5000;
    while (!releaseCreation && Date.now() < deadline) await new Promise(resolve => setTimeout(resolve, 20));
    assert.ok(releaseCreation);
    await page.getByRole('button', { name: 'Заблокировать доступ', exact: true }).click();
    await page.getByRole('heading', { name: 'Личные данные защищены' }).waitFor();
    releaseCreation();
    await page.waitForTimeout(200);
    await secretAbsent(); assert.equal(await page.locator('article.client').count(), 0);
    unlocked = true;
    await page.getByRole('button', { name: 'Проверить разрешение', exact: true }).click();
    await card(3).waitFor();
    await page.getByRole('heading', { name: 'Проверьте результат создания', exact: true }).waitFor();
    assert.equal(clients.length, 3); await secretAbsent();
    checks.push('lock clears transient data; late create response cannot reveal key; unknown retained in current screen');

    stage = 'expiry';
    unlocked = false;
    await page.getByRole('button', { name: 'Обновить список', exact: true }).click();
    await page.getByRole('heading', { name: 'Личные данные защищены' }).waitFor();
    await secretAbsent(); assert.equal(await page.locator('article.client').count(), 0);
    unlocked = true;
    await page.getByRole('button', { name: 'Проверить разрешение', exact: true }).click();
    await card(3).waitFor();
    assert.equal(await page.evaluate(() => localStorage.length + sessionStorage.length), 0);
    assert.ok(!tokens.some(token => logs.some(log => log.includes(token))));
    assert.deepEqual(external, []); assert.deepEqual(errors, []);
    assert.ok(requested.filter(url => url.startsWith('/admin/')).every(url => url === '/admin/lock' || url === '/admin/session' || url === '/admin/consumer-inboxes' || url.startsWith('/admin/consumers')));
    assert.equal(await page.evaluate(() => document.documentElement.scrollWidth > innerWidth + 1), false);
    checks.push('401 hides data/secret; no browser storage, console secrets, external/legacy API requests or page errors');
    // Screenshot only after the transient key has been removed. No token-bearing artifact.
    await secretAbsent();
    await page.screenshot({ path: path.join(output, 'consumer-access.png'), fullPage: true });
    const result = { status: 'passed', scope: 'Angular + HTTP fixture only, NOT Rust/LocalAdmin/SQLite runtime', checks,
      realBrowser: 'Google Chrome', headless: false, viewport: null, maximized: true, disableGpu, browserPid, posts,
      writes, creationRequests, checkedAt: new Date().toISOString(), session: process.env.BOY_SCOUT_VERIFY_SESSION };
    fs.writeFileSync(path.join(output, 'receipt.json'), JSON.stringify(result, null, 2));
    console.log(`PASS: ${checks.length} consumer screen fixture checks. Receipt: ${path.join(output, 'receipt.json')}`);
  } catch (error) {
    const text = page ? await page.locator('body').innerText({ timeout: 2000 }).catch(() => '') : '';
    fs.writeFileSync(path.join(output, 'receipt.json'), JSON.stringify({ status: 'failed', stage, checks, failureKind: error.code ?? error.name,
      clients, writes, creationRequests,
      disableGpu, browserPid,
      screenText: text.replace(/ainbox_[a-f0-9]{64}/g, '[REDACTED]'),
      diagnostic: String(error.message).replace(/ainbox_[a-f0-9]{64}/g, '[REDACTED]').slice(0, 1200) }, null, 2));
    console.error(`FAIL: consumer screen at ${stage}; diagnostics redacted. Receipt: ${path.join(output, 'receipt.json')}`);
    process.exitCode = 1;
  } finally {
    releaseCreation?.();
    try {
      console.log('Fixture cleanup: closing owned Chrome');
      if (browserServer) {
      const deadline = new Promise(resolve => { const timer = setTimeout(() => resolve(false), 5000); timer.unref(); });
      if (!await Promise.race([browserServer.close().then(() => true), deadline])) {
        console.log('Fixture cleanup: graceful close timed out; terminating only owned Chrome');
        // Public process handle belongs to this launchServer, never a PID found by port/name.
        const owned = browserServer.process();
        if (owned.exitCode === null && owned.signalCode === null) {
          const ended = new Promise(resolve => owned.once('exit', resolve));
          owned.kill('SIGKILL');
          await Promise.race([ended, new Promise((_, reject) => setTimeout(() => reject(new Error('Owned Chrome cleanup failed')), 5000))]);
        }
      }
      } else if (browser) await browser.close();
    } catch (error) {
      fs.writeFileSync(path.join(output, 'cleanup.json'), JSON.stringify({ status: 'failed', browserPid,
        failureKind: error.code ?? error.name, note: 'Only this launchServer process was targeted; do not stop other Chrome processes.' }, null, 2));
      console.error(`Owned Chrome cleanup was not confirmed (PID ${browserPid}); see cleanup.json`);
      process.exitCode = 1;
    } finally {
      console.log('Fixture cleanup: closing own HTTP listener');
      await new Promise(resolve => { server.close(resolve); server.closeAllConnections(); });
    }
  }
})().catch(() => { console.error('Consumer screen verification failed before browser scenario; diagnostics redacted.'); process.exitCode = 1; });
