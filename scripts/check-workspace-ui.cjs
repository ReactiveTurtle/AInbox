// Usage: node scripts/check-workspace-ui.cjs <installed-playwright-module>
// Isolated static/API fixture only. Never reads personal entries, sends messages or grants permissions.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const http = require('node:http');
const { chromium } = require(process.argv[2]);

(async () => {
  const root = path.resolve(process.argv[3] ?? 'web/dist/workspace-verify/browser');
  assert.ok(fs.existsSync(path.join(root, 'index.html')), 'Build the staged workspace UI first');
  const output = path.resolve(process.env.AINBOX_NAVIGATION_EVIDENCE ? path.join(process.env.AINBOX_NAVIGATION_EVIDENCE, 'workspace') : 'artifacts/workspace-ui/browser');
  fs.mkdirSync(output, { recursive: true });
  let unlocked = false;
  let fail = false;
  let sessionStatus = null;
  let releaseSession;
  let holdSession = false;
  let sessionRequests = 0;
  let sessionArrived;
  let channelsStatus = 200;
  const writes = [];
  const queries = [];
  const aliasAdminRequests = [];
  const full = 'Полный исходный текст без потерь.\n' + 'Длинное русское описание работы и ожидаемого результата. '.repeat(80) + '\nКОНЕЦ ИСХОДНОГО ТЕКСТА';
  const items = [
    { id: 'q:8', kind: 'permission', status: 'pending', source: 'OpenCode', title: 'Разрешить запуск проверки проекта с длинным русским названием?', message: 'Разрешение выдаётся только явным решением. <script>window.injected = true</script>', sessionId: 'ses_exact_permission', createdAtMillis: null },
    { id: 'n:7', kind: 'text', status: 'pending', source: 'todograph', title: 'Уточнение требований к подключению сообщества', message: 'Какой результат необходимо проверить? Ответьте в исходном интерфейсе.', sessionId: 'ses_workflow', createdAtMillis: 1795440000000 },
    { id: 'n:6', kind: 'completion', status: 'unread', source: 'OpenCode', title: 'Результат выполнения', message: full, sessionId: 'ses_exact_completion', createdAtMillis: 1795440000000 },
  ];
  const last = { id: 'n:5', kind: 'choice', status: 'answered', source: 'todograph', title: 'Сохранённый выбор', message: 'Ответ сохранён, но владелец ещё не подтвердил применение.', sessionId: 'ses_answered', createdAtMillis: 1795440000000 };
  const server = http.createServer((req, res) => {
    const url = new URL(req.url, 'http://127.0.0.1');
    if (req.headers.host?.startsWith('localhost:') && url.pathname.startsWith('/admin/')) aliasAdminRequests.push(req.url);
    const json = (status, value) => { res.writeHead(status, { 'content-type': 'application/json', 'cache-control': 'no-store' }); res.end(JSON.stringify(value)); };
    if (req.method !== 'GET') {
      writes.push(req.url);
      if (req.url === '/admin/lock' && req.method === 'POST') { unlocked = false; res.writeHead(204); return res.end(); }
      return json(405, {});
    }
    if (url.pathname === '/health') return json(200, { status: 'ok' });
    if (url.pathname.startsWith('/admin/')) {
      if (url.pathname === '/admin/session') {
        sessionRequests++;
        const reply = () => { res.writeHead(sessionStatus ?? (unlocked ? 204 : 401)); res.end(); };
        if (holdSession) { releaseSession = reply; sessionArrived(); return; }
        return reply();
      }
      if (!unlocked) return json(401, { error: 'Local grant required' });
      if (url.pathname === '/admin/session') { res.writeHead(204); return res.end(); }
      if (url.pathname === '/admin/telegram') return json(channelsStatus, { revision: 'fixture', bot: { id: 1, username: 'fixture_bot', name: 'Тестовый бот' }, recipient: { userId: 42, chatId: 42, name: 'Тестовый получатель' }, pairing: null, deliveryEnabled: true, unknown: 0, watch: null });
      if (url.pathname === '/admin/vk') return json(channelsStatus, { revision: null, group: null, recipient: null, pairing: null });
      if (url.pathname === '/admin/inbox') {
        queries.push(Object.fromEntries(url.searchParams));
        if (fail) return json(503, { error: 'fixture unavailable' });
        return json(200, url.searchParams.has('before') ? { items: [last], nextBefore: null } : { items, nextBefore: 'n:6' });
      }
      return json(404, {});
    }
    const relative = url.pathname === '/' ? 'index.html' : url.pathname.replace(/^\/ui-assets\//, '');
    const file = path.resolve(root, relative);
    if (!file.startsWith(root + path.sep) || !fs.existsSync(file) || !fs.statSync(file).isFile()) { res.writeHead(404); return res.end(); }
    const type = { '.html': 'text/html; charset=utf-8', '.js': 'application/javascript', '.css': 'text/css' }[path.extname(file)] || 'application/octet-stream';
    res.writeHead(200, { 'content-type': type, 'content-security-policy': "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; connect-src 'self'; img-src 'self' data:" });
    fs.createReadStream(file).pipe(res);
  });
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
  const origin = `http://127.0.0.1:${server.address().port}`;
  const aliasOrigin = `http://localhost:${server.address().port}`;
  let browser;
  try {
    browser = await chromium.launch({ channel: 'chrome', headless: false, args: ['--start-maximized'] });
    const context = await browser.newContext({ viewport: null });
    const external = [];
    await context.route('**/*', route => {
      if (![origin, aliasOrigin].includes(new URL(route.request().url()).origin)) { external.push(route.request().url()); return route.abort(); }
      return route.continue();
    });
    const page = await context.newPage();
    const errors = [];
    page.on('pageerror', e => errors.push(e.message));
    page.on('console', m => { if (m.type() === 'error' && /content security policy|violates.*directive/i.test(m.text())) errors.push(m.text()); });
    await page.goto(aliasOrigin + '/?originProbe=locked#channels');
    await page.waitForURL(origin + '/?originProbe=locked#channels');
    await page.getByRole('heading', { name: 'Каналы связи', exact: true }).waitFor();
    await page.getByRole('heading', { name: 'Личные данные защищены' }).waitFor();
    assert.deepEqual(aliasAdminRequests, [], 'No admin request before canonical navigation');
    await page.goto(origin);
    await page.getByRole('heading', { name: 'Входящие', exact: true }).waitFor();
    await page.getByRole('heading', { name: 'Личные данные защищены' }).waitFor();
    await page.getByRole('button', { name: 'Проверить разрешение', exact: true }).waitFor();
    await page.waitForFunction(() => !document.querySelector('.access-card button.primary')?.disabled);
    holdSession = true;
    const waitingForSession = new Promise(resolve => { sessionArrived = resolve; });
    const beforeSession = sessionRequests;
    await page.getByRole('button', { name: 'Проверить разрешение', exact: true }).click();
    await waitingForSession;
    await page.waitForFunction(() => document.querySelector('.access-card button.primary')?.disabled);
    assert.equal(await page.getByRole('button', { name: 'Проверяем…', exact: true }).isEnabled(), false);
    assert.equal(sessionRequests, beforeSession + 1);
    assert.ok(releaseSession);
    holdSession = false;
    releaseSession();
    await page.getByRole('alert').filter({ hasText: 'Сначала выдайте AInbox локальный доступ' }).waitFor();
    assert.equal(await page.locator('#access-help').evaluate(e => e.open), true);
    assert.equal(await page.getByRole('heading', { name: 'Личные данные защищены' }).count(), 1);
    for (const [status, text] of [[403, 'Сервер отклонил доступ'], [503, 'Не удалось подтвердить локальный доступ']]) {
      sessionStatus = status;
      await page.getByRole('button', { name: 'Проверить разрешение', exact: true }).click();
      await page.getByRole('alert').filter({ hasText: text }).waitFor();
      assert.equal(await page.getByRole('heading', { name: 'Личные данные защищены' }).count(), 1);
    }
    sessionStatus = null;
    // Reset the page after the access-only negative checks for existing help regressions.
    await page.reload();
    await page.getByRole('heading', { name: 'Личные данные защищены' }).waitFor();
    assert.equal(await page.locator('.entry').count(), 0);
    await page.getByRole('link', { name: 'Каналы связи', exact: true }).click();
    for (const channel of ['Telegram', 'VK']) {
      const help = page.locator(channel === 'Telegram' ? '#telegram-access-help' : '#vk-access-help');
      const button = page.getByRole('button', { name: `Настроить ${channel}`, exact: true });
      await button.scrollIntoViewIfNeeded();
      const before = await page.locator('main').evaluate(e => e.scrollTop);
      await button.click();
      await help.waitFor();
      await help.getByRole('status').filter({ hasText: `Для настройки ${channel} сначала выдайте` }).waitFor();
      assert.equal(await page.locator('app-telegram-settings, app-vk-settings').count(), 0);
      assert.equal(await page.locator('#access-heading').evaluate(e => e === document.activeElement), false);
      assert.equal(await page.locator('.access-card details').evaluate(e => e.open), false);
      assert.ok(await page.locator('main').evaluate(e => e.scrollTop) >= before - 2, 'Configure must not jump to the top help');
      if (process.argv.includes('--expect-access-command')) {
        const command = await help.locator('.access-command').innerText();
        const helper = fs.realpathSync(path.resolve('scripts/open-settings.ps1'));
        assert.equal(command, `powershell.exe -NoProfile -ExecutionPolicy Bypass -File '${helper.replace(/'/g, "''")}' -Origin '${origin}'`);
        assert.ok(!command.includes('-File scripts/'));
      }
    }
    await page.screenshot({ path: path.join(output, 'locked-settings-help.png'), fullPage: true });
    await page.getByRole('button', { name: 'Настроить Telegram', exact: true }).click();
    unlocked = true;
    await page.locator('#telegram-access-help').getByRole('button', { name: 'Я выдал доступ — проверить', exact: true }).click();
    await page.getByRole('heading', { name: 'Настройки Telegram', exact: true }).waitFor();
    await page.getByRole('button', { name: 'Скрыть настройки', exact: true }).click();
    await page.getByRole('link', { name: 'Входящие', exact: true }).click();
    await page.getByRole('heading', { name: items[0].title }).waitFor();
    await page.goto(aliasOrigin + '/?originProbe=unlocked#inbox');
    await page.waitForURL(origin + '/?originProbe=unlocked#inbox');
    await page.getByRole('heading', { name: items[0].title }).waitFor();
    assert.equal(await page.getByRole('heading', { name: 'Личные данные защищены' }).count(), 0);
    assert.deepEqual(aliasAdminRequests, [], 'Canonical entry preserves simulated grant without localhost admin calls');
    assert.equal(await page.locator('.entry').count(), 3);
    await page.locator('.banner').filter({ hasText: 'Здесь пока доступен просмотр. Для ответа используйте исходный интерфейс.' }).waitFor();
    assert.match(await page.locator('.feed-note').innerText(), /Просмотр не отмечает их прочитанными\./);
    assert.deepEqual(writes, [], 'Viewing entries must not mark read or send replies');
    assert.equal(await page.evaluate(() => window.injected), undefined);
    const completion = page.locator('article').filter({ has: page.getByRole('heading', { name: 'Результат выполнения', exact: true }) });
    await completion.getByText('Полный текст и адрес обращения', { exact: true }).click();
    assert.equal(await completion.locator('.message').innerText(), full);
    await completion.getByText('Полный текст и адрес обращения', { exact: true }).click();
    await page.getByRole('button', { name: /Нужен ответ/ }).click();
    await page.waitForFunction(() => document.querySelectorAll('.entry').length === 2);
    assert.equal(await page.locator('.entry').count(), 2);
    await page.getByRole('button', { name: /Все загруженные/ }).click();
    await page.waitForFunction(() => document.querySelectorAll('.entry').length === 3);
    await page.getByRole('button', { name: 'Загрузить ещё', exact: true }).click();
    await page.getByRole('heading', { name: last.title }).waitFor();
    assert.equal(await page.locator('.entry').count(), 4);
    assert.ok(queries.some(q => q.before === 'n:6'));
    await page.getByLabel('Включить историю').check();
    await page.getByRole('button', { name: 'Обновить', exact: true }).waitFor({ state: 'visible' });
    await page.waitForFunction(() => document.querySelectorAll('.entry').length === 3);
    assert.ok(queries.some(q => q.history === 'true' && !q.before));
    await page.screenshot({ path: path.join(output, 'inbox-wide.png'), fullPage: true });
    const layout = () => page.evaluate(() => ({ width: innerWidth, overflow: document.documentElement.scrollWidth > innerWidth + 1, bodyFont: getComputedStyle(document.body).fontSize, headings: [...document.querySelectorAll('h1,h2')].map(e => ({ text: e.textContent, clipped: e.scrollWidth > e.clientWidth + 1 })) }));
    assert.equal((await layout()).overflow, false);
    assert.equal((await layout()).bodyFont, '16px');
    await page.getByRole('link', { name: 'Каналы связи', exact: true }).click();
    await page.getByRole('heading', { name: 'Каналы связи', exact: true }).waitFor();
    assert.equal(new URL(page.url()).hash, '#channels');
    await page.getByText('Получатель подтверждён', { exact: true }).waitFor();
    assert.equal(await page.getByRole('heading', { name: 'OpenCode', exact: true }).count(), 0);
    assert.ok(!(await page.locator('main').innerText()).includes('PostgreSQL'));
    assert.equal(await page.getByText('Доставка включена', { exact: true }).count(), 0);
    await page.getByText('Автодоставка и ответы VK ещё не включены.', { exact: false }).waitFor();
    assert.equal(await page.locator('app-telegram-settings').count(), 0);
    await page.getByRole('button', { name: 'Настроить Telegram', exact: true }).click();
    await page.getByRole('heading', { name: 'Настройки Telegram', exact: true }).waitFor();
    assert.equal(await page.locator('.delivery-settings').count(), 0);
    assert.equal(await page.getByRole('button', { name: 'Выбрать сессии', exact: true }).count(), 0);
    await page.getByRole('button', { name: 'Скрыть настройки', exact: true }).click();
    await page.locator('app-telegram-settings').waitFor({ state: 'detached' });
    assert.equal(await page.locator('app-telegram-settings').count(), 0);
    await page.getByRole('button', { name: 'Настроить VK', exact: true }).click();
    await page.getByRole('heading', { name: 'Настройки VK', exact: true }).waitFor();
    await page.getByLabel('ID сообщества VK', { exact: true }).waitFor();
    await page.getByRole('button', { name: 'Скрыть настройки VK', exact: true }).click();
    await page.locator('app-vk-settings').waitFor({ state: 'detached' });
    const shell = await page.locator('.layout').elementHandle();
    for (const hash of ['#connections', '#telegram', '#vk']) {
      await page.goto(origin + '/' + hash);
      await page.getByRole('heading', { name: 'Каналы связи', exact: true }).waitFor();
      assert.equal(await shell.evaluate(e => e === document.querySelector('.layout')), true);
    }
    // Close any alias-opened panel before forcing unavailable adapter APIs.
    await page.getByRole('link', { name: 'Входящие', exact: true }).click();
    channelsStatus = 404;
    await page.getByRole('link', { name: 'Каналы связи', exact: true }).click();
    await page.getByText('Недоступен в этом экземпляре', { exact: true }).first().waitFor();
    assert.equal(await page.getByText('Недоступен в этом экземпляре', { exact: true }).count(), 2);
    for (const channel of ['Telegram', 'VK']) assert.equal(await page.getByRole('button', { name: `Настроить ${channel}`, exact: true }).isEnabled(), false);
    assert.equal(await page.locator('app-telegram-settings,app-vk-settings').count(), 0);
    channelsStatus = 503;
    await page.getByRole('button', { name: 'Проверить настройки каналов', exact: true }).click();
    await page.getByText('Не удалось проверить', { exact: true }).first().waitFor();
    assert.equal(await page.getByText('Не удалось проверить', { exact: true }).count(), 2);
    assert.equal(await page.getByText('Недоступен в этом экземпляре', { exact: true }).count(), 0);
    channelsStatus = 200;
    await page.getByRole('button', { name: 'Проверить настройки каналов', exact: true }).click();
    await page.getByText('Получатель подтверждён', { exact: true }).waitFor();
    assert.equal(await page.getByRole('button', { name: 'Настроить Telegram', exact: true }).isEnabled(), true);
    await page.screenshot({ path: path.join(output, 'connections-wide.png'), fullPage: true });
    if (!process.argv.includes('--no-narrow')) {
    const cdp = await context.newCDPSession(page);
    const { windowId } = await cdp.send('Browser.getWindowForTarget');
    await cdp.send('Browser.setWindowBounds', { windowId, bounds: { windowState: 'normal' } });
    await cdp.send('Browser.setWindowBounds', { windowId, bounds: { width: 500, height: 900 } });
    await page.waitForFunction(() => innerWidth < 550);
    assert.equal((await layout()).overflow, false);
    await page.screenshot({ path: path.join(output, 'connections-narrow.png'), fullPage: true });
    await page.getByRole('link', { name: 'Входящие', exact: true }).click();
    assert.equal((await layout()).overflow, false);
    assert.ok((await layout()).headings.every(h => !h.clipped));
    await page.screenshot({ path: path.join(output, 'inbox-narrow.png'), fullPage: true });
    await cdp.send('Browser.setWindowBounds', { windowId, bounds: { windowState: 'maximized' } });
    }
    await page.getByRole('link', { name: 'Входящие', exact: true }).click();
    await page.getByRole('heading', { name: 'Входящие', exact: true }).waitFor();
    fail = true;
    await page.getByRole('button', { name: 'Обновить', exact: true }).click();
    await page.getByRole('alert').filter({ hasText: 'Не удалось обновить обращения' }).waitFor();
    assert.equal(await page.locator('.entry').count(), 0);
    fail = false;
    await page.getByRole('button', { name: 'Обновить', exact: true }).click();
    await page.getByRole('heading', { name: items[0].title }).waitFor();
    unlocked = false;
    await page.getByRole('button', { name: 'Обновить', exact: true }).click();
    await page.getByRole('heading', { name: 'Личные данные защищены' }).waitFor();
    assert.equal(await page.locator('.entry').count(), 0);
    assert.equal(await page.locator('app-telegram-settings').count(), 0);
    unlocked = true;
    await page.getByRole('button', { name: 'Проверить разрешение', exact: true }).click();
    await page.getByRole('heading', { name: items[0].title }).waitFor();
    await page.getByRole('button', { name: 'Заблокировать доступ', exact: true }).click();
    await page.getByRole('heading', { name: 'Личные данные защищены' }).waitFor();
    assert.equal(await page.locator('.entry').count(), 0);
    assert.ok(!(await page.locator('body').innerText()).includes('ses_exact_completion'));
    assert.deepEqual(writes, ['/admin/lock']);
    assert.equal(await page.evaluate(() => localStorage.length + sessionStorage.length), 0);
    assert.deepEqual(external, []);
    assert.deepEqual(errors, []);
    const result = { result: 'PASS', realBrowser: 'Google Chrome', headless: false, viewport: null, fixtureOnly: true, canonicalOriginChecks: ['localhost becomes literal loopback before admin requests', 'port/query/hash preserved', 'locked and simulated-unlocked navigation'], accessChecks: ['401 explicit grant instruction', '403 reissue instruction', '503 outage explanation', 'single in-flight/disabled progress', 'inline channel help without top jump', 'requested Telegram settings open after grant', ...(process.argv.includes('--expect-access-command') ? ['absolute helper command matches local build and current origin'] : [])], channelChecks: ['canonical channels and legacy aliases', 'same shell/grant', 'no static OpenCode/PostgreSQL claims', 'no legacy session selection', '404 unsupported, 503 unknown, 200 recovery', 'settings retained where API exists'], privateEntryCount: 4, filtering: true, pagination: true, history: true, fullTextPreserved: true, literalSourceText: true, compactConnections: true, lockedSettingsHelp: true, bothSettingsOpenWithGrant: true, narrowRealWindow: !process.argv.includes('--no-narrow'), errorRecovery: true, lockClearedData: true, realMessengerCalls: 0 };
    fs.writeFileSync(path.join(output, 'result.json'), JSON.stringify(result, null, 2));
    console.log(JSON.stringify(result));
  } finally {
    if (browser) await browser.close();
    await new Promise(resolve => server.close(resolve));
  }
})().catch(e => { console.error(e); process.exitCode = 1; });
