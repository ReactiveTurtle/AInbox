// Usage: node scripts/check-swagger.cjs <installed-playwright-module> [base-url] [output-directory]
// Visible Google Chrome only. No real key, writes, Telegram or OpenCode actions.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { chromium } = require(process.argv[2]);

(async () => {
  const base = new URL(process.argv[3] || 'http://127.0.0.1:5218');
  assert.ok(['127.0.0.1', 'localhost', '[::1]'].includes(base.hostname), 'Select a loopback API');
  const output = path.resolve(process.argv[4] || 'artifacts/swagger/browser');
  fs.mkdirSync(output, { recursive: true });
  const browser = await chromium.launch({ channel: 'chrome', headless: false, args: ['--start-maximized'] });
  try {
    const context = await browser.newContext({ viewport: null });
    const external = [];
    const writes = [];
    await context.route('**/*', route => {
      const request = route.request();
      const url = new URL(request.url());
      if (url.origin !== base.origin) {
        external.push(url.origin);
        return route.abort();
      }
      if (!['GET', 'HEAD'].includes(request.method())) {
        writes.push(request.method());
        return route.abort();
      }
      return route.continue();
    });
    const page = await context.newPage();
    const errors = [];
    page.on('pageerror', error => errors.push(error.message));
    await page.goto(new URL('/swagger-ui/', base).href);
    await page.getByRole('heading', { name: 'AInbox API', exact: false }).waitFor();
    await page.waitForFunction(() => window.ui && window.ui.specSelectors.specJson().get('paths'));
    assert.equal(await page.locator('.opblock').count(), 4);
    const config = await page.evaluate(() => {
      const config = window.ui.getConfigs();
      return { methods: config.supportedSubmitMethods, persist: config.persistAuthorization,
        query: config.queryConfigEnabled, validator: config.validatorUrl };
    });
    assert.deepEqual(config.methods, ['get']);
    assert.equal(config.persist, false);
    assert.equal(config.query, false);
    assert.ok(config.validator === 'none' || config.validator === null);

    for (const id of ['publishNotification', 'markNotificationRead']) {
      const operation = page.locator(`#operations-Inbox-${id}`);
      await operation.locator('.opblock-summary').click();
      assert.equal(await operation.getByRole('button', { name: /Try it out/i }).count(), 0);
    }
    const health = page.locator('#operations-Service-health');
    await health.locator('.opblock-summary').click();
    await health.getByRole('button', { name: /Try it out/i }).click();
    await health.getByRole('button', { name: 'Execute', exact: true }).click();
    await health.locator('.responses-inner .response-col_status').filter({ hasText: '200' }).first().waitFor();
    await health.locator('.microlight').filter({ hasText: '"ok"' }).first().waitFor();

    const inbox = page.locator('#operations-Inbox-listInbox');
    await inbox.locator('.opblock-summary').click();
    await inbox.getByRole('button', { name: /Try it out/i }).click();
    const denied = page.waitForResponse(response => new URL(response.url()).pathname === '/v1/inbox');
    await inbox.getByRole('button', { name: 'Execute', exact: true }).click();
    assert.equal((await denied).status(), 401);

    // A deliberately invalid fixture value, never a real consumer key.
    const fakeKey = 'ainbox_' + '0'.repeat(64);
    await page.locator('.auth-wrapper button.authorize').click();
    const dialog = page.locator('.dialog-ux');
    await dialog.locator('input').fill(fakeKey);
    await dialog.getByRole('button', { name: 'Apply credentials', exact: true }).click();
    await dialog.getByRole('button', { name: 'Close', exact: true }).last().click();
    assert.equal(await page.evaluate(() => window.ui.authSelectors.authorized().size), 1);
    assert.equal(await page.evaluate(key => Object.values(localStorage).some(value => value.includes(key)), fakeKey), false);
    await page.reload();
    await page.waitForFunction(() => window.ui && window.ui.specSelectors.specJson().get('paths'));
    assert.equal(await page.evaluate(() => window.ui.authSelectors.authorized().size), 0);

    // URL query parameters must not replace the local specification/config.
    await page.goto(new URL('/swagger-ui/?url=https://example.invalid/forbidden.json&configUrl=https://example.invalid/config', base).href);
    await page.getByRole('heading', { name: 'AInbox API', exact: false }).waitFor();
    assert.equal(await page.locator('.opblock').count(), 4);
    assert.deepEqual(external, []);
    assert.deepEqual(writes, []);
    assert.deepEqual(errors, []);
    await page.screenshot({ path: path.join(output, 'swagger.png'), fullPage: true });
    const result = { result: 'PASS', browser: 'Google Chrome', headless: false, viewport: null,
      operations: 4, healthStatus: 200, unauthenticatedInboxStatus: 401,
      getOnly: true, authorizationNotPersisted: true, queryOverrideDisabled: true,
      externalRequests: external.length, writeRequests: writes.length,
      checkedAt: new Date().toISOString() };
    fs.writeFileSync(path.join(output, 'result.json'), JSON.stringify(result, null, 2));
    console.log(JSON.stringify(result));
  } finally {
    await browser.close();
  }
})().catch(error => { console.error(error); process.exitCode = 1; });
