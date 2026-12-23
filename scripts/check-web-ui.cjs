// Usage: node scripts/check-web-ui.cjs <installed-playwright-module> [origin]
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { chromium } = require(process.argv[2]);

(async () => {
  const base = new URL(process.argv[3] || 'http://127.0.0.1:5218');
  assert.ok(['localhost', '127.0.0.1', '[::1]'].includes(base.hostname));
  const output = path.resolve('artifacts/web-ui/browser');
  fs.mkdirSync(output, { recursive: true });
  const browser = await chromium.launch({ channel: 'chrome', headless: false, args: ['--start-maximized'] });
  try {
    const context = await browser.newContext({ viewport: null });
    const external = [];
    const writes = [];
    await context.route('**/*', route => {
      const request = route.request();
      if (new URL(request.url()).origin !== base.origin) { external.push(request.method()); return route.abort(); }
      if (!['GET', 'HEAD'].includes(request.method())) { writes.push(request.method()); return route.abort(); }
      return route.continue();
    });
    const page = await context.newPage();
    const errors = [];
    page.on('pageerror', error => errors.push(error.message));
    page.on('console', message => {
      if (message.type() === 'error' && /content security policy|violates.*directive/i.test(message.text())) errors.push('CSP violation');
    });
    await page.goto(base.href);
    await page.getByRole('heading', { name: 'Входящие', exact: true }).waitFor();
    await page.getByRole('status').filter({ hasText: 'Сервис на связи' }).waitFor();
    assert.equal(await page.locator('input[type=password]').count(), 0);
    await page.getByRole('heading', { name: 'Личные данные защищены', exact: true }).waitFor();
    await page.getByRole('link', { name: /^(Подключения|Каналы связи)$/, exact: true }).click();
    await page.getByRole('heading', { name: /^(Подключения|Каналы связи)$/, exact: true }).waitFor();
    await page.getByText('AInbox отвечает, PostgreSQL доступен.', { exact: true }).waitFor();
    const layout = await page.evaluate(() => ({ width: innerWidth,
      overflow: document.documentElement.scrollWidth > innerWidth + 1,
      bodyFont: getComputedStyle(document.body).fontSize }));
    assert.equal(layout.overflow, false);
    assert.equal(layout.bodyFont, '16px');
    await page.screenshot({ path: path.join(output, 'overview.png'), fullPage: true });
    const initial = await page.request.get(new URL('/v1/inbox', base).href);
    assert.equal(initial.status(), 401);
    for (const endpoint of ['/v1/unknown', '/ui-assets/not-present.js', '/Cargo.toml']) {
      assert.equal((await page.request.get(new URL(endpoint, base).href)).status(), 404);
    }

    await page.route('**/health', route => route.fulfill({ status: 503, contentType: 'application/json', body: '{"error":"fixture unavailable"}' }));
    await page.locator('.service-card').getByRole('button', { name: 'Проверить снова', exact: true }).click();
    await page.getByRole('status').filter({ hasText: 'Нет связи с сервисом' }).waitFor();
    await page.getByText('Не удалось проверить сервис или хранилище.', { exact: true }).waitFor();
    await page.screenshot({ path: path.join(output, 'unavailable.png'), fullPage: true });
    await page.unroute('**/health');
    await page.route('**/health', route => route.fulfill({ status: 200, contentType: 'application/json', body: '{"status":"unexpected"}' }));
    const malformed = page.waitForResponse(response => new URL(response.url()).pathname === '/health');
    await page.locator('.service-card').getByRole('button', { name: 'Проверить снова', exact: true }).click();
    await malformed;
    await page.getByRole('status').filter({ hasText: 'Нет связи с сервисом' }).waitFor();
    await page.unroute('**/health');
    await page.locator('.service-card').getByRole('button', { name: 'Проверить снова', exact: true }).click();
    await page.getByRole('status').filter({ hasText: 'Сервис на связи' }).waitFor();
    await page.getByRole('link', { name: /Документация API/ }).click();
    await page.getByRole('heading', { name: 'AInbox API', exact: false }).waitFor();
    await page.goBack();
    await page.getByRole('heading', { name: /^(Подключения|Каналы связи)$/, exact: true }).waitFor();
    await page.getByRole('status').filter({ hasText: 'Сервис на связи' }).waitFor();
    assert.deepEqual(external, []);
    assert.deepEqual(writes, []);
    assert.deepEqual(errors, []);
    assert.equal(await page.evaluate(() => localStorage.length), 0);
    const result = { result: 'PASS', browser: 'Google Chrome', headless: false, viewport: null,
      publicPage: true, realHealth: true, unavailableAndMalformedStates: true, recovery: true,
      privateInboxStatus: 401, swaggerNavigation: true, externalRequests: 0, writeRequests: 0,
      ...layout, checkedAt: new Date().toISOString() };
    fs.writeFileSync(path.join(output, 'result.json'), JSON.stringify(result, null, 2));
    console.log(JSON.stringify(result));
  } finally { await browser.close(); }
})().catch(error => { console.error(error); process.exitCode = 1; });
