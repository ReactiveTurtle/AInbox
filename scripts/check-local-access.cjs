// Read-only live Windows owner flow. Only local grant/unlock/lock mutate state.
// Invoke through invoke-verify.ps1. No source/consumer keys, model or messenger calls.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { pathToFileURL } = require('node:url');
const { execFileSync } = require('node:child_process');
if (!process.env.BOY_SCOUT_VERIFY_SESSION) throw new Error('Use invoke-verify.ps1');
const [modulePath, origin, executable, ...flags] = process.argv.slice(2);
const { chromium } = require(modulePath);
const base = new URL(origin);
assert.equal(base.protocol, 'http:');
assert.equal(base.hostname, '127.0.0.1');
assert.ok(base.port && origin === base.origin);
const exe = path.resolve(executable);
const quote = value => String(value).replaceAll("'", "''");
const output = path.resolve('artifacts/local-access', new Date().toISOString().replaceAll(/[:.]/g, '-'));
fs.mkdirSync(output, { recursive: true });
const grantDirectory = path.join(process.env.LOCALAPPDATA, 'AInbox/grants', `access-${require('node:crypto').randomUUID()}`);
const file = path.join(grantDirectory, 'open.html');
const result = { status: 'failed', origin, executable: exe, visibleChrome: true, viewport: null, maximized: true, checks: [], businessWrites: 0, modelCalls: 0, messengerCalls: 0 };
let browser;
(async () => {
  try {
    execFileSync('pwsh', ['-NoProfile', '-Command', `$ErrorActionPreference='Stop'
$l=@(Get-NetTCPConnection -LocalAddress 127.0.0.1 -LocalPort ${Number(base.port)} -State Listen)
if($l.Count -ne 1){throw 'Listener mismatch'}
$p=Get-CimInstance Win32_Process -Filter ('ProcessId='+$l[0].OwningProcess)
if($p.ExecutablePath -ne '${quote(exe)}'){throw 'Executable mismatch'}
$o=Invoke-CimMethod -InputObject $p -MethodName GetOwnerSid
$sid=[Security.Principal.WindowsIdentity]::GetCurrent().User
if($o.ReturnValue -ne 0 -or $o.Sid -ne $sid.Value){throw 'Owner mismatch'}
[void][IO.Directory]::CreateDirectory('${quote(grantDirectory)}')
$acl=New-Object Security.AccessControl.DirectorySecurity
$acl.SetAccessRuleProtection($true,$false)
$acl.SetOwner($sid)
$acl.AddAccessRule((New-Object Security.AccessControl.FileSystemAccessRule($sid,'FullControl','ContainerInherit,ObjectInherit','None','Allow')))
Set-Acl -LiteralPath '${quote(grantDirectory)}' -AclObject $acl
Set-Acl -LiteralPath '${quote(output)}' -AclObject $acl`], { stdio: 'pipe', timeout: 20000 });
    browser = await chromium.launch({ channel: 'chrome', headless: false, args: ['--start-maximized'] });
    const context = await browser.newContext({ viewport: null });
    const unexpected = [], errors = [], operations = [];
    await context.route('**/*', route => {
      const request = route.request(), url = new URL(request.url());
      if (request.url() === pathToFileURL(file).href) return route.continue();
      if (url.origin !== origin || (!['GET', 'HEAD'].includes(request.method()) && !['/admin/unlock', '/admin/lock'].includes(url.pathname))) {
        unexpected.push(`${request.method()} ${url.pathname}`); return route.abort();
      }
      operations.push(`${request.method()} ${url.pathname}`);
      return route.continue();
    });
    const page = await context.newPage();
    page.setDefaultTimeout(20000);
    page.on('pageerror', () => errors.push('pageerror'));
    await page.goto(`${origin}/#inbox`);
    await page.getByRole('heading', { name: 'Личные данные защищены' }).waitFor();
    assert.equal((await page.request.get(`${origin}/admin/session`)).status(), 401);
    const response = page.waitForResponse(r => r.url() === `${origin}/admin/session` && r.request().method() === 'GET');
    await page.getByRole('button', { name: 'Проверить разрешение', exact: true }).click();
    assert.equal((await response).status(), 401);
    if (flags.includes('--expect-silent')) {
      assert.equal(await page.getByRole('alert').count(), 0);
      assert.equal(await page.locator('#access-help').evaluate(e => e.open), false);
      result.checks.push('reproduced: explicit access click receives 401 but gives no feedback and leaves help closed');
    } else {
      await page.getByRole('alert').filter({ hasText: 'Сначала выдайте AInbox локальный доступ' }).waitFor();
      assert.equal(await page.locator('#access-help').evaluate(e => e.open), true);
      assert.equal(await page.getByRole('button', { name: 'Проверить разрешение', exact: true }).isEnabled(), true);
      result.checks.push('manual denied check shows explanation and opens local grant help, stays locked');
    }
    await page.screenshot({ path: path.join(output, 'denied-access.png'), fullPage: true });
    if (flags.includes('--access-ui')) {
      const expected = `powershell.exe -NoProfile -ExecutionPolicy Bypass -File '${quote(fs.realpathSync(path.resolve('scripts/open-settings.ps1')))}' -Origin '${origin}'`;
      assert.equal(await page.locator('#access-help .access-command').innerText(), expected);
      const nav = page.getByRole('navigation', { name: 'Основная навигация' });
      await nav.getByRole('link', { name: /^(Каналы|Каналы связи)$/, exact: true }).click();
      for (const channel of ['Telegram', 'VK']) {
        const button = page.getByRole('button', { name: `Настроить ${channel}`, exact: true });
        await button.scrollIntoViewIfNeeded();
        const before = await page.locator('main').evaluate(e => e.scrollTop);
        await button.click();
        const help = page.locator(channel === 'Telegram' ? '#telegram-access-help' : '#vk-access-help');
        await help.waitFor();
        assert.equal(await help.locator('.access-command').innerText(), expected);
        assert.ok(await page.locator('main').evaluate(e => e.scrollTop) >= before - 2);
        assert.equal(await page.locator('#access-heading').evaluate(e => e === document.activeElement), false);
        assert.equal(await page.locator('app-telegram-settings,app-vk-settings').count(), 0);
      }
      await page.screenshot({ path: path.join(output, 'inline-access-help.png') });
      await nav.getByRole('link', { name: 'Входящие', exact: true }).click();
      result.checks.push('working UI shows absolute helper/current origin and inline channel instructions without focus/top jump or bypass');
    }
    execFileSync(exe, ['admin', 'prepare', origin, file], { stdio: 'pipe', timeout: 10000 });
    await page.goto(pathToFileURL(file).href);
    await page.waitForURL(`${origin}/#inbox`);
    fs.unlinkSync(file);
    await page.getByRole('button', { name: 'Заблокировать доступ', exact: true }).waitFor();
    assert.equal((await page.request.get(`${origin}/admin/session`)).status(), 204);
    const inbox = await page.request.get(`${origin}/admin/inbox?limit=20`);
    assert.equal(inbox.status(), 200);
    result.inboxItems = (await inbox.json()).items.length;
    assert.equal(await page.getByRole('alert').count(), 0);
    result.checks.push('installed executable/Windows credential one-time grant unlocks real service and personal Inbox');
    if (flags.includes('--registry')) {
      const nav = page.getByRole('navigation', { name: 'Основная навигация' });
      const shell = await page.locator('.layout').elementHandle();
      await nav.getByRole('link', { name: /^(Интеграции|Источники)$/, exact: true }).click();
      await page.getByRole('heading', { name: 'Регистрации Producer', exact: true }).waitFor();
      const producers = await page.request.get(`${origin}/admin/producers`);
      const consumers = await page.request.get(`${origin}/admin/consumers`);
      assert.equal(producers.status(), 200); assert.equal(consumers.status(), 200);
      const rows = await producers.json(), clients = await consumers.json();
      assert.equal(producers.headers()['cache-control'], 'no-store');
      await page.waitForFunction(count => document.querySelectorAll('[data-producer-id]').length === count, rows.length);
      assert.equal(await page.locator('[data-client-id]').count(), clients.length);
      result.producers = rows.length; result.consumers = clients.length;
      if (flags.includes('--scroll')) {
        const measure = () => page.evaluate(() => {
          const main = document.querySelector('main'), side = document.querySelector('.sidebar');
          return { viewportHeight: innerHeight, viewportWidth: innerWidth, documentHeight: document.scrollingElement.scrollHeight, documentWidth: document.scrollingElement.scrollWidth, documentTop: document.scrollingElement.scrollTop, sidebarTop: side.getBoundingClientRect().top, sidebarHeight: side.getBoundingClientRect().height, mainTop: main.scrollTop, mainHeight: main.clientHeight, mainContentHeight: main.scrollHeight };
        });
        const before = await measure();
        assert.ok(before.documentHeight <= before.viewportHeight + 1);
        assert.ok(before.documentWidth <= before.viewportWidth + 1);
        assert.ok(before.mainContentHeight > before.mainHeight + 100, 'Working registry must be long enough to exercise scroll');
        const box = await page.locator('main').boundingBox();
        await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
        await page.mouse.wheel(0, 700);
        await page.waitForFunction(() => document.querySelector('main').scrollTop > 100);
        const after = await measure();
        assert.equal(after.documentTop, 0); assert.equal(after.sidebarTop, 0);
        assert.equal(after.sidebarHeight, before.sidebarHeight);
        result.scrollMetrics = { before, after };
        await page.locator('main').evaluate(e => e.scrollTo({ top: 0, behavior: 'instant' }));
        result.checks.push('real long registry wheel-scrolls only main, document/menu remain viewport-bounded and stationary');
      }
      for (const section of [/^(Подключения|Каналы|Каналы связи)$/, 'Входящие', /^(Интеграции|Источники)$/]) {
        await nav.getByRole('link', { name: section, exact: true }).click();
        await page.getByRole('heading', { name: section, exact: true }).waitFor();
        assert.equal(await shell.evaluate(e => e === document.querySelector('.layout')), true);
        assert.equal(await page.getByRole('heading', { name: 'Личные данные защищены' }).count(), 0);
      }
      await page.getByRole('heading', { name: 'Регистрации Producer', exact: true }).waitFor();
      assert.equal(await page.locator('#new-consumer-key').count(), 0);
      result.checks.push('deployed full Producer/Consumer registries match owner API; common menu/shell/grant retained without key changes');
      if (flags.includes('--channels')) {
        await nav.getByRole('link', { name: /^(Каналы|Каналы связи)$/, exact: true }).click();
        await page.getByRole('heading', { name: /^(Каналы|Каналы связи)$/, exact: true }).waitFor();
        assert.equal(new URL(page.url()).hash, '#channels');
        await page.getByText('Недоступен в этом экземпляре', { exact: true }).first().waitFor();
        assert.equal(await page.getByText('Недоступен в этом экземпляре', { exact: true }).count(), 2);
        assert.equal(await page.getByRole('heading', { name: 'OpenCode', exact: true }).count(), 0);
        for (const channel of ['Telegram', 'VK']) assert.equal(await page.getByRole('button', { name: `Настроить ${channel}`, exact: true }).isEnabled(), false);
        assert.equal(await page.locator('app-telegram-settings,app-vk-settings').count(), 0);
        assert.ok(!(await page.locator('main').innerText()).includes('PostgreSQL'));
        await page.screenshot({ path: path.join(output, 'core-channels.png'), fullPage: true });
        for (const alias of ['#connections', '#telegram', '#vk']) {
          await page.goto(`${origin}/${alias}`);
          await page.getByRole('heading', { name: /^(Каналы|Каналы связи)$/, exact: true }).waitFor();
          assert.equal(await page.locator('app-telegram-settings,app-vk-settings').count(), 0);
        }
        result.checks.push('real SQLite core 404 explicitly shown as unsupported channels; no legacy OpenCode card/settings/fallback; aliases retain shell');
      }
    }
    await page.getByRole('button', { name: 'Заблокировать доступ', exact: true }).click();
    await page.getByRole('heading', { name: 'Личные данные защищены' }).waitFor();
    assert.equal((await page.request.get(`${origin}/admin/session`)).status(), 401);
    assert.equal(await page.locator('[data-client-id],[data-producer-id],article.entry').count(), 0);
    assert.equal(await page.evaluate(() => localStorage.length + sessionStorage.length), 0);
    assert.deepEqual(unexpected, []); assert.deepEqual(errors, []);
    result.checks.push('explicit lock denies protected reads and clears data; no business writes/external requests/storage');
    result.operations = operations;
    result.status = 'passed';
  } finally {
    if (browser) await browser.close();
    if (fs.existsSync(file)) fs.unlinkSync(file);
    if (fs.existsSync(grantDirectory)) fs.rmdirSync(grantDirectory);
  }
})().catch(error => {
  result.failure = String(error.message).replace(/ainbox_[a-f0-9]{64}/g, '[REDACTED]');
  process.exitCode = 1;
}).finally(() => {
  fs.writeFileSync(path.join(output, 'receipt.json'), JSON.stringify(result, null, 2));
  console.log(`${result.status}: ${path.join(output, 'receipt.json')}`);
});
