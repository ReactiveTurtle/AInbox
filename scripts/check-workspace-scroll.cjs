// Visible maximized Chrome + disposable fixture. No working service, keys or channels.
// node scripts/check-workspace-scroll.cjs <installed-playwright> <built-assets> [--expect-document-scroll]
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const http = require('node:http');
const { randomUUID } = require('node:crypto');
if (!process.env.BOY_SCOUT_VERIFY_SESSION) throw new Error('Use invoke-verify.ps1');
const { chromium } = require(process.argv[2]);

(async () => {
  const root = path.resolve(process.argv[3]);
  assert.ok(fs.existsSync(path.join(root, 'index.html')));
  const output = path.resolve('artifacts/workspace-scroll', randomUUID());
  fs.mkdirSync(output, { recursive: true });
  const baseline = process.argv.includes('--expect-document-scroll');
  const longText = 'Полный текст обращения. '.repeat(100) + '\nКОНЕЦ ПОЛНОГО ТЕКСТА';
  const entries = Array.from({ length: 20 }, (_, i) => ({ id: `n:${100 - i}`, kind: 'notification', status: 'unread', source: 'Тестовый источник', title: `Обращение ${i + 1}`, message: longText, sessionId: `ses_fixture_${i}`, createdAtMillis: 1795440000000 }));
  const producers = Array.from({ length: 20 }, (_, i) => ({ id: i + 1, name: `Тестовый Producer ${i + 1}`, createdAtMillis: 1795440000000, revokedAtMillis: null, canReadOwn: true, canPublish: true }));
  let unlocked = false, browser, page, stage = 'prepare';
  const writes = [], external = [], errors = [], checks = [], metrics = [];
  const server = http.createServer((req, res) => {
    const url = new URL(req.url, 'http://127.0.0.1');
    const json = (status, data) => { res.writeHead(status, { 'content-type': 'application/json', 'cache-control': 'no-store' }); res.end(JSON.stringify(data)); };
    if (req.method !== 'GET') {
      writes.push(`${req.method} ${url.pathname}`);
      if (req.method === 'POST' && url.pathname === '/admin/lock') { unlocked = false; res.writeHead(204); return res.end(); }
      return json(405, {});
    }
    if (url.pathname === '/health') return json(200, { status: 'ok' });
    if (url.pathname.startsWith('/admin/')) {
      if (!unlocked) return json(401, {});
      if (url.pathname === '/admin/session') { res.writeHead(204); return res.end(); }
      if (url.pathname === '/admin/inbox') return json(200, { items: entries, nextBefore: null });
      if (url.pathname === '/admin/producers') return json(200, producers);
      if (['/admin/consumers', '/admin/consumer-inboxes', '/admin/integrations'].includes(url.pathname)) return json(200, []);
      if (url.pathname === '/admin/telegram') return json(200, { revision: 'fixture', bot: { id: 1, username: 'fixture_bot', name: 'Тестовый бот' }, recipient: { userId: 42, chatId: 42, name: 'Тестовый получатель' }, pairing: null, deliveryEnabled: false, unknown: 0, watch: null });
      if (url.pathname === '/admin/vk') return json(200, { revision: null, group: null, recipient: null, pairing: null });
      return json(404, {});
    }
    const relative = url.pathname === '/' ? 'index.html' : url.pathname.replace(/^\/ui-assets\//, '');
    const file = path.resolve(root, relative);
    if (!file.startsWith(root + path.sep) || !fs.existsSync(file) || !fs.statSync(file).isFile()) { res.writeHead(404); return res.end(); }
    const type = { '.html': 'text/html; charset=utf-8', '.js': 'application/javascript', '.css': 'text/css' }[path.extname(file)] || 'application/octet-stream';
    res.writeHead(200, { 'content-type': type, 'cache-control': 'no-store', 'content-security-policy': "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; connect-src 'self'; img-src 'self' data:" });
    fs.createReadStream(file).pipe(res);
  });
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
  const origin = `http://127.0.0.1:${server.address().port}`;
  const result = { status: 'failed', fixtureOnly: true, baseline, headless: false, viewport: null, maximized: true, realServiceChanged: false, checks, metrics };
  try {
    browser = await chromium.launch({ channel: 'chrome', headless: false, args: ['--start-maximized'] });
    const context = await browser.newContext({ viewport: null });
    await context.route('**/*', route => {
      if (new URL(route.request().url()).origin !== origin) { external.push('blocked'); return route.abort(); }
      return route.continue();
    });
    page = await context.newPage();
    page.setDefaultTimeout(10000);
    page.on('pageerror', e => errors.push(e.message));
    const nav = page.getByRole('navigation', { name: 'Основная навигация' });
    const measure = () => page.evaluate(() => {
      const main = document.querySelector('main'), side = document.querySelector('.sidebar');
      const rect = element => { const r = element.getBoundingClientRect(); return { x: r.x, y: r.y, height: r.height, width: r.width, bottom: r.bottom }; };
      return { viewport: { width: innerWidth, height: innerHeight }, documentHeight: document.scrollingElement.scrollHeight, documentWidth: document.scrollingElement.scrollWidth, documentTop: document.scrollingElement.scrollTop, main: { ...rect(main), top: main.scrollTop, heightInside: main.clientHeight, contentHeight: main.scrollHeight }, sidebar: { ...rect(side), scrollTop: side.scrollTop } };
    });
    const bounded = async label => {
      const value = await measure(); metrics.push({ label, ...value });
      assert.ok(value.documentHeight <= value.viewport.height + 1, `${label}: document must not scroll`);
      assert.ok(value.documentWidth <= value.viewport.width + 1, `${label}: no horizontal document scroll`);
      assert.equal(value.documentTop, 0);
      assert.equal(value.sidebar.y, 0);
      assert.equal(value.sidebar.scrollTop, 0);
      assert.ok(value.sidebar.bottom <= value.viewport.height + 1);
      assert.ok(value.main.bottom <= value.viewport.height + 1);
      return value;
    };
    stage = 'load';
    await page.goto(origin);
    await page.getByRole('heading', { name: 'Личные данные защищены' }).waitFor();
    unlocked = true;
    await page.getByRole('button', { name: 'Проверить разрешение', exact: true }).click();
    await page.getByRole('heading', { name: 'Обращение 20', exact: true }).waitFor({ state: 'attached' });
    const initial = await measure();
    if (baseline) {
      assert.ok(initial.documentHeight > initial.viewport.height + 500, 'Baseline must reproduce a long document');
      assert.ok(initial.sidebar.height > initial.viewport.height + 500, 'Baseline sidebar must stretch with the document');
      metrics.push({ label: 'before-fix', ...initial });
      await page.screenshot({ path: path.join(output, 'before-fix.png') });
      checks.push('original long document and stretched sidebar reproduced');
      result.status = 'baseline-reproduced';
      return;
    }
    const shell = await page.locator('.layout').elementHandle();
    const main = page.locator('main');
    const sidebarBefore = await nav.boundingBox();
    const inbox = await bounded('inbox-start');
    assert.ok(inbox.main.contentHeight > inbox.main.heightInside + 500);
    stage = 'wheel';
    const box = await main.boundingBox();
    await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
    await page.mouse.wheel(0, 800);
    await page.waitForFunction(() => document.querySelector('main').scrollTop > 100);
    await bounded('inbox-wheel');
    assert.deepEqual(await nav.boundingBox(), sidebarBefore);
    checks.push('real wheel scroll moves main, document and menu stay fixed');
    await page.mouse.wheel(0, 100000);
    await page.waitForFunction(() => { const m = document.querySelector('main'); return m.scrollTop >= m.scrollHeight - m.clientHeight - 2; });
    await bounded('inbox-end');
    await page.screenshot({ path: path.join(output, 'inbox-bottom.png') });
    checks.push('last inbox card/footer reachable without moving sidebar');
    stage = 'keyboard';
    await main.focus();
    await page.keyboard.press('Control+Home');
    await page.waitForFunction(() => document.querySelector('main').scrollTop === 0);
    await page.evaluate(() => {
      window.fixtureKeyboardScrollEnded = false;
      document.querySelector('main').addEventListener('scrollend', () => { window.fixtureKeyboardScrollEnded = true; }, { once: true });
    });
    await page.keyboard.press('PageDown');
    await page.waitForFunction(() => document.querySelector('main').scrollTop > 100);
    await page.waitForFunction(() => window.fixtureKeyboardScrollEnded === true);
    await bounded('inbox-keyboard');
    checks.push('keyboard PageDown scrolls focused main; wait for native scrollend before navigation');
    stage = 'registry';
    await nav.getByRole('link', { name: 'Источники', exact: true }).click();
    await page.locator('[data-producer-id="20"]').waitFor({ state: 'attached' });
    await page.waitForFunction(() => document.querySelector('main').scrollTop === 0);
    await bounded('registry-start');
    await page.locator('[data-producer-id="20"]').scrollIntoViewIfNeeded();
    const registry = await bounded('registry-end');
    assert.ok(registry.main.top > 100);
    assert.equal(await shell.evaluate(element => element === document.querySelector('.layout')), true);
    assert.equal(await page.getByRole('button', { name: 'Заблокировать доступ', exact: true }).count(), 1);
    checks.push('registry uses same shell/grant and content-only scrolling');
    stage = 'channels';
    await nav.getByRole('link', { name: 'Каналы связи', exact: true }).click();
    await page.getByRole('button', { name: 'Настроить Telegram', exact: true }).waitFor();
    await page.waitForFunction(() => document.querySelector('main').scrollTop === 0);
    await page.getByRole('button', { name: 'Настроить Telegram', exact: true }).click();
    await page.getByRole('heading', { name: 'Настройки Telegram', exact: true }).waitFor();
    await page.getByRole('button', { name: 'Настроить VK', exact: true }).click();
    await page.getByRole('heading', { name: 'Настройки VK', exact: true }).waitFor();
    await page.getByLabel('ID сообщества VK', { exact: true }).scrollIntoViewIfNeeded();
    await bounded('channels-settings');
    checks.push('expanded channel settings remain reachable in main with shared navigation');
    stage = 'return';
    await nav.getByRole('link', { name: 'Входящие', exact: true }).click();
    await page.getByRole('heading', { name: 'Обращение 1', exact: true }).waitFor();
    await page.waitForFunction(() => document.querySelector('main').scrollTop === 0);
    const first = page.locator('article.entry').first();
    await first.getByText('Полный текст и адрес обращения', { exact: true }).click();
    assert.equal(await first.locator('.message').innerText(), longText);
    await first.locator('.message').scrollIntoViewIfNeeded();
    await bounded('expanded-exact-text');
    await page.keyboard.press('Control+Home');
    await main.evaluate(element => element.scrollTo(0, 0));
    await page.screenshot({ path: path.join(output, 'inbox-top.png') });
    checks.push('return opens section start; full untruncated text preserved');
    stage = 'lock';
    await page.getByRole('button', { name: 'Заблокировать доступ', exact: true }).click();
    await page.getByRole('heading', { name: 'Личные данные защищены' }).waitFor();
    assert.equal(await page.locator('article.entry').count(), 0);
    await bounded('locked');
    assert.deepEqual(writes, ['POST /admin/lock']);
    assert.deepEqual(external, []);
    assert.deepEqual(errors, []);
    assert.equal(await page.evaluate(() => localStorage.length + sessionStorage.length), 0);
    checks.push('lock hides entries; no business writes, external requests or browser storage');
    result.status = 'passed';
  } catch (error) {
    result.error = `${stage}: ${error.message}`;
    if (page) metrics.push(await page.evaluate(() => ({ label: 'failure', mainTop: document.querySelector('main')?.scrollTop, documentTop: document.scrollingElement.scrollTop, hash: location.hash })).catch(() => ({ label: 'unavailable' })));
    if (page) await page.screenshot({ path: path.join(output, 'failure.png') }).catch(() => {});
    throw error;
  } finally {
    if (browser) await browser.close();
    await new Promise(resolve => server.close(resolve));
    fs.writeFileSync(path.join(output, 'receipt.json'), JSON.stringify(result, null, 2));
    console.log(JSON.stringify({ status: result.status, checks: checks.length, output, error: result.error }));
  }
})().catch(error => { console.error(error); process.exitCode = 1; });
