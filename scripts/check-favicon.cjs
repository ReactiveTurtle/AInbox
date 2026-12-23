// node scripts/check-favicon.cjs <installed-playwright-module> <origin> <expected-png>
// Read-only visible Chrome check of the actual UI/static route, not a fixture or admin action.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { createHash } = require('node:crypto');
if (!process.env.BOY_SCOUT_VERIFY_SESSION) throw new Error('Use invoke-verify.ps1');
const [modulePath, origin, expectedPath] = process.argv.slice(2);
const { chromium } = require(modulePath);
const base = new URL(origin);
assert.equal(base.protocol, 'http:');
assert.equal(base.hostname, '127.0.0.1');
assert.ok(base.port && !base.username && !base.password && !base.search && !base.hash);
const expected = fs.readFileSync(path.resolve(expectedPath));
assert.deepEqual(expected.subarray(0, 8), Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]));
assert.equal(expected.readUInt32BE(16), 64);
assert.equal(expected.readUInt32BE(20), 64);
const hash = data => createHash('sha256').update(data).digest('hex');
const output = path.resolve('artifacts/favicon', new Date().toISOString().replaceAll(/[:.]/g, '-'));
fs.mkdirSync(output, { recursive: true });
const result = { status: 'failed', origin: base.origin, visibleChrome: true, viewport: null,
  maximized: true, checks: [], businessWrites: 0, modelCalls: 0, botCalls: 0 };
let browser;
(async () => {
  try {
    browser = await chromium.launch({ channel: 'chrome', headless: false, args: ['--start-maximized'] });
    const context = await browser.newContext({ viewport: null });
    const unexpected = [], external = [], errors = [];
    await context.route('**/*', route => {
      const request = route.request(), url = new URL(request.url());
      if (url.origin !== base.origin) { external.push('blocked'); return route.abort(); }
      if (!['GET', 'HEAD'].includes(request.method())) { unexpected.push(`${request.method()} ${url.pathname}`); return route.abort(); }
      return route.continue();
    });
    const page = await context.newPage();
    page.setDefaultTimeout(15000);
    page.on('pageerror', error => errors.push(error.message));
    await page.goto(`${base.origin}/#inbox`);
    await page.getByRole('heading', { name: 'Входящие', exact: true }).waitFor();
    await page.getByRole('heading', { name: 'Личные данные защищены', exact: true }).waitFor();
    const icon = page.locator('head link[rel="icon"]');
    assert.equal(await icon.count(), 1);
    assert.equal(await icon.getAttribute('href'), '/ui-assets/favicon.png');
    assert.equal(await icon.getAttribute('type'), 'image/png');
    assert.equal(await icon.getAttribute('sizes'), '64x64');
    const response = await page.request.get(`${base.origin}/ui-assets/favicon.png`);
    assert.equal(response.status(), 200);
    assert.match(response.headers()['content-type'], /^image\/png(?:;|$)/);
    assert.equal(response.headers()['cache-control'], 'no-store');
    const received = await response.body();
    assert.equal(hash(received), hash(expected));
    const image = await page.evaluate(async () => {
      const image = new Image();
      image.src = document.querySelector('link[rel="icon"]').href;
      await image.decode();
      const canvas = document.createElement('canvas');
      canvas.width = canvas.height = 64;
      const ctx = canvas.getContext('2d');
      ctx.drawImage(image, 0, 0);
      const pixels = ctx.getImageData(0, 0, 64, 64).data;
      return { width: image.naturalWidth, height: image.naturalHeight,
        cornerAlpha: pixels[3], visiblePixels: [...pixels].filter((value, i) => i % 4 === 3 && value > 32).length };
    });
    assert.equal(image.width, 64); assert.equal(image.height, 64);
    assert.equal(image.cornerAlpha, 0); assert.ok(image.visiblePixels > 500);
    result.checks.push('declared 64x64 PNG fetched through real Rust /ui-assets with exact bytes and decoded transparency');
    const shell = await page.locator('.layout').elementHandle();
    const nav = page.getByRole('navigation', { name: 'Основная навигация' });
    for (const section of [/^(Подключения|Каналы|Каналы связи)$/, /^(Потребители API|Интеграции|Источники)$/, 'Входящие']) {
      await nav.getByRole('link', { name: section, exact: true }).click();
      await page.getByRole('heading', { name: section, exact: true }).waitFor();
      assert.equal(await shell.evaluate(element => element === document.querySelector('.layout')), true);
      assert.equal(await icon.getAttribute('href'), '/ui-assets/favicon.png');
    }
    result.checks.push('same favicon and shared locked shell across Inbox/Connections/Consumers');
    assert.deepEqual(unexpected, []); assert.deepEqual(external, []); assert.deepEqual(errors, []);
    assert.equal(await page.evaluate(() => localStorage.length + sessionStorage.length), 0);
    result.sha256 = hash(received);
    result.image = image;
    result.status = 'passed';
  } finally { if (browser) await browser.close(); }
})().catch(error => { result.error = error.message; process.exitCode = 1; })
  .finally(() => {
    const receipt = path.join(output, 'receipt.json');
    fs.writeFileSync(receipt, JSON.stringify(result, null, 2));
    console.log(JSON.stringify({ ...result, receipt }));
  });
