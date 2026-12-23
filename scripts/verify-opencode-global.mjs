// Real isolated OpenCode: migrate local -> global without losing addressed watch.
// No prompts/model calls, no working AInbox, only own sessions/OS credentials.
import assert from "node:assert/strict";
import { spawn, execFileSync } from "node:child_process";
import { createHash, randomBytes, randomUUID } from "node:crypto";
import { mkdir, mkdtemp, writeFile } from "node:fs/promises";
import { createServer } from "node:http";
import { join, normalize, resolve } from "node:path";
import { pathToFileURL, fileURLToPath } from "node:url";
import { setTimeout as delay } from "node:timers/promises";

if (!process.env.BOY_SCOUT_VERIFY_SESSION) throw new Error("Run through invoke-verify.ps1");
const [binary, stagedName, previousName] = process.argv.slice(2);
for (const name of [stagedName, previousName]) {
  if (!/^[a-z0-9][a-z0-9_-]{0,63}$/i.test(name ?? "")) throw new Error("Supply staged and previous package names");
}
const repo = fileURLToPath(new URL("../", import.meta.url));
const stage = resolve(repo, "artifacts/opencode-staging", stagedName);
const previous = resolve(repo, "artifacts/opencode-staging", previousName);
const { openSecretStore } = await import(pathToFileURL(join(stage, "src/secret-store.mjs")));
const root = await mkdtemp(join(process.env.LOCALAPPDATA, "Temp/opencode/ainbox-global-"));
const receipt = { status: "preparing", root, stage, previous, checks: [], registrations: 0,
  sessionsCreated: 0, sessionsRemoved: 0, credentialsRemoved: 0, modelCalls: 0 };
