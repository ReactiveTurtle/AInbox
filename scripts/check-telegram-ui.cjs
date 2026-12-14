// Isolated fixture host only: invoked by tests/telegram_postgres.rs, never a production bot.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { pathToFileURL } = require('node:url');
const { execFileSync } = require('node:child_process');
const { chromium } = require(process.argv[2]);
const TOKEN = '123456:ainbox_fixture_token_not_a_real_bot';

(async () => {
  const base = new URL(process.argv[3]);
  const fixture = new URL(process.argv[4]);
  for (const url of [base, fixture]) assert.equal(url.hostname, '127.0.0.1');
  const output = path.resolve('artifacts/telegram-settings/browser');
  fs.mkdirSync(output, { recursive: true });
  const control = async body => {
    const r = await fetch(new URL('/__fixture', fixture), { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) });
    assert.equal(r.status, 200);
    return r.json();
  };
  const browser = await chromium.launch({ channel: 'chrome', headless: false, args: ['--start-maximized'] });
  let directory;
  try {
    const context = await browser.newContext({ viewport: null });
    const external = [];
    await context.route('**/*', route => {
      const request = route.request();
      const url = new URL(request.url());
      if (url.protocol !== 'file:' && url.origin !== base.origin) { external.push(url.origin); return route.abort(); }
      return route.continue();
    });
    const page = await context.newPage();
    const errors = [];
    page.on('pageerror', error => errors.push(error.message));
    page.on('console', message => { if (message.type() === 'error' && /content security policy|violates.*directive/i.test(message.text())) errors.push('CSP violation'); });
    await page.goto(new URL('/#telegram', base).href);
    const settings = page.locator('app-telegram-settings');
    await page.getByRole('heading', { name: 'Личные данные защищены', exact: true }).waitFor();
    assert.equal((await page.request.get(new URL('/admin/telegram', base).href)).status(), 401);

    // Same protected-directory + CLI + local-file POST flow as open-settings.ps1.
    const parent = path.join(process.env.LOCALAPPDATA, 'AInbox', 'grants');
    fs.mkdirSync(parent, { recursive: true });
    directory = fs.mkdtempSync(path.join(parent, 'ui-check-'));
    execFileSync('powershell.exe', ['-NoProfile', '-Command', `$ErrorActionPreference='Stop'; $p='${directory.replaceAll("'", "''")}'; $sid=[Security.Principal.WindowsIdentity]::GetCurrent().User; $acl=New-Object Security.AccessControl.DirectorySecurity; $acl.SetAccessRuleProtection($true,$false); $acl.SetOwner($sid); $acl.AddAccessRule((New-Object Security.AccessControl.FileSystemAccessRule($sid,'FullControl','ContainerInherit,ObjectInherit','None','Allow'))); Set-Acl -LiteralPath $p -AclObject $acl`], { stdio: 'pipe' });
    const file = path.join(directory, 'open.html');
    execFileSync(path.resolve('target/debug/ainbox.exe'), ['admin', 'prepare', base.origin, file], { stdio: 'pipe' });
    const grant = fs.readFileSync(file, 'utf8').match(/name=grant value="([^"]+)"/)[1];
    await page.goto(pathToFileURL(file).href);
    await page.waitForURL(new URL('/#telegram', base).href);
    fs.unlinkSync(file);
    await settings.getByLabel('Токен бота из BotFather', { exact: true }).waitFor();
    assert.equal(page.url(), new URL('/#telegram', base).href);
    const replay = await page.request.post(new URL('/admin/unlock', base).href, { headers: { Origin: 'null' }, form: { grant }, maxRedirects: 0 });
    assert.equal(replay.status(), 401);
    const cookie = (await context.cookies()).find(c => c.name === 'ainbox_admin');
    assert.ok(cookie.httpOnly);
    assert.equal(cookie.sameSite, 'Strict');
    assert.equal(cookie.path, '/admin');
    const api = (method, endpoint, data) => page.request.fetch(new URL(`/admin/telegram${endpoint}`, base).href, { method, data, headers: { Origin: base.origin, 'X-AInbox-Admin': '1' } });
    const save = async token => {
      await settings.locator('input[type=password]').fill(token);
      await settings.getByRole('button', { name: 'Проверить и сохранить токен', exact: true }).click();
    };
    await save('123456:invalid_fixture_token');
    await settings.getByRole('alert').filter({ hasText: 'Telegram отклонил токен бота.' }).waitFor();
    assert.equal(await settings.locator('input[type=password]').inputValue(), '');
    await save(TOKEN);
    await settings.getByText('Бот проверен, токен сохранён', { exact: false }).waitFor();
    assert.equal(await settings.locator('input[type=password]').inputValue(), '');
    assert.ok(!(await page.content()).includes(TOKEN));
    let view = await (await api('GET', '')).json();
    assert.ok(!JSON.stringify(view).includes(TOKEN));
    assert.equal(view.recipient, null);
    assert.equal(view.deliveryEnabled, false);
    assert.equal((await api('POST', '/test', { revision: view.revision })).status(), 400);
    const ownership = settings.getByRole('checkbox');
    const begin = settings.getByRole('button', { name: 'Получить код привязки', exact: true });
    assert.ok(await begin.isDisabled());
    await ownership.check();
    await control({ webhook: true });
    await begin.click();
    await settings.getByRole('alert').filter({ hasText: 'У бота настроен webhook.' }).waitFor();
    await control({ webhook: false });
    await begin.click();
    const commandElement = settings.getByTestId('pairing-command');
    await commandElement.waitFor();
    const command = (await commandElement.innerText()).trim();
    assert.match(command, /^\/start [a-f0-9]{32}$/);
    const poll = settings.getByRole('button', { name: 'Проверить код в Telegram', exact: true });
    await control({ conflict: true });
    await poll.click();
    await settings.getByRole('alert').filter({ hasText: 'Конфликт polling' }).waitFor();
    await control({ conflict: false, command: '/start wrong', userId: 13, chatId: 13, name: 'Wrong' });
    await control({ command, userId: 13, chatId: -99, chatType: 'group', name: 'Wrong group' });
    await control({ command, userId: 13, chatId: 13, name: 'Old proof', date: 1 });
    await poll.click();
    await settings.getByText('Код пока не получен.', { exact: false }).waitFor();
    assert.equal(await settings.getByRole('button', { name: 'Подтвердить этого получателя', exact: true }).count(), 0);
    await control({ command, userId: 42, chatId: 42, name: 'Confirmed Owner' });
    await poll.click();
    const confirm = settings.getByRole('button', { name: 'Подтвердить этого получателя', exact: true });
    await confirm.waitFor();
    view = await (await api('GET', '')).json();
    assert.equal(view.pairing.candidate.userId, 42);
    assert.equal(view.recipient, null);
    assert.ok(!JSON.stringify(view).includes(command.slice(7)));
    assert.equal((await api('POST', '/pairing/confirm', { revision: view.revision, pairingId: view.pairing.id, userId: 13, chatId: 13 })).status(), 400);
    const proof = { revision: view.revision, pairingId: view.pairing.id, userId: 42, chatId: 42 };
    await confirm.click();
    await settings.getByText('Получатель подтверждён.', { exact: false }).waitFor();
    assert.equal((await api('POST', '/pairing/confirm', proof)).status(), 200);
    await page.reload();
    await settings.getByText('Подтверждён: Confirmed Owner', { exact: false }).waitFor();
    await page.screenshot({ path: path.join(output, 'confirmed.png'), fullPage: true });
    await control({ fail: true });
    await settings.getByRole('button', { name: 'Отправить тестовое сообщение', exact: true }).click();
    await settings.getByRole('alert').filter({ hasText: 'Telegram недоступен' }).waitFor();
    assert.ok(!(await settings.innerText()).includes('sensitive upstream error'));
    await control({ fail: false });
    await settings.getByRole('button', { name: 'Отправить тестовое сообщение', exact: true }).click();
    await settings.getByText('Telegram принял тестовое сообщение', { exact: false }).waitFor();
    const evidence = await control({});
    assert.equal(evidence.sent.at(-1), 42);
    assert.equal(evidence.calls.filter(m => ['deleteWebhook', 'setWebhook'].includes(m)).length, 0);
    assert.equal((await api('POST', '/disconnect', { revision: 'stale' })).status(), 409);
    page.once('dialog', dialog => dialog.accept());
    await settings.getByRole('button', { name: 'Удалить подключение', exact: true }).click();
    await settings.getByText('Бот ещё не подключён.', { exact: true }).waitFor();
    await settings.getByRole('button', { name: 'Заблокировать настройки', exact: true }).click();
    await page.getByRole('heading', { name: 'Личные данные защищены', exact: true }).waitFor();
    assert.equal((await api('GET', '')).status(), 401);
    assert.equal((await page.request.get(new URL('/v1/inbox', base).href)).status(), 401);
    assert.equal(await page.evaluate(() => localStorage.length), 0);
    assert.deepEqual(external, []);
    assert.deepEqual(errors, []);
    const result = { result: 'PASS', browser: 'Google Chrome', headless: false, viewport: null,
      localOsGrant: true, singleUse: true, tokenNeverReturned: true, webhookBlocked: true,
      pollingConsentAndConflict: true, invalidGroupAndStaleProofRejected: true,
      candidateNotYetRecipient: true, explicitConfirmation: true, duplicateConfirmation: true,
      confirmedChatId: 42, reloadPreserved: true, apiFailureAndRecovery: true,
      disconnectAndLock: true, realTelegramCalls: 0, openCodeCalls: 0, checkedAt: new Date().toISOString() };
    fs.writeFileSync(path.join(output, 'result.json'), JSON.stringify(result, null, 2));
    console.log(JSON.stringify(result));
  } finally {
    if (directory) {
      const file = path.join(directory, 'open.html');
      if (fs.existsSync(file)) fs.unlinkSync(file);
      fs.rmdirSync(directory);
    }
    await browser.close();
  }
})().catch(error => { console.error(error); process.exitCode = 1; });
