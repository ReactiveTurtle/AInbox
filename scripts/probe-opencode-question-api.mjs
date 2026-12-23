// Installed-version public plugin context and forms, on an isolated native host only.
// Own sessions/forms; no model, AInbox, Telegram or credential-store calls.
import assert from "node:assert/strict";
import { spawn, execFileSync } from "node:child_process";
import { randomBytes } from "node:crypto";
import { mkdir, mkdtemp, writeFile, readFile, copyFile } from "node:fs/promises";
import { createServer } from "node:net";
import { join, normalize } from "node:path";
import { fileURLToPath } from "node:url";
import { setTimeout as delay } from "node:timers/promises";
import { normalizeQuestion } from "../integrations/opencode/src/question-normalizer.mjs";
if (!process.env.BOY_SCOUT_VERIFY_SESSION) throw new Error("Use invoke-verify.ps1");
const binary = process.argv[2]; assert.ok(binary);
const inspectOnly = process.argv.includes("--inspect-only");
const httpForms = process.argv.includes("--http-forms");
assert.ok(!(inspectOnly && httpForms), "Choose one probe mode");
const repo = fileURLToPath(new URL("../", import.meta.url));
const root = await mkdtemp(join(process.env.LOCALAPPDATA, "Temp/opencode/ainbox-question-api-"));
const quote = value => String(value).replaceAll("'", "''");
execFileSync("pwsh", ["-NoProfile", "-Command", `$ErrorActionPreference='Stop'
$sid=[Security.Principal.WindowsIdentity]::GetCurrent().User
$acl=New-Object Security.AccessControl.DirectorySecurity
$acl.SetAccessRuleProtection($true,$false);$acl.SetOwner($sid)
$acl.AddAccessRule((New-Object Security.AccessControl.FileSystemAccessRule($sid,'FullControl','ContainerInherit,ObjectInherit','None','Allow')))
Set-Acl -LiteralPath '${quote(root)}' -AclObject $acl`], { stdio: "pipe", timeout: 20000 });
const result = { status: "failed", root, workingConfigChanged: false, credentialStoreWrites: 0,
  realCoreCalls: 0, realTelegramCalls: 0, modelCalls: 0, sessionsCreated: 0, sessionsRemoved: 0,
  mode: inspectOnly ? "inspect-only" : httpForms ? "http-forms" : "plugin-forms" };
const env = {};
for (const name of ["PATH", "SystemRoot", "WINDIR", "COMSPEC", "PATHEXT", "TEMP", "TMP", "LOCALAPPDATA", "APPDATA", "ProgramData"])
  if (process.env[name]) env[name] = process.env[name];
Object.assign(env, { HOME: join(root, "home"), USERPROFILE: join(root, "home"),
  XDG_CONFIG_HOME: join(root, "config"), XDG_DATA_HOME: join(root, "data"),
  XDG_CACHE_HOME: join(root, "cache"), XDG_STATE_HOME: join(root, "state"),
  OPENCODE_DB: join(root, "data/native.db"), OPENCODE_PASSWORD: randomBytes(32).toString("hex") });
