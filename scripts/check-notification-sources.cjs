// Read-only active configuration, real Windows owner grants. No bot/native actions.
// node scripts/check-notification-sources.cjs <installed-playwright-module>
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { pathToFileURL } = require('node:url');
const { execFileSync } = require('node:child_process');
if (!process.env.BOY_SCOUT_VERIFY_SESSION) throw new Error('Run through invoke-verify.ps1');
const { chromium } = require(process.argv[2]);
const project = path.resolve(__dirname, '..');
const output = path.join(project, 'artifacts/notification-source-check', new Date().toISOString().replaceAll(/[:.]/g, '-'));
fs.mkdirSync(output, { recursive: true });
const quote = value => String(value).replaceAll("'", "''");
const targets = [
  { origin: 'http://127.0.0.1:5218', exe: path.join(project, 'target/debug/ainbox.exe'), kind: 'legacy' },
  { origin: 'http://127.0.0.1:5220', exe: path.join(process.env.LOCALAPPDATA, 'AInbox/app/ainbox.exe'), kind: 'sqlite' },
];
const result = { status: 'failed', targets: [], modelCalls: 0, botCalls: 0, businessWrites: 0 };
(async () => {
  for (const target of targets) {
    const parent = path.join(process.env.LOCALAPPDATA, 'AInbox/grants');
    fs.mkdirSync(parent, { recursive: true });
    const directory = fs.mkdtempSync(path.join(parent, 'source-read-'));
    const file = path.join(directory, 'open.html');
    let browser;
    try {
      const base = new URL(target.origin);
      const raw = execFileSync('pwsh', ['-NoProfile', '-Command', `$ErrorActionPreference='Stop'; $p=@(Get-NetTCPConnection -LocalAddress 127.0.0.1 -LocalPort ${Number(base.port)} -State Listen); if($p.Count -ne 1){throw 'Listener mismatch'}; $s=Get-CimInstance Win32_Process -Filter ('ProcessId='+$p[0].OwningProcess); if($s.ExecutablePath -ne '${quote(target.exe)}'){throw 'Executable mismatch'}; $o=Invoke-CimMethod -InputObject $s -MethodName GetOwnerSid; if($o.ReturnValue -ne 0 -or $o.Sid -ne [Security.Principal.WindowsIdentity]::GetCurrent().User.Value){throw 'Owner mismatch'}; $sid=[Security.Principal.WindowsIdentity]::GetCurrent().User; $acl=New-Object Security.AccessControl.DirectorySecurity; $acl.SetAccessRuleProtection($true,$false); $acl.SetOwner($sid); $acl.AddAccessRule((New-Object Security.AccessControl.FileSystemAccessRule($sid,'FullControl','ContainerInherit,ObjectInherit','None','Allow'))); Set-Acl -LiteralPath '${quote(directory)}' -AclObject $acl; $s.ProcessId`], { stdio: 'pipe', timeout: 20000, encoding: 'utf8' });
      const pid = Number(raw.trim()); assert.ok(Number.isSafeInteger(pid) && pid > 0);
      execFileSync(target.exe, ['admin', 'prepare', target.origin, file], { stdio: 'pipe', timeout: 10000 });
      browser = await chromium.launch({ channel: 'chrome', headless: false, args: ['--start-maximized'] });
      const context = await browser.newContext({ viewport: null });
      const unexpected = [], external = [];
      await context.route('**/*', route => {
        const request = route.request(), url = new URL(request.url());
        if (url.protocol === 'file:' && request.url() === pathToFileURL(file).href) return route.continue();
        if (url.origin !== target.origin) { external.push('blocked'); return route.abort(); }
        if (!['GET', 'HEAD'].includes(request.method()) && !['/admin/unlock', '/admin/lock'].includes(url.pathname)) {
          unexpected.push(`${request.method()} ${url.pathname}`); return route.abort();
        }
        return route.continue();
      });
      const page = await context.newPage(); page.setDefaultTimeout(15000);
      await page.goto(pathToFileURL(file).href);
      await page.waitForURL(url => url.origin === target.origin);
      fs.unlinkSync(file);
      const readPath = target.kind === 'legacy' ? '/admin/telegram' : '/admin/integrations';
      const response = await page.request.get(`${target.origin}${readPath}`);
      assert.equal(response.status(), 200);
      const value = await response.json();
      let config;
      if (target.kind === 'legacy') {
        config = { deliveryEnabled: value.deliveryEnabled, recipientConfigured: !!value.recipient,
          botConfigured: !!value.bot, watchAll: value.watch?.all === true,
          watchSessionCount: Array.isArray(value.watch?.sessions) ? value.watch.sessions.length : 0,
          watchConfigured: value.watch !== null && value.watch !== undefined };
      } else {
        assert.ok(Array.isArray(value));
        config = { integrationCount: value.length, childPolicyEnabledIDs: value.filter(row => row.includeChildSessions === true).map(row => row.id),
          childPolicyOffCount: value.filter(row => row.includeChildSessions === false).length };
      }
      result.targets.push({ origin: target.origin, kind: target.kind, pid, ...config });
      const locked = await page.request.post(`${target.origin}/admin/lock`, { headers: { origin: target.origin, 'X-AInbox-Admin': '1' }, data: {} });
      assert.equal(locked.status(), 204);
      assert.equal((await page.request.get(`${target.origin}${readPath}`)).status(), 401);
      assert.deepEqual(unexpected, []); assert.deepEqual(external, []);
    } finally {
      if (browser) await browser.close();
      if (fs.existsSync(file)) fs.unlinkSync(file);
      fs.rmdirSync(directory);
    }
  }
  result.status = 'passed';
})().catch(error => { result.error = String(error.message).replace(/ainbox_[a-f0-9]{64}/g, '[REDACTED]'); process.exitCode = 1; })
  .finally(() => {
    fs.writeFileSync(path.join(output, 'receipt.json'), JSON.stringify(result, null, 2));
    console.log(JSON.stringify({ ...result, receipt: path.join(output, 'receipt.json') }));
  });
