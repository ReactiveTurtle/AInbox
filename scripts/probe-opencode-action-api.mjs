// Private installed API probe. Prompts are opt-in and always resume:false; never calls models/forms.
import assert from "node:assert/strict";
import { spawn, execFileSync } from "node:child_process";
import { randomBytes, createHash } from "node:crypto";
import { mkdir, mkdtemp, writeFile, readFile } from "node:fs/promises";
import { createServer } from "node:net";
import { isAbsolute, join, normalize } from "node:path";
import { setTimeout as delay } from "node:timers/promises";

if (!process.env.BOY_SCOUT_VERIFY_SESSION) throw new Error("Use invoke-verify.ps1");
const binary = process.argv[2];
assert.ok(binary && isAbsolute(binary), "Pass the installed executable's absolute path");
const admitNoResume = process.argv.includes("--admit-no-resume");
const guardNoResume = process.argv.includes("--guard-no-resume");
const promptMode = admitNoResume || guardNoResume;
assert.ok(!(admitNoResume && guardNoResume), "Choose one opt-in prompt mode");
assert.ok(process.argv.slice(3).every(value => ["--admit-no-resume", "--guard-no-resume"].includes(value)), "Unknown probe option");
const root = await mkdtemp(join(process.env.LOCALAPPDATA, "Temp/opencode/ainbox-action-api-"));
const result = { status: "failed", root, verificationSession: process.env.BOY_SCOUT_VERIFY_SESSION,
  workingConfigChanged: false, credentialStoreWrites: 0, realCoreCalls: 0, realTelegramCalls: 0,
  promptCalls: 0, modelCalls: 0, sessionsCreated: 0, sessionsRemoved: 0, requests: [] };
result.mode = guardNoResume ? "guard-no-resume" : admitNoResume ? "admit-no-resume" : "schema-only";
result.probeSha256 = createHash("sha256").update(await readFile(new URL(import.meta.url))).digest("hex");
const env = {};
for (const name of ["PATH", "SystemRoot", "WINDIR", "COMSPEC", "PATHEXT", "TEMP", "TMP", "LOCALAPPDATA", "APPDATA", "ProgramData"])
  if (process.env[name]) env[name] = process.env[name];
Object.assign(env, { HOME: join(root, "home"), USERPROFILE: join(root, "home"),
  XDG_CONFIG_HOME: join(root, "config"), XDG_DATA_HOME: join(root, "data"),
  XDG_CACHE_HOME: join(root, "cache"), XDG_STATE_HOME: join(root, "state"),
  OPENCODE_DB: join(root, "data/native.db"), OPENCODE_PASSWORD: randomBytes(32).toString("hex") });
