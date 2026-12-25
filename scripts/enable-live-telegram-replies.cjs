// Explicit owner-approved activation through the installed UI. Never extracts credentials.
// No Cargo/build/lifecycle: do not hold the workspace build lock while awaiting owner input.
// node scripts/enable-live-telegram-replies.cjs <playwright-module> <new-output-dir> --owner-approved
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const origin = 'http://127.0.0.1:5220';

function normalized(grants) {
  assert.ok(Array.isArray(grants));
  const result = grants.map(grant => {
    assert.ok(Object.keys(grant).every(key => ['inbox', 'canMarkRead', 'canCreateTask', 'canAnswerQuestions'].includes(key)));
    assert.ok(typeof grant.inbox === 'string' && grant.inbox.length > 0);
    assert.equal(typeof grant.canMarkRead, 'boolean');
    for (const key of ['canCreateTask', 'canAnswerQuestions']) assert.ok(grant[key] === undefined || typeof grant[key] === 'boolean');
    return { inbox: grant.inbox, canMarkRead: grant.canMarkRead,
      canCreateTask: grant.canCreateTask === true, canAnswerQuestions: grant.canAnswerQuestions === true };
  }).sort((a, b) => a.inbox.localeCompare(b.inbox));
  assert.equal(new Set(result.map(grant => grant.inbox)).size, result.length);
  return result;
}
function grantChange(grants, targets, field) {
  assert.ok(['canCreateTask', 'canAnswerQuestions'].includes(field));
  const before = normalized(grants);
  assert.ok([...targets].every(inbox => before.some(grant => grant.inbox === inbox)));
  return before.map(grant => targets.has(grant.inbox) ? { ...grant, [field]: true } : grant);
}
function validateWrite(requestPath, body, expected) {
  assert.equal(requestPath, expected.path);
  if (expected.grants) {
    assert.deepEqual(Object.keys(body), ['grants']);
    assert.deepEqual(normalized(body.grants), expected.grants);
  } else assert.deepEqual(body, { enabled: expected.enabled });
}
function selfTest() {
  const before = [{ inbox: 'one', canMarkRead: true }, { inbox: 'history', canMarkRead: false, canCreateTask: true }];
  const targets = new Set(['one']);
  const after = grantChange(grantChange(before, targets, 'canAnswerQuestions'), targets, 'canCreateTask');
  assert.deepEqual(after.find(grant => grant.inbox === 'history'), normalized(before).find(grant => grant.inbox === 'history'));
  assert.equal(after.find(grant => grant.inbox === 'one').canMarkRead, true);
  assert.throws(() => grantChange(before, new Set(['new-read']), 'canCreateTask'));
  const expected = { path: '/admin/consumers/1/grants', grants: after };
  validateWrite(expected.path, { grants: after }, expected);
  assert.throws(() => validateWrite('/admin/consumers/2/grants', { grants: after }, expected));
  assert.throws(() => validateWrite(expected.path, { grants: [...after, { inbox: 'new-read', canMarkRead: false }] }, expected));
  assert.throws(() => validateWrite(expected.path, { grants: after.map(grant => ({ ...grant, canMarkRead: false })) }, expected));
  assert.throws(() => normalized([{ inbox: 'one', canMarkRead: false, canAdmin: true }]));
  console.log('PASS: activation guard preserves read/history rights and refuses expanded scope. No browser or network calls.');
}

