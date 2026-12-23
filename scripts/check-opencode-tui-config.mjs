// Private native OpenCode/TUI probe: does a local plugins:[] hide a global TUI part?
// No working config, credentials, AInbox, Telegram or model calls.
import assert from "node:assert/strict";
import { spawn, execFileSync } from "node:child_process";
import { randomBytes, randomUUID } from "node:crypto";
import { mkdir, mkdtemp, writeFile, readFile, unlink } from "node:fs/promises";
import { createServer } from "node:net";
import { join, resolve, normalize } from "node:path";
import { fileURLToPath } from "node:url";
import { setTimeout as delay } from "node:timers/promises";
if (!process.env.BOY_SCOUT_VERIFY_SESSION) throw new Error("Use invoke-verify.ps1");
const binary = process.argv[2];
assert.ok(binary);
const repo = fileURLToPath(new URL("../", import.meta.url));
const root = await mkdtemp(join(process.env.LOCALAPPDATA, "Temp/opencode/ainbox-tui-config-"));
const quote = value => String(value).replaceAll("'", "''");
execFileSync("pwsh", ["-NoProfile", "-Command", `$ErrorActionPreference='Stop'
$sid=[Security.Principal.WindowsIdentity]::GetCurrent().User
$acl=New-Object Security.AccessControl.DirectorySecurity
$acl.SetAccessRuleProtection($true,$false);$acl.SetOwner($sid)
$acl.AddAccessRule((New-Object Security.AccessControl.FileSystemAccessRule($sid,'FullControl','ContainerInherit,ObjectInherit','None','Allow')))
Set-Acl -LiteralPath '${quote(root)}' -AclObject $acl`], { stdio: "pipe", timeout: 20000 });
const result = { status: "failed", root, workingConfigChanged: false, credentialStoreWrites: 0,
  realCoreCalls: 0, realTelegramCalls: 0, modelCalls: 0, phases: [] };
const env = {};
for (const name of ["PATH", "SystemRoot", "WINDIR", "COMSPEC", "PATHEXT", "TEMP", "TMP", "LOCALAPPDATA", "APPDATA", "ProgramData"])
  if (process.env[name]) env[name] = process.env[name];
Object.assign(env, { HOME: join(root, "home"), USERPROFILE: join(root, "home"),
  XDG_CONFIG_HOME: join(root, "config"), XDG_DATA_HOME: join(root, "data"),
  XDG_CACHE_HOME: join(root, "cache"), XDG_STATE_HOME: join(root, "state"),
  OPENCODE_DB: join(root, "data/native.db"), OPENCODE_PASSWORD: randomBytes(32).toString("hex"),
  BOY_SCOUT_VERIFY_SESSION: process.env.BOY_SCOUT_VERIFY_SESSION });