const project = join(root, "project"), pkg = join(root, "package"), surfacePath = join(root, "plugin-surface.json");
const rpcID = "ainbox-action-api-probe";
const ownSessions = new Set();
const firstID = `msg_${randomBytes(16).toString("hex")}`;
const inputs = {
  first: { id: firstID, text: "  Own first поручение\n😀  ", metadata: { ainboxProbe: "ITR127", fixture: "first" } },
  firstChanged: { id: firstID, text: "Changed payload for own first ID", metadata: { ainboxProbe: "ITR127", fixture: "firstChanged" } },
  second: { id: `msg_${randomBytes(16).toString("hex")}`, text: "  Own second поручение\n💬  ", metadata: { ainboxProbe: "ITR127", fixture: "second" } },
  stale: { id: `msg_${randomBytes(16).toString("hex")}`, text: "Own known stale fixture", metadata: { ainboxProbe: "ITR128", phase: "stale" } },
  guarded: { id: `msg_${randomBytes(16).toString("hex")}`, text: "Own guard-checked fixture", metadata: { ainboxProbe: "ITR128", phase: "guarded" } },
  competitor: { id: `msg_${randomBytes(16).toString("hex")}`, text: "Own competing native HTTP input", metadata: { ainboxProbe: "ITR128", phase: "competitor" } },
};
let child, exited, request, sessionID, deleteStatus;
async function until(check, label) {
  const end = Date.now() + 30000;
  while (Date.now() < end) {
    if (await check()) return;
    if (child?.exitCode !== null && child?.exitCode !== undefined) throw new Error("Private host exited");
    await delay(100);
  }
  throw new Error(label);
}
function schemaClosure(spec, paths) {
  const selected = { openapi: spec.openapi, info: spec.info, paths, components: { schemas: {} } };
  const visit = value => {
    if (!value || typeof value !== "object") return;
    if (typeof value.$ref === "string" && value.$ref.startsWith("#/components/schemas/")) {
      const name = value.$ref.slice("#/components/schemas/".length).replaceAll("~1", "/").replaceAll("~0", "~");
      if (!Object.hasOwn(selected.components.schemas, name)) {
        assert.ok(Object.hasOwn(spec.components.schemas, name), "Missing referenced schema");
        selected.components.schemas[name] = spec.components.schemas[name];
        visit(spec.components.schemas[name]);
      }
    }
    for (const nested of Object.values(value)) visit(nested);
  };
  visit(paths);
  return selected;
}
try {
  const quote = value => String(value).replaceAll("'", "''");
  execFileSync("pwsh", ["-NoProfile", "-Command", `$ErrorActionPreference='Stop'
$sid=[Security.Principal.WindowsIdentity]::GetCurrent().User
$acl=New-Object Security.AccessControl.DirectorySecurity
$acl.SetAccessRuleProtection($true,$false);$acl.SetOwner($sid)
$acl.AddAccessRule((New-Object Security.AccessControl.FileSystemAccessRule($sid,'FullControl','ContainerInherit,ObjectInherit','None','Allow')))
Set-Acl -LiteralPath '${quote(root)}' -AclObject $acl`], { stdio: "pipe", timeout: 20000 });
  for (const directory of [project, pkg, env.HOME, join(env.XDG_CONFIG_HOME, "opencode"), env.XDG_DATA_HOME, env.XDG_CACHE_HOME, env.XDG_STATE_HOME])
    await mkdir(directory, { recursive: true });
  const command = args => execFileSync(binary, args, { cwd: project, env, encoding: "utf8", timeout: 20000, windowsHide: true });
  result.version = command(["--version"]).trim();
  assert.equal(result.version, "opencode v2.2.7", "Reassess probe for a different installed version");
  result.isolatedPaths = {};
  for (const name of ["home", "config", "data", "cache", "state", "db", "log"]) {
    const path = normalize(command(["debug", "paths", name]).trim());
    assert.ok(path.startsWith(normalize(root) + "\\"), `Path isolation: ${name}`);
    result.isolatedPaths[name] = path;
  }
  await writeFile(join(pkg, "package.json"), JSON.stringify({ name: rpcID, type: "module", exports: { ".": "./index.mjs" } }));
  await writeFile(join(pkg, "index.mjs"), `import {Plugin} from "@opencode/plugin";
import {Rpc} from "@opencode/plugin/rpc";
import {writeFileSync} from "node:fs";
const inputs=${JSON.stringify(inputs)};
const Probe=Rpc.define({id:${JSON.stringify(rpcID)},methods:{read:{
 input:{type:"object",properties:{sessionID:{type:"string"}},required:["sessionID"],additionalProperties:false},
 output:{type:"object",properties:{info:{type:"object"},context:{type:"array"}},required:["info","context"],additionalProperties:false}
}${promptMode ? `,admit:{
 input:{type:"object",properties:{sessionID:{type:"string"},fixture:{type:"string",enum:${JSON.stringify(guardNoResume ? ["stale", "guarded"] : ["first", "firstChanged", "second"])}}},required:["sessionID","fixture"],additionalProperties:false},
 output:{type:"object"}
}` : ""}${guardNoResume ? `,release:{
 input:{type:"object",properties:{competitorAdmitted:{type:"boolean"}},required:["competitorAdmitted"],additionalProperties:false},
 output:{type:"object",additionalProperties:false}
}` : ""}},events:{}});
export default Plugin.define({id:${JSON.stringify(rpcID)},async setup(ctx){
 const keys=value=>value!==null&&(typeof value==="object"||typeof value==="function")?Object.keys(value).filter(key=>!key.startsWith("_")&&!key.startsWith("$")).sort():[];
 const surface={version:ctx.app.version,location:ctx.location,sessionKeys:keys(ctx.session),
  methods:{prompt:typeof ctx.session.prompt,get:typeof ctx.session.get,context:typeof ctx.session.context,
   inbox:typeof ctx.session.inbox,message:typeof ctx.session.message,form:typeof ctx.session.form},
  hook:typeof ctx.session.hook,promptCalls:0,events:[]};
 const save=()=>writeFileSync(${JSON.stringify(surfacePath)},JSON.stringify(surface,null,2));save();
 const abort=new AbortController();
  ${promptMode ? `void(async()=>{for await(const event of ctx.event.subscribe({types:["session.inbox.enqueued","session.inbox.delivered","session.execution.started","session.execution.succeeded","session.execution.failed","session.step.started"],signal:abort.signal})){
  surface.events.push({type:event.type,sessionID:event.data.sessionID});save();
  }})().catch(()=>{if(!abort.signal.aborted){surface.streamError=true;save();}});` : ""}
 ${guardNoResume ? `let releaseGate;
 const gate=new Promise(resolve=>{releaseGate=resolve;});
 surface.guard={checks:[],laterHookEntered:false,released:false,fixtureStale:false};save();
 const guardRegistration=await ctx.session.hook("prompt",event=>{
  if(event.metadata?.ainboxProbe!=="ITR128")return;
  const phase=event.metadata.phase;
  const stale=phase==="stale"||surface.guard.fixtureStale;
  surface.guard.checks.push({phase,stale,keys:Object.keys(event).sort(),sessionID:event.sessionID,messageID:event.messageID});save();
  if(stale)throw new Error("ainbox_probe_known_stale");
 });
 const laterRegistration=await ctx.session.hook("prompt",async event=>{
  if(event.metadata?.ainboxProbe!=="ITR128"||event.metadata.phase!=="guarded")return;
  surface.guard.laterHookEntered=true;save();
  let timer;
  try{await Promise.race([gate,new Promise((_,fail)=>{timer=setTimeout(()=>fail(new Error("ainbox_probe_gate_timeout")),8000);})]);}
  finally{clearTimeout(timer);}
 });` : ""}
 const registration=await ctx.rpc.register(Probe,{read:async({sessionID})=>{
  const info=await ctx.session.get({sessionID});
  if(info.title!=="AInbox isolated action schema probe"||info.location.directory!==${JSON.stringify(project)})throw new Error("Not own fixture session");
  const context=await ctx.session.context({sessionID});
  return {info,context};
 }${promptMode ? `,admit:async({sessionID,fixture})=>{
  const info=await ctx.session.get({sessionID});
  if(info.title!=="AInbox isolated action schema probe"||info.location.directory!==${JSON.stringify(project)})throw new Error("Not own fixture session");
  surface.promptCalls++;save();
  try{
   const value=await ctx.session.prompt({sessionID,...inputs[fixture],resume:false,delivery:"queue"});
   return {ok:true,value};
  }catch(error){
   const name=typeof error?.name==="string"&&/^[A-Za-z0-9_.-]{1,80}$/.test(error.name)?error.name:"native_error";
   const tag=typeof error?._tag==="string"&&/^[A-Za-z0-9_.-]{1,80}$/.test(error._tag)?error._tag:"unclassified";
   return {ok:false,error:{name,tag}};
  }
 }` : ""}${guardNoResume ? `,release:async({competitorAdmitted})=>{
  surface.guard.fixtureStale=competitorAdmitted;surface.guard.released=true;save();releaseGate();return {};
 }` : ""}});
 return async()=>{abort.abort();${guardNoResume ? "releaseGate();await laterRegistration.dispose();await guardRegistration.dispose();" : ""}await registration.dispose();};
}});`);
  await writeFile(join(env.XDG_CONFIG_HOME, "opencode/opencode.json"), JSON.stringify({
    "$schema": "https://opencode.ai/config.json", update: "disable", snapshots: false,
    policies: [{ action: "provider.use", resource: "*", effect: "deny" }], plugins: [pkg] }));
  const socket = createServer(); await new Promise(ok => socket.listen(0, "127.0.0.1", ok));
  const port = socket.address().port; await new Promise(ok => socket.close(ok));
  const origin = `http://127.0.0.1:${port}`;
  const authorization = `Basic ${Buffer.from(`opencode:${env.OPENCODE_PASSWORD}`).toString("base64")}`;
  request = async (path, method = "GET", body, expected = 200) => {
    const ownID = [...ownSessions].find(id => path === `/api/session/${id}` || path.startsWith(`/api/session/${id}/`));
    const allowed = method === "GET" ? ["/api/info", "/openapi.json", "/api/plugin", "/api/location"].includes(path) ||
      (ownID && ["", "/context", "/inbox"].includes(path.slice(`/api/session/${ownID}`.length))) :
      (method === "POST" && (path === "/api/session" || path === `/api/rpc/${rpcID}/read` ||
        (promptMode && path === `/api/rpc/${rpcID}/admit`) ||
        (guardNoResume && path === `/api/rpc/${rpcID}/release`) ||
        (guardNoResume && ownID && path === `/api/session/${ownID}/prompt`))) ||
      (method === "DELETE" && ownID && path === `/api/session/${ownID}`);
    assert.ok(allowed, "Request outside probe allowlist");
    if (path.endsWith("/prompt")) {
      assert.deepEqual(body, { ...inputs.competitor, resume: false, delivery: "queue" }, "Only the fixed no-resume competitor is allowed");
      result.directPromptCalls = (result.directPromptCalls ?? 0) + 1;
    }
    const url = new URL(path, origin);
    url.searchParams.set("location[directory]", project);
    const response = await fetch(url, { method, redirect: "error", signal: AbortSignal.timeout(10000),
      headers: { authorization, ...(body === undefined ? {} : { "content-type": "application/json" }) },
      body: body === undefined ? undefined : JSON.stringify(body) });
    result.requests.push({ method, path, status: response.status });
    assert.equal(response.status, expected, `Native ${method} ${path}`);
    return response.status === 204 ? undefined : response.json();
  };
  child = spawn(binary, ["serve", "--hostname", "127.0.0.1", "--port", String(port)],
    { cwd: project, env, stdio: ["ignore", "pipe", "pipe"], windowsHide: true });
  child.stdout.resume(); child.stderr.resume();
  exited = new Promise((ok, fail) => { child.once("exit", ok); child.once("error", fail); });
  await until(async () => { try { return (await request("/api/info")).pid === child.pid; } catch { return false; } }, "Private host readiness failed");
  result.ownHostPID = child.pid;
  const spec = await request("/openapi.json");
  const success = (path, method) => {
    const codes = Object.keys(spec.paths[path][method].responses).filter(code => /^2\d\d$/.test(code));
    assert.equal(codes.length, 1, "Ambiguous success status"); return Number(codes[0]);
  };
  deleteStatus = success("/api/session/{sessionID}", "delete");
  const selected = {};
  for (const [path, methods] of [
    ["/api/session", ["post"]], ["/api/session/{sessionID}", ["get", "delete"]],
    ["/api/session/{sessionID}/prompt", ["post"]], ["/api/session/{sessionID}/context", ["get"]],
    ["/api/session/{sessionID}/inbox", ["get"]], ["/api/session/{sessionID}/message/{messageID}", ["get"]],
  ]) {
    selected[path] = {};
    for (const method of methods) {
      assert.ok(spec.paths[path]?.[method], `Missing public ${method} ${path}`);
      selected[path][method] = spec.paths[path][method];
    }
  }
  const closure = schemaClosure(spec, selected);
  const schemaFile = join(root, "selected-openapi.json");
  await writeFile(schemaFile, JSON.stringify(closure, null, 2));
  result.schema = { file: schemaFile, sha256: createHash("sha256").update(await readFile(schemaFile)).digest("hex"),
    paths: Object.keys(selected), schemas: Object.keys(closure.components.schemas).sort() };
  await until(async () => {
    const external = (await request("/api/plugin")).data.filter(item => item.source.type !== "builtin");
    assert.ok(external.every(item => item.id === rpcID), "Unexpected inherited plugin");
    return external.length === 1 && external[0].state.status === "active";
  }, "Sole fixture plugin did not activate");
  result.surface = JSON.parse(await readFile(surfacePath, "utf8"));
  assert.equal(result.surface.version, "2.2.7");
  assert.equal(normalize(result.surface.location.directory), normalize(project));
  for (const method of ["prompt", "get", "context"]) assert.equal(result.surface.methods[method], "function");
  sessionID = (await request("/api/session", "POST", { title: "AInbox isolated action schema probe", location: { directory: project } }, success("/api/session", "post"))).data.id;
  assert.match(sessionID, /^ses_[A-Za-z0-9_-]+$/); ownSessions.add(sessionID); result.sessionsCreated++;
  const info = (await request(`/api/session/${sessionID}`)).data;
  assert.equal(info.id, sessionID); assert.equal(normalize(info.location.directory), normalize(project));
  const contextEnvelope = await request(`/api/session/${sessionID}/context`);
  const inboxEnvelope = await request(`/api/session/${sessionID}/inbox`);
  const viaPlugin = (await request(`/api/rpc/${rpcID}/read`, "POST", { input: { sessionID } })).output;
  assert.deepEqual(viaPlugin.info, info);
  assert.deepEqual(viaPlugin.context, contextEnvelope.data);
  assert.deepEqual(viaPlugin.context, []);
  assert.deepEqual(inboxEnvelope.data, []);
  assert.equal(info.cost, 0);
  result.ownSession = { id: sessionID, info, httpContext: contextEnvelope, httpInbox: inboxEnvelope,
    pluginContextMatches: true, pluginInfoMatches: true };
  result.status = "schema-and-own-empty-session-verified-not-prompt-admission";
  if (admitNoResume) {
    const secondSession = (await request("/api/session", "POST", { title: "AInbox isolated action schema probe", location: { directory: project } }, success("/api/session", "post"))).data.id;
    assert.match(secondSession, /^ses_[A-Za-z0-9_-]+$/); ownSessions.add(secondSession); result.sessionsCreated++;
    assert.notEqual(secondSession, sessionID);
    const admit = async (id, fixture) => (await request(`/api/rpc/${rpcID}/admit`, "POST", { input: { sessionID: id, fixture } })).output;
    const [first, second] = await Promise.all([admit(sessionID, "first"), admit(secondSession, "second")]);
    result.admission = { first, second };
    for (const [value, id, fixture] of [[first, sessionID, "first"], [second, secondSession, "second"]]) {
      assert.equal(value.ok, true, "Own native admission failed");
      assert.equal(value.value.id, inputs[fixture].id);
      assert.equal(value.value.sessionID, id);
      assert.equal(value.value.type, "user"); assert.equal(value.value.delivery, "queue");
      assert.equal(value.value.payload.text, inputs[fixture].text);
      assert.deepEqual(value.value.payload.metadata, inputs[fixture].metadata);
    }
    result.admission.sameIDSamePayload = await admit(sessionID, "first");
    result.admission.sameIDChangedPayload = await admit(sessionID, "firstChanged");
    // Installed 2.2.7 returns the original input even for changed content at the
    // same ID. Pin the observation; a caller must compare the returned payload.
    assert.deepEqual(result.admission.sameIDSamePayload, first);
    assert.deepEqual(result.admission.sameIDChangedPayload, first);
    for (const [id, fixture] of [[sessionID, "first"], [secondSession, "second"]]) {
      const inbox = (await request(`/api/session/${id}/inbox`)).data;
      assert.equal(inbox.length, 1, "Expected one own undelivered input per session");
      assert.equal(inbox[0].id, inputs[fixture].id); assert.equal(inbox[0].sessionID, id);
      assert.equal(inbox[0].payload.text, inputs[fixture].text);
      assert.deepEqual(inbox[0].payload.metadata, inputs[fixture].metadata);
      const context = (await request(`/api/rpc/${rpcID}/read`, "POST", { input: { sessionID: id } })).output.context;
      assert.deepEqual(context, [], "resume:false must not deliver the input or run the agent");
      result.admission[`${fixture}PersistedInbox`] = inbox;
    }
    await until(async () => {
      const facts = JSON.parse(await readFile(surfacePath, "utf8"));
      return [...ownSessions].every(id => facts.events.some(event => event.type === "session.inbox.enqueued" && event.sessionID === id));
    }, "Own enqueued events not observed");
    await delay(250);
    const facts = JSON.parse(await readFile(surfacePath, "utf8"));
    result.surface = facts;
    result.promptCalls = facts.promptCalls;
    result.admission.events = facts.events;
    assert.equal(facts.streamError, undefined);
    assert.equal(facts.promptCalls, 4);
    assert.equal(facts.events.some(event => event.type !== "session.inbox.enqueued"), false, "No execution/delivery event is allowed");
    for (const id of ownSessions) {
      const session = (await request(`/api/session/${id}`)).data;
      assert.equal(session.cost, 0);
      assert.deepEqual(session.tokens, { input: 0, output: 0, reasoning: 0, cache: { read: 0, write: 0 } });
    }
    result.status = "native-admission-with-resume-false-verified-no-execution";
  }
  if (guardNoResume) {
    const raceSession = (await request("/api/session", "POST", { title: "AInbox isolated action schema probe", location: { directory: project } }, success("/api/session", "post"))).data.id;
    assert.match(raceSession, /^ses_[A-Za-z0-9_-]+$/); ownSessions.add(raceSession); result.sessionsCreated++;
    const admit = async (id, fixture) => (await request(`/api/rpc/${rpcID}/admit`, "POST", { input: { sessionID: id, fixture } })).output;
    const stale = await admit(sessionID, "stale");
    const staleInbox = (await request(`/api/session/${sessionID}/inbox`)).data;
    result.guard = { staleReply: stale, staleInbox,
      knownStaleWasBlocked: !stale.ok && !staleInbox.some(item => item.id === inputs.stale.id) };
    // Keep ownership of pending promises even if an observation fails, so cleanup
    // can release the fixture-only barrier before deleting its sessions.
    const guarded = admit(raceSession, "guarded");
    guarded.catch(() => {});
    await until(async () => JSON.parse(await readFile(surfacePath, "utf8")).guard.laterHookEntered, "Later fixture hook did not enter");
    let competitorDone = false;
    const competitor = request(`/api/session/${raceSession}/prompt`, "POST", { ...inputs.competitor, resume: false, delivery: "queue" })
      .then(reply => { competitorDone = true; return reply.data; });
    competitor.catch(() => {});
    const end = Date.now() + 1500;
    while (!competitorDone && Date.now() < end) await delay(50);
    result.guard.competitorCompletedWhileLaterHookPaused = competitorDone;
    if (competitorDone) {
      const inbox = (await request(`/api/session/${raceSession}/inbox`)).data;
      result.guard.inboxWhilePaused = inbox;
      assert.ok(inbox.some(item => item.id === inputs.competitor.id));
      assert.ok(!inbox.some(item => item.id === inputs.guarded.id));
    }
    await request(`/api/rpc/${rpcID}/release`, "POST", { input: { competitorAdmitted: competitorDone } });
    result.guard.guardedReply = await guarded;
    result.guard.competitorReply = await competitor;
    result.guard.raceInbox = (await request(`/api/session/${raceSession}/inbox`)).data;
    assert.equal(result.guard.competitorReply.id, inputs.competitor.id);
    assert.equal(result.guard.competitorReply.sessionID, raceSession);
    assert.equal(result.guard.competitorReply.payload.text, inputs.competitor.text);
    result.guard.checkedInputAdmittedAfterCompetingInput = competitorDone && result.guard.guardedReply.ok &&
      result.guard.raceInbox.some(item => item.id === inputs.guarded.id);
    for (const id of ownSessions) {
      assert.deepEqual((await request(`/api/rpc/${rpcID}/read`, "POST", { input: { sessionID: id } })).output.context, []);
      const info = (await request(`/api/session/${id}`)).data;
      assert.equal(info.cost, 0);
      assert.deepEqual(info.tokens, { input: 0, output: 0, reasoning: 0, cache: { read: 0, write: 0 } });
    }
    await delay(250);
    result.surface = JSON.parse(await readFile(surfacePath, "utf8"));
    result.promptCalls = result.surface.promptCalls + (result.directPromptCalls ?? 0);
    assert.equal(result.surface.streamError, undefined);
    assert.ok(result.surface.events.every(event => event.type === "session.inbox.enqueued"));
    result.status = "native-hook-boundary-observed-no-execution-not-an-atomic-guard";
  }
} catch (error) {
  result.error = String(error.message).replaceAll(env.OPENCODE_PASSWORD, "[REDACTED]"); process.exitCode = 1;
} finally {
  if (guardNoResume && request && ownSessions.size) {
    try { await request(`/api/rpc/${rpcID}/release`, "POST", { input: { competitorAdmitted: false } }); }
    catch { result.guardReleaseCleanupError = true; }
  }
  for (const id of ownSessions) {
    try { await request(`/api/session/${id}`, "DELETE", undefined, deleteStatus); result.sessionsRemoved++; }
    catch { result.cleanupError = "own_session_removal_failed"; process.exitCode = 1; }
  }
  if (child) {
    try {
      if (child.exitCode === null) child.kill();
      let timeout;
      try { await Promise.race([exited, new Promise((_, fail) => { timeout = setTimeout(() => fail(new Error("Own host exit timed out")), 10000); })]); }
      finally { clearTimeout(timeout); }
      result.ownHostStopped = true;
    } catch { result.hostCleanupError = true; process.exitCode = 1; }
  }
  if (process.exitCode) result.status = "failed";
  result.finished = new Date().toISOString();
  await writeFile(join(root, "receipt.json"), JSON.stringify(result, null, 2));
  console.log(`${result.status}: ${join(root, "receipt.json")}`);
}
