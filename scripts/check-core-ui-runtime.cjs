// Native Rust/SQLite and real Angular. Lost ACK/outage are explicitly fault-injected after the happy path.
// No authorization bypass or working-instance mutations. Invoked by core_ui_runtime.rs.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { pathToFileURL } = require('node:url');
if (!process.env.BOY_SCOUT_VERIFY_SESSION) throw new Error('Run through invoke-verify.ps1.');
const [modulePath, origin, lockedOrigin, grantFile, output] = process.argv.slice(2);
const { chromium } = require(modulePath);
const redact = value => String(value).replace(/ainbox_[a-f0-9]{64}/g, '[REDACTED]');
(async () => {
  let browser, browserServer, launching, stage = 'launch', passed = false, cancelled = false;
  let chromeExited = false, profileRemoved = false, profile;
  const abort = new AbortController();
  const cancellation = new Promise((_, reject) => {
    const cancel = () => { cancelled = true; abort.abort(); reject(new Error('Owned browser cancelled by parent')); };
    process.stdin.once('data', cancel);
    process.stdin.once('end', cancel);
    process.stdin.once('error', cancel);
    process.stdin.resume();
  });
  const checks = [], network = [], pageErrors = [], operations = [];
  let capturePendingDiagnostic;
  let ownerCreatePosts = 0;
  let producerRevokePosts = 0;
  const api = async (method, url, token, body) => {
    assert.ok([origin, lockedOrigin].includes(new URL(url).origin));
    abort.signal.throwIfAborted();
    const response = await fetch(url, { method, redirect: 'manual', headers: { ...(token ? { authorization: `Bearer ${token}` } : {}), ...(body ? { 'content-type': 'application/json' } : {}) }, body: body ? JSON.stringify(body) : undefined, signal: AbortSignal.any([abort.signal, AbortSignal.timeout(10000)]) });
    operations.push({ role: token ? 'fixture-bearer' : 'anonymous', method, path: new URL(url).pathname, status: response.status });
    return response;
  };
  try {
    await Promise.race([cancellation, (async () => {
    launching = chromium.launchServer({ channel: 'chrome', headless: false, args: ['--start-maximized'] });
    browserServer = await launching;
    // Playwright owns a new temporary profile; never use an inherited working profile.
    profile = browserServer.process().spawnargs.find(arg => arg.startsWith('--user-data-dir='))?.slice('--user-data-dir='.length);
    abort.signal.throwIfAborted();
    browser = await chromium.connect(browserServer.wsEndpoint());
    const context = await browser.newContext({ viewport: null });
    await context.route('**/*', route => {
      const url = route.request().url();
      if (url === pathToFileURL(grantFile).href || [origin, lockedOrigin].includes(new URL(url).origin)) return route.continue();
      network.push('blocked external request'); return route.abort();
    });
    const page = await context.newPage();
    if (process.env.AINBOX_UI_TEST_TIMEOUT_PROBE === '1') {
      stage = 'blank-chrome-timeout-probe';
      fs.writeFileSync(path.join(output, 'timeout-ready.json'), JSON.stringify({ nodePid: process.pid, browserPid: browserServer.process().pid, profile, url: page.url() }, null, 2));
      await new Promise(() => {}); // Parent injects a short outer timeout before any API/UI mutation.
    }
    page.setDefaultTimeout(15000);
    page.on('pageerror', () => pageErrors.push('pageerror'));
    page.on('request', request => {
      if (request.method() === 'POST' && request.url() === `${origin}/admin/consumers`) ownerCreatePosts++;
      if (request.method() === 'POST' && new URL(request.url()).pathname.match(/^\/admin\/producers\/\d+\/revoke$/)) producerRevokePosts++;
    });
    page.on('response', response => {
      const request = response.request();
      const url = new URL(response.url());
      if (url.origin === origin && url.pathname.startsWith('/admin/'))
        operations.push({ role: 'browser-owner', method: request.method(), path: url.pathname, status: response.status() });
    });
    stage = 'copied-executable-locked';
    assert.equal((await api('GET', `${lockedOrigin}/admin/session`)).status, 401);
    assert.equal((await api('GET', `${lockedOrigin}/admin/inbox`)).status, 401);
    assert.equal((await api('GET', `${lockedOrigin}/admin/producers`)).status, 401);
    await page.goto(`${lockedOrigin}/?view=consumers`);
    await page.getByRole('heading', { name: 'Личные данные защищены' }).waitFor();
    assert.equal(await page.locator('#new-consumer-key').count(), 0);
    await page.screenshot({ path: path.join(output, 'copied-exe-locked.png'), fullPage: true });
    checks.push('copied executable serves built Angular locked consumers screen; admin session and personal Inbox require owner');

    stage = 'registration-publish';
    const registered = await api('POST', `${origin}/v1/integrations`, null, { name: 'Native UI source', apiBaseUrl: 'http://127.0.0.1:1/provider/' });
    assert.equal(registered.status, 201);
    const registration = await registered.json();
    const publisher = registration.token;
    const published = await api('POST', `${origin}/v1/notifications`, publisher, { externalId: 'native-ui-event', title: 'Fixture', message: 'SQLite UI fixture 😀', sessionId: 'ses_fixture' });
    assert.equal(published.status, 201);
    const notice = await published.json();

    stage = 'protected-file-unlock';
    await page.goto(`${origin}/?view=consumers`);
    await page.getByRole('heading', { name: 'Личные данные защищены' }).waitFor();
    await page.goto(pathToFileURL(grantFile).href);
    await page.getByRole('button', { name: 'Обновить список', exact: true }).waitFor();
    // The supported one-time file form was consumed by native LocalAdmin, not by a mock.
    fs.unlinkSync(grantFile);
    checks.push('Memory LocalAdmin protected one-time file form unlocks real native owner routes');
    stage = 'sqlite-personal-inbox';
    await page.goto(`${origin}/#inbox`);
    await page.getByRole('heading', { name: 'Входящие', exact: true }).waitFor();
    const entry = page.locator('article.entry').filter({ hasText: 'SQLite UI fixture 😀' });
    await entry.waitFor();
    assert.equal(await entry.locator('.preview').textContent(), 'SQLite UI fixture 😀');
    await entry.getByText('Не прочитано', { exact: true }).waitFor();
    await page.getByRole('button', { name: 'Обновить', exact: true }).click();
    await entry.getByText('Не прочитано', { exact: true }).waitFor();
    await entry.locator('summary').click();
    await entry.getByText('ses_fixture', { exact: true }).waitFor();
    assert.equal(await page.getByRole('heading', { name: 'Личные данные защищены' }).count(), 0);
    assert.equal(await page.getByRole('alert').count(), 0);
    assert.equal((await (await api('GET', `${origin}/v1/inbox`, publisher)).json()).items[0].readAtMillis, null);
    await page.screenshot({ path: path.join(output, 'sqlite-personal-inbox.png'), fullPage: true });
    checks.push('existing personal Inbox renders actual SQLite full text/session without Telegram/VK endpoints; refresh does not mark read');
    await page.goto(`${origin}/?view=consumers`);
    await page.getByRole('button', { name: 'Обновить список', exact: true }).waitFor();
    stage = 'ui-create';
    await page.getByLabel('Название приложения', { exact: true }).fill('Native UI fixture');
    const read = page.getByRole('checkbox', { name: /^Читать inbox / });
    const mark = page.getByRole('checkbox', { name: /^Отмечать прочитанным inbox / });
    assert.equal(await read.count(), 1);
    await read.check(); await mark.check();
    await page.getByRole('button', { name: 'Создать ключ', exact: true }).click();
    await page.getByRole('heading', { name: 'Сохраните новый ключ', exact: true }).waitFor();
    const consumer = await page.locator('#new-consumer-key').inputValue();
    assert.ok(/^ainbox_[a-f0-9]{64}$/.test(consumer));
    await page.getByRole('button', { name: 'Я сохранил ключ — скрыть', exact: true }).click();
    await page.locator('#new-consumer-key').waitFor({ state: 'detached' });
    stage = 'consumer-read-mark';
    const feed = await api('GET', `${origin}/v1/consumer/inbox`, consumer);
    assert.equal(feed.status, 200);
    const items = (await feed.json()).items;
    assert.equal(items.length, 1); assert.equal(items[0].id, notice.id); assert.equal(items[0].readAtMillis, null);
    const again = (await (await api('GET', `${origin}/v1/consumer/inbox`, consumer)).json()).items;
    assert.equal(again[0].readAtMillis, null);
    stage = 'owner-explicit-read-shared-receipt';
    await page.goto(`${origin}/#inbox`);
    await entry.getByRole('button', { name: 'Отметить прочитанным', exact: true }).waitFor();
    await page.screenshot({ path: path.join(output, 'owner-read-before.png'), fullPage: true });
    const ownerAck = page.waitForResponse(r => new URL(r.url()).origin === origin && decodeURIComponent(new URL(r.url()).pathname) === `/admin/inbox/n:${notice.id}/read` && r.request().method() === 'PUT');
    await entry.getByRole('button', { name: 'Отметить прочитанным', exact: true }).click();
    const ownerResponse = await ownerAck;
    assert.equal(ownerResponse.status(), 200);
    const ownerReceipt = await ownerResponse.json();
    assert.equal(ownerReceipt.id, `n:${notice.id}`);
    assert.ok(Number.isSafeInteger(ownerReceipt.readAtMillis) && ownerReceipt.readAtMillis > 0);
    await entry.getByText('Прочитано', { exact: true }).waitFor();
    assert.equal(await entry.getByRole('button', { name: 'Отметить прочитанным', exact: true }).count(), 0);
    const shared = (await (await api('GET', `${origin}/v1/consumer/inbox`, consumer)).json()).items[0];
    assert.equal(shared.readAtMillis, ownerReceipt.readAtMillis);
    const ownerRetry = await page.evaluate(async id => {
      const response = await fetch(`/admin/inbox/${id}/read`, { method: 'PUT', headers: { 'x-ainbox-admin': '1' } });
      return { status: response.status, receipt: await response.json() };
    }, ownerReceipt.id);
    assert.equal(ownerRetry.status, 200);
    assert.deepEqual(ownerRetry.receipt, ownerReceipt);
    await page.screenshot({ path: path.join(output, 'owner-read-after.png'), fullPage: true });
    checks.push('real UI explicit owner PUT commits SQLite shared read; Consumer sees exact receipt; explicit owner retry retains timestamp');
    assert.equal((await api('PUT', `${origin}/v1/consumer/inbox/${notice.id}/read`, consumer)).status, 200);
    const marked = (await (await api('GET', `${origin}/v1/consumer/inbox`, consumer)).json()).items[0];
    assert.equal(typeof marked.readAtMillis, 'number');
    assert.equal(marked.readAtMillis, ownerReceipt.readAtMillis);
    checks.push('UI-issued consumer key reads published item; GET does not mark read; explicit mark succeeds');
    const pendingResponse = await api('POST', `${origin}/v1/text-requests`, publisher, { externalId: 'owner-pending', title: 'Pending read fixture', message: 'Still requires an answer' });
    assert.equal(pendingResponse.status, 201);
    const pendingNotice = await pendingResponse.json();
    await page.getByRole('button', { name: 'Обновить', exact: true }).click();
    const pendingEntry = page.locator('article.entry').filter({ hasText: 'Pending read fixture' });
    await pendingEntry.getByText('Нужен ответ', { exact: true }).waitFor();
    const pendingDiagnostic = { pendingId: pendingNotice.id, ownerId: `n:${pendingNotice.id}`, captureStatus: 'started' };
    capturePendingDiagnostic = async label => {
      const observed = { ...pendingDiagnostic, label, url: page.url(), capturedAt: new Date().toISOString() };
      try {
        observed.cardCount = await pendingEntry.count();
        observed.regexLocatorCount = await pendingEntry.getByText(/^Прочитано ·/).count();
        observed.dom = observed.cardCount ? await pendingEntry.first().evaluate(card => {
          const visible = node => !!(node.getClientRects().length && getComputedStyle(node).visibility !== 'hidden');
          const muted = [...card.querySelectorAll('.muted')].map(node => ({ textContent: node.textContent, jsonTextContent: JSON.stringify(node.textContent), innerText: node.innerText, visible: visible(node) }));
          return { outerHTML: card.outerHTML, textContent: card.textContent, innerText: card.innerText,
            title: card.querySelector('h2')?.textContent ?? null,
            badges: [...card.querySelectorAll('.badge')].map(node => ({ textContent: node.textContent, visible: visible(node) })),
            muted, normalizedReadBadgeCount: muted.filter(node => /^Прочитано ·/.test((node.textContent ?? '').replace(/\s+/g, ' ').trim())).length,
            buttons: [...card.querySelectorAll('button')].map(node => ({ textContent: node.textContent, disabled: node.disabled, visible: visible(node) })),
            cardAlerts: [...card.querySelectorAll('[role="alert"]')].map(node => node.textContent) };
        }) : null;
        observed.markButtonCount = await pendingEntry.getByRole('button', { name: 'Отметить прочитанным', exact: true }).count();
        observed.savingButtonCount = await pendingEntry.getByRole('button', { name: 'Сохраняем отметку…', exact: true }).count();
        observed.pageAlerts = await page.getByRole('alert').allTextContents();
        observed.locked = await page.getByRole('heading', { name: 'Личные данные защищены' }).count() > 0;
        observed.ownerProjection = await page.evaluate(async id => {
          const response = await fetch('/admin/inbox?history=true');
          const body = await response.json();
          const item = body.items?.find(entry => entry.id === id);
          return { status: response.status, item: item ? { id: item.id, readAtMillis: item.readAtMillis, status: item.status } : null };
        }, pendingDiagnostic.ownerId);
        const consumerResponse = await api('GET', `${origin}/v1/consumer/inbox`, consumer);
        const consumerBody = await consumerResponse.json();
        const consumerItem = consumerBody.items?.find(item => item.id === pendingNotice.id);
        observed.consumerProjection = { status: consumerResponse.status, item: consumerItem ? { id: consumerItem.id, readAtMillis: consumerItem.readAtMillis, state: consumerItem.state } : null };
        await page.screenshot({ path: path.join(output, `pending-${label}.png`), fullPage: true });
        observed.captureStatus = 'captured';
      } catch (error) { observed.captureStatus = 'partial'; observed.captureError = redact(error.message); }
      finally { fs.writeFileSync(path.join(output, `pending-${label}.json`), JSON.stringify(observed, null, 2)); }
    };
    const pendingAck = page.waitForResponse(response => new URL(response.url()).origin === origin && decodeURIComponent(new URL(response.url()).pathname) === `/admin/inbox/${pendingDiagnostic.ownerId}/read` && response.request().method() === 'PUT');
    await pendingEntry.getByRole('button', { name: 'Отметить прочитанным', exact: true }).click();
    const pendingAckResponse = await pendingAck;
    pendingDiagnostic.putStatus = pendingAckResponse.status();
    try { const receipt = await pendingAckResponse.json(); pendingDiagnostic.putReceipt = { id: receipt.id, readAtMillis: receipt.readAtMillis }; }
    catch (error) { pendingDiagnostic.putBodyError = redact(error.message); }
    try {
      await page.waitForFunction(title => {
        const card = [...document.querySelectorAll('article.entry')].find(node => node.querySelector('h2')?.textContent?.trim() === title);
        return !card || !!card.querySelector('[role="alert"]') || [...card.querySelectorAll('.muted')].some(node => node.textContent?.includes('Прочитано')) || [...document.querySelectorAll('h2')].some(node => node.textContent?.includes('Личные данные защищены'));
      }, 'Pending read fixture', { timeout: 2500 });
      pendingDiagnostic.renderObservation = 'read candidate, alert, unmounted or locked detected';
    } catch (error) { pendingDiagnostic.renderObservation = 'bounded render wait timed out'; pendingDiagnostic.renderWaitError = redact(error.message); }
    await capturePendingDiagnostic('before-assertion');
    await pendingEntry.getByText(/^Прочитано ·/).waitFor();
    await pendingEntry.getByText('Нужен ответ', { exact: true }).waitFor();
    const pendingShared = (await (await api('GET', `${origin}/v1/consumer/inbox`, consumer)).json()).items.find(i => i.id === pendingNotice.id);
    assert.ok(pendingShared.readAtMillis > 0);
    await page.screenshot({ path: path.join(output, 'owner-pending-read.png'), fullPage: true });
    checks.push('real saved pending text read shows separate read badge without replacing pending lifecycle');
    await page.goto(`${origin}/?view=consumers`);
    await page.getByRole('button', { name: 'Обновить список', exact: true }).waitFor();
    stage = 'ui-edit-revoke';
    await page.getByRole('button', { name: 'Изменить права', exact: true }).click();
    await page.getByRole('heading', { name: /^Изменить права потребителя/ }).waitFor();
    await page.waitForFunction(() => document.querySelector('[aria-label^="Отмечать прочитанным inbox "]')?.checked === true);
    await mark.uncheck();
    await page.getByRole('button', { name: 'Сохранить права', exact: true }).click();
    await page.getByRole('status').filter({ hasText: 'Права сохранены' }).waitFor();
    assert.equal((await api('PUT', `${origin}/v1/consumer/inbox/${notice.id}/read`, consumer)).status, 403);
    await page.getByRole('button', { name: 'Отозвать доступ', exact: true }).click();
    await page.getByRole('button', { name: 'Подтвердить отзыв', exact: true }).click();
    await page.getByText('Отозван', { exact: true }).waitFor();
    assert.equal((await api('GET', `${origin}/v1/consumer/inbox`, consumer)).status, 401);
    await page.reload();
    await page.getByText('Отозван', { exact: true }).waitFor();
    assert.equal(await page.locator('#new-consumer-key').count(), 0);
    assert.equal(await page.evaluate(() => localStorage.length + sessionStorage.length), 0);
    assert.equal(ownerCreatePosts, 1);
    assert.deepEqual(network, []); assert.deepEqual(pageErrors, []);
    await page.screenshot({ path: path.join(output, 'native-consumers-revoked.png'), fullPage: true });
    checks.push('real Angular grant edit denies mark-read; confirmed revoke denies consumer; refresh never reissues key');

    stage = 'full-registration-registry';
    const secondResponse = await api('POST', `${origin}/v1/producers`, null, { name: 'Native UI source', apiBaseUrl: 'http://127.0.0.1:1/provider/' });
    assert.equal(secondResponse.status, 201);
    const secondProducer = await secondResponse.json();
    const consumerResponse = await api('POST', `${origin}/v1/consumers`, null, { name: 'Native UI source' });
    assert.equal(consumerResponse.status, 201);
    const ungrantedConsumer = await consumerResponse.json();
    const nav = page.getByRole('navigation', { name: 'Основная навигация' });
    await nav.getByRole('link', { name: 'Источники', exact: true }).click();
    assert.equal(new URL(page.url()).hash, '#integrations');
    await page.getByRole('button', { name: 'Обновить список', exact: true }).click();
    const producerCard = id => page.locator(`article[data-producer-id="${id}"]`);
    const consumerCard = id => page.locator(`article[data-client-id="${id}"]`);
    await producerCard(secondProducer.id).waitFor();
    await consumerCard(ungrantedConsumer.id).waitFor();
    assert.equal(await page.locator('[data-integration-role="producer"]').count(), 2);
    assert.equal(await page.locator('[data-integration-role="consumer"]').count(), 2);
    await producerCard(registration.id).getByText('Действует', { exact: true }).waitFor();
    await consumerCard(ungrantedConsumer.id).getByText('Нет доступа ни к одному inbox.', { exact: true }).waitFor();
    assert.match(await producerCard(registration.id).innerText(), /Producer №\d+ · создан/);
    assert.match(await producerCard(registration.id).innerText(), /Публикация своих обращений: разрешена/);
    assert.equal((await api('GET', `${origin}/v1/consumers/inbox`, ungrantedConsumer.token)).status, 403);
    const shell = await page.locator('.layout').elementHandle();
    for (const section of ['Каналы связи', 'Входящие', 'Источники']) {
      await nav.getByRole('link', { name: section, exact: true }).click();
      await page.getByRole('heading', { name: section, exact: true }).waitFor();
      assert.equal(await shell.evaluate(element => element === document.querySelector('.layout')), true);
      assert.equal(await page.getByRole('heading', { name: 'Личные данные защищены' }).count(), 0);
      assert.equal(await page.locator('#new-consumer-key').count(), 0);
    }
    await producerCard(secondProducer.id).waitFor();
    await page.screenshot({ path: path.join(output, 'native-registry-active.png'), fullPage: true });
    checks.push('same-name Producer repeats and self-registered ungranted Consumer are distinct rows with roles/dates/rights; shared menu/grant retained');

    stage = 'producer-confirm-cancel-and-unknown-ack';
    await producerCard(registration.id).getByRole('button', { name: 'Отозвать Producer', exact: true }).click();
    await producerCard(registration.id).getByRole('button', { name: 'Не отзывать Producer', exact: true }).click();
    assert.equal(producerRevokePosts, 0);
    const revokeURL = `${origin}/admin/producers/${registration.id}/revoke`;
    await page.route(revokeURL, route => route.fulfill({ status: 200, contentType: 'application/json', body: '{}' }));
    await producerCard(registration.id).getByRole('button', { name: 'Отозвать Producer', exact: true }).click();
    await producerCard(registration.id).getByRole('button', { name: `Подтвердить отзыв Producer №${registration.id}`, exact: true }).click();
    await page.getByRole('status').filter({ hasText: 'Отзыв Producer не подтверждён' }).waitFor();
    await producerCard(registration.id).getByText('Действует', { exact: true }).waitFor();
    assert.equal((await api('GET', `${origin}/v1/producers/current`, publisher)).status, 200);
    assert.equal(producerRevokePosts, 1);
    await page.unroute(revokeURL);
    checks.push('unexpected 200 ACK is not reported as successful revoke; GET confirms the still-active Producer, no automatic retry');
    await page.route(revokeURL, async route => {
      // Real owner mutation is committed; only its acknowledgement is fault-injected.
      const applied = await route.fetch();
      assert.equal(applied.status(), 204);
      await route.fulfill({ status: 503, contentType: 'application/json', body: '{}' });
    });
    await producerCard(registration.id).getByRole('button', { name: 'Отозвать Producer', exact: true }).click();
    await producerCard(registration.id).getByRole('button', { name: `Подтвердить отзыв Producer №${registration.id}`, exact: true }).click();
    await page.getByRole('status').filter({ hasText: 'Отзыв Producer не подтверждён' }).waitFor();
    await producerCard(registration.id).getByText('Отозван', { exact: true }).waitFor();
    await page.unroute(revokeURL);
    assert.equal(producerRevokePosts, 2);
    assert.equal((await api('GET', `${origin}/v1/producers/current`, publisher)).status, 401);
    assert.equal((await api('GET', `${origin}/v1/producers/current`, secondProducer.token)).status, 200);
    assert.equal((await api('GET', `${origin}/v1/consumers/current`, ungrantedConsumer.token)).status, 200);
    await page.reload();
    await producerCard(registration.id).getByText('Отозван', { exact: true }).waitFor();
    await producerCard(secondProducer.id).getByText('Действует', { exact: true }).waitFor();
    assert.equal(producerRevokePosts, 2);
    checks.push('explicit cancel does not revoke; lost ACK reconciles without second POST; only selected Producer key revoked, history and Consumer preserved');

    stage = 'producer-list-outage-and-recovery';
    const listURL = `${origin}/admin/producers`;
    await page.route(listURL, route => route.fulfill({ status: 503, contentType: 'application/json', body: '{}' }));
    await page.getByRole('button', { name: 'Обновить регистрации', exact: true }).click();
    await page.getByRole('alert').filter({ hasText: 'Не удалось проверить регистрации Producer' }).waitFor();
    assert.equal(await page.locator('[data-producer-id]').count(), 0);
    assert.equal(await page.getByText('Producer ещё не регистрировались.', { exact: true }).count(), 0);
    await consumerCard(ungrantedConsumer.id).waitFor();
    await page.unroute(listURL);
    await page.getByRole('button', { name: 'Обновить регистрации', exact: true }).click();
    await producerCard(registration.id).getByText('Отозван', { exact: true }).waitFor();
    await producerCard(secondProducer.id).getByText('Действует', { exact: true }).waitFor();
    assert.equal(await page.getByRole('alert').count(), 0);
    await page.screenshot({ path: path.join(output, 'native-registry-revoked.png'), fullPage: true });
    await page.getByRole('button', { name: 'Заблокировать доступ', exact: true }).click();
    await page.getByRole('heading', { name: 'Личные данные защищены' }).waitFor();
    assert.equal(await page.locator('[data-producer-id],[data-client-id]').count(), 0);
    assert.equal(producerRevokePosts, 2);
    assert.deepEqual(network, []); assert.deepEqual(pageErrors, []);
    checks.push('Producer outage hides stale rows without fake empty/revoked result; recovery and shared lock hide both role registries');
    passed = true;
    })()]);
  } catch (error) {
    if (capturePendingDiagnostic) await capturePendingDiagnostic('on-failure');
    fs.writeFileSync(path.join(output, 'browser-failure.json'), JSON.stringify({ stage, error: redact(error.message), code: error.code ?? error.name }, null, 2));
    process.exitCode = 1;
  } finally {
    process.stdin.destroy();
    try {
      // Cancellation may arrive during launch: do not leave a late Chrome orphaned.
      if (!browserServer && launching) browserServer = await launching;
      if (browserServer) {
        const closed = await Promise.race([browserServer.close().then(() => true), new Promise(resolve => { const timer = setTimeout(() => resolve(false), 5000); timer.unref(); })]);
        if (!closed) {
          const owned = browserServer.process();
          if (owned.exitCode === null && owned.signalCode === null) {
            // Existing Playwright helper kills its exact owned process tree and
            // cleans its temporary profile. If it hangs, Rust kills the live Node tree.
            await browserServer.kill();
          }
        }
        chromeExited = browserServer.process().exitCode !== null || browserServer.process().signalCode !== null;
        profileRemoved = !!profile && !fs.existsSync(profile);
      } else if (browser) await browser.close();
    } catch { passed = false; process.exitCode = 1; }
    fs.writeFileSync(path.join(output, 'browser-receipt.json'), JSON.stringify({ status: passed ? 'passed' : 'failed', stage, cancelled, chromeExited, profileRemoved, nodePid: process.pid, checks, operations, ownerCreatePosts, producerRevokePosts, network, pageErrors, browserPid: browserServer?.process().pid, chrome: true, headless: false, viewport: null, maximized: true, scope: 'copied executable locked UI + native Rust/SQLite personal Inbox and Producer/Consumer registry with Memory LocalAdmin; NOT installed OpenCode or Windows credential flow' }, null, 2));
  }
})().catch(error => { console.error(redact(error.message)); process.exitCode = 1; });
