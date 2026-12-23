// Own native host only: failed startup must be visible and redact native input.
import assert from "node:assert/strict";
import { spawn, execFileSync } from "node:child_process";
import { randomBytes } from "node:crypto";
import { mkdir, mkdtemp, writeFile } from "node:fs/promises";
import { createServer } from "node:net";
import { join, normalize, resolve } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
if (!process.env.BOY_SCOUT_VERIFY_SESSION) throw new Error("Use invoke-verify.ps1");
const [binary, packagePath] = process.argv.slice(2);
assert.ok(binary && packagePath);
const root = await mkdtemp(join(process.env.LOCALAPPDATA, "Temp/opencode/ainbox-init-"));
const env = {};
for (const name of ["PATH", "SystemRoot", "WINDIR", "COMSPEC", "PATHEXT", "TEMP", "TMP", "LOCALAPPDATA", "APPDATA", "ProgramData"])
  if (process.env[name]) env[name] = process.env[name];
Object.assign(env, { HOME: join(root, "home"), USERPROFILE: join(root, "home"), XDG_CONFIG_HOME: join(root, "config"),
  XDG_DATA_HOME: join(root, "data"), XDG_CACHE_HOME: join(root, "cache"), XDG_STATE_HOME: join(root, "state"),
  OPENCODE_DB: join(root, "data/native.db"), OPENCODE_PASSWORD: randomBytes(32).toString("hex") });
const project = join(root, "project");
const result = { status: "failed", root, modelCalls: 0, realCoreCalls: 0, realTelegramCalls: 0,
  workingConfigChanged: false, credentialStoreWrites: 0, sessionsCreated: 0 };
let child, exited;
try {
  for (const directory of [project, env.HOME, join(env.XDG_CONFIG_HOME, "opencode"), env.XDG_DATA_HOME, env.XDG_CACHE_HOME, env.XDG_STATE_HOME]) await mkdir(directory, { recursive: true });
  const command = args => execFileSync(binary, args, { cwd: project, env, encoding: "utf8", timeout: 20000, windowsHide: true });
  assert.equal(command(["--version"]).trim(), "opencode v2.2.7");
  for (const name of ["home", "config", "data", "cache", "state", "db", "log"])
    assert.ok(normalize(command(["debug", "paths", name]).trim()).startsWith(normalize(root) + "\\"));
  await writeFile(join(env.XDG_CONFIG_HOME, "opencode/opencode.json"), JSON.stringify({
    "$schema": "https://opencode.ai/config.json", update: "disable", snapshots: false,
    policies: [{ action: "provider.use", resource: "*", effect: "deny" }],
    plugins: [{ package: resolve(packagePath), options: { enabled: true, profileId: "PRIVATE_NATIVE_INPUT", providerPort: -1,
      coreBaseUrl: "http://PRIVATE_NATIVE_SECRET.invalid/" } }],
  }));
  const socket = createServer(); await new Promise(ok => socket.listen(0, "127.0.0.1", ok));
  const port = socket.address().port; await new Promise(ok => socket.close(ok));
  const origin = `http://127.0.0.1:${port}`;
  const authorization = `Basic ${Buffer.from(`opencode:${env.OPENCODE_PASSWORD}`).toString("base64")}`;
  const request = async path => {
    const response = await fetch(origin + path, { redirect: "error", signal: AbortSignal.timeout(5000), headers: { authorization } });
    assert.equal(response.status, 200); return response.json();
  };
  child = spawn(binary, ["serve", "--hostname", "127.0.0.1", "--port", String(port)], { cwd: project, env, stdio: ["ignore", "pipe", "pipe"], windowsHide: true });
  child.stdout.resume(); child.stderr.resume();
  exited = new Promise((ok, fail) => { child.once("exit", ok); child.once("error", fail); });
  const until = async check => {
    const end = Date.now() + 30000;
    while (Date.now() < end) {
      if (await check()) return;
      if (child.exitCode !== null) throw new Error("Own host exited");
      await delay(100);
    }
    throw new Error("Native initialization observation timed out");
  };
  await until(async () => { try { return (await request("/api/info")).pid === child.pid; } catch { return false; } });
  let state;
  await until(async () => {
    const external = (await request("/api/plugin")).data.filter(item => item.source.type !== "builtin");
    assert.ok(external.every(item => item.id === "ainbox"));
    state = external[0]?.state;
    return state?.status === "failed";
  });
  assert.ok(JSON.stringify(state).includes("AInbox initialization failed (configuration:unavailable)"));
  assert.equal(JSON.stringify(state).includes("PRIVATE_NATIVE"), false);
  result.nativeState = state;
  result.status = "passed";
} catch (error) { result.error = String(error.message).replaceAll(env.OPENCODE_PASSWORD, "[REDACTED]"); process.exitCode = 1; }
finally {
  if (child) { if (child.exitCode === null) child.kill(); await Promise.race([exited, delay(10000).then(() => { throw new Error("Own host exit timed out"); })]); }
  if (process.exitCode) result.status = "failed";
  await writeFile(join(root, "receipt.json"), JSON.stringify(result, null, 2));
  console.log(`${result.status}: ${join(root, "receipt.json")}`);
}
