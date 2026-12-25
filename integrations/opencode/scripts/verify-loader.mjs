// Opt-in: real private OpenCode, no shared service, sessions, models or real AInbox.
import assert from "node:assert/strict";
import { spawn, execFileSync } from "node:child_process";
import { createHash, randomBytes, randomUUID } from "node:crypto";
import { mkdir, mkdtemp, readdir, realpath, rm, stat, writeFile } from "node:fs/promises";
import { createServer } from "node:http";
import { createServer as createSocketServer } from "node:net";
import { join, normalize, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { setTimeout as delay } from "node:timers/promises";

if (!process.env.BOY_SCOUT_VERIFY_SESSION) throw new Error("Run through invoke-verify.ps1.");
const binary = process.argv[2];
if (!binary || process.platform !== "win32") throw new Error("Supply the installed Windows OpenCode executable.");
const sourceRoot = fileURLToPath(new URL("../", import.meta.url));
const stagedName = process.argv[3];
if (stagedName !== undefined && (!/^[a-z0-9][a-z0-9_-]{0,63}$/i.test(stagedName) ||
    /^(con|prn|aux|nul|com[0-9]|lpt[0-9])$/i.test(stagedName))) throw new Error("Invalid staging name.");
const packageRoot = resolve(sourceRoot, stagedName ? `../../artifacts/opencode-staging/${stagedName}` : ".");
const checks = [];
let stage = "prepare";
let child;
let exited;
let fixture;
let store;
let callbackStore;
let ownSession;
let apiRequest;
let ownDeleteStatus;
let root;
let failure;
const result = { scope: "real OpenCode loader/keyring with HTTP fixture; no model, Rust or production activation",
  packageRoot, mode: stagedName ? "staged" : "source", checks };

async function listen(server) {
  await new Promise((ok, fail) => { server.once("error", fail); server.listen(0, "127.0.0.1", ok); });
  return server.address().port;
}
async function close(server) {
  if (!server?.listening) return;
  await new Promise((ok, fail) => {
    server.close(error => error ? fail(error) : ok());
    server.closeAllConnections?.();
  });
}
async function freePort() {
  const server = createSocketServer();
  const port = await listen(server);
  await close(server);
  return port;
}
async function until(test, label) {
  const deadline = Date.now() + 30000;
  while (Date.now() < deadline) {
    if (await test()) return;
    if (child && child.exitCode !== null) throw new Error("Private server exited");
    await delay(100);
  }
  throw new Error(label);
}
async function stop() {
  if (!child) return;
  const owned = child;
  if (owned.exitCode === null) owned.kill();
  await Promise.race([exited, delay(10000).then(() => { throw new Error("Owned server did not stop"); })]);
  child = undefined;
}

try {
  if (stagedName) {
    const addon = join(packageRoot, "node_modules/@napi-rs/keyring-win32-x64-msvc/keyring.win32-x64-msvc.node");
    const entry = join(packageRoot, "src/index.mjs");
    for (const file of [addon, entry]) {
      assert.equal((await realpath(file)).toLowerCase(), normalize(file).toLowerCase());
      assert.ok((await stat(file)).isFile());
    }
    checks.push("entry and native addon present under staged package (no linked source paths)");
  }
  const { openSecretStore } = await import(pathToFileURL(join(packageRoot, "src/secret-store.mjs")).href);
  const temp = join(process.env.LOCALAPPDATA, "Temp/opencode");
  root = await mkdtemp(join(temp, "ainbox-loader-"));
  result.directory = root;
  const project = join(root, "project");
  const home = join(root, "home");
  for (const dir of [project, home, "config", "data", "cache", "state"].map(path => resolve(root, path))) {
    await mkdir(dir, { recursive: true });
  }
  // Deliberate allowlist: no inherited provider keys, plugin/config overrides or telemetry.
  const env = {};
  for (const name of ["PATH", "SystemRoot", "WINDIR", "COMSPEC", "PATHEXT", "TEMP", "TMP", "LOCALAPPDATA", "APPDATA", "ProgramData"]) {
    if (process.env[name]) env[name] = process.env[name];
  }
  Object.assign(env, {
    HOME: home, USERPROFILE: home,
    XDG_CONFIG_HOME: join(root, "config"), XDG_DATA_HOME: join(root, "data"),
    XDG_CACHE_HOME: join(root, "cache"), XDG_STATE_HOME: join(root, "state"),
    OPENCODE_DB: join(root, "data/loader.db"), OPENCODE_PASSWORD: randomBytes(32).toString("hex"),
  });
  const command = args => execFileSync(binary, args, { cwd: project, env, encoding: "utf8", timeout: 20000, windowsHide: true });
  assert.equal(command(["--version"]).trim(), "opencode v2.2.7");
  result.version = "2.2.7";
  for (const name of ["home", "data", "config", "cache", "state", "db", "log"]) {
    const path = normalize(command(["debug", "paths", name]).trim());
    assert.ok(path.startsWith(normalize(root) + "\\"), `Non-isolated ${name}`);
  }
  checks.push("HOME/config/data/cache/state/log/DB resolve inside unique fixture root");
  const baseConfig = { "$schema": "https://opencode.ai/config.json", update: "disable", snapshots: false,
    policies: [{ action: "provider.use", resource: "*", effect: "deny" }], plugins: [] };
  await mkdir(join(root, "config/opencode"), { recursive: true });
  await writeFile(join(root, "config/opencode/opencode.json"), JSON.stringify(baseConfig));
  const configPath = join(project, "opencode.json");
  await writeFile(configPath, JSON.stringify(baseConfig));

  const apiPort = await freePort();
  const providerPort = await freePort();
  const base = `http://127.0.0.1:${apiPort}`;
  const auth = `Basic ${Buffer.from(`opencode:${env.OPENCODE_PASSWORD}`).toString("base64")}`;
  const request = apiRequest = async (path, method = "GET", body) => {
    const response = await fetch(`${base}${path}`, { method, headers: { authorization: auth, ...(body===undefined?{}:{"content-type":"application/json"}) },
      body:body===undefined?undefined:JSON.stringify(body),
      signal: AbortSignal.timeout(10000), redirect: "error" });
    assert.ok(response.ok, `Private API failed: ${method} ${path} (${response.status})`);
    return response.status === 204 ? undefined : response.json();
  };
  async function start() {
    child = spawn(binary, ["serve", "--hostname", "127.0.0.1", "--port", String(apiPort)], {
      cwd: project, env, stdio: ["ignore", "pipe", "pipe"], windowsHide: true,
    });
    // Foreground startup may print its password. Never persist or echo raw output.
    child.stdout.resume(); child.stderr.resume();
    exited = new Promise((ok, fail) => { child.once("error", fail); child.once("exit", ok); });
    await until(async () => {
      try {
        const info = await request("/api/info");
        assert.equal(info.pid, child.pid); assert.equal(info.version, "2.2.7");
        return true;
      } catch { return false; }
    }, "Private server readiness/PID failed");
  }
  stage = "private-server";
  await start();
  stage = "public-openapi";
  const spec = await request("/openapi.json");
  ownDeleteStatus=Number(Object.keys(spec.paths["/api/session/{sessionID}"].delete.responses).find(code=>/^2\d\d$/.test(code)));
  assert.ok(spec.paths["/api/plugin"]?.get);
  assert.ok(spec.paths["/api/location/reload"]?.post);
  stage = "private-location";
  const location = await request("/api/location");
  result.location = location;
  assert.equal(normalize(location.directory), normalize(project));
  assert.ok(typeof location.project?.id === "string");
  stage = "initial-plugin-isolation";
  const pluginList = async () => {
    const page = await request("/api/plugin");
    assert.equal(normalize(page.location.directory), normalize(project));
    assert.ok(Array.isArray(page.data));
    return page.data;
  };
  const initialPlugins = await pluginList();
  result.initialPlugins = initialPlugins.map(plugin => ({ id: plugin.id, status: plugin.state.status,
    sourceType: plugin.source.type }));
  assert.ok(initialPlugins.every(plugin => plugin.source.type === "builtin"));
  checks.push("private server PID/version and public routes verified; no inherited plugins");

  const token = `ainbox_${randomBytes(32).toString("hex")}`;
  let posts = 0;
  let reads = 0;
  let fixtureFailure = false;
  fixture = createServer(async (req, res) => {
    try {
      const send = (status, body) => { res.writeHead(status, { "content-type": "application/json" }); res.end(JSON.stringify(body)); };
      if (req.method === "POST" && req.url === "/v1/integrations") {
        let body = "";
        for await (const chunk of req) { body += chunk; assert.ok(body.length < 4096); }
        const draft = JSON.parse(body);
        assert.equal(draft.name, "OpenCode");
        assert.equal(draft.apiBaseUrl, `http://127.0.0.1:${providerPort}/`);
        posts++;
        send(201, { id: 1, token });
      } else if (req.method === "GET" && req.url === "/v1/integrations/current") {
        assert.equal(req.headers.authorization, `Bearer ${token}`);
        reads++;
        send(200, { id: 1, includeChildSessions:false, enabledSinceMillis:null });
      } else if (req.method === "GET" && req.url === "/v1/producers/current") {
        assert.equal(req.headers.authorization, `Bearer ${token}`);
        send(200,{id:1});
      } else if (req.method === "PUT" && req.url === "/v1/producers/current/action-connection") {
        assert.equal(req.headers.authorization, `Bearer ${token}`);
        let body="";for await(const chunk of req)body+=chunk;
        const draft=JSON.parse(body);assert.match(draft.routeKey,/^[a-f0-9]{64}$/);assert.match(draft.token,/^[a-f0-9]{64}$/);
        res.writeHead(204);res.end();
      } else { fixtureFailure = true; send(404, {}); }
    } catch { fixtureFailure = true; res.writeHead(500); res.end(); }
  });
  const coreBaseUrl = `http://127.0.0.1:${await listen(fixture)}/`;
  const profileId = `verify_${randomUUID()}`;
  const connectionKey = createHash("sha256").update(JSON.stringify([coreBaseUrl, profileId, providerPort,
    normalize(location.directory), null, location.project.id])).digest("hex");
  store = await openSecretStore(connectionKey, "publisher-token");
  if (await store.read() !== null) {
    store = undefined; // Never remove a preexisting entry, including an improbable reference collision.
    throw new Error("Fixture credential already exists");
  }
  callbackStore=await openSecretStore(connectionKey,"callback-key");
  if(await callbackStore.read()!==null){callbackStore=undefined;throw new Error("Fixture callback credential already exists");}
  const options = { enabled: false, coreBaseUrl, profileId, providerPort, sessions: ["ses_fixture_not_created"] };
  const writeConfig = () => writeFile(configPath, JSON.stringify({ ...baseConfig, plugins: [{ package: packageRoot, options }] }));
  const pluginActive = async () => {
    await until(async () => {
      const plugins = await pluginList();
      result.plugins = plugins.filter(plugin => plugin.source.type !== "builtin")
        .map(plugin => ({ id: plugin.id, status: plugin.state.status, sourceType: plugin.source.type,
          initialization:/AInbox initialization failed \(([a-zA-Z0-9_:]+)\)/.exec(plugin.state.error??"")?.[1] }));
      assert.ok(plugins.every(plugin => plugin.source.type === "builtin" ||
        (plugin.id === "ainbox" && plugin.source.type === "local" &&
          resolve(plugin.source.path) === resolve(packageRoot))));
      assert.ok(!plugins.some(plugin => plugin.state.status === "failed"), "Plugin loader reported failure");
      return plugins.some(plugin => plugin.id === "ainbox" && plugin.state.status === "active");
    }, "Plugin did not become active after configuration settled");
  };
  stage = "disabled-loader";
  await writeConfig();
  await request("/api/location/reload", "POST");
  await pluginActive();
  assert.equal(posts, 0); assert.equal(await store.read(), null);
  checks.push("actual entrypoint loads disabled without enrollment or credential");

  stage = "enabled-loader-keyring";
  options.enabled = true;
  await writeConfig();
  await request("/api/location/reload", "POST");
  await pluginActive();
  await until(async () => posts === 1 && await store.read() === token, "Plugin setup/keyring registration failed");
  assert.equal(fixtureFailure, false);
  const denied = await fetch(`http://127.0.0.1:${providerPort}/`, { signal: AbortSignal.timeout(5000) });
  assert.equal(denied.status, 401);
  checks.push("enabled real plugin registers fixture; native keyring write independently read by Node; callback listener rejects anonymous request");

  stage="actual-watch-session";
  ownSession=(await request("/api/session","POST",{title:"AInbox owned loader watch verification",location:{directory:project}})).data.id;
  const watch=(await request("/api/rpc/ainbox.watch/getWatch","POST",{input:{sessionID:ownSession}})).output;
  assert.equal(watch.sessionID,ownSession);assert.equal(watch.mode,"inherit");assert.equal(watch.enabled,true);
  result.watch={mode:watch.mode,enabled:watch.enabled};
   checks.push("real source getWatch for own native empty session confirms inherited global ON without model calls");
   const rpc=async(method,input)=>(await request(`/api/rpc/ainbox.watch/${method}`,"POST",{input:{sessionID:ownSession,...input}})).output;
   const global=await rpc("getGlobalWatch");assert.equal(global.enabled,true);
   const changed=await rpc("setGlobalWatch",{enabled:false,expectedRevision:global.revision});
   assert.equal(changed.enabled,false);assert.equal((await rpc("getWatch")).enabled,false);
   const explicit=await rpc("setWatchMode",{mode:"on",expectedRevision:watch.revision});assert.equal(explicit.enabled,true);
   checks.push("actual native RPC persists plugin global OFF, inherited session follows, explicit session ON overrides without AInbox policy API");

  stage = "reload-reuse";
  const previous = reads;
  await request("/api/location/reload", "POST");
  await pluginActive();
  await until(() => reads > previous, "No authenticated reuse after reload");
  assert.equal(posts, 1);
  checks.push("reload reuses protected token and public durable registration without reenrollment");

  stage = "restart-reuse";
  const beforeRestart = reads;
  await stop();
  await start();
  await request("/api/location");
  await pluginActive();
  await until(() => reads > beforeRestart, "No authenticated reuse after restart");
  assert.equal(posts, 1); assert.equal(fixtureFailure, false);
  checks.push("fresh OpenCode process reuses durable plugin identity and native keyring token");
  assert.equal((await rpc("getGlobalWatch")).enabled,false);
  assert.equal((await rpc("getWatch")).mode,"on");
  checks.push("plugin-owned global OFF and session override survive own native host restart");

  stage = "unload";
  options.enabled = false;
  await writeConfig();
  await request("/api/location/reload", "POST");
  await pluginActive();
  const probe = createSocketServer();
  try {
    await new Promise((ok, fail) => { probe.once("error", fail); probe.listen(providerPort, "127.0.0.1", ok); });
  } finally { await close(probe); }
  checks.push("disabling/unloading releases owned callback listener");
} catch (error) {
  result.failureKind = error.code ?? error.name;
  failure = `Verification failed at ${stage}; raw native/server diagnostics redacted`;
} finally {
  if(ownSession&&apiRequest){try{await apiRequest(`/api/session/${ownSession}`,"DELETE");result.ownSessionRemoved=true;}catch{failure??="Own session cleanup failed";}}
  let stopped = false;
  try { await stop(); stopped = true; } catch { failure ??= "Owned private server cleanup failed"; }
  try { await close(fixture); } catch { failure ??= "HTTP fixture cleanup failed"; }
  for(const ownedStore of [store,callbackStore].filter(Boolean)) {
    try {
      if(await ownedStore.read()!==null)await ownedStore.remove();
      assert.equal(await ownedStore.read(), null);
      checks.push("own temporary credential removed and absence checked");
    } catch { failure ??= "Temporary OS credential cleanup failed"; }
  }
  result.stage = stage;
  result.status = failure ? "failed" : "passed";
  result.checkedAt = new Date().toISOString();
  result.session = process.env.BOY_SCOUT_VERIFY_SESSION;
  if (root) {
    if (stagedName && stopped) {
      try {
        for (const name of await readdir(root)) {
          await rm(join(root, name), { recursive: true, force: true, maxRetries: 3 });
        }
      } catch { failure ??= "Private fixture files cleanup failed"; }
      result.status = failure ? "failed" : "passed";
    }
    await writeFile(join(root, "receipt.json"), JSON.stringify(result, null, 2));
  }
}
console.log(`${failure ? "FAIL" : "PASS"}: ${checks.length} isolated OpenCode loader checks`);
if (root) console.log(`Receipt: ${join(root, "receipt.json")}`);
if (failure) { console.error(failure); process.exitCode = 1; }
