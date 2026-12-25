// Visible Chrome, real disposable Rust/core/control/SQLite, fake Bot only.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { spawn } = require('node:child_process');
const readline = require('node:readline');
const { chromium } = require(process.argv[2]);

(async () => {
  if (!process.env.BOY_SCOUT_VERIFY_SESSION) throw new Error('Use invoke-verify.ps1');
  const root = path.resolve(__dirname, '..');
  const assets = path.resolve(process.argv[3]);
  const output = path.resolve(process.argv[4]);
  const exe = path.resolve(process.env.AINBOX_TELEGRAM_BROWSER_TEST_EXE ?? 'missing');
  assert.ok(exe.startsWith(path.join(root, 'artifacts', 'choices-target', 'debug', 'deps') + path.sep));
  assert.ok(assets.startsWith(path.join(root, 'web', 'dist') + path.sep));
  fs.mkdirSync(output, { recursive: true });
  const env = Object.fromEntries(Object.entries(process.env).filter(([name]) => !name.startsWith('AINBOX_')));
  env.AINBOX_TELEGRAM_BROWSER_FIXTURE = 'own-loopback-fixture';
  env.AINBOX_TELEGRAM_BROWSER_ASSETS = assets;
  const child = spawn(exe, ['--exact', 'browser::browser_bridge_worker', '--ignored', '--nocapture', '--test-threads=1'], { cwd: root, env, windowsHide: true, stdio: ['pipe', 'pipe', 'pipe'] });
  child.stdin.on('error', () => {});
  let transcript = '';
  child.stdout.on('data', data => { transcript += data; });
  child.stderr.on('data', data => { transcript += data; });
  const exited = new Promise((resolve, reject) => { child.once('error', reject); child.once('exit', (code, signal) => resolve({ code, signal })); });
  let browser, page, context, fixtureOwnerToken;
  const result = { status: 'failed', realTelegramCalls: 0, workingInstallationTouched: false, credentialStoreWrites: 0, nativeFixture: true, actions: [] };
  const writes = [], errors = [], external = [];
  try {
    const origin = await new Promise((resolve, reject) => {
      const timer = setTimeout(() => reject(new Error('Native UI fixture readiness timeout')), 30000);
      const lines = readline.createInterface({ input: child.stdout });
      lines.on('line', line => {
        const index = line.indexOf('AINBOX_UI_READY ');
        if (index >= 0) { clearTimeout(timer); lines.close(); resolve(JSON.parse(line.slice(index + 16)).origin); }
      });
      child.once('exit', () => { clearTimeout(timer); reject(new Error('Native UI fixture exited before readiness')); });
    });
    assert.match(origin, /^http:\/\/127\.0\.0\.1:\d+$/);
    const fixture = async (name, body) => {
      const response = await fetch(`${origin}/fixture/${name}`, body === undefined ? {} : { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(body) });
      assert.ok(response.ok, `Fixture ${name} returned ${response.status}`);
      return response.status === 204 ? null : response.json();
    };
    const until = async (predicate, label, timeout = 15000) => {
      const deadline = Date.now() + timeout;
      while (Date.now() < deadline) { if (await predicate()) return; await new Promise(resolve => setTimeout(resolve, 75)); }
      throw new Error(`Timeout: ${label}`);
    };
    browser = await chromium.launch({ channel: 'chrome', headless: false, args: ['--start-maximized'] });
    context = await browser.newContext({ viewport: null });
    await context.tracing.start({ screenshots: true, snapshots: true, sources: true });
    await context.route('**/*', route => {
      if (new URL(route.request().url()).origin !== origin) { external.push(route.request().url()); return route.abort(); }
      return route.continue();
    });
    const attach = current => {
      current.on('pageerror', error => errors.push(error.message));
      current.on('request', request => {
        const url = new URL(request.url());
        if (url.pathname.startsWith('/admin/') && request.method() !== 'GET') {
          let body = {}; try { body = request.postDataJSON() ?? {}; } catch {}
          assert.equal(request.headers()['x-ainbox-admin'], '1');
             writes.push({ path: url.pathname, method: request.method(), fields: Object.keys(body), requestId: body.requestId,
               ...(url.pathname === '/admin/completion-policy' ? { enabled: body.enabled, expectedRevision: body.expectedRevision } : {}),
              ...(body.grants ? { grants: body.grants } : {}) });
        }
        assert.ok(!url.pathname.startsWith('/control/'), 'Browser must never access the control API');
      });
    };
    const login = async first => {
      console.log(first ? 'UI step: first owner registration' : 'UI step: owner login after page close');
      await page.goto(origin);
      await page.getByRole('heading', { name: first ? 'Создать аккаунт' : 'Войти', exact: true }).waitFor();
      assert.equal(await page.getByRole('navigation').count(), 0);
      await page.locator('input[name="username"]').fill('owner');
      console.log('UI step: username filled');
      await page.locator('input[name="password"]').fill('browser-test-password');
      if (first) await page.locator('input[name="confirmation"]').fill('browser-test-password');
      const admission = page.waitForResponse(response => new URL(response.url()).pathname === `/admin/auth/${first ? 'register' : 'login'}` && response.request().method() === 'POST');
      await page.getByRole('button', { name: first ? 'Создать аккаунт' : 'Войти', exact: true }).click();
      // Only this disposable fixture's own login receipt; never a working browser session.
      fixtureOwnerToken = (await (await admission).json()).sessionToken;
      assert.equal(typeof fixtureOwnerToken, 'string');
      await page.getByRole('heading', { name: 'Входящие', exact: true }).waitFor();
    };
    const channels = async () => {
      await page.getByRole('navigation').getByRole('link', { name: 'Каналы связи', exact: true }).click();
      await page.getByRole('heading', { name: 'Каналы связи', exact: true }).waitFor();
      // The common shell retains the expanded Telegram panel when returning via its menu.
      const configure = page.getByRole('button', { name: 'Настроить Telegram', exact: true });
      if (await configure.count()) await configure.click();
      else assert.equal(await page.getByRole('button', { name: 'Скрыть настройки', exact: true }).isVisible(), true);
      await page.getByRole('heading', { name: 'Подключение Telegram', exact: true }).waitFor();
      return page.locator('#telegram-panel');
    };
    page = await context.newPage(); attach(page); await login(true);
    let panel = await channels();
    assert.equal(writes.filter(write => write.path.startsWith('/admin/channels/')).length, 0);
    assert.equal((await fixture('receipts')).polls, 0);
    await panel.getByLabel('Токен бота из BotFather').fill('7:ONLY_A_FIXTURE_SECRET');
    await panel.getByRole('button', { name: 'Подключить бота', exact: true }).click();
    await panel.getByRole('heading', { name: 'Подтвердите личный чат в боте', exact: true }).waitFor();
    assert.equal(await panel.locator('#telegram-bot-token').count(), 0);
    assert.equal(writes.filter(write => write.path.endsWith('/register') && write.path.includes('/channels/')).length, 1);
    assert.equal(writes.filter(write => write.path.endsWith('/grants')).length, 0);
    const storage = await page.evaluate(() => JSON.stringify([Object.entries(localStorage), Object.entries(sessionStorage)]));
    assert.ok(!storage.includes('ONLY_A_FIXTURE_SECRET') && !storage.includes('ainbox_control_'));
    await panel.getByRole('checkbox', { name: /Другие polling-потребители остановлены/ }).check();
    await panel.getByRole('button', { name: 'Получить код подтверждения', exact: true }).click();
    await panel.getByTestId('pairing-command').waitFor();
    const command = (await panel.getByTestId('pairing-command').innerText()).trim();
    assert.match(command, /^\/start [0-9a-f]{64}$/);
    assert.equal((await fixture('receipts')).polls, 0);
    await fixture('telegram-proof', { command: '/start wrong' });
    await panel.getByRole('button', { name: 'Я отправил команду — проверить', exact: true }).click();
    await until(async () => await panel.getByRole('button', { name: 'Я отправил команду — проверить', exact: true }).isEnabled(), 'wrong proof completed');
    assert.equal(await panel.getByRole('button', { name: 'Подтвердить этого получателя', exact: true }).count(), 0);
    await fixture('telegram-proof', { command });
    await panel.getByRole('button', { name: 'Я отправил команду — проверить', exact: true }).click();
    await panel.getByRole('button', { name: 'Подтвердить этого получателя', exact: true }).click();
    await panel.getByRole('heading', { name: 'Получатель подтверждён', exact: true }).waitFor();
    const grant = panel.getByRole('checkbox', { name: 'Разрешаю Telegram читать обращения текущих источников, включая историю.', exact: true });
    assert.equal(await grant.isChecked(), false);
    assert.equal(await panel.getByRole('checkbox', { name: 'Fixture source', exact: true }).count(), 0);
    assert.equal(await panel.getByText('Сессии выбираются в OpenCode', { exact: true }).count(), 1);
    assert.equal(await panel.getByText('Тест проверяет связь с ботом, но не включает обычные уведомления.', { exact: false }).count(), 1);
    const enable = panel.getByRole('button', { name: 'Разрешить доступ и включить', exact: true });
    assert.equal(await enable.isEnabled(), false);
    await panel.getByRole('button', { name: 'Обновить статус', exact: true }).click();
    await until(async () => await grant.isEnabled(), 'read-only refresh');
    assert.equal(writes.filter(write => write.path.endsWith('/grants')).length, 0);
    assert.equal(await grant.isChecked(), false);
    await panel.getByRole('heading', { name: '3. Доставка уведомлений', exact: true }).scrollIntoViewIfNeeded();
    await page.screenshot({ path: path.join(output, 'telegram-consent.png') });
    await grant.check(); await enable.click();
    await until(async () => await panel.getByRole('button', { name: 'Приостановить доставку', exact: true }).isEnabled(), 'delivery enabled');
    assert.equal(writes.filter(write => write.path.endsWith('/grants')).length, 1);
    assert.ok(writes.find(write => write.path.endsWith('/grants')).grants.every(grant => grant.canMarkRead === false));
    assert.equal(await grant.count(), 0);
    result.actions.push('token/private proof/single explicit current-source consent/enable through common menu; no per-inbox checkboxes');
    for (const section of ['Источники', 'Входящие']) {
      await page.getByRole('navigation').getByRole('link', { name: section, exact: true }).click();
      await page.getByRole('heading', { name: section, exact: true }).waitFor();
      assert.equal(await page.getByRole('navigation').count(), 1);
    }
    await page.close();
    await fixture('notification', { id: 'ui-a', message: 'A: итог отдельной сессии' });
    await fixture('notification', { id: 'ui-b', message: 'B: другой итог без смешивания адресов' });
    await until(async () => (await fixture('receipts')).messages.length === 2, 'delivery continues with browser page closed');
    const messages = (await fixture('receipts')).messages;
    assert.ok(messages.some(message => message.chat_id === 42 && message.text.includes('ses_ui-a') && message.text.includes('A: итог')));
    assert.ok(messages.some(message => message.chat_id === 42 && message.text.includes('ses_ui-b') && message.text.includes('B: другой итог')));
    await fixture('obsolete', { id: 'ui-a' });
    await until(async () => (await fixture('receipts')).deleted === 1, 'confirmed obsolete cleanup');
    result.actions.push('two addressed notifications and obsolete cleanup while page closed');
    page = await context.newPage(); attach(page); await login(false); panel = await channels();
    await panel.getByText('✓ Доступ к текущим источникам разрешён.', { exact: true }).waitFor();
    assert.equal(await panel.getByRole('checkbox', { name: 'Разрешаю Telegram читать обращения текущих источников, включая историю.', exact: true }).count(), 0);
    const ownerHeaders = { authorization: `Bearer ${fixtureOwnerToken}`, origin, 'X-AInbox-Admin': '1' };
    const channelResponse = await context.request.get(`${origin}/admin/channels/telegram`, { headers: ownerHeaders });
    assert.equal(channelResponse.status(), 200);
    const channel = await channelResponse.json();
    assert.equal(channel.connection, 'available');
    const consumerId = channel.status.setup.consumerId;
    const consumerResponse = await context.request.get(`${origin}/admin/consumers`, { headers: ownerHeaders });
    assert.equal(consumerResponse.status(), 200);
    const consumers = await consumerResponse.json();
    const originalGrants = consumers.find(consumer => consumer.id === consumerId).grants;
    assert.equal(originalGrants.length, 1);
    const preserve = await context.request.put(`${origin}/admin/consumers/${consumerId}/grants`, {
      headers: ownerHeaders, data: { grants: originalGrants.map(grant => ({ ...grant, canMarkRead: true })) },
    });
    assert.equal(preserve.status(), 204);
    const addSource = async suffix => {
      const response = await context.request.post(`${origin}/v1/producers`, {
        data: { name: 'OpenCode', apiBaseUrl: `${origin}/fixture/source-${suffix}/` },
      });
      assert.equal(response.status(), 201);
    };
    await addSource('two');
    await panel.getByRole('button', { name: 'Обновить статус', exact: true }).click();
    const currentConsent = panel.getByRole('checkbox', { name: 'Разрешаю Telegram читать обращения текущих источников, включая историю.', exact: true });
    await currentConsent.waitFor();
    assert.equal(await currentConsent.isChecked(), false);
    assert.equal(writes.filter(write => write.path.endsWith('/grants')).length, 1);
    await currentConsent.check();
    await addSource('three');
    await panel.getByRole('button', { name: 'Обновить статус', exact: true }).click();
    await until(async () => await currentConsent.isEnabled() && !await currentConsent.isChecked(), 'new source snapshot and its consent reset rendered');
    assert.equal(await currentConsent.isChecked(), false, 'A newly discovered registration must reset the old consent');
    assert.equal(await panel.getByRole('button', { name: 'Разрешить доступ и включить', exact: true }).isEnabled(), false);
    assert.equal(writes.filter(write => write.path.endsWith('/grants')).length, 1);
    await currentConsent.check();
    await panel.getByRole('button', { name: 'Разрешить доступ и включить', exact: true }).click();
    await panel.getByText('✓ Доступ к текущим источникам разрешён.', { exact: true }).waitFor();
    const extended = writes.filter(write => write.path.endsWith('/grants')).at(-1).grants;
    assert.equal(extended.length, 3);
    assert.equal(extended.find(grant => grant.inbox === originalGrants[0].inbox).canMarkRead, true);
    assert.ok(extended.filter(grant => grant.inbox !== originalGrants[0].inbox).every(grant => grant.canMarkRead === false));
    result.actions.push('new registrations require fresh consent; refresh never grants; existing rights retained, additions read-only');
    await panel.getByRole('button', { name: 'Приостановить доставку', exact: true }).click();
    await until(async () => !(await panel.getByRole('button', { name: 'Приостановить доставку', exact: true }).isEnabled()), 'delivery paused');
    const grantWrites = writes.filter(write => write.path.endsWith('/grants')).length;
    await panel.getByRole('button', { name: 'Включить доставку', exact: true }).click();
    await until(async () => await panel.getByRole('button', { name: 'Приостановить доставку', exact: true }).isEnabled(), 'resume existing access');
    assert.equal(writes.filter(write => write.path.endsWith('/grants')).length, grantWrites);
    await panel.getByRole('button', { name: 'Приостановить доставку', exact: true }).click();
    await until(async () => !(await panel.getByRole('button', { name: 'Приостановить доставку', exact: true }).isEnabled()), 'delivery paused again');
    await new Promise(resolve => setTimeout(resolve, 1250));
    await panel.getByRole('button', { name: 'Отправить тестовое сообщение', exact: true }).click();
    await panel.getByRole('status').filter({ hasText: 'Telegram принял тестовое сообщение' }).waitFor();
    await fixture('unknown', { enabled: true }); await new Promise(resolve => setTimeout(resolve, 1250));
    await panel.getByRole('button', { name: 'Отправить тестовое сообщение', exact: true }).click();
    await panel.getByRole('button', { name: 'Повторить запрос того же теста', exact: true }).waitFor();
    const beforeRepeat = (await fixture('receipts')).messages.length;
    await panel.getByRole('button', { name: 'Повторить запрос того же теста', exact: true }).click();
    await until(async () => await panel.getByRole('button', { name: 'Повторить запрос того же теста', exact: true }).isEnabled(), 'saved unknown outcome returned');
    assert.equal((await fixture('receipts')).messages.length, beforeRepeat);
    const testRequests = writes.filter(write => write.path.endsWith('/test'));
    assert.equal(testRequests.at(-1).requestId, testRequests.at(-2).requestId);
    await fixture('unknown', { enabled: false }); await new Promise(resolve => setTimeout(resolve, 1250));
    await panel.getByRole('checkbox', { name: /Я проверил чат и явно разрешаю новый тест/ }).check();
    await panel.getByRole('button', { name: 'Отправить новый тест — возможен дубль', exact: true }).click();
    await panel.getByRole('status').filter({ hasText: 'Telegram принял тестовое сообщение' }).waitFor();
    assert.equal((await fixture('receipts')).messages.length, beforeRepeat + 1);
    result.actions.push('pause/fixed test/unknown stable requestId/explicit new-test consent');
    await panel.getByRole('button', { name: 'Включить доставку', exact: true }).click();
    await until(async () => await panel.getByRole('button', { name: 'Приостановить доставку', exact: true }).isEnabled(), 'delivery ready for replies');
    const replyConsent = panel.getByRole('checkbox', { name: /Разрешаю ответы на итоги текущих источников/ });
    const enableReplies = panel.getByRole('button', { name: 'Включить ответы на итоги', exact: true });
    assert.equal(await replyConsent.isChecked(), false);
    assert.equal(await enableReplies.isEnabled(), false);
    const pollsBeforeReplies = (await fixture('receipts')).polls;
    await panel.getByRole('button', { name: 'Обновить статус', exact: true }).click();
    await until(async () => await replyConsent.isEnabled(), 'read-only reply refresh');
    assert.equal((await fixture('receipts')).polls, pollsBeforeReplies);
    await replyConsent.check(); await enableReplies.click();
    await panel.getByText('✓ Ответы на итоги включены.', { exact: false }).waitFor();
    const replyGrants = writes.filter(write => write.path.endsWith('/grants')).at(-1).grants;
     assert.equal(replyGrants.length, 3); assert.ok(replyGrants.every(grant => grant.canCreateTask === true));
     assert.ok(replyGrants.every(grant => !grant.canAnswerQuestions), 'Old completion consent must not grant question rights');
    assert.equal(replyGrants.find(grant => grant.inbox === originalGrants[0].inbox).canMarkRead, true);
     await until(async () => (await fixture('receipts')).polls > pollsBeforeReplies, 'single coordinator polls only after explicit reply consent');
     const questionConsent = panel.getByRole('checkbox', { name: 'Разрешаю отвечать на вопросы текущих источников с доступом чтения.', exact: true });
     const enableQuestions = panel.getByRole('button', { name: 'Разрешить ответы на вопросы', exact: true });
     const disableQuestions = panel.getByRole('button', { name: 'Запретить ответы на вопросы', exact: true });
     assert.equal(await questionConsent.isChecked(), false); assert.equal(await enableQuestions.isEnabled(), false);
     const pollingWritesBeforeQuestions = writes.filter(write => write.path === '/admin/channels/telegram/replies').length;
     await questionConsent.scrollIntoViewIfNeeded();
     await page.screenshot({path:path.join(output,'telegram-questions-consent.png')});
     await questionConsent.check(); await enableQuestions.click();
     await panel.getByText('✓ Право ответа на вопросы разрешено для 3 из 3 текущих источников.', { exact: true }).waitFor();
     let questionGrants = writes.filter(write => write.path.endsWith('/grants')).at(-1).grants;
     assert.ok(questionGrants.every(grant => grant.canAnswerQuestions === true && grant.canCreateTask === true));
     assert.equal(questionGrants.find(grant => grant.inbox === originalGrants[0].inbox).canMarkRead, true);
     await page.getByRole('navigation').getByRole('link', { name: 'Входящие', exact: true }).click();
     await page.getByRole('heading', { name: 'Входящие', exact: true }).waitFor(); panel = await channels();
     await panel.getByText('✓ Право ответа на вопросы разрешено для 3 из 3 текущих источников.', { exact: true }).waitFor();
     await disableQuestions.click(); await questionConsent.waitFor();
     await until(async () => await questionConsent.isEnabled(), 'question rights explicitly revoked');
     assert.ok(writes.filter(write => write.path.endsWith('/grants')).at(-1).grants.every(grant => !grant.canAnswerQuestions && grant.canCreateTask));
     await questionConsent.check();
     const grantWritesBeforeNewQuestionSource = writes.filter(write => write.path.endsWith('/grants')).length;
     await addSource('four-question');
     await panel.getByRole('button', { name: 'Обновить статус', exact: true }).click();
     await until(async () => await questionConsent.isEnabled() && !await questionConsent.isChecked(), 'new source resets question consent');
     assert.equal(await enableQuestions.isEnabled(), false);
     assert.equal(writes.filter(write => write.path.endsWith('/grants')).length, grantWritesBeforeNewQuestionSource);
     await questionConsent.check(); await enableQuestions.click();
     await panel.getByText('✓ Право ответа на вопросы разрешено для 3 из 3 текущих источников.', { exact: true }).waitFor();
     questionGrants = writes.filter(write => write.path.endsWith('/grants')).at(-1).grants;
     assert.equal(questionGrants.length, 3, 'A new source without read grant must not inherit question rights');
     assert.ok(questionGrants.every(grant => replyGrants.some(before => before.inbox === grant.inbox)));
     assert.equal(writes.filter(write => write.path === '/admin/channels/telegram/replies').length, pollingWritesBeforeQuestions);
     result.actions.push('separate question consent/grants; old completion consent not expanded; current read grants only; source change resets consent; common menu/auth retained; task/read rights preserved without polling writes');
    await page.getByRole('navigation').getByRole('link', { name: 'Входящие', exact: true }).click();
    await page.getByRole('heading', { name: 'Входящие', exact: true }).waitFor();
    panel = await channels();
    await panel.getByText('✓ Ответы на итоги включены.', { exact: false }).waitFor();
    await panel.getByRole('button', { name: 'Отключить ответы', exact: true }).click();
    await until(async () => await panel.getByRole('button', { name: 'Включить ответы на итоги', exact: true }).isVisible(), 'replies explicitly disabled');
     assert.ok(writes.filter(write => write.path.endsWith('/grants')).at(-1).grants.every(grant => grant.canCreateTask === false));
     assert.ok(writes.filter(write => write.path.endsWith('/grants')).at(-1).grants.every(grant => grant.canAnswerQuestions === true));
     await disableQuestions.click(); await questionConsent.waitFor();
     await until(async () => await questionConsent.isEnabled(), 'question revoke while polling OFF');
     assert.ok(writes.filter(write => write.path.endsWith('/grants')).at(-1).grants.every(grant => !grant.canCreateTask && !grant.canAnswerQuestions));
    result.actions.push('explicit reply/polling consent, separate action grants, common-menu return and disable; previous mark-read right retained');
    await page.getByRole('navigation').getByRole('link', { name: 'Источники', exact: true }).click();
    const sourcePolicies = page.locator('details.source-policies');
    await sourcePolicies.locator('summary').click();
     await until(async () => await sourcePolicies.getByRole('button', {name:'Обновить настройки',exact:true}).isEnabled(), 'source policies loaded through common menu');
     assert.equal(await sourcePolicies.getByRole('checkbox', { name: 'Уведомлять о завершении по умолчанию', exact: true }).count(),0);
    await page.getByRole('navigation').getByRole('link', { name: 'Входящие', exact: true }).click();
    await page.getByRole('heading', { name: 'Входящие', exact: true }).waitFor();
    await page.getByRole('navigation').getByRole('link', { name: 'Источники', exact: true }).click();
    if (!await sourcePolicies.evaluate(element => element.open)) await sourcePolicies.locator('summary').click();
     assert.equal(await sourcePolicies.getByRole('checkbox', { name: 'Уведомлять о завершении по умолчанию', exact: true }).count(),0);
     assert.equal(writes.filter(write => write.path === '/admin/completion-policy').length, 0);
     result.actions.push('OpenCode global completion control absent from AInbox before and after common-menu return; no retired policy writes');
    panel = await channels();
    assert.equal(await page.evaluate(() => document.documentElement.scrollWidth > innerWidth + 1), false);
    await panel.getByRole('heading', { name: '3. Доставка уведомлений', exact: true }).scrollIntoViewIfNeeded();
    await page.screenshot({ path: path.join(output, 'telegram-channel.png') });
    await panel.getByRole('heading', { name: 'Подключение Telegram', exact: true }).scrollIntoViewIfNeeded();
    await page.screenshot({ path: path.join(output, 'telegram-setup.png') });
    await fixture('control-offline', {});
    await panel.getByRole('button', { name: 'Обновить статус', exact: true }).click();
    await panel.getByText('Фоновый адаптер недоступен.', { exact: false }).waitFor();
    assert.equal(await panel.getByLabel('Токен бота из BotFather').count(), 0);
    await page.getByRole('button', { name: 'Выйти', exact: true }).click();
    await page.getByRole('heading', { name: 'Войти', exact: true }).waitFor();
    assert.equal(await page.getByRole('navigation').count(), 0);
    assert.equal(await page.locator('#telegram-panel').count(), 0);
    assert.ok(!await page.locator('body').innerText().then(text => text.includes('ONLY_A_FIXTURE_SECRET') || text.includes('ainbox_control_')));
    assert.deepEqual(errors, []); assert.deepEqual(external, []);
    result.actions.push('outage is not bot reset; owner logout hides channel/private data');
    result.writes = writes; result.status = 'passed';
  } catch (error) {
    result.error = error.message;
    if (page && !page.isClosed()) await page.screenshot({ path: path.join(output, 'failure.png'), fullPage: true }).catch(() => {});
    throw error;
  } finally {
    result.pageErrors = errors; result.externalRequests = external;
    await context?.tracing.stop({ path: path.join(output, 'trace.zip') }).catch(() => {});
    await browser?.close().catch(() => {});
    child.stdin.end();
    let stopTimer;
    const done = await Promise.race([exited, new Promise(resolve => { stopTimer = setTimeout(() => resolve(null), 15000); })]);
    clearTimeout(stopTimer);
    if (!done) { child.kill(); result.nativeFixtureExit = 'forced after own graceful-stop timeout'; result.status = 'failed'; }
    else { result.nativeFixtureExit = done; if (done.code !== 0) result.status = 'failed'; }
    fs.writeFileSync(path.join(output, 'native-fixture.log'), transcript);
    fs.writeFileSync(path.join(output, 'receipt.json'), JSON.stringify(result, null, 2));
    if (result.status !== 'passed') process.exitCode = 1;
  }
})().catch(error => { console.error(error.message); process.exitCode = 1; });
