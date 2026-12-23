// node scripts/check-sqlite-inbox-deployed.cjs <playwright> <origin> <exe> [exact-session-id]
// Read-only deployed Inbox check; the supported owner grant is the only mutation.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { pathToFileURL } = require('node:url');
const { execFileSync } = require('node:child_process');
const [modulePath, origin, exePath, ...options] = process.argv.slice(2);
const sessionID = options.find(value => !value.startsWith('--'));
const consumers = options.includes('--consumers');
const { chromium } = require(modulePath);
const base = new URL(origin);
assert.equal(base.protocol, 'http:');
assert.equal(base.hostname, '127.0.0.1');
assert.ok(base.port && !base.username && !base.password && !base.search && !base.hash);
const exe = path.resolve(exePath);
const quote = value => String(value).replaceAll("'", "''");
const output = path.resolve(__dirname, '../artifacts/sqlite-inbox-deployed', new Date().toISOString().replaceAll(/[:.]/g, '-'));
fs.mkdirSync(output, { recursive: true });
const parent = path.join(process.env.LOCALAPPDATA, 'AInbox', 'grants');
fs.mkdirSync(parent, { recursive: true });
const directory = fs.mkdtempSync(path.join(parent, 'sqlite-inbox-'));
const file = path.join(directory, 'open.html');
let browser;
const result = { status: 'failed', origin: base.origin, executable: exe, sessionID, output, checks: [], chrome: true, headless: false, viewport: null, maximized: true };
(async () => {
  try {
    execFileSync('pwsh', ['-NoProfile', '-Command', `$ErrorActionPreference='Stop'; $p=@(Get-NetTCPConnection -LocalAddress 127.0.0.1 -LocalPort ${Number(base.port)} -State Listen); if($p.Count -ne 1){throw 'Listener mismatch'}; $s=Get-CimInstance Win32_Process -Filter ('ProcessId='+$p[0].OwningProcess); if($s.ExecutablePath -ne '${quote(exe)}'){throw 'Executable mismatch'}; $o=Invoke-CimMethod -InputObject $s -MethodName GetOwnerSid; if($o.ReturnValue -ne 0 -or $o.Sid -ne [Security.Principal.WindowsIdentity]::GetCurrent().User.Value){throw 'Owner mismatch'}; $sid=[Security.Principal.WindowsIdentity]::GetCurrent().User; $acl=New-Object Security.AccessControl.DirectorySecurity; $acl.SetAccessRuleProtection($true,$false); $acl.SetOwner($sid); $acl.AddAccessRule((New-Object Security.AccessControl.FileSystemAccessRule($sid,'FullControl','ContainerInherit,ObjectInherit','None','Allow'))); Set-Acl -LiteralPath '${quote(directory)}' -AclObject $acl`], { stdio: 'pipe', timeout: 20000 });
    execFileSync(exe, ['admin', 'prepare', base.origin, file], { stdio: 'pipe', timeout: 10000 });
    browser = await chromium.launch({ channel: 'chrome', headless: false, args: ['--start-maximized'] });
    const context = await browser.newContext({ viewport: null });
    const external = [], writes = [], errors = [];
    await context.route('**/*', route => {
      const request = route.request();
      const url = new URL(request.url());
      if (url.protocol === 'file:' && request.url() === pathToFileURL(file).href) return route.continue();
      if (url.origin !== base.origin) { external.push(url.origin); return route.abort(); }
      if (!['GET', 'HEAD'].includes(request.method()) && !['/admin/unlock', '/admin/lock'].includes(url.pathname)) { writes.push(url.pathname); return route.abort(); }
      return route.continue();
    });
    const page = await context.newPage();
    page.setDefaultTimeout(20000);
    page.on('pageerror', () => errors.push('pageerror'));
    await page.goto(`${base.origin}/#inbox`);
    await page.getByRole('heading', { name: 'Личные данные защищены' }).waitFor();
    assert.equal((await page.request.get(`${base.origin}/admin/inbox`)).status(), 401);
    result.checks.push('anonymous personal Inbox denied');
    await page.goto(pathToFileURL(file).href);
    await page.waitForURL(`${base.origin}/#inbox`);
    fs.unlinkSync(file);
    await page.getByRole('button', { name: 'Обновить', exact: true }).waitFor();
    assert.equal(await page.getByRole('heading', { name: 'Личные данные защищены' }).count(), 0);
    const response = await page.request.get(`${base.origin}/admin/inbox?limit=20`);
    assert.equal(response.status(), 200);
    assert.equal(response.headers()['cache-control'], 'no-store');
    const data = await response.json();
    result.entryCount = data.items.length;
    result.checks.push('Windows owner grant unlocks deployed SQLite personal Inbox');
    if (sessionID) {
      const expected = data.items.filter(item => item.sessionId === sessionID);
      assert.equal(expected.length, 1, 'Expected exactly one active notification for the test session');
      const item = expected[0];
      const card = page.locator('article.entry').filter({ hasText: item.title });
      await card.waitFor();
      await card.locator('summary').click();
      assert.equal(await card.locator('.message').textContent(), item.message);
      await card.getByText(sessionID, { exact: true }).waitFor();
      result.notification = { id: item.id, sessionId: item.sessionId, source: item.source, title: item.title, status: item.status, message: item.message };
      result.checks.push('exact native test session and full final text visible in deployed UI');
    } else if (data.items.length === 0) {
      await page.getByRole('heading', { name: 'Сохранённых обращений пока нет' }).waitFor();
      result.checks.push('empty deployed Inbox is available without Telegram');
    }
    assert.equal(await page.getByRole('alert').count(), 0);
    assert.equal(await page.evaluate(() => localStorage.length + sessionStorage.length), 0);
    assert.equal(await page.evaluate(() => document.documentElement.scrollWidth > innerWidth + 1), false);
    await page.screenshot({ path: path.join(output, 'inbox.png'), fullPage: true });
    if (consumers) {
      const nav = page.getByRole('navigation', { name: 'Основная навигация' });
      const shell = await page.locator('.layout').elementHandle();
      await nav.getByRole('link', { name: /^(Потребители API|Интеграции|Источники)$/ }).click();
      await page.getByRole('heading', { name: /^(Потребители API|Интеграции|Источники)$/ }).waitFor();
      await page.locator('#access-editor fieldset:not([disabled])').waitFor();
      assert.equal(await page.locator('#new-consumer-key').count(), 0);
      const response = await page.request.get(`${base.origin}/admin/consumers`);
      assert.equal(response.status(), 200);
      assert.equal(response.headers()['cache-control'], 'no-store');
      const clients = await response.json();
      assert.ok(Array.isArray(clients));
      assert.equal(await page.locator('[data-client-id]').count(), clients.length);
      assert.equal(await page.locator('main').count(), 1);
      assert.equal(await page.getByRole('button', { name: 'Заблокировать доступ', exact: true }).count(), 1);
      await nav.getByRole('link', { name: /^(Подключения|Каналы|Каналы связи)$/ }).click();
      await page.getByRole('heading', { name: /^(Подключения|Каналы|Каналы связи)$/ }).waitFor();
      await nav.getByRole('link', { name: 'Входящие', exact: true }).click();
      await page.getByRole('heading', { name: 'Входящие', exact: true }).waitFor();
      await nav.getByRole('link', { name: /^(Потребители API|Интеграции|Источники)$/ }).click();
      await page.locator('#access-editor fieldset:not([disabled])').waitFor();
      assert.equal(await shell.evaluate(element => element === document.querySelector('.layout')), true);
      assert.equal(await page.getByRole('heading', { name: 'Личные данные защищены' }).count(), 0);
      await page.goto(`${base.origin}/?view=consumers`);
      await page.locator('#access-editor fieldset:not([disabled])').waitFor();
      assert.equal(new URL(page.url()).hash, '#consumers');
      assert.equal(new URL(page.url()).searchParams.has('view'), false);
      assert.equal(await page.locator('#new-consumer-key').count(), 0);
      assert.equal(await nav.count(), 1);
      assert.equal(await page.evaluate(() => localStorage.length + sessionStorage.length), 0);
      result.consumerCount = clients.length;
      await page.screenshot({ path: path.join(output, 'consumers.png'), fullPage: false });
      result.checks.push('deployed consumer list and Inbox/Connections share shell/menu/owner grant; legacy URL stays in shared UI; no key/business writes');
    }
    await page.getByRole('button', { name: 'Заблокировать доступ', exact: true }).click();
    await page.getByRole('heading', { name: 'Личные данные защищены' }).waitFor();
    assert.equal((await page.request.get(`${base.origin}/admin/inbox`)).status(), 401);
    assert.equal(await page.locator('#new-consumer-key,[data-client-id]').count(), 0);
    assert.deepEqual(external, []); assert.deepEqual(writes, []); assert.deepEqual(errors, []);
    result.checks.push('explicit lock denies owner reads; no business writes, external requests or browser storage');
    result.status = 'passed';
  } finally {
    if (browser) await browser.close();
    if (fs.existsSync(file)) fs.unlinkSync(file);
    fs.rmdirSync(directory);
  }
})().catch(error => {
  result.failure = String(error.message).replace(/ainbox_[a-f0-9]{64}/g, '[REDACTED]');
  process.exitCode = 1;
}).finally(() => {
  fs.writeFileSync(path.join(output, 'receipt.json'), JSON.stringify(result, null, 2));
  console.log(`${result.status}: ${path.join(output, 'receipt.json')}`);
});
