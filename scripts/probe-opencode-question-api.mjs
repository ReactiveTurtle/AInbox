// Installed-version public plugin context and forms, on an isolated native host only.
// Own sessions/forms; no model, AInbox, Telegram or credential-store calls.
import assert from "node:assert/strict";
import { spawn, execFileSync } from "node:child_process";
import { randomBytes, createHash } from "node:crypto";
import { mkdir, mkdtemp, writeFile, readFile, copyFile } from "node:fs/promises";
import { createServer } from "node:net";
import { createServer as createHttpServer } from "node:http";
import { join, normalize } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { setTimeout as delay } from "node:timers/promises";
import { normalizeQuestion } from "../integrations/opencode/src/question-normalizer.mjs";
if (!process.env.BOY_SCOUT_VERIFY_SESSION) throw new Error("Use invoke-verify.ps1");
const binary = process.argv[2]; assert.ok(binary);
const inspectOnly = process.argv.includes("--inspect-only");
const questionCallback = process.argv.includes("--question-callback");
const sourceQuestions = process.argv.includes("--source-questions") || questionCallback;
const boundClient = process.argv.includes("--bound-client") || sourceQuestions;
const httpForms = process.argv.includes("--http-forms") || boundClient;
const requiredDefaults = process.argv.includes("--required-defaults");
assert.ok(!requiredDefaults || (httpForms && !sourceQuestions), "Default probe uses own native forms only");
const omitRequired = process.argv.includes("--omit-required");
assert.ok(!omitRequired || sourceQuestions, "Omission regression requires the source publication fixture");
assert.ok(!(inspectOnly && httpForms), "Choose one probe mode");
const repo = fileURLToPath(new URL("../", import.meta.url));
const packageIndex=process.argv.indexOf("--package-root");
const packageRoot=packageIndex<0?join(repo,"integrations/opencode"):normalize(process.argv[packageIndex+1]??"");
assert.ok(packageIndex<0||packageRoot.startsWith(normalize(join(repo,"artifacts/opencode-staging"))+"\\"),"Only a frozen local package may override the fixture source");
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
  mode: inspectOnly ? "inspect-only" : questionCallback ? "question-callback" : sourceQuestions ? "source-questions" : boundClient ? "bound-client" : httpForms ? "http-forms" : "plugin-forms" };
const env = {};
for (const name of ["PATH", "SystemRoot", "WINDIR", "COMSPEC", "PATHEXT", "TEMP", "TMP", "LOCALAPPDATA", "APPDATA", "ProgramData"])
  if (process.env[name]) env[name] = process.env[name];
Object.assign(env, { HOME: join(root, "home"), USERPROFILE: join(root, "home"),
  XDG_CONFIG_HOME: join(root, "config"), XDG_DATA_HOME: join(root, "data"),
  XDG_CACHE_HOME: join(root, "cache"), XDG_STATE_HOME: join(root, "state"),
  OPENCODE_DB: join(root, "data/native.db"), OPENCODE_PASSWORD: randomBytes(32).toString("hex") });
