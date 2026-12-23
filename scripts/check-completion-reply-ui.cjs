// Read-only UI exercise. It never submits a prompt to a working session.
const { chromium } = require(process.env.AINBOX_PLAYWRIGHT_MODULE || 'C:/Users/denis.aktuganov/AppData/Local/Temp/opencode/repair-chain-browser-a91d/node_modules/playwright');
const fs = require('node:fs');
const path = require('node:path');
(async () => {
  const browser = await chromium.launch({ channel: 'chrome', headless: false, args: ['--start-maximized'] });
  const context = await browser.newContext({ viewport: null });
  const page = await context.newPage();
  let blockedSubmissions = 0;
  await page.route('**/api/inbox/notifications/*/reply', async route => {
    if (route.request().method() === 'POST') { blockedSubmissions++; await route.abort(); }
    else await route.continue();
  });
  try {
    const response = await context.request.get('http://127.0.0.1:5207/api/inbox/entries');
    if (!response.ok()) throw new Error(`Inbox feed returned HTTP ${response.status()}`);
    const feed = await response.json();
    if (feed.sourceErrors?.length) throw new Error('Inbox feed contains source errors');
    const completions = feed.items.filter(item => item.sessionCompletion);
    if (!completions.some(item => item.sessionCompletion.replyStatus === 'Available')) throw new Error('No live addressed completion available for read-only UI exercise');
    await page.goto('http://127.0.0.1:5207/inbox', { waitUntil: 'domcontentloaded' });
    await page.getByRole('button', { name: 'Все', exact: true }).click();
    const cards = page.locator('app-inbox-card').filter({ has: page.locator('time.completion-time') })
      .filter({ has: page.getByRole('button', { name: /^(Ответить|Скрыть ответ)$/ }) });
    await cards.first().waitFor({ state: 'visible', timeout: 60000 });
    const count = await cards.count();
    const card = cards.first();
    await card.getByRole('button', { name: 'Ответить', exact: true }).click();
    const text = card.locator('form.session-reply-form textarea');
    await text.waitFor({ state: 'visible' });
    await text.fill('Проверка формы — не отправлять');
    const canSubmit = await card.getByRole('button', { name: 'Отправить в сессию', exact: true }).isEnabled();
    if (!canSubmit) throw new Error('The reply form did not become ready');
    if (blockedSubmissions) throw new Error('Unexpected submit attempt was blocked');
    const output = path.resolve(__dirname, '../artifacts/ui-completion-reply');
    fs.mkdirSync(output, { recursive: true });
    await page.screenshot({ path: path.join(output, 'reply-form.png'), fullPage: true });
    const typography = await text.evaluate(element => ({ fontSize: getComputedStyle(element).fontSize, pageOverflow: document.documentElement.scrollWidth > window.innerWidth }));
    if (Number.parseFloat(typography.fontSize) < 16 || typography.pageOverflow) throw new Error('Reply form typography or page width check failed');
    const result = { feedCompletions: completions.length, sourceErrors: feed.sourceErrors?.length ?? 0, replyButtons: count, formOpened: true, submitEnabled: canSubmit, actualSubmissions: 0, ...typography };
    fs.writeFileSync(path.join(output, 'result.json'), JSON.stringify(result, null, 2));
    await text.fill('');
    console.log(JSON.stringify(result));
    if (process.argv.includes('--keep-open')) await new Promise(resolve => page.once('close', resolve));
  } finally { await browser.close(); }
})().catch(error => { console.error(error.message); process.exitCode = 1; });
