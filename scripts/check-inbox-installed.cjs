// Read-only working UI availability: never logs in, obtains credentials or mutates a session.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
if (!process.env.BOY_SCOUT_VERIFY_SESSION) throw new Error('Use invoke-verify.ps1');
const { chromium } = require(process.argv[2]);
const output = path.resolve(process.argv[3]);
const origin = 'http://127.0.0.1:5220';
(async () => {
  fs.mkdirSync(output, { recursive: false });
  let server, browser, profile, passed = false;
  const blocked = [], errors = [];
  try {
    server = await chromium.launchServer({ channel: 'chrome', headless: false, args: ['--start-maximized'] });
    profile = server.process().spawnargs.find(arg => arg.startsWith('--user-data-dir='))?.slice('--user-data-dir='.length);
    browser = await chromium.connect(server.wsEndpoint());
    const context = await browser.newContext({ viewport: null });
    await context.route('**/*', route => {
      const request = route.request();
      if (new URL(request.url()).origin === origin && ['GET', 'HEAD'].includes(request.method())) return route.continue();
      blocked.push({ method: request.method(), path: new URL(request.url()).pathname }); return route.abort();
    });
    const page = await context.newPage();
    page.on('pageerror', () => errors.push('pageerror'));
    await page.goto(origin + '/#inbox');
    await page.getByRole('heading', { name: 'Войти', exact: true }).waitFor();
    assert.equal(await page.locator('.sidebar,.layout,article.entry').count(), 0);
    assert.equal(await page.getByLabel('Пароль', { exact: true }).inputValue(), '');
    assert.equal(await page.getByLabel('Логин', { exact: true }).inputValue(), '');
    assert.deepEqual(blocked, []); assert.deepEqual(errors, []);
    await page.screenshot({ path: path.join(output, 'installed-login.png'), fullPage: true });
    passed = true;
  } finally {
    if (browser) await browser.close().catch(() => {});
    if (server) await server.close().catch(() => {});
    const chromeExited = !!server && server.process().exitCode !== null;
    const profileRemoved = !!profile && !fs.existsSync(profile);
    fs.writeFileSync(path.join(output, 'receipt.json'), JSON.stringify({ status: passed && chromeExited && profileRemoved ? 'passed-installed-locked-ui' : 'failed',
      origin, realChrome: true, ownerLoginScreenRendered: passed, ownerAuthenticated: false, privateInboxNotVerifiedLive: true,
      blocked, errors, chromeExited, profileRemoved, workingWrites: 0, botCalls: 0, modelCalls: 0 }, null, 2));
    if (!passed || !chromeExited || !profileRemoved) process.exitCode = 1;
  }
})().catch(error => { console.error(error.message); process.exitCode = 1; });
