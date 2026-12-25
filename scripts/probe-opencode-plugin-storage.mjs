// Disposable installed-version probe. No working configuration, sessions, keys or model calls.
import assert from "node:assert/strict";
import { spawn, execFileSync } from "node:child_process";
import { randomBytes } from "node:crypto";
import { mkdir, mkdtemp, writeFile } from "node:fs/promises";
import { createServer } from "node:net";
import { join, normalize } from "node:path";
import { setTimeout as delay } from "node:timers/promises";

if (!process.env.BOY_SCOUT_VERIFY_SESSION) throw new Error("Use invoke-verify.ps1");
const binary = process.argv[2];
const root = await mkdtemp(join(process.env.LOCALAPPDATA, "Temp/opencode/ainbox-storage-"));
const a = join(root, "project-a"), b = join(root, "project-b"), pkg = join(root, "plugin");
const receipt = { status: "preparing", root, modelCalls: 0, workingChanges: false, checks: [] };
const env = {};
for (const name of ["PATH", "SystemRoot", "WINDIR", "COMSPEC", "PATHEXT", "TEMP", "TMP", "LOCALAPPDATA", "APPDATA", "ProgramData"])
  if (process.env[name]) env[name] = process.env[name];
Object.assign(env, { HOME: join(root, "home"), USERPROFILE: join(root, "home"), XDG_CONFIG_HOME: join(root, "config"),
  XDG_DATA_HOME: join(root, "data"), XDG_CACHE_HOME: join(root, "cache"), XDG_STATE_HOME: join(root, "state"),
  OPENCODE_DB: join(root, "data/probe.db"), OPENCODE_PASSWORD: randomBytes(32).toString("hex") });
let child, exited, request;
async function stop() {
  if (child?.exitCode === null) child.kill();
  if (exited) await Promise.race([exited, delay(10000).then(() => { throw new Error("Own host exit timed out"); })]);
  child = undefined;
}
try {
  for (const dir of [a, b, pkg, env.HOME, join(root, "config/opencode"), env.XDG_DATA_HOME, env.XDG_CACHE_HOME, env.XDG_STATE_HOME]) await mkdir(dir, { recursive: true });
  const command = args => execFileSync(binary, args, { cwd: a, env, encoding: "utf8", timeout: 20000, windowsHide: true });
  assert.equal(command(["--version"]).trim(), "opencode v2.2.7");
  for (const name of ["home", "config", "data", "cache", "state", "db", "log"])
    assert.ok(normalize(command(["debug", "paths", name]).trim()).startsWith(normalize(root) + "\\"));
  await writeFile(join(pkg, "package.json"), JSON.stringify({ name: "ainbox-storage-probe", type: "module", exports: { ".": "./index.mjs" } }));
  await writeFile(join(pkg, "index.mjs"), `import {Plugin} from "@opencode/plugin";
import {Rpc} from "@opencode/plugin/rpc";
const Probe=Rpc.define({id:"ainbox.storage_probe",methods:{read:{input:{type:"object",additionalProperties:false},output:{type:"object",properties:{value:{type:"integer"}},required:["value"],additionalProperties:false}},write:{input:{type:"object",properties:{value:{type:"integer"}},required:["value"],additionalProperties:false},output:{type:"object",properties:{value:{type:"integer"}},required:["value"],additionalProperties:false}}},events:{}});
export default Plugin.define({id:"ainbox-storage-probe",async setup(ctx){
const registration=await ctx.rpc.register(Probe,{
read:async()=>({value:(await ctx.storage.get("shared-probe"))??-1}),
write:async({value})=>{await ctx.storage.set("shared-probe",value);return {value};}
});return ()=>registration.dispose();}});`);
  await writeFile(join(root, "config/opencode/opencode.json"), JSON.stringify({ "$schema": "https://opencode.ai/config.json", update: "disable", snapshots: false,
    policies: [{ action: "provider.use", resource: "*", effect: "deny" }], plugins: [pkg] }));
  const socket = createServer();
  await new Promise(resolve => socket.listen(0, "127.0.0.1", resolve));
  const port = socket.address().port;
  await new Promise(resolve => socket.close(resolve));
  const auth = `Basic ${Buffer.from(`opencode:${env.OPENCODE_PASSWORD}`).toString("base64")}`;
  request = async (path, directory, body) => {
    const response = await fetch(`http://127.0.0.1:${port}${path}`, { method: body === undefined ? "GET" : "POST", redirect: "error", signal: AbortSignal.timeout(10000),
      headers: { authorization: auth, "x-opencode-directory": encodeURIComponent(directory), ...(body === undefined ? {} : { "content-type": "application/json" }) },
      body: body === undefined ? undefined : JSON.stringify(body) });
    assert.equal(response.status, 200, `Private route ${path}`); return response.json();
  };
  const start = async () => {
    child = spawn(binary, ["serve", "--hostname", "127.0.0.1", "--port", String(port)], { cwd: a, env, stdio: ["ignore", "pipe", "pipe"], windowsHide: true });
    child.stdout.resume(); child.stderr.resume();
    exited = new Promise((ok, fail) => { child.once("exit", ok); child.once("error", fail); });
    const end = Date.now() + 30000;
    for (;;) {
      assert.equal(child.exitCode, null, "Own server exited");
      try { if ((await request("/api/info", a)).pid === child.pid) break; } catch {}
      assert.ok(Date.now() < end, "Own server readiness"); await delay(100);
    }
    for (const directory of [a, b]) {
      const end = Date.now() + 30000;
      for (;;) {
        const page = await request("/api/plugin", directory);
        const plugins = page.data.filter(p => p.source.type !== "builtin");
        assert.ok(plugins.every(p => p.id === "ainbox-storage-probe"));
        if (plugins.length === 1 && plugins[0].state.status === "active") break;
        assert.ok(Date.now() < end, "Own probe plugin readiness"); await delay(100);
      }
    }
  };
  const rpc = async (directory, method, input = {}) => (await request(`/api/rpc/ainbox.storage_probe/${method}`, directory, { input })).output.value;
  await start();
  assert.equal(await rpc(a, "read"), -1); assert.equal(await rpc(b, "read"), -1);
  assert.equal(await rpc(a, "write", { value: 17 }), 17);
  receipt.aAfterAWrite = await rpc(a, "read"); receipt.bAfterAWrite = await rpc(b, "read");
  await rpc(b, "write", { value: 29 });
  receipt.aAfterBWrite = await rpc(a, "read"); receipt.bAfterBWrite = await rpc(b, "read");
  await stop(); await start();
  receipt.aAfterRestart = await rpc(a, "read"); receipt.bAfterRestart = await rpc(b, "read");
  receipt.scope = receipt.bAfterAWrite === 17 && receipt.aAfterBWrite === 29 ? "shared-across-projects" : "location-isolated";
  assert.equal(receipt.aAfterRestart, receipt.aAfterBWrite); assert.equal(receipt.bAfterRestart, receipt.bAfterBWrite);
  receipt.checks.push("two distinct private native locations wrote/read the same plugin key and persisted across own host restart");
  receipt.status = "passed";
} catch (error) {
  receipt.status = "failed"; receipt.error = String(error.message).replaceAll(env.OPENCODE_PASSWORD, "[REDACTED]"); process.exitCode = 1;
} finally {
  try { await stop(); receipt.ownHostStopped = true; } catch { receipt.cleanupFailed = true; process.exitCode = 1; }
  await writeFile(join(root, "receipt.json"), JSON.stringify(receipt, null, 2));
  console.log(JSON.stringify(receipt));
}
