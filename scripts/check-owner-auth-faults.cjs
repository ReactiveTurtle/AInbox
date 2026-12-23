// Actual retained Angular, explicitly MOCKED HTTP faults. Does not replace native T1 evidence.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const http = require('node:http');
if (!process.env.BOY_SCOUT_VERIFY_SESSION) throw new Error('Use invoke-verify.ps1');
const [modulePath, assets, output] = process.argv.slice(2);
const { chromium } = require(modulePath);
const A = 'ainbox_' + 'a'.repeat(64), B = 'ainbox_' + 'b'.repeat(64);
const password = 'isolated fault fixture password';
const redact = text => String(text).replace(/ainbox_[a-f0-9]{64}/g, '[REDACTED]').replaceAll(password, '[REDACTED]');
const deferred = () => { let resolve; const promise = new Promise(r => { resolve = r; }); return { promise, resolve }; };
const receipt = token => ({ sessionToken: token, expiresAtMillis: Date.now() + 3600000 });
const projection = title => ({ items: [{ id: 'n:1', kind: 'notification', status: 'unread', source: 'Fault fixture', title, message: 'Private fixture data', readAtMillis: null, createdAtMillis: null }], nextBefore: null });

async function fixture() {
  const state = { registered: true, registerMode: '', logoutMode: '', holdInbox: false, holdOldSession: false,
    inboxArrived: deferred(), sessionArrived: deferred(), logoutArrived: deferred(),
    inboxRelease: deferred(), sessionRelease: deferred(), logoutRelease: deferred(),
    registerPosts: 0, statusGets: 0, tokens: new Set([A]), operations: [] };
  const server = http.createServer(async (req, res) => {
    const url = new URL(req.url, 'http://127.0.0.1');
    const auth = req.headers.authorization === `Bearer ${A}` ? 'A' : req.headers.authorization === `Bearer ${B}` ? 'B' : req.headers.authorization ? 'other' : 'none';
    const operation = { method: req.method, path: url.pathname, auth, status: null };
    state.operations.push(operation);
    const json = (status, body) => { operation.status = status; res.writeHead(status, { 'content-type': 'application/json', 'cache-control': 'no-store' }); res.end(status === 204 ? undefined : JSON.stringify(body)); };
    try {
      if (url.pathname === '/health') return json(200, { status: 'ok' });
      if (url.pathname === '/admin/auth/status') { state.statusGets++; return json(200, { registered: state.registered }); }
      if (url.pathname === '/admin/auth/register' && req.method === 'POST') {
        state.registerPosts++; state.registered = true;
        if (state.registerMode === 'abort') { operation.status = 'transport-abort'; req.socket.destroy(); return; }
        return json(409, { error: 'Conflict' });
      }
      if (url.pathname === '/admin/auth/login' && req.method === 'POST') {
        // Consume fixture credentials only in memory. Never write request bodies or raw headers.
        for await (const _chunk of req) { /* discarded */ }
        state.tokens.add(B); return json(200, receipt(B));
      }
      if (url.pathname === '/admin/auth/logout' && req.method === 'POST') {
        state.logoutArrived.resolve();
        if (state.logoutMode === 'hold500') await state.logoutRelease.promise;
        if (['500', 'hold500'].includes(state.logoutMode)) return json(500, { error: 'Fixture logout failure' });
        if (state.logoutMode === 'abort') { operation.status = 'transport-abort'; req.socket.destroy(); return; }
        state.tokens.delete(auth === 'A' ? A : B); return json(204);
      }
      if (url.pathname === '/admin/session') {
        if (state.holdOldSession && auth === 'A') {
          state.sessionArrived.resolve(); await state.sessionRelease.promise; return json(401, { error: 'Delayed old session' });
        }
        return json(state.tokens.has(auth === 'A' ? A : auth === 'B' ? B : '') ? 204 : 401, {});
      }
      if (url.pathname.startsWith('/admin/')) {
        if (!state.tokens.has(auth === 'A' ? A : auth === 'B' ? B : '')) return json(401, {});
        if (url.pathname === '/admin/inbox') {
          if (state.holdInbox) { state.inboxArrived.resolve(); await state.inboxRelease.promise; return json(200, projection('STALE private response')); }
          return json(200, projection(`Private account ${auth}`));
        }
        return json(404, {}); // Channels are deliberately unsupported; no adapter/OS store.
      }
      const relative = url.pathname === '/' ? 'index.html' : url.pathname.replace(/^\/ui-assets\//, '');
      const file = path.resolve(assets, relative);
      if (!file.startsWith(path.resolve(assets) + path.sep) || !fs.existsSync(file) || !fs.statSync(file).isFile()) return json(404, {});
      operation.status = 200;
      res.writeHead(200, { 'content-type': { '.html': 'text/html; charset=utf-8', '.js': 'application/javascript', '.css': 'text/css' }[path.extname(file)] || 'application/octet-stream',
        'content-security-policy': "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; connect-src 'self'; img-src 'self' data:; base-uri 'self'; frame-ancestors 'none'" });
      fs.createReadStream(file).pipe(res);
    } catch { if (!res.destroyed) res.destroy(); }
  });
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
  return { state, origin: `http://127.0.0.1:${server.address().port}`, close: async () => {
    state.inboxRelease.resolve(); state.sessionRelease.resolve(); state.logoutRelease.resolve();
    server.closeAllConnections(); await new Promise(resolve => server.close(resolve));
  } };
}

(async () => {
  let browserServer, launching, browser, profile, passed = false, stage = 'launch';
  const scenarios = [], errors = [], external = [];
  const cancel = deferred();
  // Standalone PowerShell invocation normally has EOF stdin; only explicit data cancels.
  process.stdin.once('data', () => cancel.resolve()); process.stdin.resume();
  const cancelled = cancel.promise.then(() => { throw new Error('Owned fault browser cancelled'); });
  const privateAbsent = async page => assert.equal(await page.locator('article.entry,[data-producer-id],[data-client-id]').count(), 0);
  const authScreenOnly = async page => {
    assert.equal(await page.locator('.layout,.sidebar,app-consumer-access').count(), 0, 'workspace must be unmounted while locked');
    assert.equal(await page.getByRole('navigation', { name: 'Основная навигация' }).count(), 0);
    assert.equal(await page.locator('#owner-heading').evaluate(node => node.tagName), 'H1');
    assert.equal(await page.locator('main').count(), 1);
  };
  const settle = page => page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
  const freshLogin = async page => {
    await page.getByRole('heading', { name: 'Войти', exact: true }).waitFor();
    await page.getByLabel('Логин', { exact: true }).fill('FaultOwner');
    await page.getByLabel('Пароль', { exact: true }).fill(password);
    await page.getByRole('button', { name: 'Войти', exact: true }).click();
    await page.getByRole('heading', { name: 'Private account B', exact: true }).waitFor();
  };
  const scenario = async (name, options, body) => {
    stage = name;
    const f = await fixture();
    const record = { name, status: 'running', origin: f.origin, startedAt: new Date().toISOString() };
    scenarios.push(record);
    let context, deadline;
    try {
      Object.assign(f.state, options.state);
      context = await browser.newContext({ viewport: null });
      await context.route('**/*', route => {
        const request = route.request(), url = new URL(request.url());
        if (url.origin === f.origin) {
          // Abort at the browser request boundary, not mid-TCP before the request
          // body is consumed (Chrome may transparently replay that transport).
          if (url.pathname === '/admin/auth/register' && request.method() === 'POST' && f.state.registerMode === 'abort') {
            f.state.registerPosts++; f.state.registered = true;
            f.state.operations.push({ method: 'POST', path: url.pathname, auth: 'none', status: 'mocked-browser-route-abort' });
            return route.abort('failed');
          }
          return route.continue();
        }
        external.push(name); return route.abort();
      });
      let registrationRequests = 0;
      context.on('request', request => {
        if (new URL(request.url()).pathname === '/admin/auth/register' && request.method() === 'POST') registrationRequests++;
      });
      await context.addInitScript(({ token, expired, timer, fault }) => {
        if (token) sessionStorage.setItem('ainbox.owner.session', JSON.stringify({ sessionToken: token, expiresAtMillis: Date.now() + (expired ? -1000 : timer ? 10000 : 3600000) }));
        const get = Storage.prototype.getItem, set = Storage.prototype.setItem;
        window.__ownerStorageFault = fault;
        Storage.prototype.getItem = function (key) {
          if (this === sessionStorage && window.__ownerStorageFault === 'read') throw new DOMException('Fixture unavailable', 'SecurityError');
          return get.call(this, key);
        };
        Storage.prototype.setItem = function (key, value) {
          if (this === sessionStorage && window.__ownerStorageFault === 'write') throw new DOMException('Fixture unavailable', 'QuotaExceededError');
          return set.call(this, key, value);
        };
      }, { token: options.seed === false ? null : A, expired: !!options.expired, timer: !!options.timer, fault: options.storageFault ?? '' });
      const page = await context.newPage();
      page.setDefaultTimeout(10000);
      page.on('pageerror', e => errors.push(redact(e.message)));
      page.on('console', m => {
        if ([A, B, password].some(s => m.text().includes(s))) errors.push('Secret in browser console');
        if (/content security policy|violates.*directive/i.test(m.text())) errors.push('CSP error');
      });
      if (options.timer) await page.clock.install();
      await page.goto(f.origin);
      await Promise.race([body(page, f.state), new Promise((_, reject) => {
        deadline = setTimeout(() => reject(new Error('Fault scenario exceeded 30 seconds')), 30000);
      })]);
      await settle(page);
      assert.deepEqual(await context.cookies(), []);
      assert.equal(await page.evaluate(() => localStorage.length), 0);
      const html = await page.content();
      assert.ok(![A, B, password].some(s => html.includes(s)), 'no secret in DOM');
      assert.ok(![A, B, password].some(s => page.url().includes(s)), 'no secret in URL');
      assert.ok(!f.state.operations.some(o => o.method === 'PUT'), 'no mark/read/answer actions');
      if (name.startsWith('registration-')) {
        assert.equal(registrationRequests, 1, 'exactly one application registration request, no retry');
        record.registrationRequests = registrationRequests;
      }
      record.status = 'passed';
    } catch (e) {
      record.status = 'failed'; record.error = redact(e.message); throw e;
    } finally {
      clearTimeout(deadline);
      if (context) await context.close();
      await f.close();
      record.fixtureClosed = true; record.finishedAt = new Date().toISOString(); record.operations = f.state.operations;
      fs.writeFileSync(path.join(output, 'fault-scenarios.json'), JSON.stringify(scenarios, null, 2));
    }
  };
  try {
    await Promise.race([cancelled, (async () => {
      launching = chromium.launchServer({ channel: 'chrome', headless: false, args: ['--start-maximized'] });
      browserServer = await launching;
      profile = browserServer.process().spawnargs.find(a => a.startsWith('--user-data-dir='))?.slice('--user-data-dir='.length);
      browser = await chromium.connect(browserServer.wsEndpoint());
      for (const storageFault of ['read', 'write']) await scenario(`storage-${storageFault}-fails-closed`, { storageFault }, async (page, state) => {
        await page.getByRole('alert').filter({ hasText: 'Хранилище вкладки недоступно.' }).waitFor();
        await privateAbsent(page);
        await authScreenOnly(page);
        assert.equal(await page.getByRole('button', { name: 'Войти', exact: true }).isDisabled(), true);
        assert.ok(state.operations.every(o => o.auth === 'none'), 'storage error must never send Bearer');
        assert.ok(!state.operations.some(o => o.method === 'POST'));
      });
      await scenario('saved-expired-receipt-denied', { expired: true }, async (page, state) => {
        await page.getByRole('heading', { name: 'Войти', exact: true }).waitFor(); await privateAbsent(page);
        await authScreenOnly(page);
        assert.equal(await page.evaluate(() => sessionStorage.length), 0);
        assert.ok(state.operations.every(o => o.auth === 'none'));
      });
      await scenario('timer-expiry-clears-private-ui', { timer: true }, async page => {
        await page.getByRole('heading', { name: 'Private account A', exact: true }).waitFor();
        await page.clock.runFor(11000);
        await page.getByRole('heading', { name: 'Войти', exact: true }).waitFor(); await privateAbsent(page);
        await authScreenOnly(page);
        assert.equal(await page.evaluate(() => sessionStorage.length), 0);
        await page.screenshot({ path: path.join(output, 'expired-private-hidden.png'), fullPage: true });
      });
      for (const logoutMode of ['500', 'abort']) await scenario(`logout-${logoutMode}-clears-local-unknown-server`, { state: { logoutMode } }, async (page, state) => {
        await page.getByRole('heading', { name: 'Private account A', exact: true }).waitFor();
        await page.getByRole('button', { name: 'Выйти', exact: true }).click();
        await page.getByRole('alert').filter({ hasText: 'Серверный выход не подтверждён' }).waitFor();
        await page.getByRole('heading', { name: 'Войти', exact: true }).waitFor(); await privateAbsent(page);
        await authScreenOnly(page);
        assert.equal(await page.evaluate(() => sessionStorage.length), 0);
        assert.ok(state.tokens.has(A), 'fixture server deliberately has not revoked old session');
      });
      for (const destination of ['navigation', 'logout']) await scenario(`late-private-response-after-${destination}`, {}, async (page, state) => {
        await page.getByRole('heading', { name: 'Private account A', exact: true }).waitFor();
        state.holdInbox = true;
        await page.getByRole('button', { name: 'Обновить', exact: true }).click(); await state.inboxArrived.promise;
        if (destination === 'navigation') {
          await page.getByRole('navigation', { name: 'Основная навигация' }).getByRole('link', { name: 'Каналы связи', exact: true }).click();
          await page.getByRole('heading', { name: 'Каналы связи', exact: true }).waitFor();
        } else {
          await page.getByRole('button', { name: 'Выйти', exact: true }).click();
          await page.getByRole('heading', { name: 'Войти', exact: true }).waitFor();
          await authScreenOnly(page);
        }
        const response = page.waitForResponse(r => new URL(r.url()).pathname === '/admin/inbox');
        state.inboxRelease.resolve(); await response; await settle(page); await privateAbsent(page);
        assert.equal(await page.getByText('STALE private response', { exact: true }).count(), 0);
      });
      await scenario('late-old-401-does-not-clear-fresh-login', {}, async (page, state) => {
        await page.getByRole('heading', { name: 'Private account A', exact: true }).waitFor();
        state.holdOldSession = true;
        await page.evaluate(() => window.dispatchEvent(new Event('focus'))); await state.sessionArrived.promise;
        await page.getByRole('button', { name: 'Выйти', exact: true }).click(); await freshLogin(page);
        const response = page.waitForResponse(r => new URL(r.url()).pathname === '/admin/session' && r.status() === 401);
        state.sessionRelease.resolve(); await response; await settle(page);
        await page.getByRole('heading', { name: 'Private account B', exact: true }).waitFor();
        assert.ok(await page.evaluate(t => JSON.parse(sessionStorage.getItem('ainbox.owner.session')).sessionToken === t, B));
      });
      await scenario('late-logout-failure-does-not-affect-fresh-login', { state: { logoutMode: 'hold500' } }, async (page, state) => {
        await page.getByRole('heading', { name: 'Private account A', exact: true }).waitFor();
        await page.getByRole('button', { name: 'Выйти', exact: true }).click(); await state.logoutArrived.promise;
        await freshLogin(page);
        const response = page.waitForResponse(r => new URL(r.url()).pathname === '/admin/auth/logout');
        state.logoutRelease.resolve(); await response; await settle(page);
        await page.getByRole('heading', { name: 'Private account B', exact: true }).waitFor();
        assert.equal(await page.getByRole('alert').filter({ hasText: 'Серверный выход не подтверждён' }).count(), 0);
        assert.ok(await page.evaluate(t => JSON.parse(sessionStorage.getItem('ainbox.owner.session')).sessionToken === t, B));
      });
      for (const registerMode of ['409', 'abort']) await scenario(`registration-${registerMode}-reconciles-without-retry`, { seed: false, state: { registered: false, registerMode } }, async (page, state) => {
        await page.getByRole('heading', { name: 'Создать аккаунт', exact: true }).waitFor();
        await authScreenOnly(page);
        const beforeStatus = state.statusGets;
        await page.getByLabel('Логин', { exact: true }).fill('FaultOwner');
        await page.getByLabel('Пароль', { exact: true }).fill(password);
        await page.getByLabel('Повторите пароль', { exact: true }).fill(password);
        await page.getByRole('button', { name: 'Создать аккаунт', exact: true }).click();
        await page.getByRole('heading', { name: 'Войти', exact: true }).waitFor();
        await authScreenOnly(page);
        await page.getByRole('alert').filter({ hasText: registerMode === '409' ? 'Аккаунт уже создан.' : 'Результат регистрации был неизвестен.' }).waitFor();
        assert.equal(state.registerPosts, 1); assert.ok(state.statusGets > beforeStatus);
        assert.equal(await page.getByLabel('Пароль', { exact: true }).inputValue(), '');
        assert.equal(await page.evaluate(() => sessionStorage.length), 0); await privateAbsent(page);
        await page.reload(); await page.getByRole('heading', { name: 'Войти', exact: true }).waitFor();
        assert.equal(state.registerPosts, 1, 'no registration retry on reload');
      });
      assert.deepEqual(errors, []); assert.deepEqual(external, []); passed = true;
    })()]);
  } catch (e) {
    fs.writeFileSync(path.join(output, 'fault-failure.json'), JSON.stringify({ stage, error: redact(e.message), code: e.code ?? e.name }, null, 2));
    process.exitCode = 1;
  } finally {
    process.stdin.destroy();
    let chromeExited = false, profileRemoved = false;
    try {
      if (!browserServer && launching) browserServer = await launching;
      if (browserServer) {
        const closed = await Promise.race([browserServer.close().then(() => true), new Promise(resolve => { const t = setTimeout(() => resolve(false), 5000); t.unref(); })]);
        if (!closed) await browserServer.kill();
        chromeExited = browserServer.process().exitCode !== null || browserServer.process().signalCode !== null;
        profileRemoved = !!profile && !fs.existsSync(profile);
      }
    } catch { passed = false; process.exitCode = 1; }
    fs.writeFileSync(path.join(output, 'fault-browser-receipt.json'), JSON.stringify({ status: passed ? 'passed' : 'failed', stage,
      scope: 'actual Angular + mocked disposable HTTP fault fixtures, not native owner server evidence', scenarios: scenarios.map(({ operations, ...r }) => r),
      chromeExited, profileRemoved, chrome: true, headless: false, maximized: true, viewport: null, errors, external, noHarOrTracing: true }, null, 2));
  }
})().catch(e => { console.error(redact(e.message)); process.exitCode = 1; });
