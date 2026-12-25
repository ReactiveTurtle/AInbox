// Owner types credentials in visible Chrome. Observe only selected GET responses.
// No token/password extraction, profile reuse, storage dump or grant/polling writes.
// Usage (under invoke-verify): node scripts/check-live-reply-access.cjs <playwright-module> <new-output-dir>
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { chromium } = require(process.argv[2]);
const controls = process.argv.includes('--completion-controls');
if (!process.env.BOY_SCOUT_VERIFY_SESSION && !(controls && process.argv.includes('--owner-approved'))) throw new Error('Use invoke-verify.ps1 or approved read-only completion UI check');
const origin = 'http://127.0.0.1:5220';
const output = path.resolve(process.argv[3]);
assert.ok(output.startsWith(path.resolve(__dirname, '../artifacts/live-replies-plan') + path.sep));
fs.mkdirSync(output, { recursive: false });
(async () => {
  const browser = await chromium.launch({ channel: 'chrome', headless: false, args: ['--start-maximized'] });
  const blocked = [];
  let loginAccepted = false, channel, inboxes, consumers;
  try {
    const context = await browser.newContext({ viewport: null });
    await context.route('**/*', route => {
      const request = route.request(), url = new URL(request.url());
      const allowed = url.origin === origin && (controls || !url.pathname.startsWith('/admin/inbox')) && (['GET', 'HEAD'].includes(request.method()) ||
        (request.method() === 'POST' && url.pathname === '/admin/auth/login'));
      if (!allowed) {
        blocked.push({ method: request.method(), pathname: url.pathname });
        return route.abort();
      }
      return route.continue();
    });
    const page = await context.newPage();
    let responseFailure = false;
    page.on('response', async response => {
      try {
        const url = new URL(response.url());
        if (url.origin !== origin) return;
        const method = response.request().method();
        if (url.pathname === '/admin/auth/login' && method === 'POST') {
          loginAccepted ||= response.status() === 200;
          return; // Never read or save the auth response.
        }
        if (!response.ok() || method !== 'GET') return;
        if (url.pathname === '/admin/channels/telegram') {
          const value = await response.json(), setup = value.status?.setup;
          channel = {
            connection: value.connection, consumerId: setup?.consumerId ?? null,
            registration: setup?.registration ?? null, botConfigured: !!setup?.bot,
            recipientConfirmed: !!setup?.recipient,
            deliveryEnabled: setup?.delivery?.enabled === true,
            repliesEnabled: setup?.delivery?.repliesEnabled === true,
            workerActive: value.status?.worker?.active === true,
          };
        } else if (url.pathname === '/admin/consumer-inboxes') {
          inboxes = (await response.json()).map(item => ({ inbox: item.inbox }));
        } else if (url.pathname === '/admin/consumers') {
          consumers = (await response.json()).map(item => ({
            id: item.id, revoked: item.revokedAtMillis !== null,
            grants: item.grants.map(grant => ({ inbox: grant.inbox,
              canMarkRead: grant.canMarkRead === true,
              canCreateTask: grant.canCreateTask === true,
              canAnswerQuestions: grant.canAnswerQuestions === true,
            })),
          }));
        }
      } catch { responseFailure = true; }
    });
    await page.goto(`${origin}/#channels`);
    await page.getByRole('heading', { name: 'Войти', exact: true }).waitFor();
    console.log('Chrome ready: sign in on the website. Only your login and GET requests are allowed.');
    await page.getByRole('navigation').waitFor({ timeout: 600_000 });
    await page.getByRole('navigation').getByRole('link', { name: 'Каналы связи', exact: true }).click();
    const configure = page.getByRole('button', { name: 'Настроить Telegram', exact: true });
    if (await configure.count()) await configure.click();
    await page.getByRole('heading', { name: 'Подключение Telegram', exact: true }).waitFor();
    const panel = page.locator('#telegram-panel');
    await panel.waitFor();
    await panel.getByRole('button', { name: 'Обновить статус', exact: true }).click();
    const deadline = Date.now() + 30_000;
    while ((!channel || !inboxes || !consumers) && Date.now() < deadline) await page.waitForTimeout(100);
    assert.ok(loginAccepted && channel && inboxes && consumers && !responseFailure);
    const consumer = consumers.find(item => item.id === channel.consumerId && !item.revoked);
    assert.ok(consumer, 'Current Telegram Consumer was not confirmed');
    const current = new Set(inboxes.map(item => item.inbox));
    const currentReadGrants = consumer.grants.filter(grant => current.has(grant.inbox));
    const result = {
      status: 'passed-read-only', origin, visibleChrome: true, viewport: null,
      ownerEnteredCredentialsOnWebsite: true, credentialsSavedOrPrinted: false,
      channel, currentInboxes: inboxes, currentReadGrants,
      otherExistingGrantsCount: consumer.grants.length - currentReadGrants.length,
      currentInboxesWithoutRead: inboxes.filter(item => !consumer.grants.some(grant => grant.inbox === item.inbox)),
      blockedRequests: blocked, grantsChanged: false, pollingChanged: false,
      explicitBotCalls: 0, modelCalls: 0,
    };
    if (controls) {
      const navigation = page.getByRole('navigation');
      await navigation.getByRole('link', {name:'Источники',exact:true}).click();
      const policies = page.locator('details.source-policies');
      if (!await policies.evaluate(element=>element.open)) await policies.locator('summary').click();
      const policiesReady=()=>page.waitForFunction(()=>{const button=document.querySelector('details.source-policies .list-heading button');return button&&!button.disabled;});
      await policiesReady();
      assert.equal(await policies.getByRole('checkbox',{name:'Уведомлять о завершении по умолчанию',exact:true}).count(),0);
      await navigation.getByRole('link',{name:'Входящие',exact:true}).click();
      await page.getByRole('heading',{name:'Входящие',exact:true}).waitFor();
      await navigation.getByRole('link',{name:'Источники',exact:true}).click();
      if (!await policies.evaluate(element=>element.open)) await policies.locator('summary').click();
      await policiesReady();
      assert.equal(await policies.getByRole('checkbox',{name:'Уведомлять о завершении по умолчанию',exact:true}).count(),0);
      await policies.scrollIntoViewIfNeeded();
      await page.screenshot({path:path.join(output,'installed-sources.png')});
      assert.ok(channel.deliveryEnabled && channel.repliesEnabled && channel.recipientConfirmed);
      assert.ok(blocked.every(request=>['GET','HEAD'].includes(request.method)));
      result.completionControlAbsentAfterMenuReturn=true;
      result.ownerAuthAndCommonShellPreserved=true;
    }
    fs.writeFileSync(path.join(output, 'receipt.json'), JSON.stringify(result, null, 2));
    console.log(JSON.stringify(controls ? {status:result.status,channel,completionControlAbsentAfterMenuReturn:true,
      readGrants:currentReadGrants.length,taskGrants:currentReadGrants.filter(g=>g.canCreateTask).length,
      questionGrants:currentReadGrants.filter(g=>g.canAnswerQuestions).length,evidence:output} : result));
  } finally { await browser.close(); }
})().catch(() => {
  fs.writeFileSync(path.join(output, 'failure.json'), JSON.stringify({ status: 'failed', privateDiagnosticsRedacted: true }));
  console.error('Owner read-only inspection did not complete; private diagnostics redacted.');
  process.exitCode = 1;
});
