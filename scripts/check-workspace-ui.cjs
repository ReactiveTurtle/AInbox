// Usage: node scripts/check-workspace-ui.cjs <installed-playwright-module>
// Isolated static/API fixture only. Never reads personal entries, sends messages or grants permissions.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const http = require('node:http');
const { chromium } = require(process.argv[2]);

(async () => {
  const root = path.resolve('web/dist/workspace-verify/browser');
  assert.ok(fs.existsSync(path.join(root, 'index.html')), 'Build the staged workspace UI first');
  const output = path.resolve('artifacts/workspace-ui/browser');
  fs.mkdirSync(output, { recursive: true });
  let unlocked = false;
  let fail = false;
  const writes = [];
  const queries = [];
  const full = 'Полный исходный текст без потерь.\n' + 'Длинное русское описание работы и ожидаемого результата. '.repeat(80) + '\nКОНЕЦ ИСХОДНОГО ТЕКСТА';
  const items = [
    { id: 'q:8', kind: 'permission', status: 'pending', source: 'OpenCode', title: 'Разрешить запуск проверки проекта с длинным русским названием?', message: 'Разрешение выдаётся только явным решением. <script>window.injected = true</script>', sessionId: 'ses_exact_permission', createdAtMillis: null },
    { id: 'n:7', kind: 'text', status: 'pending', source: 'todograph', title: 'Уточнение требований к подключению сообщества', message: 'Какой результат необходимо проверить? Ответьте в исходном интерфейсе.', sessionId: 'ses_workflow', createdAtMillis: 1795440000000 },
    { id: 'n:6', kind: 'completion', status: 'unread', source: 'OpenCode', title: 'Результат выполнения', message: full, sessionId: 'ses_exact_completion', createdAtMillis: 1795440000000 },
  ];
  const last = { id: 'n:5', kind: 'choice', status: 'answered', source: 'todograph', title: 'Сохранённый выбор', message: 'Ответ сохранён, но владелец ещё не подтвердил применение.', sessionId: 'ses_answered', createdAtMillis: 1795440000000 };
  const server = http.createServer((req, res) => {
    const url = new URL(req.url, 'http://127.0.0.1');
    const json = (status, value) => { res.writeHead(status, { 'content-type': 'application/json', 'cache-control': 'no-store' }); res.end(JSON.stringify(value)); };
    if (req.method !== 'GET') {
      writes.push(req.url);
      if (req.url === '/admin/lock' && req.method === 'POST') { unlocked = false; res.writeHead(204); return res.end(); }
      return json(405, {});
    }
    if (url.pathname === '/health') return json(200, { status: 'ok' });
    if (url.pathname.startsWith('/admin/')) {
      if (!unlocked) return json(401, { error: 'Local grant required' });
      if (url.pathname === '/admin/telegram') return json(200, { revision: 'fixture', bot: { id: 1, username: 'fixture_bot', name: 'Тестовый бот' }, recipient: { userId: 42, chatId: 42, name: 'Тестовый получатель' }, pairing: null, deliveryEnabled: true, unknown: 0, watch: null });
      if (url.pathname === '/admin/vk') return json(200, { revision: null, group: null, recipient: null, pairing: null });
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
  let browser;
  try {
    browser = await chromium.launch({ channel: 'chrome', headless: false, args: ['--start-maximized'] });
    const context = await browser.newContext({ viewport: null });
    const external = [];
    await context.route('**/*', route => {
      if (new URL(route.request().url()).origin !== origin) { external.push(route.request().url()); return route.abort(); }
      return route.continue();
    });
    const page = await context.newPage();
    const errors = [];
    page.on('pageerror', e => errors.push(e.message));
    page.on('console', m => { if (m.type() === 'error' && /content security policy|violates.*directive/i.test(m.text())) errors.push(m.text()); });
    await page.goto(origin);
    await page.getByRole('heading', { name: 'Входящие', exact: true }).waitFor();
    await page.getByRole('heading', { name: 'Личные данные защищены' }).waitFor();
    assert.equal(await page.locator('.entry').count(), 0);
    await page.getByRole('link', { name: 'Подключения', exact: true }).click();
    for (const channel of ['Telegram', 'VK']) {
      await page.getByRole('button', { name: `Настроить ${channel}`, exact: true }).click();
      await page.waitForFunction(() => document.querySelector('.access-card details')?.open, undefined, { timeout: 3000 });
      await page.getByRole('status').filter({ hasText: `Для настройки ${channel}` }).waitFor();
      assert.equal(await page.locator('app-telegram-settings, app-vk-settings').count(), 0);
      assert.equal(await page.locator('#access-heading').evaluate(e => e === document.activeElement), true);
      await page.getByText('Как разрешить доступ на этом компьютере', { exact: true }).click();
      assert.equal(await page.locator('.access-card details').evaluate(e => e.open), false);
      await page.getByRole('button', { name: `Настроить ${channel}`, exact: true }).click();
      assert.equal(await page.locator('.access-card details').evaluate(e => e.open), true);
    }
    await page.screenshot({ path: path.join(output, 'locked-settings-help.png'), fullPage: true });
    await page.getByRole('link', { name: 'Входящие', exact: true }).click();
    unlocked = true;
    await page.getByRole('button', { name: 'Проверить разрешение', exact: true }).click();
    await page.getByRole('heading', { name: items[0].title }).waitFor();
    assert.equal(await page.locator('.entry').count(), 3);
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
    await page.getByRole('link', { name: 'Подключения', exact: true }).click();
    await page.getByRole('heading', { name: 'Подключения', exact: true }).waitFor();
    await page.getByText('Доставка включена', { exact: true }).waitFor();
    await page.getByText('Автодоставка и ответы VK ещё не включены.', { exact: false }).waitFor();
    assert.equal(await page.locator('app-telegram-settings').count(), 0);
    await page.getByRole('button', { name: 'Настроить Telegram', exact: true }).click();
    await page.getByRole('heading', { name: 'Настройки Telegram', exact: true }).waitFor();
    await page.getByRole('button', { name: 'Скрыть настройки', exact: true }).click();
    await page.locator('app-telegram-settings').waitFor({ state: 'detached' });
    assert.equal(await page.locator('app-telegram-settings').count(), 0);
    await page.getByRole('button', { name: 'Настроить VK', exact: true }).click();
    await page.getByRole('heading', { name: 'Настройки VK', exact: true }).waitFor();
    await page.getByLabel('ID сообщества VK', { exact: true }).waitFor();
    await page.getByRole('button', { name: 'Скрыть настройки VK', exact: true }).click();
    await page.locator('app-vk-settings').waitFor({ state: 'detached' });
    await page.screenshot({ path: path.join(output, 'connections-wide.png'), fullPage: true });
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
    const result = { result: 'PASS', realBrowser: 'Google Chrome', headless: false, viewport: null, fixtureOnly: true, privateEntryCount: 4, filtering: true, pagination: true, history: true, fullTextPreserved: true, literalSourceText: true, compactConnections: true, lockedSettingsHelp: true, bothSettingsOpenWithGrant: true, narrowRealWindow: true, errorRecovery: true, lockClearedData: true, realMessengerCalls: 0 };
    fs.writeFileSync(path.join(output, 'result.json'), JSON.stringify(result, null, 2));
    console.log(JSON.stringify(result));
  } finally {
    if (browser) await browser.close();
    await new Promise(resolve => server.close(resolve));
  }
})().catch(e => { console.error(e); process.exitCode = 1; });
