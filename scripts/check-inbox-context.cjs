// Actual native owner/API/UI, isolated visible Chrome; no mocked API or working credentials.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
if (!process.env.BOY_SCOUT_VERIFY_SESSION) throw new Error('Use invoke-verify.ps1');
const [modulePath, origin, output] = process.argv.slice(2);
const { chromium } = require(modulePath);
const login = 'ContextOwner', password = 'isolated context fixture password 2026';
const redact = value => String(value).replace(/ainbox_[a-f0-9]{64}/g, '[REDACTED]').replaceAll(password, '[REDACTED]');
(async () => {
  let launching, server, browser, profile, page, stage = 'prepare', passed = false;
  let chromeExited = false, profileRemoved = false;
  const checks = [], operations = [], blocked = [], errors = [], browserWrites = [];
  const controller = new AbortController();
  const cancellation = new Promise((_, reject) => {
    const cancel = () => { controller.abort(); reject(new Error('Owned browser cancelled')); };
    process.stdin.once('data', cancel); process.stdin.once('end', cancel); process.stdin.resume();
  });
  const api = async (method, route, token, body) => {
    const response = await fetch(origin + route, { method, redirect: 'manual', signal: AbortSignal.any([controller.signal, AbortSignal.timeout(10000)]),
      headers: { ...(token ? { authorization: `Bearer ${token}` } : {}), ...(body ? { 'content-type': 'application/json' } : {}) }, ...(body ? { body: JSON.stringify(body) } : {}) });
    operations.push({ method, path: route, status: response.status });
    return response;
  };
  try {
    await Promise.race([cancellation, (async () => {
      const source = async () => {
        const response = await api('POST', '/v1/producers', null, { name: 'OpenCode', apiBaseUrl: 'http://127.0.0.1:1/provider/' });
        assert.equal(response.status, 201); return response.json();
      };
      const a = await source(), b = await source();
      assert.notEqual(a.id, b.id);
      const publish = async (token, body) => assert.equal((await api('POST', '/v1/producers/current/events', token, body)).status, 201);
      const full = 'Точный итог выполнения 😀\n' + 'Полный текст без скрытой обрезки. '.repeat(180) + '\nКОНЕЦ ПОЛНОГО ТЕКСТА';
      await publish(a.token, { externalId: 'completion', state: 'active', title: 'Итог с полным контекстом', message: full,
        sessionTitle: 'Завершённое выполнение', sourceRef: { projectId: 'project_context_a', sessionId: 'ses_completion', executionId: 'run_completion', messageId: 'msg_completion' }, completion: {} });
      const fields = [
        { key: 'PRIVATE_FIELD_KEY', type: 'singleChoice', title: 'Куда выкладываем?', description: 'Сохранённое описание\nДействия не выполняются.', required: true, allowCustom: true,
          options: [{ value: 'PRIVATE_OPTION_VALUE', label: 'Тестовое окружение', description: 'Без рабочих данных' }, { value: 'production', label: '<img src=x onerror="window.__contextXss=1">' }] },
        { key: 'note', type: 'text', title: 'Комментарий', required: false },
        { key: 'checks', type: 'multipleChoice', title: 'Какие проверки нужны?', required: true, allowCustom: false, options: [{ value: 'short', label: 'Короткая' }, { value: 'full', label: 'Полная' }] },
      ];
      await publish(a.token, { externalId: 'question-a', state: 'active', title: 'Проверка релиза A', message: 'Уточните окружение и набор проверок.',
        sessionTitle: 'Оплата · проект A', sourceRef: { projectId: 'project_context_a', sessionId: 'ses_context_a', executionId: 'run_context_a', messageId: 'msg_context_a', requestId: 'req_context_a' }, question: { fields } });
      await publish(b.token, { externalId: 'question-b', state: 'active', title: 'Проверка релиза B', message: 'Независимый вопрос другого проекта.',
        sessionTitle: 'Бронирование · проект B', sourceRef: { projectId: 'project_context_b', sessionId: 'ses_context_b', requestId: 'req_context_b' }, question: { fields: [fields[1]] } });
      await publish(a.token, { externalId: 'closed', state: 'active', title: 'Прежний вопрос', message: 'Сохранённая история.', sourceRef: { sessionId: 'ses_old', requestId: 'req_old' }, question: { fields: [fields[1]] } });
      assert.equal((await api('POST', '/v1/producers/current/events', a.token, { externalId: 'closed', state: 'obsolete', reason: 'answeredElsewhere' })).status, 200);
      assert.equal((await api('POST', '/v1/notifications', a.token, { externalId: 'legacy', title: 'Обычное уведомление', message: 'Без новых метаданных.', sessionId: 'ses_legacy' })).status, 201);
      launching = chromium.launchServer({ channel: 'chrome', headless: false, args: ['--start-maximized'] });
      server = await launching;
      profile = server.process().spawnargs.find(arg => arg.startsWith('--user-data-dir='))?.slice('--user-data-dir='.length);
      browser = await chromium.connect(server.wsEndpoint());
      const context = await browser.newContext({ viewport: null });
      await context.route('**/*', route => {
        if (new URL(route.request().url()).origin === origin) return route.continue();
        blocked.push('external request'); return route.abort();
      });
      page = await context.newPage(); page.setDefaultTimeout(15000);
      page.on('pageerror', e => errors.push(redact(e.message)));
      page.on('request', request => { if (!['GET', 'HEAD'].includes(request.method())) browserWrites.push({ method: request.method(), path: new URL(request.url()).pathname }); });
      stage = 'owner-boundary';
      assert.equal((await api('GET', '/admin/inbox')).status, 401);
      assert.equal((await api('GET', '/admin/inbox', a.token)).status, 401);
      await page.goto(origin + '/#inbox');
      await page.getByRole('heading', { name: 'Создать аккаунт', exact: true }).waitFor();
      assert.equal(await page.locator('.sidebar, article.entry').count(), 0);
      await page.getByLabel('Логин', { exact: true }).fill(login);
      await page.getByLabel('Пароль', { exact: true }).fill(password);
      await page.getByLabel('Повторите пароль', { exact: true }).fill(password);
      const receiptResponse = page.waitForResponse(r => r.url() === origin + '/admin/auth/register');
      await page.getByRole('button', { name: 'Создать аккаунт', exact: true }).click();
      const receipt = await (await receiptResponse).json(); const owner = receipt.sessionToken;
      const aCard = page.locator('article.entry').filter({ has: page.getByRole('heading', { name: 'Проверка релиза A', exact: true }) });
      const bCard = page.locator('article.entry').filter({ has: page.getByRole('heading', { name: 'Проверка релиза B', exact: true }) });
      const completion = page.locator('article.entry').filter({ has: page.getByRole('heading', { name: 'Итог с полным контекстом', exact: true }) });
      const legacy = page.locator('article.entry').filter({ has: page.getByRole('heading', { name: 'Обычное уведомление', exact: true }) });
      await aCard.waitFor(); await bCard.waitFor();
      checks.push('real owner login boundary protects new context; Producer token is not owner');
      stage = 'exact-context';
      assert.match(await aCard.locator('.entry-heading').innerText(), new RegExp(`#${a.id}\\b`));
      assert.match(await bCard.locator('.entry-heading').innerText(), new RegExp(`#${b.id}\\b`));
      assert.match(await aCard.getByLabel('Контекст обращения').innerText(), /Оплата · проект A/);
      assert.match(await aCard.getByLabel('Контекст обращения').innerText(), /project_context_a/);
      assert.match(await bCard.getByLabel('Контекст обращения').innerText(), /Бронирование · проект B/);
      assert.equal(await aCard.locator('.kind').innerText(), 'Вопрос агента');
      assert.equal(await completion.locator('.kind').innerText(), 'Итог выполнения');
      assert.match(await legacy.getByLabel('Контекст обращения').innerText(), /ses_legacy/);
      await aCard.locator('summary').click();
      const saved = aCard.getByRole('region', { name: 'Сохранённые поля вопроса' });
      await saved.getByText('Куда выкладываем?', { exact: true }).waitFor();
      assert.equal(await saved.locator('ol > li').count(), 3);
      assert.match(await saved.innerText(), /Один вариант · Обязательно/);
      assert.match(await saved.innerText(), /Свободный текст · Необязательно/);
      assert.match(await saved.innerText(), /Несколько вариантов · Обязательно/);
      assert.match(await saved.innerText(), /Тестовое окружение/);
      assert.match(await saved.innerText(), /Без рабочих данных/);
      assert.match(await saved.innerText(), /свой вариант текстом/);
      assert.equal(await saved.locator('input,textarea,select,button,img,script').count(), 0);
      assert.equal(await page.evaluate(() => window.__contextXss), undefined);
      for (const id of ['ses_context_a', 'run_context_a', 'msg_context_a', 'req_context_a']) await aCard.locator('dd').getByText(id, { exact: true }).waitFor();
      const snapshot = await (await api('GET', '/admin/inbox', owner)).json();
      assert.ok(snapshot.items.every(row => row.readAtMillis === null));
      assert.ok(!JSON.stringify(snapshot).includes('PRIVATE_FIELD_KEY') && !JSON.stringify(snapshot).includes('PRIVATE_OPTION_VALUE'));
      assert.ok(!(await page.locator('.feed').innerText()).includes('undefined'));
      await page.screenshot({ path: path.join(output, 'inbox-context.png'), fullPage: true });
      checks.push('two identically named sources keep IDs/projects/sessions separate; question labels/descriptions/types shown without internal payload; injected markup inert');
      stage = 'full-text-history-filter';
      await aCard.locator('summary').click();
      await completion.locator('summary').click();
      assert.equal(await completion.locator('.message').first().textContent(), full);
      await completion.locator('dd').getByText('msg_completion', { exact: true }).waitFor();
      await completion.locator('summary').click();
      await page.getByRole('button', { name: /Нужен ответ/ }).click();
      await page.waitForFunction(() => document.querySelectorAll('article.entry').length === 2);
      await page.getByRole('button', { name: /Все загруженные/ }).click();
      await page.waitForFunction(() => document.querySelectorAll('article.entry').length === 4);
      await page.getByLabel('Включить историю').check();
      const old = page.locator('article.entry').filter({ has: page.getByRole('heading', { name: 'Прежний вопрос', exact: true }) });
      await old.waitFor(); assert.equal(await old.locator('.badge').innerText(), 'Закрыто');
      await old.locator('summary').click(); await old.locator('dd').getByText('req_old', { exact: true }).waitFor();
      checks.push('full completion text exact; pending typed question filter works; inactive question details remain in history');
      stage = 'shared-shell-and-no-side-effects';
      const shell = await page.locator('.layout').elementHandle();
      const nav = page.getByRole('navigation', { name: 'Основная навигация' });
      for (const section of ['Каналы связи', 'Источники', 'Входящие']) {
        await nav.getByRole('link', { name: section, exact: true }).click();
        await page.getByRole('heading', { name: section, exact: true }).waitFor();
        assert.equal(await shell.evaluate(element => element === document.querySelector('.layout')), true);
      }
      await aCard.waitFor();
      assert.ok(browserWrites.every(write => write.path === '/admin/auth/register'), 'viewing/navigation must not mark read or send actions');
      assert.ok((await (await api('GET', '/admin/inbox?history=true', owner)).json()).items.every(row => row.readAtMillis === null));
      checks.push('same shell/auth across Inbox/Channels/Sources and return; no automatic reads, action POSTs or registration grants');
      stage = 'existing-explicit-read-and-lock';
      await page.getByLabel('Включить историю').uncheck();
      // Controlled transport failure/delay only; successful acknowledgements still use the real core.
      let releaseRead, startedRead;
      let readStarted = new Promise(resolve => { startedRead = resolve; });
      let readGate = new Promise(resolve => { releaseRead = resolve; });
      const readPattern = '**/admin/inbox/*/read';
      const failRead = async route => { startedRead(); await readGate; await route.fulfill({ status: 503, contentType: 'application/json', body: JSON.stringify({ error: 'isolated transport failure' }) }); };
      await page.route(readPattern, failRead);
      await completion.getByRole('button', { name: 'Отметить прочитанным', exact: true }).click();
      await readStarted;
      assert.equal(await completion.count(), 1, 'delayed acknowledgement cannot hide the row');
      assert.ok((await (await api('GET', '/admin/inbox?history=true', owner)).json()).items.every(row => row.readAtMillis === null));
      releaseRead();
      await completion.getByText(/Не удалось подтвердить отметку прочтения/).waitFor();
      assert.equal(await completion.count(), 1, 'failed acknowledgement cannot hide the row');
      await page.unroute(readPattern, failRead);
      readStarted = new Promise(resolve => { startedRead = resolve; });
      readGate = new Promise(resolve => { releaseRead = resolve; });
      const delayRead = async route => { startedRead(); await readGate; await route.continue(); };
      await page.route(readPattern, delayRead);
      await completion.getByRole('button', { name: 'Отметить прочитанным', exact: true }).click();
      await readStarted;
      assert.equal(await completion.count(), 1);
      releaseRead();
      await completion.waitFor({ state: 'hidden' });
      await page.unroute(readPattern, delayRead);
      await aCard.getByRole('button', { name: 'Отметить прочитанным', exact: true }).click();
      await aCard.waitFor({ state: 'hidden' });
      await bCard.waitFor(); await legacy.waitFor();
      const activeAfter = await (await api('GET', '/admin/inbox', owner)).json();
      assert.deepEqual(activeAfter.items.map(row => row.title).sort(), ['Обычное уведомление', 'Проверка релиза B']);
      await page.getByLabel('Включить историю').check();
      await aCard.waitFor(); await completion.waitFor();
      await completion.getByText('Прочитано', { exact: true }).waitFor();
      await completion.getByLabel('Контекст обращения').getByText(/Завершённое выполнение/).waitFor();
      const after = await (await api('GET', '/admin/inbox?history=true', owner)).json();
      assert.equal(after.items.filter(row => row.readAtMillis !== null).length, 2);
      const beforeQuestion = snapshot.items.find(row => row.requestId === 'req_context_a');
      const readQuestion = after.items.find(row => row.id === beforeQuestion.id);
      assert.equal(readQuestion.status, 'pending');
      assert.ok(Number.isSafeInteger(readQuestion.readAtMillis) && readQuestion.readAtMillis > 0);
      assert.deepEqual(readQuestion, { ...beforeQuestion, readAtMillis: readQuestion.readAtMillis });
      assert.equal(after.items.find(row => row.requestId === 'req_old').status, 'closed');
      await completion.locator('summary').click();
      assert.equal(await completion.locator('.message').first().textContent(), full);
      await completion.locator('summary').click();
      checks.push('delayed/failed read acknowledgements retain active row; successful completion and typed-question reads hide only their rows; full history/source-pending context preserved');
      await page.getByRole('button', { name: 'Выйти', exact: true }).click();
      await page.getByRole('heading', { name: 'Войти', exact: true }).waitFor();
      assert.equal(await page.locator('.feed,article.entry,.sidebar').count(), 0);
      await page.getByLabel('Логин', { exact: true }).fill(login); await page.getByLabel('Пароль', { exact: true }).fill(password);
      await page.getByRole('button', { name: 'Войти', exact: true }).click();
      await page.getByLabel('Включить историю').check(); await aCard.waitFor();
      assert.match(await aCard.getByLabel('Контекст обращения').innerText(), /Оплата · проект A/);
      await aCard.locator('summary').click();
      await page.screenshot({ path: path.join(output, 'inbox-context-final.png'), fullPage: true });
      assert.equal(await page.evaluate(() => document.documentElement.scrollWidth > innerWidth + 1), false);
      assert.deepEqual(blocked, []); assert.deepEqual(errors, []);
      assert.ok(browserWrites.every(write => ['/admin/auth/register', '/admin/auth/logout', '/admin/auth/login'].includes(write.path)
        || write.method === 'PUT' && /^\/admin\/inbox\/n%3A\d+\/read$/.test(write.path)), 'no source actions, approvals, answers or implicit grants');
      checks.push('explicit read keeps context; logout hides all data; real login restores projection without overflow');
      passed = true;
    })()]);
  } catch (error) {
    if (page) await page.screenshot({ path: path.join(output, 'failure.png'), fullPage: true }).catch(() => {});
    fs.writeFileSync(path.join(output, 'failure.txt'), redact(error.stack ?? error));
    throw error;
  } finally {
    if (!server && launching) server = await launching.catch(() => null);
    if (browser) await browser.close().catch(() => {});
    if (server) { await server.close().catch(() => {}); chromeExited = server.process().exitCode !== null; profileRemoved = !!profile && !fs.existsSync(profile); }
    const status = passed && chromeExited && profileRemoved ? 'passed' : 'failed';
    fs.writeFileSync(path.join(output, 'browser-receipt.json'), JSON.stringify({ status, stage, checks, operations, browserWrites, blocked, errors, chromeExited, profileRemoved, workingWrites: 0, realTelegramCalls: 0, nativeModelCalls: 0 }, null, 2));
    process.stdin.pause(); if (status !== 'passed') process.exitCode = 1;
  }
})().catch(error => { console.error(redact(error.stack ?? error)); process.exitCode = 1; });