const pkg = join(root, "package"), marker = join(root, "tui-mounts.jsonl");
let child, exited, request, deleteStatus;
const sessions = [], windows = [];
async function until(test, label) {
  const end = Date.now() + 30000;
  while (Date.now() < end) {
    if (await test()) return;
    if (child?.exitCode !== null && child?.exitCode !== undefined) throw new Error("Own host exited");
    await delay(100);
  }
  throw new Error(label);
}
function windowTool(args) {
  return execFileSync("pwsh", ["-NoProfile", "-File", join(repo, "scripts/check-watch-hover-window.ps1"), ...args],
    { stdio: "pipe", timeout: 65000 });
}
try {
  for (const directory of [env.HOME, env.XDG_CONFIG_HOME, env.XDG_DATA_HOME, env.XDG_CACHE_HOME,
    env.XDG_STATE_HOME, join(env.XDG_CONFIG_HOME, "opencode"), pkg]) await mkdir(directory, { recursive: true });
  const projects = ["without-local-list", "empty-local-list"].map(name => join(root, name));
  for (const directory of projects) await mkdir(directory);
  const command = args => execFileSync(binary, args, { cwd: projects[0], env, encoding: "utf8", timeout: 20000, windowsHide: true });
  assert.equal(command(["--version"]).trim(), "opencode v2.2.7");
  for (const name of ["home", "config", "data", "cache", "state", "db", "log"])
    assert.ok(normalize(command(["debug", "paths", name]).trim()).startsWith(normalize(root) + "\\"));
  await writeFile(join(pkg, "package.json"), JSON.stringify({ name: "ainbox-tui-config-probe", type: "module",
    exports: { ".": "./index.mjs", "./tui": "./tui.tsx" } }));
  await writeFile(join(pkg, "index.mjs"), `import {Plugin} from "@opencode/plugin";
export default Plugin.define({id:"ainbox-tui-config-probe",setup(){}});`);
  await writeFile(join(pkg, "tui.tsx"), `import {Plugin} from "@opencode/plugin/tui";
import {appendFileSync} from "node:fs";
export default Plugin.define({id:"ainbox.tui-config-probe",setup(ctx){
 appendFileSync(${JSON.stringify(marker)},JSON.stringify({event:"setup"})+"\\n");
 return ctx.ui.slot({prepend:"sidebar.content",render:props=>{
  appendFileSync(${JSON.stringify(marker)},JSON.stringify({event:"render",sessionID:props.sessionID})+"\\n");
  return <box flexDirection="column"><text>[ ] Уведомлять о завершении</text><text>AInbox isolated config probe</text></box>;
 }});
}});`);
  const base = { "$schema": "https://opencode.ai/config.json", update: "disable", snapshots: false,
    policies: [{ action: "provider.use", resource: "*", effect: "deny" }], plugins: [pkg] };
  await writeFile(join(env.XDG_CONFIG_HOME, "opencode/opencode.json"), JSON.stringify(base));
  await writeFile(join(env.XDG_CONFIG_HOME, "opencode/cli.json"), JSON.stringify({ "$schema": "https://opencode.ai/v2/cli.json", session: { sidebar: "auto" } }));
  await writeFile(join(projects[0], "opencode.json"), JSON.stringify({ "$schema": base.$schema }));
  await writeFile(join(projects[1], "opencode.json"), JSON.stringify({ "$schema": base.$schema, plugins: [] }));
  const socket = createServer(); await new Promise(ok => socket.listen(0, "127.0.0.1", ok));
  const port = socket.address().port; await new Promise(ok => socket.close(ok));
  const origin = `http://127.0.0.1:${port}`;
  const authorization = `Basic ${Buffer.from(`opencode:${env.OPENCODE_PASSWORD}`).toString("base64")}`;
  request = async (directory, endpoint, method = "GET", body, expected = 200) => {
    const response = await fetch(origin + endpoint, { method, redirect: "error", signal: AbortSignal.timeout(10000),
      headers: { authorization, "x-opencode-directory": encodeURIComponent(directory),
        ...(body === undefined ? {} : { "content-type": "application/json" }) },
      body: body === undefined ? undefined : JSON.stringify(body) });
    assert.equal(response.status, expected, `Native ${method} ${endpoint}`);
    return response.status === 204 ? undefined : response.json();
  };
  child = spawn(binary, ["serve", "--hostname", "127.0.0.1", "--port", String(port)],
    { cwd: projects[0], env, stdio: ["ignore", "pipe", "pipe"], windowsHide: true });
  child.stdout.resume(); child.stderr.resume();
  exited = new Promise((ok, fail) => { child.once("exit", ok); child.once("error", fail); });
  await until(async () => { try { return (await request(projects[0], "/api/info")).pid === child.pid; } catch { return false; } }, "Private host readiness failed");
  const spec = await request(projects[0], "/openapi.json");
  deleteStatus = Number(Object.keys(spec.paths["/api/session/{sessionID}"].delete.responses).find(code => /^2\d\d$/.test(code)));
  for (const [index, directory] of projects.entries()) {
    await until(async () => {
      const plugins = (await request(directory, "/api/plugin")).data.filter(item => item.source.type !== "builtin");
      assert.ok(plugins.every(item => item.id === "ainbox-tui-config-probe"), "Unexpected inherited plugin");
      return plugins.length === 1 && plugins[0].state.status === "active" && plugins[0].features.tui === true;
    }, "Sole fixture server/TUI metadata unavailable");
    const sessionID = (await request(directory, "/api/session", "POST", { title: `AInbox private config probe ${index}`, location: { directory } })).data.id;
    sessions.push({ directory, sessionID });
    const output = join(root, `window-${index}`); await mkdir(output);
    const title = `AInbox-config-${randomUUID()}`;
    windows.push({ title, output });
    const launch = join(output, "launch.ps1"), environmentFile = join(root, "tui-env.json");
    await writeFile(environmentFile, JSON.stringify(env));
    await writeFile(launch, `$ErrorActionPreference='Stop'
$environment=Get-Content -LiteralPath '${quote(environmentFile)}' -Raw|ConvertFrom-Json -AsHashtable
Get-ChildItem Env: | ForEach-Object {[Environment]::SetEnvironmentVariable($_.Name,$null,'Process')}
foreach($name in $environment.Keys){[Environment]::SetEnvironmentVariable($name,$environment[$name],'Process')}
Set-Location '${quote(directory)}'
& '${quote(binary)}' --server '${origin}' --session '${sessionID}' '${quote(directory)}'
exit $LASTEXITCODE
`);
    try {
      windowTool(["-LaunchScript", launch, "-Directory", directory, "-Title", title, "-Output", output, "-ReadOnly"]);
      const observation = JSON.parse(await readFile(join(output, "window-receipt.json"), "utf8"));
      assert.equal(observation.renderedControl, true);
      result.phases.push({ localPlugins: index ? [] : "absent", visibleControl: true });
    } finally { windowTool(["-Title", title, "-Output", output, "-Close"]); }
  }
  const events = (await readFile(marker, "utf8")).trim().split("\n").map(line => JSON.parse(line));
  for (const { sessionID } of sessions) assert.ok(events.some(event => event.event === "render" && event.sessionID === sessionID));
  result.hypothesis = "local plugins:[] hides global TUI";
  result.hypothesisConfirmed = false;
  result.status = "passed";
} catch (error) {
  result.error = String(error.message).replaceAll(env.OPENCODE_PASSWORD, "[REDACTED]");
  process.exitCode = 1;
} finally {
  for (const { title, output } of windows) { try { windowTool(["-Title", title, "-Output", output, "-Close"]); } catch { result.windowCleanupFailed = true; process.exitCode = 1; } }
  for (const { directory, sessionID } of sessions) { try { await request(directory, `/api/session/${encodeURIComponent(sessionID)}`, "DELETE", undefined, deleteStatus); } catch { result.sessionCleanupFailed = true; process.exitCode = 1; } }
  if (child) { if (child.exitCode === null) child.kill(); await Promise.race([exited, delay(10000).then(() => { throw new Error("Own host exit timed out"); })]); }
  await unlink(join(root, "tui-env.json")).catch(() => {});
  if (process.exitCode) result.status = "failed";
  await writeFile(join(root, "receipt.json"), JSON.stringify(result, null, 2));
  console.log(`${result.status}: ${join(root, "receipt.json")}`);
}
