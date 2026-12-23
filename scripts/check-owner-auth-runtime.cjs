// Actual native owner auth, no routed/mocked HTTP responses, no saved credentials/HAR.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
if (!process.env.BOY_SCOUT_VERIFY_SESSION) throw new Error('Use invoke-verify.ps1');
const [modulePath, origin, secondOrigin, output] = process.argv.slice(2);
const { chromium } = require(modulePath);
const login = 'RuntimeOwner', password = 'isolated fixture password 2026';
const secrets = [password];
const redact = value => String(value).replace(/ainbox_[a-f0-9]{64}/g, '[REDACTED]').replaceAll(password, '[REDACTED]');
(async () => {
  let server, launching, browser, profile, stage = 'launch', passed = false;
  let cancelled = false, chromeExited = false, profileRemoved = false;
  const stages = [];
  const markStage = name => {
    stage = name;
    stages.push({ stage, at: new Date().toISOString(), origin });
    fs.writeFileSync(path.join(output, 'browser-stages.json'), JSON.stringify(stages, null, 2));
  };
  const checks = [], operations = [], networkFailures = [], pageErrors = [], consoleMessages = [];
  const authScreenOnly = async (page, heading) => {
    await page.getByRole('heading', { name: heading, exact: true, level: 1 }).waitFor();
    assert.equal(await page.locator('.layout,.sidebar,app-consumer-access,article.entry').count(), 0, 'workspace is not mounted before session confirmation');
    assert.equal(await page.getByRole('navigation', { name: 'Основная навигация' }).count(), 0);
    assert.equal(await page.getByRole('button', { name: 'Выйти', exact: true }).count(), 0);
    assert.equal(await page.locator('main').count(), 1);
    assert.equal(await page.locator('#owner-policy,#owner-auth > p:not([role])').count(), 0, 'auth screen has no explanatory paragraphs');
    assert.equal(await page.locator('input[aria-describedby]').evaluateAll(inputs => inputs.every(input =>
      input.getAttribute('aria-describedby').split(/\s+/).every(id => !!document.getElementById(id)))), true, 'field descriptions only reference existing errors');
  };
  const cancellation = new Promise((_, reject) => {
    const cancel = () => { cancelled = true; reject(new Error('Owned browser cancelled by parent')); };
    process.stdin.once('data', cancel); process.stdin.once('end', cancel); process.stdin.resume();
  });
  const api = async (method, route, token, body, extra = {}) => {
    const response = await fetch(origin + route, { method, redirect: 'manual', signal: AbortSignal.timeout(10000),
      headers: { ...(token ? { authorization: `Bearer ${token}` } : {}), ...(body ? { 'content-type': 'application/json' } : {}), ...extra },
      ...(body ? { body: body instanceof URLSearchParams ? body : JSON.stringify(body) } : {}) });
    operations.push({ role: token ? 'fixture-bearer' : 'anonymous', method, path: route, status: response.status });
    return response;
  };
  try {
    await Promise.race([cancellation, (async () => {
      markStage('launch');
      launching = chromium.launchServer({ channel: 'chrome', headless: false, args: ['--start-maximized'] });
      server = await launching;
      markStage('chrome-created');
      profile = server.process().spawnargs.find(arg => arg.startsWith('--user-data-dir='))?.slice('--user-data-dir='.length);
      browser = await chromium.connect(server.wsEndpoint());
      const context = await browser.newContext({ viewport: null });
      await context.route('**/*', route => {
        const url = new URL(route.request().url());
        if ([origin, secondOrigin].includes(url.origin)) return route.continue();
        networkFailures.push('external request blocked'); return route.abort();
      });
      const page = await context.newPage();
      page.setDefaultTimeout(15000);
      page.on('pageerror', e => pageErrors.push(redact(e.message)));
      page.on('console', m => consoleMessages.push(m.text()));
      const observedRequests = [];
      context.on('request', request => {
        const url = new URL(request.url()), headers = request.headers();
        observedRequests.push({ url: request.url(), method: request.method(), authorization: headers.authorization, cookie: headers.cookie, setup: headers['x-ainbox-setup'] });
      });
      page.on('response', r => {
        const u = new URL(r.url());
        if (u.origin === origin && u.pathname.startsWith('/admin/'))
          operations.push({ role: 'browser', method: r.request().method(), path: u.pathname, status: r.status() });
      });
      markStage('direct-website-registration-form');
      await page.goto(origin);
      await authScreenOnly(page, 'Создать аккаунт');
      assert.equal(await page.locator('article.entry').count(), 0);
      assert.equal(await page.evaluate(() => sessionStorage.length + localStorage.length), 0);
      assert.equal(await page.getByLabel('Пароль', { exact: true }).inputValue(), '');
      assert.equal(await page.getByLabel('Повторите пароль', { exact: true }).inputValue(), '');
      await page.screenshot({ path: path.join(output, 'registration-empty.png'), fullPage: true });
      for (const hash of ['#channels', '#integrations', '#inbox']) {
        await page.evaluate(hash => { window.location.hash = hash; }, hash);
        await authScreenOnly(page, 'Создать аккаунт');
      }
      assert.ok(!observedRequests.some(r => /^\/admin\/(inbox|producers|consumers|consumer-inboxes|telegram|vk)(\/|$)/.test(new URL(r.url).pathname)), 'locked deep links do not load workspace data');
      checks.push('standalone registration H1 without menu/workspace/private requests on root and section deep links; empty fields and no storage');
      markStage('anonymous-and-role-boundaries');
      for (const route of ['/admin/session', '/admin/inbox', '/admin/producers', '/admin/consumers'])
        assert.equal((await api('GET', route)).status, 401, `anonymous ${route}`);
      assert.equal((await api('GET', '/admin/session', null, null, { cookie: 'ainbox_admin=legacy-fixture' })).status, 401);
      assert.equal((await api('POST', '/admin/unlock', null, new URLSearchParams({ grant: 'invalid-fixture-proof' }), { origin: 'null', 'content-type': 'application/x-www-form-urlencoded' })).status, 403);
      assert.equal((await api('POST', '/admin/auth/bootstrap')).status, 404, 'removed OS bootstrap route');
      const producerResponse = await api('POST', '/v1/producers', null, { name: 'Owner runtime source', apiBaseUrl: 'http://127.0.0.1:1/provider/' });
      assert.equal(producerResponse.status, 201);
      const producer = await producerResponse.json(); secrets.push(producer.token);
      const consumerResponse = await api('POST', '/v1/consumers', null, { name: 'Owner runtime consumer' });
      assert.equal(consumerResponse.status, 201);
      const consumer = await consumerResponse.json(); secrets.push(consumer.token);
      for (const [role, credential] of [['producer', producer.token], ['consumer', consumer.token]]) {
        for (const route of ['/admin/session', '/admin/inbox'])
          assert.equal((await api('GET', route, credential)).status, 401, `${role} must not be owner`);
        assert.equal((await api('GET', `/v1/${role}s/current`, credential)).status, 200);
      }
      assert.equal((await api('GET', '/v1/consumers/inbox', consumer.token)).status, 403);
      const payload = '<img src=x onerror="window.__ownerXss=1">';
      const noticeResponse = await api('POST', '/v1/notifications', producer.token, {
        externalId: 'owner-runtime-only', title: 'Owner runtime inbox', message: `Isolated native owner fixture ${payload}`, sessionId: 'ses_owner_fixture',
      });
      assert.equal(noticeResponse.status, 201);
      const notice = await noticeResponse.json();
      checks.push('real anonymous/legacy/Producer/Consumer credentials denied owner; public roles independent; Consumer has no initial inbox grant');
      markStage('password-validation-before-registration');
      await page.getByLabel('Логин', { exact: true }).fill(login);
      await page.getByRole('button', { name: 'Создать аккаунт', exact: true }).click();
      await page.locator('#owner-password-error').getByText('Введите пароль.', { exact: true }).waitFor();
      await page.screenshot({ path: path.join(output, 'password-required-validation.png'), fullPage: true });
      const passwordInput = page.getByLabel('Пароль', { exact: true });
      for (const [value, text] of [['short', 'не менее 12 символов'], ['x'.repeat(129), 'не более 128 символов']]) {
        await passwordInput.fill(value);
        await page.locator('#owner-password-error').filter({ hasText: text }).waitFor();
        assert.equal(await passwordInput.getAttribute('aria-invalid'), 'true');
        await page.getByRole('button', { name: 'Создать аккаунт', exact: true }).click();
        assert.equal((await passwordInput.inputValue()).length, value.length, 'invalid input is preserved for correction');
      }
      await passwordInput.fill('😀'.repeat(128));
      await page.locator('#owner-password-error').waitFor({ state: 'detached' });
      assert.equal(await page.locator('#owner-password-error').count(), 0, 'Unicode bound counts characters rather than UTF-16 units');
      await passwordInput.fill(password);
      await page.getByLabel('Повторите пароль', { exact: true }).fill('different fixture password');
      await page.getByRole('button', { name: 'Создать аккаунт', exact: true }).click();
      await page.locator('#owner-confirmation-error').getByText('Пароли не совпадают.', { exact: true }).waitFor();
      assert.equal(observedRequests.filter(r => r.method === 'POST' && new URL(r.url).pathname === '/admin/auth/register').length, 0, 'invalid passwords/confirmation never reach the API');
      await page.getByLabel('Повторите пароль', { exact: true }).fill(password);
      await page.locator('#owner-confirmation-error').waitFor({ state: 'detached' });
      assert.equal(await page.locator('#owner-confirmation-error').count(), 0);
      checks.push('live required/short/long/Unicode password and confirmation validation; accessible errors; invalid submissions blocked without clearing typed input');
      markStage('register-confirm-session');
      await page.getByLabel('Логин', { exact: true }).fill(login);
      await page.getByLabel('Пароль', { exact: true }).fill(password);
      await page.getByLabel('Повторите пароль', { exact: true }).fill(password);
      const registeredResponse = page.waitForResponse(r => r.url() === `${origin}/admin/auth/register`);
      await page.getByRole('button', { name: 'Создать аккаунт', exact: true }).click();
      const registered = await registeredResponse;
      assert.equal(registered.status(), 200);
      const registrationHeaders = await registered.request().allHeaders();
      assert.equal(registrationHeaders['x-ainbox-setup'], undefined);
      assert.equal(registrationHeaders['x-ainbox-admin'], '1');
      assert.equal(registrationHeaders.origin, origin);
      assert.equal(registered.headers()['cache-control'], 'no-store');
      assert.equal(registered.headers()['set-cookie'], undefined);
      const ownerReceipt = await registered.json(), token = ownerReceipt.sessionToken;
      assert.ok(/^ainbox_[a-f0-9]{64}$/.test(token)); secrets.push(token);
      assert.ok(ownerReceipt.expiresAtMillis > Date.now() + 11.99 * 3600000 && ownerReceipt.expiresAtMillis <= Date.now() + 12 * 3600000);
      const entry = page.locator('article.entry').filter({ hasText: 'Owner runtime inbox' });
      await entry.waitFor();
      const confirmed = observedRequests.find(r => r.url === `${origin}/admin/session` && r.authorization === `Bearer ${token}`);
      assert.ok(confirmed, 'UI must confirm exact Bearer before private projection');
      assert.ok(operations.some(o => o.role === 'browser' && o.path === '/admin/session' && o.status === 204));
      assert.ok(operations.some(o => o.role === 'browser' && o.path === '/admin/inbox' && o.status === 200));
      assert.equal((await api('GET', '/admin/session', token)).status, 204);
      assert.equal((await api('GET', '/admin/inbox', token)).status, 200);
      assert.equal(await page.locator('input[type=password]').count(), 0);
      assert.equal(await page.evaluate(() => sessionStorage.getItem('ainbox.owner.setup')), null);
      assert.equal(await page.evaluate(() => localStorage.length), 0);
      assert.deepEqual(await context.cookies(), []);
      assert.ok(!(await page.content()).includes(token));
      assert.equal(await page.evaluate(() => window.__ownerXss), undefined);
      await entry.getByText('Не прочитано', { exact: true }).waitFor();
      await page.screenshot({ path: path.join(output, 'logged-in-inbox.png'), fullPage: true });
      assert.equal((await api('POST', '/admin/auth/register', null, { login, password }, { origin, 'x-ainbox-admin': '1' })).status, 409);
      checks.push('direct root URL shows registration with empty storage; real JSON register has exact Origin/admin header and no setup; confirms Bearer; repeated registration 409; no cookies/localStorage/password DOM; payload inert');
      markStage('shared-navigation-and-reload');
      const nav = page.getByRole('navigation', { name: 'Основная навигация' });
      const shell = await page.locator('.layout').elementHandle();
      for (const section of ['Источники', 'Каналы связи', 'Входящие', 'Источники']) {
        await nav.getByRole('link', { name: section, exact: true }).click();
        await page.getByRole('heading', { name: section, exact: true }).waitFor();
        assert.equal(await shell.evaluate(element => element === document.querySelector('.layout')), true);
        assert.equal(await page.locator('#owner-auth').count(), 0);
      }
      await page.locator(`article[data-producer-id="${producer.id}"]`).waitFor();
      await page.locator(`article[data-client-id="${consumer.id}"]`).getByText('Нет доступа ни к одному inbox.', { exact: true }).waitFor();
      let heldConfirmation;
      let confirmationArrived;
      const confirming = new Promise(resolve => { confirmationArrived = resolve; });
      await page.route(`${origin}/admin/session`, route => {
        heldConfirmation = route;
        confirmationArrived();
      }, { times: 1 });
      await page.reload();
      await confirming;
      await authScreenOnly(page, 'Войти');
      await page.screenshot({ path: path.join(output, 'session-confirmation-no-shell.png'), fullPage: true });
      await heldConfirmation.continue();
      await page.locator(`article[data-producer-id="${producer.id}"]`).waitFor();
      assert.ok(await page.evaluate(t => JSON.parse(sessionStorage.getItem('ainbox.owner.session')).sessionToken === t, token));
      checks.push('same shell/auth across Inbox/Sources/Channels; both distinct registrations rendered; reload retains and confirms tab session');
      markStage('origin-and-browser-context-isolation');
      const separate = await browser.newContext({ viewport: null });
      const separatePage = await separate.newPage();
      await separatePage.goto(`${origin}/#integrations`);
      await authScreenOnly(separatePage, 'Войти');
      await separatePage.screenshot({ path: path.join(output, 'login-standalone.png'), fullPage: true });
      assert.equal(await separatePage.locator('article.entry,[data-producer-id],[data-client-id]').count(), 0);
      assert.equal(await separatePage.evaluate(() => sessionStorage.length + localStorage.length), 0);
      await separate.close();
      const secondPage = await context.newPage();
      await secondPage.goto(`${secondOrigin}/#inbox`);
      await authScreenOnly(secondPage, 'Создать аккаунт');
      assert.equal(await secondPage.evaluate(() => sessionStorage.length + localStorage.length), 0);
      for (const r of observedRequests.filter(r => new URL(r.url).origin === secondOrigin)) {
        assert.equal(r.authorization, undefined, 'second-origin application request has no owner Bearer');
        assert.equal(r.cookie, undefined, 'second-origin request has no cookie');
      }
      await secondPage.close();
      checks.push('separate browser context requires login, not second registration; second own port has no sessionStorage/Bearer/Cookie');
      markStage('logout-and-generic-login');
      await page.getByRole('button', { name: 'Выйти', exact: true }).click();
      await authScreenOnly(page, 'Войти');
      assert.equal((await api('GET', '/admin/session', token)).status, 401);
      assert.equal(await page.locator('article.entry,[data-producer-id],[data-client-id]').count(), 0);
      assert.equal(await page.evaluate(() => sessionStorage.length + localStorage.length), 0);
      await page.screenshot({ path: path.join(output, 'login-after-logout.png'), fullPage: true });
      const failedMessages = [];
      for (const username of ['UnknownRuntimeOwner', login]) {
        await page.getByLabel('Логин', { exact: true }).fill(username);
        await page.getByLabel('Пароль', { exact: true }).fill('incorrect fixture password');
        const failure = page.waitForResponse(r => r.url() === `${origin}/admin/auth/login`);
        await page.getByRole('button', { name: 'Войти', exact: true }).click();
        const response = await failure; assert.equal(response.status(), 401);
        await page.getByRole('alert').filter({ hasText: 'Не удалось войти.' }).waitFor();
        failedMessages.push(await page.getByRole('alert').allTextContents());
        assert.equal(await page.getByLabel('Пароль', { exact: true }).inputValue(), '');
      }
      assert.deepEqual(failedMessages[0], failedMessages[1]);
      await page.getByLabel('Логин', { exact: true }).fill(login);
      await page.getByLabel('Пароль', { exact: true }).fill(password);
      await page.getByRole('button', { name: 'Войти', exact: true }).click();
      await page.locator(`article[data-producer-id="${producer.id}"]`).waitFor();
      await nav.getByRole('link', { name: 'Входящие', exact: true }).click();
      await entry.getByText('Не прочитано', { exact: true }).waitFor();
      checks.push('logout revokes exact server token and clears private DOM/tab state; wrong name/password generic and input cleared; correct UI login restores unread Inbox');
      markStage('owner-read-shared-receipts');
      // The original Consumer started ungranted; only now the fixture owner explicitly grants it.
      const activeOwner = await page.evaluate(() => JSON.parse(sessionStorage.getItem('ainbox.owner.session')).sessionToken);
      secrets.push(activeOwner);
      const ownerHeaders = { origin, 'x-ainbox-admin': '1', 'sec-fetch-site': 'same-origin' };
      const catalogResponse = await api('GET', '/admin/consumer-inboxes', activeOwner);
      assert.equal(catalogResponse.status, 200);
      const catalog = await catalogResponse.json();
      const bucket = catalog.find(row => row.sources.some(source => source.id === producer.id));
      assert.ok(bucket, 'own Producer inbox is discoverable via owner API');
      assert.equal((await api('PUT', `/admin/consumers/${consumer.id}/grants`, activeOwner,
        { grants: [{ inbox: bucket.inbox, canMarkRead: true }] }, ownerHeaders)).status, 204);
      const pendingResponse = await api('POST', '/v1/text-requests', producer.token,
        { externalId: 'owner-read-pending', title: 'Owner read pending fixture', message: 'Reading is not answering or resolving this request' });
      assert.equal(pendingResponse.status, 201);
      const pending = await pendingResponse.json();
      const consumerItems = async () => {
        const response = await api('GET', '/v1/consumers/inbox', consumer.token);
        assert.equal(response.status, 200); return (await response.json()).items;
      };
      for (let n = 0; n < 2; n++) {
        const items = await consumerItems();
        assert.equal(items.length, 2);
        assert.ok(items.every(item => item.readAtMillis === null), 'Consumer GET never marks read');
      }
      await page.getByRole('button', { name: 'Обновить', exact: true }).click();
      const pendingEntry = page.locator('article.entry').filter({ hasText: 'Owner read pending fixture' });
      await pendingEntry.getByText('Нужен ответ', { exact: true }).waitFor();
      await entry.getByText('Не прочитано', { exact: true }).waitFor();
      assert.ok((await consumerItems()).every(item => item.readAtMillis === null), 'owner UI GET never marks read');
      await page.screenshot({ path: path.join(output, 'owner-read-before.png'), fullPage: true });
      const markFromUi = async (card, id) => {
        const ack = page.waitForResponse(r => r.request().method() === 'PUT' &&
          new URL(r.url()).origin === origin && decodeURIComponent(new URL(r.url()).pathname) === `/admin/inbox/n:${id}/read`);
        await card.getByRole('button', { name: 'Отметить прочитанным', exact: true }).click();
        const response = await ack;
        assert.equal(response.status(), 200);
        const headers = await response.request().allHeaders();
        assert.ok(headers.authorization === `Bearer ${activeOwner}`, 'UI read uses exact current owner Bearer');
        assert.equal(headers.origin, origin); assert.equal(headers['x-ainbox-admin'], '1');
        const result = await response.json();
        assert.equal(result.id, `n:${id}`);
        assert.ok(Number.isSafeInteger(result.readAtMillis) && result.readAtMillis > 0);
        return result;
      };
      const normalRead = await markFromUi(entry, notice.id);
      await entry.getByText('Прочитано', { exact: true }).waitFor();
      assert.equal(await entry.getByRole('button', { name: 'Отметить прочитанным', exact: true }).count(), 0);
      assert.equal((await consumerItems()).find(item => item.id === notice.id).readAtMillis, normalRead.readAtMillis);
      // Native fetch does not use Angular's interceptor: supply the fixture owner explicitly.
      const retry = await page.evaluate(async ({ id, token }) => {
        const response = await fetch(`/admin/inbox/${encodeURIComponent(id)}/read`, { method: 'PUT',
          headers: { authorization: `Bearer ${token}`, 'x-ainbox-admin': '1' } });
        return { status: response.status, receipt: await response.json() };
      }, { id: normalRead.id, token: activeOwner });
      assert.equal(retry.status, 200); assert.deepEqual(retry.receipt, normalRead);
      await page.screenshot({ path: path.join(output, 'owner-read-after.png'), fullPage: true });
      const pendingRead = await markFromUi(pendingEntry, pending.id);
      const pendingBadge = pendingEntry.locator('.muted').filter({ hasText: /Прочитано\s*·/ });
      await pendingBadge.waitFor({ state: 'visible' }); assert.equal(await pendingBadge.count(), 1);
      assert.match((await pendingBadge.innerText()).replace(/\s+/g, ' ').trim(), /^Прочитано ·/);
      await pendingEntry.getByText('Нужен ответ', { exact: true }).waitFor();
      assert.equal(await pendingEntry.getByRole('button', { name: 'Отметить прочитанным', exact: true }).count(), 0);
      assert.equal((await consumerItems()).find(item => item.id === pending.id).readAtMillis, pendingRead.readAtMillis);
      const ownerFeedResponse = await api('GET', '/admin/inbox?history=true', activeOwner);
      assert.equal(ownerFeedResponse.status, 200);
      const pendingProjection = (await ownerFeedResponse.json()).items.find(item => item.id === pendingRead.id);
      assert.equal(pendingProjection.status, 'pending'); assert.equal(pendingProjection.readAtMillis, pendingRead.readAtMillis);
      await page.screenshot({ path: path.join(output, 'owner-read-pending.png'), fullPage: true });
      fs.writeFileSync(path.join(output, 'owner-read-receipts.json'), JSON.stringify({
        notification: { notificationId: notice.id, ...normalRead }, pending: { notificationId: pending.id, ...pendingRead },
      }, null, 2));
      checks.push('R025 actual owner buttons PUT exact Bearer/Origin; Consumer sees shared timestamps; GET does not mark; explicit retry retains receipt; pending read retains Needs answer lifecycle');
      markStage('leak-and-error-checks');
      for (const s of secrets) {
        assert.ok(!observedRequests.some(r => r.url.includes(s)), 'no secret in request URL');
        assert.ok(!consoleMessages.some(m => m.includes(s)), 'no secret in browser console');
        assert.ok(!(await page.content()).includes(s), 'no secret in DOM');
      }
      assert.deepEqual(networkFailures, []); assert.deepEqual(pageErrors, []);
      assert.ok(!consoleMessages.some(m => /content security policy|refused to execute|violates.*policy/i.test(m)), 'no CSP errors');
      assert.ok(!observedRequests.some(r => new URL(r.url).pathname === '/admin/auth/bootstrap'), 'UI never uses removed bootstrap');
      assert.ok(observedRequests.every(r => r.setup === undefined), 'application requests never require or expose setup header');
      assert.equal(await page.evaluate(() => sessionStorage.getItem('ainbox.owner.setup')), null);
      const allowedPuts = new Set([`/admin/consumers/${consumer.id}/grants`, `/admin/inbox/${normalRead.id}/read`, `/admin/inbox/${pendingRead.id}/read`]);
      assert.ok(operations.filter(o => o.method === 'PUT').every(o => allowedPuts.has(decodeURIComponent(o.path))), 'only own fixture grants and explicit read actions');
      assert.equal(operations.filter(o => o.role === 'browser' && o.method === 'PUT' && /\/read$/.test(o.path)).length, 3);
      assert.ok(!operations.some(o => /\/(answer|reply|resolve|cancel)$/.test(o.path)), 'read never sends answers or resolves requests');
      await page.getByRole('button', { name: 'Выйти', exact: true }).click();
      await authScreenOnly(page, 'Войти');
      passed = true;
    })()]);
  } catch (error) {
    fs.writeFileSync(path.join(output, 'browser-failure.json'), JSON.stringify({ stage, error: redact(error.message), code: error.code ?? error.name }, null, 2));
    process.exitCode = 1;
  } finally {
    process.stdin.destroy();
    try {
      if (!server && launching) server = await launching;
      if (server) {
        const closed = await Promise.race([server.close().then(() => true), new Promise(resolve => { const t = setTimeout(() => resolve(false), 5000); t.unref(); })]);
        if (!closed) await server.kill();
        chromeExited = server.process().exitCode !== null || server.process().signalCode !== null;
        profileRemoved = !!profile && !fs.existsSync(profile);
      }
    } catch { passed = false; process.exitCode = 1; }
    fs.writeFileSync(path.join(output, 'browser-receipt.json'), JSON.stringify({ status: passed ? 'passed' : 'failed', stage, cancelled,
      origin, secondOrigin, stages, finishedAt: new Date().toISOString(), checks, operations, chromeExited, profileRemoved, nodePid: process.pid, browserPid: server?.process().pid,
      chrome: true, headless: false, maximized: true, viewport: null, pageErrors, networkFailures,
      noHarOrTracing: true, scope: 'actual copied core + SQLite + direct website registration + actual Angular; no OS proof/credentials, working data or real grants' }, null, 2));
  }
})().catch(error => { console.error(redact(error.message)); process.exitCode = 1; });
