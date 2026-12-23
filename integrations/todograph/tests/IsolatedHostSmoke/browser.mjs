import assert from 'node:assert/strict';
import { writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';

const [origin, owner, playwright, executablePath, output, scenario] = process.argv.slice(2);
assert(process.env.BOY_SCOUT_VERIFY_SESSION && /^http:\/\/127\.0\.0\.1:[1-9]\d*$/.test(origin) &&
  /^[0-9a-f-]{36}$/.test(owner) && playwright && executablePath && output &&
  ['positive', 'invalid-receipt'].includes(scenario), 'Use verify.ps1 with explicit browser inputs.');
const invalidReceipt = scenario === 'invalid-receipt';
const evidence = name => join(output, (invalidReceipt ? 'invalid-receipt-' : '') + name);
const receiptTime = 1234567890123;
const { chromium } = await import(pathToFileURL(playwright));
const documentPath = `/projects/${owner}/content`;
const pluginId = 'ainbox-consumer-smoke-fixture';
const listPath = `/api/plugins/${pluginId}/projects/${owner}/fixture-inbox`;
const markPath = `${listPath}/11/read`;
const assetPath = `/api/plugins/${pluginId}/assets/ui/main.js`;
const catalogPath = `/api/plugins/projects/${owner}`;
const bootstrap = ['/api/plugins', catalogPath, '/api/projects', '/api/workshop/attention'];
const secret = /ainbox_[a-f0-9]{64}|\bBearer\s+[A-Za-z0-9_=-]+/i;
const check = (condition, message) => { if (!condition) throw new Error(message); };
const trace = { scenario, gets: 0, puts: 0, realReceiptVerified: false, blocked: [], responses: [], errors: [], legacyBootstrapBlocked: 0 };
const inspections = [];
let phase = 'launch visible Chrome', browser, context, page, arm = false, release;
const gate = new Promise(resolve => { release = resolve; });

try {
  // An isolated temporary Playwright profile. Page requests can reach only this
  // exact origin; any non-loopback background proxy traffic has no external route.
  browser = await chromium.launch({ executablePath, headless: false, timeout: 20_000,
    proxy: { server: origin, bypass: '127.0.0.1' },
    args: ['--start-maximized', '--disable-background-networking', '--disable-quic',
      '--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1'] });
  context = await browser.newContext({ viewport: null, serviceWorkers: 'block' });
  await context.routeWebSocket('**/*', socket => {
    trace.blocked.push('WebSocket');
    return socket.close();
  });
  await context.route('**/*', async route => {
    const request = route.request();
    const url = new URL(request.url());
    const headers = await request.allHeaders();
    const deny = reason => { trace.blocked.push(reason); return route.abort(); };
    if (['authorization', 'proxy-authorization', 'cookie'].some(key => key in headers) ||
        secret.test(JSON.stringify(headers)) || secret.test(request.url()) || secret.test(request.postData() ?? '')) {
      return deny('Credential on browser request');
    }
    if (url.origin !== origin) return deny('Outside fixture origin');
    const path = url.pathname;
    const method = request.method();
    if (method === 'PUT' && path === markPath && !url.search && request.postDataBuffer() === null && arm && trace.puts === 0) {
      trace.puts++;
      await gate;
      if (!invalidReceipt) return route.continue();
      // Forward the exact click request once, then replace only its browser acknowledgment.
      let actual;
      try {
        actual = await route.fetch({ maxRedirects: 0, maxRetries: 0, timeout: 12_000 });
        const body = await actual.text();
        const receipt = JSON.parse(body);
        check(actual.url() === origin + markPath && actual.status() === 200 &&
          receipt.id === 11 && receipt.readAtMillis === receiptTime &&
          !secret.test(JSON.stringify(actual.headers())) && !secret.test(body), 'Invalid original live fixture receipt');
        trace.realReceiptVerified = true;
        await route.fulfill({ status: 200, json: { ...receipt, readAtMillis: null } });
      } catch {
        return deny('Could not forward and verify the single real PUT or replace its receipt');
      } finally {
        if (actual) await actual.dispose();
      }
      return;
    }
    if (method !== 'GET' || request.postDataBuffer() !== null) return deny('Unexpected method or request body');
    if (path === '/api/inbox/entries' && !url.search) {
      // The shell's own badge read must not enter any legacy Inbox backend.
      trace.legacyBootstrapBlocked++;
      return route.abort();
    }
    const staticPath = /^\/(?:[A-Za-z0-9_-]+\.(?:html|js|css|ico|svg)|(?:fonts|routing)\/[A-Za-z0-9_./-]+)$/.test(path);
    const allowed = (!url.search && (bootstrap.includes(path) || path === documentPath || path === listPath || staticPath)) ||
      (path === assetPath && /^\?v=[0-9A-Za-z.+-]+$/.test(url.search)) ||
      (path === assetPath && !url.search) || (['/favicon.ico', '/favicon.svg'].includes(path) && url.search === '?v=4');
    if (!allowed) return deny('Unexpected same-origin read');
    if (path === listPath) trace.gets++;
    return route.continue();
  });
  page = await context.newPage();
  page.setDefaultTimeout(12_000);
  page.on('pageerror', () => trace.errors.push('Uncaught page error'));
  page.on('response', response => {
    const path = new URL(response.url()).pathname;
    // Record only fixed categories/status; never emit payloads/headers or arbitrary URLs.
    const kind = path === listPath ? 'inbox' : path === markPath ? 'receipt' : path === catalogPath ? 'project catalog' :
      path === assetPath ? 'plugin module' : path === documentPath ? 'project document' : path.startsWith('/api/') ? 'bootstrap' : 'shell asset';
    trace.responses.push({ kind, status: response.status() });
    inspections.push((async () => {
      if (new URL(response.url()).origin !== origin || response.status() !== 200 ||
          secret.test(JSON.stringify(await response.allHeaders())) || secret.test((await response.body()).toString('utf8'))) {
        return `Invalid ${kind} response or credential in browser response`;
      }
      return null;
    })().catch(() => `Could not inspect ${kind} response`));
  });
  await page.bringToFront();
  const cdp = await context.newCDPSession(page);
  try {
    const { bounds } = await cdp.send('Browser.getWindowForTarget');
    check(bounds.windowState === 'maximized', 'Chrome did not open maximized');
  } finally { await cdp.detach(); }

  phase = 'mount actual project.content slot and read fresh list';
  const screen = page.locator('app-project-content-page app-plugin-slot ainbox-smoke-inbox');
  const allowed = screen.getByRole('article').filter({ has: page.getByRole('heading', { name: 'Synthetic <b>inbox item</b>', exact: true }) });
  const denied = screen.getByRole('article').filter({ has: page.getByRole('heading', { name: 'Synthetic item without mark-read permission', exact: true }) });
  const unread = allowed.getByText('Не прочитано', { exact: true });
  const read = allowed.getByText('Прочитано', { exact: true });
  const button = screen.getByRole('button', { name: 'Отметить прочитанным', exact: true });
  const uncertainty = screen.getByText('Отметка не подтверждена', { exact: true });
  const listReply = () => page.waitForResponse(response => response.url() === origin + listPath && response.request().method() === 'GET');
  const first = listReply();
  await page.goto(origin + documentPath);
  const initial = await (await first).json();
  check(initial.items?.find(item => item.id === 11)?.readAtMillis === null, 'Initial GET did not return unread');
  await unread.waitFor();
  await denied.getByText('Не прочитано', { exact: true }).waitFor();
  await allowed.getByText('Read over <i>private HTTP</i>', { exact: true }).waitFor();
  check(await allowed.locator('b,i').count() === 0, 'Untrusted title or body rendered as markup');
  check(await screen.evaluate(node => node.context?.projectId) === owner, 'Wrong native slot context');
  check(await denied.getByRole('button').count() === 0 && await button.count() === 1 && await button.isEnabled(), 'Invalid affordance');
  check(trace.gets === 1 && trace.puts === 0, 'Expected exactly one fresh read before click');
  check(trace.responses.some(x => x.kind === 'project catalog' && x.status === 200) &&
    trace.responses.some(x => x.kind === 'plugin module' && x.status === 200), 'Expected successful actual catalog and module reads');
  await page.screenshot({ path: evidence('before.png') });

  phase = 'click once, hold bodyless PUT until pending state is verified';
  const response = page.waitForResponse(r => r.url() === origin + markPath && r.request().method() === 'PUT');
  arm = true;
  await button.click();
  await screen.getByRole('button', { name: 'Отмечаем прочитанным…', exact: true }).waitFor();
  check(await unread.isVisible() && await read.count() === 0, 'Read state changed without acknowledgement');
  release();
  phase = invalidReceipt ? 'verify invalid receipt preserves unread and blocks repeat' : 'verify receipt and visible read state';
  const acknowledgment = await response;
  const receipt = await acknowledgment.json();
  check(acknowledgment.status() === 200 && receipt.id === 11, 'Expected a parseable same-ID HTTP 200 receipt');
  if (invalidReceipt) {
    check(trace.realReceiptVerified && receipt.readAtMillis === null, 'Expected one real successful PUT with an invalid browser acknowledgment');
    await uncertainty.waitFor();
    await screen.getByText('Обновите страницу, чтобы проверить состояние сообщения.', { exact: true }).waitFor();
    await button.waitFor();
    check(await unread.isVisible() && await read.count() === 0 && await button.isDisabled(), 'Uncertain item must stay unread with the action disabled');
    check(trace.gets === 1 && trace.puts === 1 && trace.blocked.length === 0, 'Unexpected retry before reconciliation');
    await page.screenshot({ path: evidence('uncertain.png') });
  } else {
    check(receipt.readAtMillis === receiptTime, 'Unexpected mark-read receipt');
    await read.waitFor();
    check(trace.puts === 1 && await button.count() === 0, 'Expected a single mark-read and no remaining action');
    await page.screenshot({ path: evidence('after.png') });
  }

  phase = 'reload and verify credential isolation';
  const reload = listReply();
  await page.reload();
  const refreshed = await (await reload).json();
  await read.waitFor();
  check(refreshed.items?.find(item => item.id === 11)?.readAtMillis === receiptTime, 'Reload did not see the retained real receipt');
  if (invalidReceipt) {
    check(await uncertainty.count() === 0 && await button.count() === 0, 'Reload did not clear uncertainty and remove the action');
    await page.screenshot({ path: evidence('reconciled.png') });
  }
  const exposed = await page.evaluate(() => JSON.stringify([document.documentElement.outerHTML,
    document.querySelector('ainbox-smoke-inbox')?.shadowRoot?.innerHTML, { ...localStorage }, { ...sessionStorage }, document.cookie]));
  check(!secret.test(exposed) && (await context.cookies()).length === 0, 'Credential or cookie in browser state');
  check((await Promise.all(inspections)).every(value => value === null), 'Browser response did not pass isolation/status checks');
  check(trace.gets === 2 && trace.puts === 1 && trace.blocked.length === 0 && trace.errors.length === 0, 'Unexpected browser traffic or page errors');
  await writeFile(evidence('browser-result.json'), JSON.stringify({ passed: true, phase, ...trace }, null, 2));
  console.log(invalidReceipt
    ? 'PASS native project.content: one real PUT, invalid browser acknowledgment left unread and disabled, reload reconciled without retry.'
    : 'PASS native project.content: fresh unread, literal text, one explicit bodyless PUT, acknowledged read, reload, no browser credential.');
} catch (error) {
  const message = String(error?.message ?? error).split('\n')[0].replace(new RegExp(secret.source, 'ig'), '[redacted]');
  await writeFile(evidence('browser-failure.json'), JSON.stringify({ phase, message, ...trace }, null, 2));
  console.error(`Browser fixture failed at ${phase}: ${message}`);
  process.exitCode = 1;
} finally {
  release();
  if (context) await context.close();
  if (browser) await browser.close();
}
