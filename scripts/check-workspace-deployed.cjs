// Usage: node scripts/check-workspace-deployed.cjs <installed-playwright-module> [origin]
// Actual owner-grant/read-only workspace check. No messenger/native replies or business writes.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { pathToFileURL } = require('node:url');
const { execFileSync } = require('node:child_process');
const { chromium } = require(process.argv[2]);

(async () => {
  const base = new URL(process.argv[3] || 'http://127.0.0.1:5218');
  assert.equal(base.hostname, '127.0.0.1');
  const output = path.resolve('artifacts/workspace-ui/deployed');
  fs.mkdirSync(output, { recursive: true });
  const parent = path.join(process.env.LOCALAPPDATA, 'AInbox', 'grants');
  fs.mkdirSync(parent, { recursive: true });
  const directory = fs.mkdtempSync(path.join(parent, 'workspace-check-'));
  const file = path.join(directory, 'open.html');
  let browser;
  try {
    execFileSync('powershell.exe', ['-NoProfile', '-Command', `$ErrorActionPreference='Stop'; $p='${directory.replaceAll("'", "''")}'; $sid=[Security.Principal.WindowsIdentity]::GetCurrent().User; $acl=New-Object Security.AccessControl.DirectorySecurity; $acl.SetAccessRuleProtection($true,$false); $acl.SetOwner($sid); $acl.AddAccessRule((New-Object Security.AccessControl.FileSystemAccessRule($sid,'FullControl','ContainerInherit,ObjectInherit','None','Allow'))); Set-Acl -LiteralPath $p -AclObject $acl`], { stdio: 'pipe' });
    // Verify process ownership/path through the same checks as the normal helper.
    execFileSync('powershell.exe', ['-NoProfile', '-Command', `$ErrorActionPreference='Stop'; $p=@(Get-NetTCPConnection -LocalAddress 127.0.0.1 -LocalPort ${base.port} -State Listen); if($p.Count -ne 1){throw 'Listener mismatch'}; $s=Get-CimInstance Win32_Process -Filter ('ProcessId='+$p[0].OwningProcess); if($s.ExecutablePath -ne '${path.resolve('target/debug/ainbox.exe').replaceAll("'", "''")}'){throw 'Executable mismatch'}; $o=Invoke-CimMethod -InputObject $s -MethodName GetOwnerSid; if($o.ReturnValue -ne 0 -or $o.Sid -ne [Security.Principal.WindowsIdentity]::GetCurrent().User.Value){throw 'Owner mismatch'}`], { stdio: 'pipe' });
    execFileSync(path.resolve('target/debug/ainbox.exe'), ['admin', 'prepare', base.origin, file], { stdio: 'pipe' });
    browser = await chromium.launch({ channel: 'chrome', headless: false, args: ['--start-maximized'] });
    const context = await browser.newContext({ viewport: null });
    const writes = [];
    const external = [];
    await context.route('**/*', route => {
      const request = route.request();
      const url = new URL(request.url());
      if (url.protocol !== 'file:' && url.origin !== base.origin) { external.push(url.origin); return route.abort(); }
      if (!['GET', 'HEAD'].includes(request.method()) && !['/admin/unlock', '/admin/lock'].includes(url.pathname)) { writes.push(url.pathname); return route.abort(); }
      return route.continue();
    });
    const page = await context.newPage();
    const errors = [];
    page.on('pageerror', e => errors.push(e.message));
    await page.goto(base.href);
    await page.getByRole('heading', { name: 'Личные данные защищены' }).waitFor();
    assert.equal((await page.request.get(new URL('/admin/inbox', base).href)).status(), 401);
    await page.getByRole('link', { name: /^(Подключения|Каналы связи)$/, exact: true }).click();
    for (const channel of ['Telegram', 'VK']) {
      await page.getByRole('button', { name: `Настроить ${channel}`, exact: true }).click();
      await page.getByRole('status').filter({ hasText: `Для настройки ${channel}` }).waitFor();
      assert.equal(await page.locator('.access-card details').evaluate(e => e.open), true);
      assert.equal(await page.locator('app-telegram-settings, app-vk-settings').count(), 0);
    }
    await page.goto(pathToFileURL(file).href);
    await page.waitForURL(new URL('/#telegram', base).href);
    fs.unlinkSync(file);
    await page.getByRole('heading', { name: 'Настройки Telegram', exact: true }).waitFor();
    await page.getByRole('link', { name: 'Входящие', exact: true }).click();
    await page.getByRole('heading', { name: 'Входящие', exact: true }).waitFor();
    await page.getByRole('button', { name: 'Обновить', exact: true }).waitFor();
    const response = await page.request.get(new URL('/admin/inbox?limit=10', base).href);
    assert.equal(response.status(), 200);
    assert.equal(response.headers()['cache-control'], 'no-store');
    const data = await response.json();
    assert.ok(Array.isArray(data.items));
    assert.ok(data.items.every(e => typeof e.message === 'string' && /^(n|q):[1-9][0-9]*$/.test(e.id)));
    const history = await page.request.get(new URL('/admin/inbox?limit=1&history=true', base).href);
    assert.equal(history.status(), 200);
    const historyData = await history.json();
    assert.ok(Array.isArray(historyData.items));
    if (data.nextBefore) {
      assert.equal((await page.request.get(new URL(`/admin/inbox?before=${encodeURIComponent(data.nextBefore)}&limit=10`, base).href)).status(), 200);
    }
    assert.equal(await page.locator('article.entry').count(), data.items.length);
    assert.equal(await page.locator('article.entry button').count(), 0);
    assert.equal(await page.evaluate(() => document.documentElement.scrollWidth > innerWidth + 1), false);
    const vkResponse = await page.request.get(new URL('/admin/vk', base).href);
    assert.equal(vkResponse.status(), 200);
    assert.equal(vkResponse.headers()['cache-control'], 'no-store');
    const vk = await vkResponse.json();
    assert.deepEqual(Object.keys(vk).sort(), ['group', 'pairing', 'recipient', 'revision']);
    await page.getByRole('link', { name: /^(Подключения|Каналы связи)$/, exact: true }).click();
    await page.getByRole('button', { name: 'Настроить VK', exact: true }).click();
    await page.getByRole('heading', { name: 'Настройки VK', exact: true }).waitFor();
    const vkPanel = page.locator('app-vk-settings');
    assert.equal(await vkPanel.locator('input[type=password]').inputValue(), '');
    assert.equal(await page.evaluate(() => document.documentElement.scrollWidth > innerWidth + 1), false);
    await page.getByRole('button', { name: 'Скрыть настройки VK', exact: true }).click();
    await vkPanel.waitFor({ state: 'detached' });
    const locked = page.waitForResponse(r => new URL(r.url()).pathname === '/admin/lock' && r.status() === 204);
    await page.getByRole('button', { name: 'Заблокировать доступ', exact: true }).click();
    await locked;
    await page.getByRole('heading', { name: 'Личные данные защищены' }).waitFor();
    assert.equal(await page.locator('article.entry').count(), 0);
    const denied = await page.request.get(new URL('/admin/inbox', base).href);
    assert.equal(denied.status(), 401);
    await page.getByRole('link', { name: /^(Подключения|Каналы связи)$/, exact: true }).click();
    await page.getByText('Автодоставка и ответы VK ещё не включены.', { exact: false }).waitFor();
    await page.screenshot({ path: path.join(output, 'public-connections.png'), fullPage: true });
    assert.deepEqual(writes, []);
    assert.deepEqual(external, []);
    assert.deepEqual(errors, []);
    const result = { result: 'PASS', origin: base.origin, browser: 'Google Chrome', visible: true, viewport: null, actualPostgresRead: true, entryCount: data.items.length, kinds: [...new Set(data.items.map(e => e.kind))], historyRead: true, historyKinds: [...new Set(historyData.items.map(e => e.kind))], cursorRead: !!data.nextBefore, vkSettingsRead: true, vkConfigured: !!vk.group, vkUiReadOnly: true, lockedSettingsHelp: true, ownerGrant: true, lockClearedData: true, noBusinessWrites: true, realMessengerCalls: 0, checkedAt: new Date().toISOString() };
    fs.writeFileSync(path.join(output, 'result.json'), JSON.stringify(result, null, 2));
    console.log(JSON.stringify(result));
  } finally {
    if (browser) await browser.close();
    if (fs.existsSync(file)) fs.unlinkSync(file);
    fs.rmdirSync(directory);
  }
})().catch(e => { console.error(e); process.exitCode = 1; });