async function main() {
  if (process.argv[2] === '--self-test') return selfTest();
  assert.equal(process.argv[4], '--owner-approved', 'Explicit owner approval is required');
  const { chromium } = require(process.argv[2]);
  const output = path.resolve(process.argv[3]);
  assert.ok(output.startsWith(path.resolve(__dirname, '../artifacts/live-replies-activation') + path.sep));
  fs.mkdirSync(output, { recursive: false });
  const record = { status: 'awaiting-owner-login', stage: 'opening-browser', ownerLoginAccepted: false, origin, visibleChrome: true, viewport: null,
    readGrantsAdded: false, processesRestarted: false, agentTestMessages: 0,
    agentModelCalls: 0, credentialsSavedOrPrinted: false, writes: [], blocked: [] };
  const save = () => fs.writeFileSync(path.join(output, 'receipt.json'), JSON.stringify(record, null, 2));
  save();
  const browser = await chromium.launch({ channel: 'chrome', headless: false, args: ['--start-maximized'] });
  let allowed = [], channel, inboxes, consumers, loginAccepted = false, responseFailed = false;
  const versions = { channel: 0, inboxes: 0, consumers: 0 };
  const observeChannel = value => {
    const setup = value.status?.setup;
    return { connection: value.connection, consumerId: setup?.consumerId ?? null,
      registration: setup?.registration ?? null, botConfigured: !!setup?.bot,
      recipientConfirmed: !!setup?.recipient, deliveryEnabled: setup?.delivery?.enabled === true,
      repliesEnabled: setup?.delivery?.repliesEnabled === true,
      workerActive: value.status?.worker?.active === true };
  };
  try {
    const context = await browser.newContext({ viewport: null });
    await context.route('**/*', route => {
      const request = route.request(), url = new URL(request.url()), method = request.method();
      if (url.origin === origin && !url.pathname.startsWith('/admin/inbox') && ['GET', 'HEAD'].includes(method)) return route.continue();
      if (url.origin === origin && url.pathname === '/admin/auth/login' && method === 'POST') return route.continue();
      try {
        assert.ok(url.origin === origin && method === 'PUT' && allowed.length > 0);
        validateWrite(url.pathname, request.postDataJSON(), allowed[0]);
        const next = allowed.shift();
        record.writes.push({ path: next.path, ...(next.grants ? { grants: next.grants } : { enabled: next.enabled }), outcome: 'started' });
        save(); // Persist the attempt before forwarding; never automatically repeat it.
        return route.continue();
      } catch {
        record.blocked.push({ method, pathname: url.pathname }); save(); return route.abort();
      }
    });
    const page = await context.newPage();
    page.on('response', async response => {
      try {
        const url = new URL(response.url());
        if (url.origin !== origin) return;
        const method = response.request().method();
        if (method === 'POST' && url.pathname === '/admin/auth/login') {
          loginAccepted ||= response.status() === 200;
          record.ownerLoginAccepted = loginAccepted; save(); return; // Do not read the auth response.
        }
        if (method === 'PUT') {
          const item = record.writes.find(write => write.path === url.pathname && write.outcome === 'started');
          if (item) { item.outcome = response.ok() ? 'http-accepted' : 'http-refused'; item.httpStatus = response.status(); save(); }
          return;
        }
        if (!response.ok() || method !== 'GET') return;
        if (url.pathname === '/admin/channels/telegram') { channel = observeChannel(await response.json()); versions.channel++; }
        else if (url.pathname === '/admin/consumer-inboxes') { inboxes = (await response.json()).map(item => item.inbox).sort(); versions.inboxes++; }
        else if (url.pathname === '/admin/consumers') {
          consumers = (await response.json()).map(item => ({ id: item.id, revoked: item.revokedAtMillis !== null, grants: normalized(item.grants) })); versions.consumers++;
        }
      } catch { responseFailed = true; }
    });
    const until = async (test, timeout = 30_000) => {
      const deadline = Date.now() + timeout;
      while (!test()) { assert.ok(Date.now() < deadline, 'Expected UI state not confirmed'); await page.waitForTimeout(100); }
      assert.equal(responseFailed, false);
    };
    await page.goto(`${origin}/#channels`);
    await page.getByRole('heading', { name: 'Войти', exact: true }).waitFor();
    record.stage = 'awaiting-owner-login'; save();
    console.log('Chrome ready: sign in on the website. Approved activation will then run; no test send or model call.');
    await page.getByRole('navigation').waitFor({ timeout: 900_000 });
    record.stage = 'reading-channel-and-grants'; save();
    await page.getByRole('navigation').getByRole('link', { name: 'Каналы связи', exact: true }).click();
    const configure = page.getByRole('button', { name: 'Настроить Telegram', exact: true });
    if (await configure.count()) await configure.click();
    await page.getByRole('heading', { name: 'Подключение Telegram', exact: true }).waitFor();
    const panel = page.locator('#telegram-panel');
    const refresh = async () => {
      const before = { ...versions };
      await panel.getByRole('button', { name: 'Обновить статус', exact: true }).click();
      await until(() => Object.keys(before).every(key => versions[key] > before[key]));
    };
    await until(() => loginAccepted && channel && inboxes && consumers);
    await refresh();
    const consumerId = channel.consumerId;
    const currentConsumer = () => consumers.find(item => item.id === consumerId && !item.revoked);
    assert.ok(channel.connection === 'available' && channel.registration === 'registered' && channel.botConfigured && channel.recipientConfirmed && channel.deliveryEnabled);
    const before = normalized(currentConsumer().grants), sourceSnapshot = [...inboxes];
    const targets = new Set(before.filter(grant => inboxes.includes(grant.inbox)).map(grant => grant.inbox));
    assert.ok(targets.size > 0, 'No current read grants: activation must not create them');
    record.status = 'activating'; record.consumerId = consumerId; record.targetInboxes = [...targets];
    record.stage = 'setting-question-grants';
    record.before = { channel, grants: before }; save();
    const questionGrants = grantChange(before, targets, 'canAnswerQuestions');
    const finalGrants = grantChange(questionGrants, targets, 'canCreateTask');
    const grantsPath = `/admin/consumers/${consumerId}/grants`;
    if (channel.repliesEnabled) {
      assert.deepEqual(before, finalGrants, 'Already-active polling has unexpected permissions; do not silently cycle it');
    } else {
      if (JSON.stringify(before) !== JSON.stringify(questionGrants)) {
        const beforeVersion = versions.consumers;
        allowed = [{ path: grantsPath, grants: questionGrants }];
        await panel.getByRole('checkbox', { name: 'Разрешаю отвечать на вопросы текущих источников с доступом чтения.', exact: true }).check();
        await panel.getByRole('button', { name: 'Разрешить ответы на вопросы', exact: true }).click();
        await until(() => allowed.length === 0 && versions.consumers > beforeVersion);
        assert.deepEqual(normalized(currentConsumer().grants), questionGrants);
      }
      await refresh();
      record.stage = 'enabling-reply-polling'; save();
      assert.equal(channel.consumerId, consumerId); assert.equal(channel.repliesEnabled, false);
      assert.deepEqual(inboxes, sourceSnapshot); assert.deepEqual(normalized(currentConsumer().grants), questionGrants);
      allowed = [{ path: '/admin/channels/telegram/replies', enabled: false },
        { path: grantsPath, grants: finalGrants }, { path: '/admin/channels/telegram/replies', enabled: true }];
      await panel.getByRole('checkbox', { name: /Разрешаю ответы на итоги текущих источников/ }).check();
      await panel.getByRole('button', { name: 'Включить ответы на итоги', exact: true }).click();
      await until(() => allowed.length === 0 && channel.repliesEnabled === true);
      await refresh();
    }
    assert.equal(channel.consumerId, consumerId); assert.equal(channel.repliesEnabled, true);
    assert.deepEqual(inboxes, sourceSnapshot); assert.deepEqual(normalized(currentConsumer().grants), finalGrants);
    assert.ok(record.writes.every(write => write.outcome === 'http-accepted'));
    assert.ok(record.blocked.every(item => ['GET', 'HEAD'].includes(item.method)));
    record.status = 'enabled-without-live-test'; record.after = { channel, grants: finalGrants };
    record.stage = 'settings-confirmed';
    record.liveTelegramReplyTested = false; record.nativeModelE2eTested = false;
    save(); console.log(JSON.stringify({ status: record.status, consumerId, targetInboxCount: targets.size, repliesEnabled: true, liveTested: false, evidence: output }));
  } catch (error) {
    record.failureKind = ['TimeoutError', 'AssertionError', 'Error'].includes(error?.name) ? error.name : 'unexpected-error';
    record.status = record.writes.length ? 'partial-or-unconfirmed-no-retry' : 'not-applied'; save();
    console.error('Activation not fully confirmed. Inspect sanitized receipt; no mutation will be repeated automatically.');
    process.exitCode = 1;
  } finally { await browser.close(); }
}
main().catch(() => { console.error('Activation could not start; private diagnostics redacted.'); process.exitCode = 1; });