const project = join(root, "project"), pkg = join(root, "package"), evidence = join(root, "api-shape.json");
let child, exited, request, sessionID, childSessionID, deleteStatus;
let coreFixture;
let callbackBinding, providerBaseUrl;
const published = [], coreStates = new Map();
const fixtureToken = `ainbox_${randomBytes(32).toString("hex")}`;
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
  await copyFile(join(packageRoot, "src/question-normalizer.mjs"), join(pkg, "question-normalizer.mjs"));
  await writeFile(join(pkg, "package.json"), JSON.stringify({ name: "ainbox-question-api-probe", type: "module", exports: { ".": "./index.mjs" } }));
  await writeFile(join(pkg, "index.mjs"), `import {Plugin} from "@opencode/plugin";
import {writeFileSync} from "node:fs";
import {normalizeQuestion} from "./question-normalizer.mjs";
${boundClient ? `import {Rpc} from "@opencode/plugin/rpc";
import {createNativeQuestionClient} from ${JSON.stringify(pathToFileURL(join(packageRoot, "src/native-question-client.mjs")).href)};` : ""}
${sourceQuestions ? `import {startCompletionSource} from ${JSON.stringify(pathToFileURL(join(packageRoot, "src/completion-source.mjs")).href)};` : ""}
export default Plugin.define({id:"ainbox-question-api-probe",async setup(ctx){
 const publicKeys=value=>value!==null&&(typeof value==="object"||typeof value==="function")?Object.keys(value).filter(key=>!key.startsWith("_")&&!key.startsWith("$")).sort():[];
 const facts={version:ctx.app.version,surface:{pendingList:typeof ctx.form?.list,sessionList:typeof ctx.session.form?.list,get:typeof ctx.session.form?.get,reply:typeof ctx.session.form?.reply,cancel:typeof ctx.session.form?.cancel},publicAPI:{context:publicKeys(ctx),session:publicKeys(ctx.session),app:publicKeys(ctx.app),experimental:publicKeys(ctx.experimental),namespaces:Object.fromEntries(publicKeys(ctx).filter(key=>typeof ctx[key]!=="function").map(key=>[key,publicKeys(ctx[key])]))},events:[]};
 const save=()=>writeFileSync(${JSON.stringify(evidence)},JSON.stringify(facts,null,2));save();
 const abort=new AbortController();
 ${sourceQuestions ? `const secrets=new Map();
 const source=await startCompletionSource(ctx,{openSecrets:async(scope,purpose)=>({read:async()=>secrets.get(scope+":"+purpose)??null,write:async value=>{secrets.set(scope+":"+purpose,value);}}),report:()=>{}});` : ""}
 ${boundClient ? `let bound;
 const contract=Rpc.define({id:"ainbox.question-probe",methods:{run:{input:{type:"object",additionalProperties:true},output:{type:"object",additionalProperties:true}}},events:{}});
 const rpc=await ctx.rpc.register(contract,{run:async input=>{
  try{
   bound??=await createNativeQuestionClient({location:ctx.location,nativeVersion:ctx.app.version,signal:abort.signal});
   if(input.op==="list")return {data:await bound.listPending()};
   if(input.op==="get")return {data:await bound.getForm(input)};
   if(input.op==="reply"){await bound.reply(input);return {ok:true};}
   return {code:"invalid_probe_operation"};
  }catch(error){return {code:error.code??"probe_failed"};}
 }});` : ""}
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
  return async ()=>{abort.abort();${sourceQuestions ? "await source.close();" : ""}${boundClient ? "await rpc.dispose();" : ""}};
}});`);
  let sourceOptions;
  if (sourceQuestions) {
    coreFixture = createHttpServer(async (req, res) => {
      try {
        const send = (status, value) => { res.writeHead(status, { "content-type": "application/json" }); res.end(JSON.stringify(value)); };
        if (req.method === "POST" && req.url === "/v1/integrations") {
          let raw = ""; for await (const chunk of req) raw += chunk;
          providerBaseUrl = JSON.parse(raw).apiBaseUrl;
          send(201, { id: 1, token: fixtureToken }); return;
        }
        if (req.headers.authorization !== `Bearer ${fixtureToken}`) { send(401, {}); return; }
        if (req.method === "GET" && req.url === "/v1/integrations/current") { send(200, { id: 1, includeChildSessions: false, enabledSinceMillis: null }); return; }
        if (req.method === "GET" && req.url === "/v1/producers/current/completion-policy") { send(200, { enabled: false, revision: 1, enabledSinceMillis: null }); return; }
        if (req.method === "PUT" && req.url === "/v1/producers/current/action-connection") {
          let raw = ""; for await (const chunk of req) raw += chunk;
          callbackBinding = JSON.parse(raw); res.writeHead(204); res.end(); return;
        }
        if (req.method === "POST" && req.url === "/v1/integrations/current/events") {
          let raw = ""; for await (const chunk of req) { raw += chunk; assert.ok(raw.length < 65536); }
          const value = JSON.parse(raw); published.push(value);
          const previous = coreStates.get(value.externalId);
          const state = previous === "obsolete" || value.state === "obsolete" ? "obsolete" : "active";
          coreStates.set(value.externalId, state);
          send(previous ? 200 : 201, { externalId: value.externalId, state, changed: previous !== state }); return;
        }
        send(404, {});
      } catch { res.writeHead(500); res.end(); }
    });
    await new Promise(ok => coreFixture.listen(0, "127.0.0.1", ok));
    const reserve = createServer(); await new Promise(ok => reserve.listen(0, "127.0.0.1", ok));
    const providerPort = reserve.address().port; await new Promise(ok => reserve.close(ok));
    sourceOptions = { enabled: true, coreBaseUrl: `http://127.0.0.1:${coreFixture.address().port}/`,
      profileId: "private-question-source", providerPort, sessions: [], retryIntervalMs: 1000 };
  }
  await writeFile(join(env.XDG_CONFIG_HOME, "opencode/opencode.json"), JSON.stringify({
    "$schema": "https://opencode.ai/config.json", update: "disable", snapshots: false,
    policies: [{ action: "provider.use", resource: "*", effect: "deny" }], plugins: [sourceQuestions ? { package: pkg, options: sourceOptions } : pkg] }));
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
   if (boundClient) {
     // Own registration for official discover(), never read/write the working one.
     const state = join(env.XDG_STATE_HOME, "opencode"); await mkdir(state, { recursive: true });
     await writeFile(join(state, "service.json"), JSON.stringify({ id: randomBytes(16).toString("hex"),
       pid: child.pid, version: "2.2.7", url: origin, password: env.OPENCODE_PASSWORD }));
   }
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
   const bound = async input => {
     const value = (await request("/api/rpc/ainbox.question-probe/run", "POST", { input })).output;
     assert.equal(value.code, undefined, "Native bound-client operation failed");
     return value;
   };
   const callbackReply = async (targetSession, formID, answer) => {
     await until(async () => callbackBinding && published.some(event => event.state === "active" && event.sourceRef?.sessionId === targetSession && event.sourceRef.requestId === formID), "Question callback source not ready");
     const active = published.find(event => event.state === "active" && event.sourceRef?.sessionId === targetSession && event.sourceRef.requestId === formID);
     const dispatchId = `dispatch_${createHash("sha256").update(active.externalId).digest("hex")}`;
     const frame = { dispatchId, externalId: active.externalId, sourceRef: active.sourceRef, action: { type: "answerQuestion", answer } };
     const url = `${providerBaseUrl}ainbox/v1/connections/${callbackBinding.routeKey}/actions`;
     const invoke = async () => {
       const response = await fetch(url, { method: "POST", redirect: "error", signal: AbortSignal.timeout(10000),
         headers: { authorization: `Bearer ${callbackBinding.token}`, "content-type": "application/json" }, body: JSON.stringify(frame) });
       assert.equal(response.status, 200); return response.json();
     };
     assert.deepEqual(await invoke(), { dispatchId, state: "accepted" });
     assert.deepEqual(await invoke(), { dispatchId, state: "accepted" });
     const status = await fetch(`${url}/${dispatchId}`, { redirect: "error", headers: { authorization: `Bearer ${callbackBinding.token}` }, signal: AbortSignal.timeout(10000) });
     assert.equal(status.status, 200); assert.deepEqual(await status.json(), { dispatchId, state: "accepted" });
   };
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
     if (boundClient) {
       assert.deepEqual((await bound({ op: "get", sessionID, formID: id })).data, value);
       assert.ok((await bound({ op: "list" })).data.some(form => form.id === id && form.sessionID === sessionID));
     }
     if (sourceQuestions) await until(async () => published.some(event => event.state === "active" && event.sourceRef?.requestId === id && event.sourceRef.sessionId === sessionID), "Root question publication missing");
  };
  const create = async () => (await request(formRoute, "POST", { title: "Fixture question", fields: [
    { key: "target", type: "string", title: "Target", required: true, custom: false, options: [{ value: "test", label: "Test" }] },
    { key: "comment", type: "string", title: "Comment", required: false },
    { key: "checks", type: "multiselect", title: "Checks", required: false, custom: false, options: [{ value: "smoke", label: "Smoke" }] },
   ].map(field=>{if(omitRequired)delete field.required;return field;}) }, success("/api/session/{sessionID}/form", "post"))).data;
  const created = await create();
  await checkPending(created.id);
  await until(async () => (await observed()).events?.some(item => item.type === "form.created" && item.formID === created.id), "Created event missing");
  const answer = { target: "test", comment: "Own isolated HTTP reply", checks: ["smoke"] };
   if (questionCallback) await callbackReply(sessionID, created.id, answer);
   else if (boundClient) assert.equal((await bound({ op: "reply", sessionID, formID: created.id, answer })).ok, true);
   else await request(`${formRoute}/${created.id}/reply`, "POST", { answer }, success("/api/session/{sessionID}/form/{formID}/reply", "post"));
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
   if (boundClient) {
     const stale = (await request("/api/rpc/ainbox.question-probe/run", "POST", { input: { op: "reply", sessionID, formID: created.id, answer } })).output;
     assert.equal(stale.code, "native_question_stale");
     childSessionID = (await request("/api/session", "POST", { parentID: sessionID, title: "AInbox isolated child question", location: { directory: project } }, success("/api/session", "post"))).data.id;
     result.sessionsCreated++;
     const childRoute = `/api/session/${childSessionID}/form`;
     const childForm = (await request(childRoute, "POST", { title: "Child question", fields: [{ key: "note", type: "string", title: "Note", required: true }] }, success("/api/session/{sessionID}/form", "post"))).data;
     if (sourceQuestions) await until(async () => published.some(event => event.state === "active" && event.sourceRef?.requestId === childForm.id && event.sourceRef.sessionId === childSessionID), "Child question publication missing with completion OFF");
     const wrong = (await request("/api/rpc/ainbox.question-probe/run", "POST", { input: { op: "reply", sessionID, formID: childForm.id, answer: { note: "Wrong parent" } } })).output;
     assert.equal(wrong.code, "native_question_unavailable");
     assert.equal((await request(`${childRoute}/${childForm.id}`)).data.state.status, "pending");
     if (questionCallback) await callbackReply(childSessionID, childForm.id, { note: "Exact child answer" });
     else await bound({ op: "reply", sessionID: childSessionID, formID: childForm.id, answer: { note: "Exact child answer" } });
     assert.deepEqual((await request(`${childRoute}/${childForm.id}`)).data.state, { status: "answered", answer: { note: "Exact child answer" } });
     assert.equal((await bound({ op: "list" })).data.length, 0);
     result.boundClient = { officialDiscovery: true, exactHostPid: true, pluginProcess: true, pendingAndDetail: true,
       typedRootAnswer: true, exactChildAnswer: true, parentCannotAnswerChildForm: true, staleRefused: true };
   }
   if (sourceQuestions) {
     await until(async () => coreStates.size === 3 && [...coreStates.values()].every(state => state === "obsolete"), "Runtime question cleanup publications missing");
     const active = published.filter(event => event.state === "active");
     assert.equal(active.length, 3); assert.ok(active.every(event => event.question && !event.completion));
      assert.deepEqual(active.find(event => event.sourceRef.requestId === created.id).question.fields.map(field => field.type), expectedTypes);
      if(omitRequired){
        assert.ok(active.find(event=>event.sourceRef.requestId===created.id).question.fields.every(field=>field.required===false));
        result.omittedRequiredPublication=true;
      }
      if(process.argv.includes("--session-titles")){
        for(const event of active){
          const session=(await request(`/api/session/${event.sourceRef.sessionId}`)).data;
          assert.equal(event.sessionTitle,session.title);
        }
        result.exactNativeQuestionSessionTitles=true;
      }
     for (const event of active) assert.ok(published.some(item => item.externalId === event.externalId && item.state === "obsolete"));
     result.runtimePublication = { rootAndChild: true, completionOff: true, childCompletionOff: true, emptyCompletionSelection: true,
       active: active.length, obsolete: published.filter(event => event.state === "obsolete").length,
       normalizerTypes: expectedTypes, allThreeTerminalInCoreFixture: true };
     if (questionCallback) result.nativeCallback = { exactRootAndChildAnswers: true, repeatedDispatchAcceptedWithoutReapply: true,
       readOnlyReceiptChecked: true, ordinaryPromptCalls: 0 };
   }
   if(requiredDefaults){
     result.requiredDefaults=[];
     for(const type of ["string","multiselect"]){
       const observations={};
       for(const mode of ["omitted","true","false"]){
         const statuses={};
         for(const input of ["missing","empty"]){
           const field={key:"value",title:"Synthetic default probe",type,custom:true,
             options:[{value:"test",label:"Test"}],...(mode==="omitted"?{}:{required:mode==="true"})};
           const created=(await request(formRoute,"POST",{title:"Own required default probe",fields:[field]},success("/api/session/{sessionID}/form","post"))).data;
           assert.equal(Object.hasOwn(created.fields[0],"required"),mode!=="omitted");
           const answer=input==="missing"?{}:{value:type==="string"?"":[]};
           const response=await fetch(origin+`${formRoute}/${created.id}/reply`,{method:"POST",redirect:"error",signal:AbortSignal.timeout(10000),
             headers:{authorization,"x-opencode-directory":encodeURIComponent(project),"content-type":"application/json"},body:JSON.stringify({answer})});
           statuses[input]=response.status;await response.arrayBuffer();
           const detailNow=await detail(created.id);
           if(detailNow.state.status==="pending")await request(`${formRoute}/${created.id}/reply`,"POST",{answer:{value:type==="string"?"test":["test"]}},success("/api/session/{sessionID}/form/{formID}/reply","post"));
         }
         observations[mode]=statuses;
       }
       const effective=JSON.stringify(observations.omitted)===JSON.stringify(observations.true)?true:
         JSON.stringify(observations.omitted)===JSON.stringify(observations.false)?false:null;
       assert.notEqual(effective,null,"Omitted required must match an explicit native mode");
       assert.notDeepEqual(observations.true,observations.false,"Probe must distinguish required from optional");
       result.requiredDefaults.push({type,effectiveRequired:effective,statuses:observations});
     }
   }
   result.status = "passed";
  }
} catch (error) { result.error = String(error.message).replaceAll(env.OPENCODE_PASSWORD, "[REDACTED]"); process.exitCode = 1; }
finally {
  if (request && childSessionID) { try { await request(`/api/session/${childSessionID}`, "DELETE", undefined, deleteStatus); result.sessionsRemoved++; } catch { result.cleanupError = true; process.exitCode = 1; } }
  if (request && sessionID) { try { await request(`/api/session/${sessionID}`, "DELETE", undefined, deleteStatus); result.sessionsRemoved++; } catch { result.cleanupError = true; process.exitCode = 1; } }
  if (child) { if (child.exitCode === null) child.kill(); await Promise.race([exited, delay(10000).then(() => { throw new Error("Own host exit timed out"); })]); }
  if (coreFixture) await new Promise(ok => { coreFixture.close(ok); coreFixture.closeAllConnections(); });
  if (process.exitCode) result.status = "failed";
  await writeFile(join(root, "receipt.json"), JSON.stringify(result, null, 2));
  console.log(`${result.status}: ${join(root, "receipt.json")}`);
}
