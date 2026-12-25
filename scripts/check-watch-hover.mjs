// Actual native TUI with production TSX/controller and an explicit private RPC fixture.
// No working server/AInbox/credentials/provider/model calls.
import assert from "node:assert/strict";
import { spawn, execFileSync } from "node:child_process";
import { randomBytes, randomUUID, createHash } from "node:crypto";
import { mkdir, mkdtemp, writeFile, copyFile, readFile, unlink } from "node:fs/promises";
import { createServer } from "node:net";
import { join, resolve, normalize } from "node:path";
import { fileURLToPath } from "node:url";
import { setTimeout as delay } from "node:timers/promises";
if (!process.env.BOY_SCOUT_VERIFY_SESSION) throw new Error("Use invoke-verify.ps1");
const binary = process.argv[2];
const manualFocus = process.argv.includes("--manual-focus");
const observeHover = process.argv.includes("--observe-hover");
const diagnostic = process.argv.includes("--diagnose-hover") || observeHover;
const rendererProbe = process.argv.includes("--renderer-probe");
const readOnly = process.argv.includes("--read-only");
const completionPopups = process.argv.includes("--completion-popups");
const repo = fileURLToPath(new URL("../", import.meta.url));
const packageIndex = process.argv.indexOf("--package-root");
const sourcePackage = packageIndex < 0 ? join(repo, "integrations/opencode") : resolve(process.argv[packageIndex + 1]);
const root = await mkdtemp(join(process.env.LOCALAPPDATA, "Temp/opencode/ainbox-hover-"));
const quote = value => String(value).replaceAll("'", "''");
execFileSync("pwsh", ["-NoProfile", "-Command", `$ErrorActionPreference='Stop'
$sid=[Security.Principal.WindowsIdentity]::GetCurrent().User
$acl=New-Object Security.AccessControl.DirectorySecurity
$acl.SetAccessRuleProtection($true,$false)
$acl.SetOwner($sid)
$acl.AddAccessRule((New-Object Security.AccessControl.FileSystemAccessRule($sid,'FullControl','ContainerInherit,ObjectInherit','None','Allow')))
Set-Acl -LiteralPath '${quote(root)}' -AclObject $acl`], { stdio: "pipe", timeout: 20000 });
const result = { status: "failed", root, checks: [], modelCalls: 0, realCoreCalls: 0, workingConfigChanged: false };
let child, exited, sessionID, request, deleteStatus;
const project = join(root, "project"), pkg = join(root, "package"), title = `AInbox-hover-${randomUUID()}`;
const env = {};
for (const name of ["PATH", "SystemRoot", "WINDIR", "COMSPEC", "PATHEXT", "TEMP", "TMP", "LOCALAPPDATA", "APPDATA", "ProgramData"])
  if (process.env[name]) env[name] = process.env[name];
Object.assign(env, { HOME: join(root, "home"), USERPROFILE: join(root, "home"), XDG_CONFIG_HOME: join(root, "config"),
  XDG_DATA_HOME: join(root, "data"), XDG_CACHE_HOME: join(root, "cache"), XDG_STATE_HOME: join(root, "state"),
  OPENCODE_DB: join(root, "data/native.db"), OPENCODE_PASSWORD: randomBytes(32).toString("hex") });
