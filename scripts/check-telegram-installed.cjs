// Read-only working-installation smoke; no login, OS grant, bot calls or writes.
// Usage: node scripts/check-telegram-installed.cjs <playwright-module> <new-evidence-dir>
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { chromium } = require(process.argv[2]);
if (!process.env.BOY_SCOUT_VERIFY_SESSION) throw new Error('Use invoke-verify.ps1');
const origin = 'http://127.0.0.1:5220';
const output = path.resolve(process.argv[3]);
fs.mkdirSync(output, { recursive: false });
(async () => {
  const browser = await chromium.launch({ channel: 'chrome', headless: false, args: ['--start-maximized'] });
  const blocked = [], errors = [];
  try {
    const context = await browser.newContext({ viewport: null });
    await context.route('**/*', route => {
      const request = route.request();
      if (new URL(request.url()).origin !== origin || !['GET', 'HEAD'].includes(request.method())) {
        blocked.push({ method: request.method(), pathname: new URL(request.url()).pathname });
        return route.abort();
      }
      return route.continue();
    });
    const page = await context.newPage();
    page.on('pageerror', error => errors.push(error.message));
    const health = await context.request.get(`${origin}/health`);
    assert.equal(health.status(), 200);
    assert.equal((await health.json()).status, 'ok');
    const status = await context.request.get(`${origin}/admin/auth/status`);
    assert.equal((await status.json()).registered, true);
    for (const fragment of ['#inbox', '#channels', '#telegram', '#integrations']) {
      await page.goto(`${origin}/${fragment}`);
      await page.getByRole('heading', { name: 'Войти', exact: true }).waitFor();
      assert.equal(await page.getByRole('heading', { name: 'Создать аккаунт', exact: true }).count(), 0);
      assert.equal(await page.locator('input[name=username]').inputValue(), '');
      assert.equal(await page.locator('input[name=password]').inputValue(), '');
      assert.equal(await page.evaluate(() => document.documentElement.scrollWidth > innerWidth + 1), false);
    }
    for (const endpoint of ['/admin/inbox', '/admin/channels/telegram']) {
      assert.equal((await context.request.get(`${origin}${endpoint}`)).status(), 401);
    }
    assert.deepEqual(blocked, []);
    assert.deepEqual(errors, []);
    const receipt = { status: 'passed', origin, visibleChrome: true, viewport: null,
      existingAccountLoginShown: true, passwordEntered: false, authenticatedNavigationChecked: false,
      protectedInboxAndTelegram: true, requestsWereReadOnly: true, realTelegramCalls: 0 };
    fs.writeFileSync(path.join(output, 'receipt.json'), JSON.stringify(receipt, null, 2));
    console.log(JSON.stringify(receipt));
  } finally { await browser.close(); }
})().catch(error => { console.error(error.message); process.exitCode = 1; });