const stores = [], created = [], identities = new Map();
let child, exited, fixture, request, deleteStatus, failureStage = "prepare";
async function listen(server) {
  await new Promise((ok, fail) => { server.once("error", fail); server.listen(0, "127.0.0.1", ok); });
  return server.address().port;
}
async function freePort() {
  const server = createServer(); const port = await listen(server);
  await new Promise(ok => server.close(ok)); return port;
}
async function until(test, label) {
  const deadline = Date.now() + 30000;
  while (Date.now() < deadline) {
    if (await test()) return;
    if (child && child.exitCode !== null) throw new Error("Owned host exited");
    await delay(100);
  }
  throw new Error(label);
}
try {
  const a = join(root, "project-a"), b = join(root, "project-b"), home = join(root, "home");
  for (const dir of [a, b, home, "config/opencode", "data", "cache", "state"].map(p => resolve(root, p))) {
    await mkdir(dir, { recursive: true });
  }
  const env = {};
  for (const key of ["PATH", "SystemRoot", "WINDIR", "COMSPEC", "PATHEXT", "TEMP", "TMP", "LOCALAPPDATA", "APPDATA", "ProgramData"]) {
    if (process.env[key]) env[key] = process.env[key];
  }
  Object.assign(env, { HOME: home, USERPROFILE: home, XDG_CONFIG_HOME: join(root, "config"),
    XDG_DATA_HOME: join(root, "data"), XDG_CACHE_HOME: join(root, "cache"), XDG_STATE_HOME: join(root, "state"),
    OPENCODE_DB: join(root, "data/global.db"), OPENCODE_PASSWORD: randomBytes(32).toString("hex") });
  const command = args => execFileSync(binary, args, { cwd: a, env, encoding: "utf8", timeout: 20000, windowsHide: true });
  assert.equal(command(["--version"]).trim(), "opencode v2.2.7");
  for (const name of ["home", "config", "data", "cache", "state", "db", "log"]) {
    assert.ok(normalize(command(["debug", "paths", name]).trim()).startsWith(normalize(root) + "\\"));
  }
  receipt.checks.push("private config/data/DB/log paths verified; no inherited provider keys/plugins");
  const providerPort = await freePort(); let fixtureError;
  fixture = createServer(async (req, res) => {
    try {
      const send = (status, body) => { res.writeHead(status, { "content-type": "application/json" }); res.end(JSON.stringify(body)); };
      if (req.method === "POST" && req.url === "/v1/integrations") {
        let body = ""; for await (const chunk of req) { body += chunk; assert.ok(body.length < 4096); }
        assert.deepEqual(JSON.parse(body), { name: "OpenCode", apiBaseUrl: `http://127.0.0.1:${providerPort}/` });
        const id = ++receipt.registrations, token = `ainbox_${randomBytes(32).toString("hex")}`;
        identities.set(token, id); send(201, { id, token }); return;
      }
      const id = identities.get(req.headers.authorization?.replace(/^Bearer /, ""));
      if (!id) { send(401, {}); return; }
      if (req.method === "GET" && req.url === "/v1/integrations/current") {
        send(200, { id, includeChildSessions: false, enabledSinceMillis: null }); return;
      }
      throw new Error("Unexpected route/publication; no completion requested");
    } catch { fixtureError = true; res.writeHead(500); res.end("{}"); }
  });
  const coreBaseUrl = `http://127.0.0.1:${await listen(fixture)}/`;
  const options = { enabled: false, coreBaseUrl, providerPort, profileId: `global_probe_${randomUUID()}` };
  const baseConfig = { "$schema": "https://opencode.ai/config.json", update: "disable", snapshots: false,
    policies: [{ action: "provider.use", resource: "*", effect: "deny" }] };
  const globalPath = join(root, "config/opencode/opencode.json"), localPath = join(a, "opencode.json");
  await writeFile(globalPath, JSON.stringify(baseConfig));
  const local = pkg => writeFile(localPath, JSON.stringify({ ...baseConfig, plugins: [{ package: pkg, options }] }));
  await local(previous);
  const apiPort = await freePort();
  const auth = `Basic ${Buffer.from(`opencode:${env.OPENCODE_PASSWORD}`).toString("base64")}`;
  request = async (path, directory, method = "GET", body, expected = 200) => {
    const response = await fetch(`http://127.0.0.1:${apiPort}${path}`, { method,
      headers: { authorization: auth, ...(directory ? { "x-opencode-directory": encodeURIComponent(directory) } : {}),
        ...(body === undefined ? {} : { "content-type": "application/json" }) },
      body: body === undefined ? undefined : JSON.stringify(body), signal: AbortSignal.timeout(10000), redirect: "error" });
    assert.equal(response.status, expected, `Native ${method} ${path}`);
    return response.status === 204 ? undefined : response.json();
  };
  const start = async () => {
    child = spawn(binary, ["serve", "--hostname", "127.0.0.1", "--port", String(apiPort)], {
      cwd: a, env, stdio: ["ignore", "pipe", "pipe"], windowsHide: true });
    child.stdout.resume(); child.stderr.resume();
    exited = new Promise((ok, fail) => { child.once("exit", ok); child.once("error", fail); });
    await until(async () => { try { return (await request("/api/info")).pid === child.pid; } catch { return false; } }, "Private host readiness failed");
  };
  const stop = async () => {
    if (child?.exitCode === null) child.kill();
    if (exited) await Promise.race([exited, delay(10000).then(() => { throw new Error("Owned host did not exit"); })]);
  };
  failureStage = "local-baseline";
  await start();
  const spec = await request("/openapi.json");
  const codes = Object.keys(spec.paths["/api/session/{sessionID}"].delete.responses).filter(code => /^2\d\d$/.test(code));
  assert.equal(codes.length, 1); deleteStatus = Number(codes[0]);
  for (const directory of [a, b]) {
    const location = await request("/api/location", directory);
    const key = createHash("sha256").update(JSON.stringify([coreBaseUrl, options.profileId, providerPort,
      normalize(location.directory), location.workspaceID ?? null, location.project?.id ?? null])).digest("hex");
    const store = await openSecretStore(key, "publisher-token");
    assert.ok(await store.read() === null, "Never overwrite an existing credential"); stores.push(store);
  }
  const active = async (directory, pkg) => until(async () => {
    const page = await request("/api/plugin", directory);
    const plugins = page.data.filter(p => p.id === "ainbox");
    return plugins.length === 1 && plugins[0].state.status === "active" && resolve(plugins[0].source.path) === pkg;
  }, "Exactly one expected plugin did not become active");
  const reload = directory => request("/api/location/reload", directory, "POST", undefined, 204);
  options.enabled = true; await local(previous); await reload(a); await active(a, previous);
  await until(() => receipt.registrations === 1, "Local registration missing");
  await until(async () => identities.has(await stores[0].read()), "Local credential missing");
  const tokenA = await stores[0].read();
  const sessions = [];
  for (const directory of [a, a, b]) {
    const response = await request("/api/session", directory, "POST", {
      title: "AInbox isolated global verification", location: { directory } });
    created.push({ directory, id: response.data.id }); sessions.push(response.data.id); receipt.sessionsCreated++;
  }
  const rpc = async (method, directory, input) => (await request(`/api/rpc/ainbox.watch/${method}`, directory, "POST", { input })).output;
  for (const id of sessions.slice(0, 2)) assert.equal((await rpc("getWatch", a, { sessionID: id })).enabled, false);
  const before = await rpc("setWatch", a, { sessionID: sessions[0], enabled: true, expectedRevision: 0 });
  assert.equal(before.enabled, true);
  receipt.checks.push("old local package: both A sessions default OFF, enable only exact A1");

  failureStage = "shared-local-upgrade";
  await local(stage); await reload(a); await active(a, stage);
  assert.deepEqual(await rpc("getWatch", a, { sessionID: sessions[0] }), before);
  assert.ok(await stores[0].read() === tokenA, "A credential identity changed"); assert.equal(receipt.registrations, 1);
  receipt.checks.push("upgrade exclusive -> shared preserves full watch revision/cutoff and credential identity");

  failureStage = "global-migration";
  await writeFile(globalPath, JSON.stringify({ ...baseConfig, plugins: [{ package: stage, options }] }));
  await writeFile(localPath, JSON.stringify(baseConfig));
  await reload(a); await active(a, stage); await active(b, stage);
  await until(() => receipt.registrations === 2, "Global project B did not independently enroll");
  assert.deepEqual(await rpc("getWatch", a, { sessionID: sessions[0] }), before);
  assert.equal((await rpc("getWatch", a, { sessionID: sessions[1] })).enabled, false);
  assert.equal((await rpc("getWatch", b, { sessionID: sessions[2] })).enabled, false);
  await until(async () => identities.has(await stores[1].read()), "B credential missing");
  assert.ok(await stores[0].read() === tokenA, "A credential identity changed");
  assert.ok(await stores[1].read() !== tokenA, "Project credentials are not isolated");
  assert.equal((await fetch(`http://127.0.0.1:${providerPort}/`)).status, 401);
  receipt.checks.push("global discovery in A/B without local plugin entries; one shared listener, separate credentials; A1 ON, A2/B OFF");

  failureStage = "restart-persistence";
  await stop(); await start(); await active(a, stage); await active(b, stage);
  assert.deepEqual(await rpc("getWatch", a, { sessionID: sessions[0] }), before);
  assert.equal((await rpc("getWatch", a, { sessionID: sessions[1] })).enabled, false);
  assert.equal((await rpc("getWatch", b, { sessionID: sessions[2] })).enabled, false);
  assert.ok(await stores[0].read() === tokenA, "A credential identity changed");
  assert.equal(receipt.registrations, 2); assert.equal(fixtureError, undefined);
  receipt.checks.push("fresh own private host preserves selection/identity without reenrollment; no publication/model call");
  receipt.status = "passed";
} catch (error) {
  receipt.status = "failed"; receipt.failureStage = failureStage; receipt.error = error.message; process.exitCode = 1;
} finally {
  try {
    for (const item of created) {
      await request(`/api/session/${encodeURIComponent(item.id)}`, item.directory, "DELETE", undefined, deleteStatus);
      receipt.sessionsRemoved++;
    }
  } catch { receipt.sessionCleanupFailed = true; process.exitCode = 1; }
  if (child) {
    if (child.exitCode === null) child.kill();
    await Promise.race([exited, delay(10000).then(() => { throw new Error("Owned host did not exit"); })]);
    receipt.ownedHostExited = child.exitCode !== null || child.signalCode !== null;
  }
  for (const store of stores) {
    if (await store.read() !== null) { await store.remove(); receipt.credentialsRemoved++; }
    assert.ok(await store.read() === null, "Own fixture credential cleanup failed");
  }
  if (fixture) await new Promise(ok => { fixture.close(ok); fixture.closeAllConnections(); });
  if (process.exitCode) receipt.status = "failed";
  receipt.finished = new Date().toISOString();
  await writeFile(join(root, "receipt.json"), JSON.stringify(receipt, null, 2));
  console.log(JSON.stringify(receipt));
}