const project = join(root, "project"), pkg = join(root, "package"), evidence = join(root, "api-shape.json");
let child, exited, request, sessionID, deleteStatus;
async function until(test, message) {
  const end = Date.now() + 30000;
  while (Date.now() < end) {
    if (await test()) return;
    if (child?.exitCode !== null && child?.exitCode !== undefined) throw new Error("Own native host exited");
    await delay(100);
  }
  throw new Error(message);
}
const observed = async () => { try { return JSON.parse(await readFile(evidence, "utf8")); } catch { return {}; } };
try {
  for (const directory of [project, pkg, env.HOME, join(env.XDG_CONFIG_HOME, "opencode"), env.XDG_DATA_HOME, env.XDG_CACHE_HOME, env.XDG_STATE_HOME]) await mkdir(directory, { recursive: true });
  const command = args => execFileSync(binary, args, { cwd: project, env, encoding: "utf8", timeout: 20000, windowsHide: true });
  assert.equal(command(["--version"]).trim(), "opencode v2.2.7");
  for (const name of ["home", "config", "data", "cache", "state", "db", "log"])
    assert.ok(normalize(command(["debug", "paths", name]).trim()).startsWith(normalize(root) + "\\"));
  await copyFile(join(repo, "integrations/opencode/src/question-normalizer.mjs"), join(pkg, "question-normalizer.mjs"));
  await writeFile(join(pkg, "package.json"), JSON.stringify({ name: "ainbox-question-api-probe", type: "module", exports: { ".": "./index.mjs" } }));
  await writeFile(join(pkg, "index.mjs"), `import {Plugin} from "@opencode/plugin";
import {writeFileSync} from "node:fs";
import {normalizeQuestion} from "./question-normalizer.mjs";
export default Plugin.define({id:"ainbox-question-api-probe",setup(ctx){
 const publicKeys=value=>value!==null&&(typeof value==="object"||typeof value==="function")?Object.keys(value).filter(key=>!key.startsWith("_")&&!key.startsWith("$")).sort():[];
 const facts={version:ctx.app.version,surface:{pendingList:typeof ctx.form?.list,sessionList:typeof ctx.session.form?.list,get:typeof ctx.session.form?.get,reply:typeof ctx.session.form?.reply,cancel:typeof ctx.session.form?.cancel},publicAPI:{context:publicKeys(ctx),session:publicKeys(ctx.session),app:publicKeys(ctx.app),experimental:publicKeys(ctx.experimental),namespaces:Object.fromEntries(publicKeys(ctx).filter(key=>typeof ctx[key]!=="function").map(key=>[key,publicKeys(ctx[key])]))},events:[]};
 const save=()=>writeFileSync(${JSON.stringify(evidence)},JSON.stringify(facts,null,2));save();
 const abort=new AbortController();
 void (async()=>{for await(const event of ctx.event.subscribe({types:["form.created","form.replied","form.cancelled"],signal:abort.signal})){
  const form=event.type==="form.created"?event.data.form:event.data;
  const observation={type:event.type,eventKeys:Object.keys(event),dataKeys:Object.keys(event.data),sessionID:form.sessionID,formID:form.id,location:event.location??null};
  try{
   if(!${JSON.stringify(httpForms)}){
   const detail=await ctx.session.form.get({sessionID:form.sessionID,formID:form.id});
   observation.detailStatus=detail.state?.status;
   const pending=await ctx.form.list();observation.pendingIsArray=Array.isArray(pending);observation.pendingCount=Array.isArray(pending)?pending.length:null;
   if(detail.state?.status==="pending"){
    const mapped=normalizeQuestion(detail,ctx.app.version);
    observation.mapping={sessionID:mapped.sourceRef.sessionId,formID:mapped.sourceRef.requestId,types:mapped.question.fields.map(field=>field.type)};
   }
   }
  }catch(error){observation.error=error.code??"native_probe_failed";}
  facts.events.push(observation);save();
 }} )().catch(()=>{if(!abort.signal.aborted){facts.streamError=true;save();}});
 return ()=>abort.abort();
}});`);
  await writeFile(join(env.XDG_CONFIG_HOME, "opencode/opencode.json"), JSON.stringify({
    "$schema": "https://opencode.ai/config.json", update: "disable", snapshots: false,
    policies: [{ action: "provider.use", resource: "*", effect: "deny" }], plugins: [pkg] }));
  const socket = createServer(); await new Promise(ok => socket.listen(0, "127.0.0.1", ok));
  const port = socket.address().port; await new Promise(ok => socket.close(ok));
  const origin = `http://127.0.0.1:${port}`;
  const authorization = `Basic ${Buffer.from(`opencode:${env.OPENCODE_PASSWORD}`).toString("base64")}`;
  request = async (endpoint, method = "GET", body, expected = 200) => {
    const response = await fetch(origin + endpoint, { method, redirect: "error", signal: AbortSignal.timeout(10000),
      headers: { authorization, "x-opencode-directory": encodeURIComponent(project), ...(body === undefined ? {} : { "content-type": "application/json" }) },
      body: body === undefined ? undefined : JSON.stringify(body) });
    assert.equal(response.status, expected, `Native ${method} ${endpoint}`);
    return response.status === 204 ? undefined : response.json();
  };
  child = spawn(binary, ["serve", "--hostname", "127.0.0.1", "--port", String(port)], { cwd: project, env, stdio: ["ignore", "pipe", "pipe"], windowsHide: true });
  child.stdout.resume(); child.stderr.resume();
  exited = new Promise((ok, fail) => { child.once("exit", ok); child.once("error", fail); });
  await until(async () => { try { return (await request("/api/info")).pid === child.pid; } catch { return false; } }, "Private host readiness failed");
  const spec = await request("/openapi.json");
  const success = (route, method) => {
    const codes = Object.keys(spec.paths[route][method].responses).filter(code => /^2\d\d$/.test(code));
    assert.equal(codes.length, 1); return Number(codes[0]);
  };
  deleteStatus = success("/api/session/{sessionID}", "delete");
  await until(async () => {
    const plugins = (await request("/api/plugin")).data.filter(item => item.source.type !== "builtin");
    assert.ok(plugins.every(item => item.id === "ainbox-question-api-probe"), "Unexpected inherited plugin");
    return plugins.length === 1 && plugins[0].state.status === "active";
  }, "Sole fixture plugin did not activate");
  const shape = await observed(); result.surface = shape.surface; result.publicAPI = shape.publicAPI;
  assert.equal(shape.version, "2.2.7");
  if (inspectOnly) result.status = "capabilities-recorded-not-a-forms-pass";
  else {
  if (!httpForms) for (const name of ["pendingList", "sessionList", "get", "reply", "cancel"]) assert.equal(shape.surface[name], "function", `Public ${name} unavailable`);
  sessionID = (await request("/api/session", "POST", { title: "AInbox isolated question API", location: { directory: project } }, success("/api/session", "post"))).data.id;
  result.sessionsCreated++;
  const formRoute = `/api/session/${sessionID}/form`;
  const expectedTypes = ["singleChoice", "text", "multipleChoice"];
  const detail = async id => (await request(`${formRoute}/${id}`)).data;
  const assertPending = async (id, expected) => {
    for (const route of ["/api/form", formRoute]) {
      const forms = (await request(route)).data;
      assert.ok(Array.isArray(forms), `Pending list envelope ${route}`);
      assert.equal(forms.some(form => form.id === id && form.sessionID === sessionID), expected, `Pending membership ${route}`);
    }
  };
  const checkPending = async id => {
    if (!httpForms) return;
    const value = await detail(id);
    assert.equal(value.id, id); assert.equal(value.sessionID, sessionID); assert.equal(value.state.status, "pending");
    const mapped = normalizeQuestion(value, "2.2.7");
    assert.deepEqual(mapped.sourceRef, { sessionId: sessionID, requestId: id });
    assert.deepEqual(mapped.question.fields.map(field => field.type), expectedTypes);
    await assertPending(id, true);
  };
  const create = async () => (await request(formRoute, "POST", { title: "Fixture question", fields: [
    { key: "target", type: "string", title: "Target", required: true, custom: false, options: [{ value: "test", label: "Test" }] },
    { key: "comment", type: "string", title: "Comment", required: false },
    { key: "checks", type: "multiselect", title: "Checks", required: false, custom: false, options: [{ value: "smoke", label: "Smoke" }] },
  ] }, success("/api/session/{sessionID}/form", "post"))).data;
  const created = await create();
  await checkPending(created.id);
  await until(async () => (await observed()).events?.some(item => item.type === "form.created" && item.formID === created.id), "Created event missing");
  const answer = { target: "test", comment: "Own isolated HTTP reply", checks: ["smoke"] };
  await request(`${formRoute}/${created.id}/reply`, "POST", { answer }, success("/api/session/{sessionID}/form/{formID}/reply", "post"));
  await until(async () => (await observed()).events?.some(item => item.type === "form.replied" && item.formID === created.id), "Replied event missing");
  if (httpForms) {
    const settled = await detail(created.id);
    assert.equal(settled.id, created.id); assert.equal(settled.sessionID, sessionID);
    assert.equal(settled.state.status, "answered"); assert.deepEqual(settled.state.answer, answer);
    await assertPending(created.id, false);
    result.httpReply = { detailStatus: settled.state.status, exactAnswer: true, removedFromPending: true };
  }
  const cancelled = await create();
  await checkPending(cancelled.id);
  await until(async () => (await observed()).events?.some(item => item.type === "form.created" && item.formID === cancelled.id), "Second created event missing");
  await request(`${formRoute}/${cancelled.id}`, "DELETE", undefined, success("/api/session/{sessionID}/form/{formID}", "delete"));
  await until(async () => (await observed()).events?.some(item => item.type === "form.cancelled" && item.formID === cancelled.id), "Cancelled event missing");
  if (httpForms) {
    const settled = await detail(cancelled.id);
    assert.equal(settled.id, cancelled.id); assert.equal(settled.sessionID, sessionID);
    assert.equal(settled.state.status, "cancelled"); await assertPending(cancelled.id, false);
    result.httpCancel = { detailStatus: settled.state.status, removedFromPending: true };
    result.httpPending = { locationList: true, sessionList: true, addressedDetail: true, mappedTypes: expectedTypes };
  }
  const facts = await observed();
  assert.equal(facts.streamError, undefined);
  for (const item of facts.events) {
    assert.equal(item.error, undefined); assert.equal(item.sessionID, sessionID);
    assert.ok([created.id, cancelled.id].includes(item.formID));
    if (httpForms) continue;
    assert.equal(item.pendingIsArray, true);
    if (item.type === "form.created") { assert.equal(item.detailStatus, "pending"); assert.deepEqual(item.mapping.types, expectedTypes); }
    else assert.equal(item.detailStatus, item.type === "form.replied" ? "answered" : "cancelled");
  }
  result.eventTypes = facts.events.map(item => item.type);
  assert.deepEqual(result.eventTypes, ["form.created", "form.replied", "form.created", "form.cancelled"]);
  result.status = "passed";
  }
} catch (error) { result.error = String(error.message).replaceAll(env.OPENCODE_PASSWORD, "[REDACTED]"); process.exitCode = 1; }
finally {
  if (request && sessionID) { try { await request(`/api/session/${sessionID}`, "DELETE", undefined, deleteStatus); result.sessionsRemoved++; } catch { result.cleanupError = true; process.exitCode = 1; } }
  if (child) { if (child.exitCode === null) child.kill(); await Promise.race([exited, delay(10000).then(() => { throw new Error("Own host exit timed out"); })]); }
  if (process.exitCode) result.status = "failed";
  await writeFile(join(root, "receipt.json"), JSON.stringify(result, null, 2));
  console.log(`${result.status}: ${join(root, "receipt.json")}`);
}