async function until(test, label) {
  const end = Date.now() + 30000;
  while (Date.now() < end) {
    if (await test()) return;
    if (child?.exitCode !== null && child?.exitCode !== undefined) throw new Error("Own native host exited");
    await delay(100);
  }
  throw new Error(label);
}
try {
  for (const dir of [project, join(pkg, "src"), join(root, "config/opencode"), env.HOME, env.XDG_DATA_HOME, env.XDG_CACHE_HOME, env.XDG_STATE_HOME]) await mkdir(dir, { recursive: true });
  const command = args => execFileSync(binary, args, { cwd: project, env, encoding: "utf8", timeout: 20000, windowsHide: true });
  assert.equal(command(["--version"]).trim(), "opencode v2.2.7");
  for (const name of ["home", "config", "data", "cache", "state", "db", "log"])
    assert.ok(normalize(command(["debug", "paths", name]).trim()).startsWith(normalize(root) + "\\"));
  const hashes = {};
  for (const name of ["tui.tsx", "watch-rpc.mjs", "watch-contract.mjs", "watch-controller.mjs", "watch-menu.mjs"]) {
    const source = join(sourcePackage, "src", name);
    await copyFile(source, join(pkg, "src", name));
    hashes[name] = createHash("sha256").update(await readFile(source)).digest("hex");
  }
  result.productionSourceHashes = hashes;
  result.instrumentedFixture = diagnostic;
  if (diagnostic) {
    const file = join(pkg, "src/tui.tsx");
    let text = await readFile(file, "utf8");
    const marker = "const highlighted = () => hovered() && interactive();";
    assert.ok(text.includes(marker));
    text = 'import { writeFileSync as recordHover } from "node:fs";\n' + text.replace(marker, marker + `
      const observed = { over: 0, out: 0, move: 0 };
      const audit = () => recordHover(${JSON.stringify(join(root, "hover-events.json"))}, JSON.stringify({
        observed, hovered: hovered(), highlighted: highlighted(), interactive: interactive(),
        status: state().status, route: ctx.ui.router.current().type,
      }));
      createEffect(audit);`);
    const handlers = "onMouseOver={() => setHovered(true)} onMouseOut={() => { sessionPressed = false; setHovered(false); }}";
    assert.ok(text.includes(handlers));
    text = text.replace(handlers, `onMouseMove={() => { observed.move++; audit(); }}
          onMouseOver={() => { observed.over++; setHovered(true); audit(); }}
           onMouseOut={() => { observed.out++; sessionPressed = false; setHovered(false); audit(); }}`);
    await writeFile(file, text);
  }
  await writeFile(join(pkg, "package.json"), JSON.stringify({ name: "ainbox-hover-fixture", type: "module", exports: { ".": "./index.mjs", "./tui": "./src/tui.tsx" } }));
  await writeFile(join(pkg, "index.mjs"), `import { Plugin } from "@opencode/plugin";
import { Rpc } from "@opencode/plugin/rpc";
import { Watch } from "./src/watch-rpc.mjs";
const Probe=Rpc.define({id:"ainbox.hover_probe",methods:{stats:{input:{type:"object",additionalProperties:false},output:{type:"object",properties:{gets:{type:"integer"},sets:{type:"integer"}},required:["gets","sets"],additionalProperties:false}}},events:{}});
export default Plugin.define({id:"ainbox-hover-fixture",async setup(ctx){
 let gets=0,sets=0,mode="inherit",globalEnabled=true,revision=0,globalRevision=0;
 const watch=sessionID=>({sessionID,mode,globalEnabled,enabled:mode==="on"||(mode==="inherit"&&globalEnabled),revision,enabledSinceMillis:mode==="off"||(mode==="inherit"&&!globalEnabled)?null:0});
 const policy=sessionID=>({sessionID,enabled:globalEnabled,revision:globalRevision,enabledSinceMillis:globalEnabled?0:null});
 const first=await ctx.rpc.register(Watch,{
   getWatch:async input=>{gets++;return watch(input.sessionID);},
   getGlobalWatch:async input=>{gets++;return policy(input.sessionID);},
   setGlobalWatch:async(input,context)=>{sets++;if(!${completionPopups})return context.error("unavailable","Fixture is read-only",{sessionID:input.sessionID});if(input.expectedRevision!==globalRevision)throw new Error("Conflict");globalEnabled=input.enabled;globalRevision++;return policy(input.sessionID);},
   setWatch:async(input,context)=>{sets++;return context.error("unavailable","Fixture is read-only",{sessionID:input.sessionID});},
   setWatchMode:async(input,context)=>{sets++;if(!${completionPopups})return context.error("unavailable","Fixture is read-only",{sessionID:input.sessionID});if(input.expectedRevision!==revision)throw new Error("Conflict");mode=input.mode;revision++;return watch(input.sessionID);}
 });
 const second=await ctx.rpc.register(Probe,{stats:async()=>({gets,sets})});
 ${rendererProbe ? `const {writeFileSync}=await import("node:fs");
 const support={};
 for(const name of ["@opentui/core/testing","@opentui/solid"]){
  try{const module=await import(name);support[name]={available:true,testRenderer:typeof module.createTestRenderer,testRender:typeof module.testRender};}
  catch(error){support[name]={available:false,error:String(error.message).slice(0,500)};}
 }
 writeFileSync(${JSON.stringify(join(root, "renderer-support.json"))},JSON.stringify(support));` : ""}
 return ()=>{first.dispose();second.dispose();};
}});`);
  const config = { "$schema": "https://opencode.ai/config.json", update: "disable", snapshots: false,
    policies: [{ action: "provider.use", resource: "*", effect: "deny" }], plugins: [pkg] };
  await writeFile(join(root, "config/opencode/opencode.json"), JSON.stringify(config));
  const portServer = createServer();
  await new Promise(resolve => portServer.listen(0, "127.0.0.1", resolve));
  const port = portServer.address().port;
  await new Promise(resolve => portServer.close(resolve));
  const origin = `http://127.0.0.1:${port}`;
  const auth = `Basic ${Buffer.from(`opencode:${env.OPENCODE_PASSWORD}`).toString("base64")}`;
  request = async (endpoint, method = "GET", body, expected = 200) => {
    const response = await fetch(origin + endpoint, { method, redirect: "error", signal: AbortSignal.timeout(10000),
      headers: { authorization: auth, "x-opencode-directory": encodeURIComponent(project), ...(body === undefined ? {} : { "content-type": "application/json" }) },
      body: body === undefined ? undefined : JSON.stringify(body) });
    assert.equal(response.status, expected, `Native ${method} ${endpoint}`);
    return response.status === 204 ? undefined : response.json();
  };
  child = spawn(binary, ["serve", "--hostname", "127.0.0.1", "--port", String(port)], { cwd: project, env, stdio: ["ignore", "pipe", "pipe"], windowsHide: true });
  child.stdout.resume(); child.stderr.resume();
  exited = new Promise((ok, fail) => { child.once("exit", ok); child.once("error", fail); });
  await until(async () => { try { return (await request("/api/info")).pid === child.pid; } catch { return false; } }, "Private host readiness failed");
  const spec = await request("/openapi.json");
  deleteStatus = Number(Object.keys(spec.paths["/api/session/{sessionID}"].delete.responses).find(code => /^2\d\d$/.test(code)));
  let plugins;
  await until(async () => {
    plugins = (await request("/api/plugin")).data.filter(plugin => plugin.source.type !== "builtin");
    result.pluginStates = plugins.map(plugin => ({ id: plugin.id, status: plugin.state.status }));
    if (plugins.some(plugin => plugin.id !== "ainbox-hover-fixture")) throw new Error("Unexpected inherited plugin");
    return plugins.length === 1 && plugins[0].state.status === "active";
  }, "Private fixture plugin did not become active");
  assert.equal(plugins.length, 1, "Unexpected inherited plugin");
  assert.equal(plugins[0].id, "ainbox-hover-fixture");
  assert.equal(plugins[0].state.status, "active");
  assert.equal(resolve(plugins[0].source.path), pkg);
  if (rendererProbe) {
    result.rendererSupport = JSON.parse(await readFile(join(root, "renderer-support.json"), "utf8"));
    result.checks.push("queried documented OpenTUI test exports in the isolated installed-version runtime; no window or pointer input");
    result.status = "probe-completed";
  } else {
  sessionID = (await request("/api/session", "POST", { title: "AInbox isolated hover check", location: { directory: project } })).data.id;
  const watch = (await request("/api/rpc/ainbox.watch/getWatch", "POST", {input:{sessionID}})).output;
  assert.equal(watch.mode,"inherit");assert.equal(watch.globalEnabled,true);assert.equal(watch.enabled,true);
  result.checks.push("installed native RPC JSON-schema accepts the tri-state output including enum and global default");
  const stats = () => request("/api/rpc/ainbox.hover_probe/stats", "POST", { input: {} });
  assert.equal((await stats()).output.sets, 0);
  result.checks.push("private OpenCode2.2.7 paths and sole fixture plugin verified; own session, provider.use denied");
  await writeFile(join(root, "tui-env.json"), JSON.stringify(env));
  const launch = join(root, "launch.ps1");
  await writeFile(launch, `$ErrorActionPreference='Stop'
$environment=Get-Content -LiteralPath '${quote(join(root, "tui-env.json"))}' -Raw|ConvertFrom-Json -AsHashtable
Get-ChildItem Env: | ForEach-Object {[Environment]::SetEnvironmentVariable($_.Name,$null,'Process')}
foreach($name in $environment.Keys){[Environment]::SetEnvironmentVariable($name,$environment[$name],'Process')}
Set-Location '${quote(project)}'
& '${quote(binary)}' --server '${origin}' --session '${sessionID}' '${quote(project)}'
exit $LASTEXITCODE
`);
  console.log(`Private hover terminal: ${title}; evidence: ${root}${observeHover ? "; move over label, leave it, then close this terminal; no automatic input" : manualFocus ? "; click its title once to activate" : ""}`);
  execFileSync("pwsh", ["-NoProfile", "-File", join(repo, "scripts/check-watch-hover-window.ps1"), "-LaunchScript", launch, "-Directory", project, "-Title", title, "-Output", root, ...(manualFocus ? ["-ManualFocus"] : []), ...(observeHover ? ["-ObserveOnly"] : []), ...(readOnly ? ["-ReadOnly"] : []), ...(completionPopups ? ["-CompletionPopups"] : [])], { stdio: "pipe", timeout: manualFocus || observeHover ? 0 : 90000 });
  const window = JSON.parse(await readFile(join(root, "window-receipt.json"), "utf8"));
  assert.equal(window.status, "passed");
  if (completionPopups) {
    assert.equal(window.sessionPopup,true);assert.equal(window.globalPopup,true);
    const final=(await request("/api/rpc/ainbox.watch/getWatch","POST",{input:{sessionID}})).output;
    assert.equal(final.mode,"off");assert.equal(final.globalEnabled,true);assert.equal(final.enabled,false);
  } else if (readOnly) assert.equal(window.renderedControl, true);
  else {
    assert.ok(window.changedHoverPixels > 20);
    assert.equal(window.changedAfterLeavePixels, 0);
  }
  const counters = (await stats()).output;
   assert.ok(counters.gets >= 1); assert.equal(counters.sets, completionPopups ? 4 : 0);
  result.counters = counters; result.window = window;
   result.checks.push(completionPopups ? "held press/release opens stable session/global popups; Escape/current Enter do not write; mouse and arrow/Enter selection change both policies with exactly four SETs; palette opening unverified" : readOnly
    ? "actual production TUI control rendered in private native Terminal; zero mouse/keyboard input and setWatch calls"
    : "actual native Terminal pointer move changes checkbox pixels; leave restores baseline; hover never calls setWatch");
  result.status = "passed";
  }
} catch (error) {
  result.error = String(error.message).replaceAll(env.OPENCODE_PASSWORD, "[REDACTED]"); process.exitCode = 1;
} finally {
  if (request && sessionID) {
    try { result.finalCounters = (await request("/api/rpc/ainbox.hover_probe/stats", "POST", { input: {} })).output; }
    catch { result.finalCountersUnavailable = true; }
  }
  try {
    execFileSync("pwsh", ["-NoProfile", "-File", join(repo, "scripts/check-watch-hover-window.ps1"), "-Title", title, "-Output", root, "-Close"], { stdio: "pipe", timeout: 15000 });
    result.ownedTerminalCloseRequested = true;
  } catch { result.terminalCleanupFailed = true; process.exitCode = 1; }
  if (sessionID && request) {
    try { await request(`/api/session/${encodeURIComponent(sessionID)}`, "DELETE", undefined, deleteStatus); result.ownSessionRemoved = true; }
    catch { result.sessionCleanupFailed = true; process.exitCode = 1; }
  }
  if (child) {
    if (child.exitCode === null) child.kill();
    await Promise.race([exited, delay(10000).then(() => { throw new Error("Own host exit timed out"); })]);
    result.ownHostExited = child.exitCode !== null || child.signalCode !== null;
  }
  await unlink(join(root, "tui-env.json")).catch(() => {});
  if (process.exitCode) result.status = "failed";
  await writeFile(join(root, "receipt.json"), JSON.stringify(result, null, 2));
  console.log(`${result.status}: ${join(root, "receipt.json")}`);
}
