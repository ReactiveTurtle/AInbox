import assert from "node:assert/strict";
import { test } from "node:test";
import { createServer } from "node:http";
import { createServer as tcpServer } from "node:net";
import { randomBytes } from "node:crypto";
import { resolve } from "node:path";
import { startCompletionSource as startSource } from "../src/completion-source.mjs";
import { COMPLETION_EVENT_TYPES } from "../src/completion-bridge.mjs";
import { QUESTION_EVENT_TYPES } from "../src/question-bridge.mjs";
import { sessionInfo } from "./fixtures/session-info.mjs";

const emptyQuestions = async () => ({ listPending: async () => [], getForm: async () => { throw new Error("Unexpected native form read"); } });
const startCompletionSource = (ctx, options) => startSource(ctx, { openQuestions: emptyQuestions, ...options });

function channel() {
  const entries = [];
  let waiting;
  let previous;
  let closed = false;
  return {
    get closed() { return closed; },
    push(event) {
      assert.equal(closed, false);
      return new Promise(processed => {
        const entry = { event, processed };
        if (waiting) { const take = waiting; waiting = undefined; take(entry); }
        else entries.push(entry);
      });
    },
    close() {
      closed = true; previous?.(); previous = undefined;
      if (waiting) { waiting(null); waiting = undefined; }
      for (const entry of entries.splice(0)) entry.processed();
    },
    [Symbol.asyncIterator]() { return this; },
    async next() {
      previous?.(); previous = undefined;
      if (closed) return { done: true };
      const entry = entries.shift() ?? await new Promise(resolve => { waiting = resolve; });
      if (!entry) return { done: true };
      previous = entry.processed;
      return { value: entry.event, done: false };
    },
    async return() { this.close(); return { done: true }; },
  };
}
function memory() {
  const records = new Map();
  return { records, async get(key) { return structuredClone(records.get(key)); },
    async scan({prefix}) { return {entries: [...records].filter(([key]) => key.startsWith(prefix)).map(([key,value]) => ({key,value:structuredClone(value)}))}; },
    async set(key, value) { records.set(key, structuredClone(value)); } };
}
function vault() {
  const entries = new Map();
  const opened = [];
  return { entries, opened, async openSecrets(profile, purpose) {
    opened.push({ profile, purpose });
    const key = `${profile}/${purpose}`;
    return { async read() { return entries.get(key) ?? null; }, async write(value) { entries.set(key, value); } };
  } };
}
async function unusedPort() {
  const server = tcpServer();
  await new Promise(resolve => server.listen(0, "127.0.0.1", resolve));
  const port = server.address().port;
  await new Promise(resolve => server.close(resolve));
  return port;
}
async function canBind(port) {
  const server = tcpServer();
  await new Promise((resolve, reject) => { server.once("error", reject); server.listen(port, "127.0.0.1", resolve); });
  await new Promise(resolve => server.close(resolve));
}
async function core(t) {
  const token = `ainbox_${randomBytes(32).toString("hex")}`;
  const f = { posts: 0, gets: 0, events: [], states: new Map(), revoked: false, unavailable: false, loseRegistration: false, draft: null, token,
    retiredPolicyReads: 0,
    policy: { includeChildSessions: false, enabledSinceMillis: null }, policyStatus: 200, policyDisconnect: false, policyHang: false, beforePolicy: null };
  const server = createServer(async (req, res) => {
    res.setHeader("content-type", "application/json");
    if (req.url === "/v1/integrations" && req.method === "POST") {
      let raw = ""; for await (const chunk of req) raw += chunk;
      f.draft = JSON.parse(raw); f.posts++;
      if (f.loseRegistration) { req.socket.destroy(); return; }
      res.writeHead(201); res.end(JSON.stringify({ id: 1, token })); return;
    }
    if (req.headers.authorization !== `Bearer ${token}` || f.revoked) {
      res.writeHead(401); res.end("{}"); return;
    }
    if (req.url === "/v1/producers/current/completion-policy" && req.method === "GET") {
      f.retiredPolicyReads++; res.writeHead(404); res.end("{}"); return;
    }
    if (req.url === "/v1/producers/current" && req.method === "GET") {
      res.writeHead(200); res.end(JSON.stringify({id:1})); return;
    }
    if (req.url === "/v1/integrations/current" && req.method === "GET") {
      f.gets++;
      if (f.beforePolicy) await f.beforePolicy();
      if (f.policyDisconnect) { req.socket.destroy(); return; }
      if (f.policyHang) return;
      res.writeHead(f.policyStatus);
      res.end(JSON.stringify({ id: 1, name: "OpenCode", apiBaseUrl: f.draft.apiBaseUrl, createdAtMillis: 1, ...f.policy })); return;
    }
    if (req.url === "/v1/producers/current/action-connection" && req.method === "PUT") {
      let raw = ""; for await (const chunk of req) raw += chunk;
      f.callback = JSON.parse(raw); res.writeHead(204); res.end(); return;
    }
    if (req.url === "/v1/integrations/current/events" && req.method === "POST") {
      let raw = ""; for await (const chunk of req) raw += chunk;
      const event = JSON.parse(raw); f.events.push(event);
      if (f.unavailable) { res.writeHead(503); res.end("{}"); return; }
      const before = f.states.get(event.externalId);
      const state = before === "obsolete" || event.state === "obsolete" ? "obsolete" : "active";
      f.states.set(event.externalId, state);
      res.writeHead(before ? 200 : 201);
      res.end(JSON.stringify({ externalId: event.externalId, state, changed: !before })); return;
    }
    res.writeHead(404); res.end("{}");
  });
  await new Promise(resolve => server.listen(0, "127.0.0.1", resolve));
  t.after(() => new Promise(resolve => { server.close(resolve); server.closeAllConnections(); }));
  t.after(() => assert.equal(f.retiredPolicyReads,0,"Plugin must not consult retired AInbox completion policy"));
  f.baseUrl = `http://127.0.0.1:${server.address().port}/`;
  return f;
}
async function context(core, override = {}) {
  const stream = channel();
  const reads = [];
  const messageIDs = new Map();
  const push = stream.push.bind(stream);
  stream.push = event => {
    if (event.type === "session.step.ended" && typeof event.data?.assistantMessageID === "string") {
      const ids = messageIDs.get(event.data.sessionID) ?? new Set();
      ids.add(event.data.assistantMessageID); messageIDs.set(event.data.sessionID, ids);
    }
    return push(event);
  };
  const fixture = { stream, reads, async readMessage(input, requestOptions) {
    assert.ok(requestOptions.signal instanceof AbortSignal);
    return { id: input.messageID, type: "assistant", finish: "stop", time: { created: 1, completed: 2 },
      content: [{ type: "reasoning", text: "PRIVATE_REASONING" }, { type: "text", text: "Fixture final" }] };
  } };
  const ctx = {
    app: { version: "2.2.7" },
    location: { directory: resolve("artifacts/source-location"), workspaceID: "work_one", project: { id: "project_one" } },
    options: { enabled: true, profileId: "fixture-one", providerPort: await unusedPort(), sessions: ["ses_one"], coreBaseUrl: core.baseUrl },
    storage: memory(),
    session: { async get({ sessionID }, requestOptions) {
      assert.ok(requestOptions.signal instanceof AbortSignal);
      return sessionInfo(sessionID, ctx.location);
    }, async context(input, requestOptions) {
      reads.push(input);
      assert.ok(requestOptions.signal instanceof AbortSignal);
      const result = [];
      for (const messageID of messageIDs.get(input.sessionID) ?? ["msg_final"])
        result.push(await fixture.readMessage({ ...input, messageID }, requestOptions));
      return result;
    } },
    event: { subscribe(options) {
      assert.deepEqual(options.types, [...COMPLETION_EVENT_TYPES, ...QUESTION_EVENT_TYPES]);
      options.signal.addEventListener("abort", () => stream.close(), { once: true });
      return stream;
    } },
    ...override,
  };
  fixture.ctx = ctx;
  return fixture;
}
function native(ctx, type, seq, extra = {}) {
  return { id: `evt_${seq}`, type, durable: { aggregateID: "ses_one", seq },
    location: { directory: ctx.location.directory, workspaceID: ctx.location.workspaceID },
    data: { sessionID: "ses_one", ...extra } };
}
async function execution(f) {
  for (const event of [native(f.ctx, "session.execution.started", 1), native(f.ctx, "session.step.started", 2),
    native(f.ctx, "session.step.ended", 3, { assistantMessageID: "msg_final", finish: "stop" }), native(f.ctx, "session.execution.succeeded", 4)]) {
    await f.stream.push(event);
  }
}
async function start(t, f, secrets = vault(), extra = {}) {
  const diagnostics = [];
  const source = await startCompletionSource(f.ctx, { openSecrets: secrets.openSecrets, report: code => diagnostics.push(code), ...extra });
  t.after(() => source.close());
  await source.idle();
  return { source, secrets, diagnostics };
}

test("completion runtime enrolls its scoped callback and delivers a task to the original native session", async t => {
  const http = await core(t), f = await context(http), nativeCalls = [];
  f.ctx.session.get = async ({ sessionID }) => sessionInfo(sessionID, f.ctx.location);
  f.ctx.session.prompt = async input => {
    nativeCalls.push(input);
    return { id: input.id, sessionID: input.sessionID, type: "user", delivery: "queue",
      payload: { text: input.text, metadata: input.metadata } };
  };
  const originalContext = f.ctx.session.context;
  f.ctx.session.context = (input, options) => originalContext(input, options ?? { signal: AbortSignal.timeout(5000) });
  const { source } = await start(t, f);
  await execution(f); await source.idle();
  const event = http.events.find(event => event.state === "active");
  assert.ok(event); assert.match(http.callback.token, /^[a-f0-9]{64}$/);
  const body = { dispatchId: `dispatch_${"a".repeat(64)}`, externalId: event.externalId,
    sourceRef: event.sourceRef, action: { type: "newTask", text: "  Original session task\n😀  " } };
  const call = () => fetch(`${http.draft.apiBaseUrl}ainbox/v1/connections/${http.callback.routeKey}/actions`, {
    method: "POST", headers: { authorization: `Bearer ${http.callback.token}`, "content-type": "application/json" }, body: JSON.stringify(body) });
  assert.deepEqual(await (await call()).json(), { dispatchId: body.dispatchId, state: "accepted" });
  assert.deepEqual(await (await call()).json(), { dispatchId: body.dispatchId, state: "accepted" });
  assert.equal(nativeCalls.length, 1); assert.equal(nativeCalls[0].sessionID, "ses_one");
  assert.equal(nativeCalls[0].text, body.action.text);
});

test("disabled setup touches no credentials, listeners, storage or subscriptions", async () => {
  let opened = false;
  const source = await startCompletionSource({ options: {}, app: {} }, { openSecrets: async () => { opened = true; throw new Error("must not run"); } });
  await source.idle(); await source.close();
  assert.equal(opened, false);
});

function nativeForm(sessionID, id = "frm_one") {
  return { id, sessionID, title: "Выбор окружения", state: { status: "pending" }, fields: [
    { key: "target", type: "string", title: "Куда?", required: true, custom: false, options: [{ value: "stable-value", label: "Тест" }] },
    { key: "note", type: "string", title: "Комментарий", required: false },
    { key: "checks", type: "multiselect", title: "Проверки", required: false, custom: false, options: [{ value: "smoke", label: "Короткая" }] },
  ] };
}
const formEvent = (form, type = "form.created", extra = {}) => ({ id: `evt_${form.id}_${type.replaceAll(".", "_")}`, created: 1,
  type, data: type === "form.created" ? { form } : { sessionID: form.sessionID, id: form.id }, ...extra });
function nativeForms(...values) {
  const forms = new Map(values.map(value => [`${value.sessionID}:${value.id}`, value]));
  const f = { forms, unavailable: false, opens: 0, replies: [], loseReply: false };
  f.openQuestions = async () => {
    f.opens++;
    return { async listPending() {
      if (f.unavailable) throw new Error("Private forms unavailable");
      return [...forms.values()].filter(form => form.state.status === "pending").map(form => structuredClone(form));
    }, async getForm({ sessionID, formID }) {
      if (f.unavailable) throw new Error("Private forms unavailable");
      const form = forms.get(`${sessionID}:${formID}`);
      if (!form) throw new Error("No such form");
      return structuredClone(form);
    }, async reply(input) {
      f.replies.push(structuredClone(input));
      const form = forms.get(`${input.sessionID}:${input.formID}`);
      if (!form || form.state.status !== "pending") throw Object.assign(new Error("Settled"), { code: "native_question_stale" });
      form.state = { status: "answered", answer: structuredClone(input.answer) };
      if (f.loseReply) throw new Error("Uncertain fixture reply");
    } };
  };
  return f;
}
test("runtime startup snapshot publishes root/child questions with completion and child completion OFF", async t => {
  const http = await core(t), f = await context(http);
  await f.ctx.storage.set("ainbox/v1/opencode-completion-default", {version:1,enabled:false,revision:1,enabledSinceMillis:null});
  f.ctx.options.sessions = [];
  f.ctx.session.get = async ({ sessionID }) => sessionInfo(sessionID, f.ctx.location, "project_one", sessionID === "ses_child" ? { parentID: "ses_one" } : {});
  const forms = nativeForms(nativeForm("ses_one"), nativeForm("ses_child", "frm_child"));
  const { source } = await start(t, f, vault(), forms);
  assert.equal((await source.getWatch({ sessionID: "ses_one" })).enabled, false);
  assert.equal(http.policy.includeChildSessions, false);
  assert.equal(http.events.length, 2);
  assert.deepEqual(http.events.map(event => event.sourceRef.sessionId).sort(), ["ses_child", "ses_one"]);
  assert.ok(http.events.every(event => event.state === "active" && event.question));
  assert.deepEqual(http.events[0].question.fields.map(field => field.type), ["singleChoice", "text", "multipleChoice"]);
  assert.equal((await source.questionStatus()).pendingEvents, 0);
  assert.equal(forms.opens, 1);
});
test("built-in question shape without required publishes once with completion OFF and retains exact address", async t => {
  const http=await core(t),f=await context(http);
  await f.ctx.storage.set("ainbox/v1/opencode-completion-default",{version:1,enabled:false,revision:1,enabledSinceMillis:null});
  f.ctx.options.sessions=[];
  const value={id:"frm_builtin",sessionID:"ses_one",title:"Questions",metadata:{kind:"question",tool:{private:"NOT_A_CALLBACK"}},
    state:{status:"pending"},fields:[{key:"q0",title:"AInbox test",description:"Synthetic question",type:"string",custom:true,
      options:[{value:"first",label:"First",description:"One"},{value:"second",label:"Second",description:"Two"}]}]};
  const forms=nativeForms(value),{source}=await start(t,f,vault(),forms);
  assert.equal((await source.getWatch({sessionID:"ses_one"})).enabled,false);
  assert.equal(http.events.length,1);
  const active=http.events[0];
  assert.deepEqual(active.sourceRef,{projectId:"project_one",sessionId:"ses_one",requestId:"frm_builtin"});
  assert.equal(active.question.fields[0].required,false);assert.equal(active.question.fields[0].allowCustom,true);
  assert.deepEqual(active.question.fields[0].options,value.fields[0].options);
  assert.ok(!JSON.stringify(active).includes("NOT_A_CALLBACK"));
  await f.stream.push(formEvent(value));await source.idle();assert.equal(http.events.length,1);
  value.state={status:"answered",answer:{q0:"first"}};
  await f.stream.push(formEvent(value,"form.replied"));await source.idle();
  assert.equal(http.events[1].state,"obsolete");assert.equal(http.events[1].externalId,active.externalId);
});

test("runtime form events deduplicate, reject foreign location and publish terminal even when reads fail", async t => {
  const http = await core(t), f = await context(http), forms = nativeForms();
  const { source } = await start(t, f, vault(), forms);
  const value = nativeForm("ses_child", "frm_live"); forms.forms.set(`${value.sessionID}:${value.id}`, value);
  await f.stream.push(formEvent(value, "form.created", { location: { directory: resolve("artifacts/foreign") } }));
  await source.idle(); assert.equal(http.events.length, 0);
  await f.stream.push(formEvent(value)); await source.idle();
  await f.stream.push(formEvent(value)); await source.idle();
  assert.equal(http.events.length, 1); const id = http.events[0].externalId;
  forms.unavailable = true;
  await f.stream.push(formEvent(value, "form.replied")); await source.idle();
  assert.deepEqual(http.events[1], { externalId: id, state: "obsolete", reason: "answeredElsewhere" });
  assert.equal((await source.questionStatus()).pendingEvents, 0);
});
test("runtime restart reconciles a formerly published question without reviving or duplicating active", async t => {
  const http = await core(t), f = await context(http), value = nativeForm("ses_one"), forms = nativeForms(value), secrets = vault();
  const { source } = await start(t, f, secrets, forms);
  const id = http.events[0].externalId;
  await source.close();
  value.state = { status: "cancelled" };
  const next = await context(http);
  next.ctx.options = f.ctx.options; next.ctx.storage = f.ctx.storage;
  const reopened = await start(t, next, secrets, forms);
  assert.deepEqual(http.events.map(event => [event.externalId, event.state]), [[id, "active"], [id, "obsolete"]]);
  assert.equal(http.events[1].reason, "sourceClosed");
  assert.equal((await reopened.source.questionStatus()).pendingEvents, 0);
});
test("missing forms binding does not disable completion or invent obsolete questions", async t => {
  const http = await core(t), f = await context(http);
  const { source, diagnostics } = await start(t, f, vault(), { openQuestions: async () => { throw new Error("Private missing host"); } });
  await execution(f); await source.idle();
  assert.equal(http.events.length, 1); assert.deepEqual(http.events[0].completion, {});
  assert.ok(diagnostics.includes("native_questions_unavailable"));
  assert.equal((await source.questionStatus()).knownQuestions, 0);
});
test("transient native form failure retains pending and recovers on an event, never closes from absence", async t => {
  const http = await core(t), f = await context(http), forms = nativeForms();
  const { source } = await start(t, f, vault(), forms);
  const value = nativeForm("ses_one"); forms.forms.set(`${value.sessionID}:${value.id}`, value); forms.unavailable = true;
  await f.stream.push(formEvent(value)); await source.idle();
  assert.equal(http.events.length, 0); assert.equal((await source.questionStatus()).pendingReads, 1);
  forms.unavailable = false;
  await f.stream.push(formEvent(value)); await source.idle();
  assert.equal(http.events.length, 1); assert.equal(http.events[0].state, "active");
});
test("runtime callback answers the exact child question once, independent of completion and newTask", async t => {
  const http = await core(t), f = await context(http), forms = nativeForms(nativeForm("ses_child", "frm_child"));
  await f.ctx.storage.set("ainbox/v1/opencode-completion-default", {version:1,enabled:false,revision:1,enabledSinceMillis:null});
  f.ctx.session.get = async ({ sessionID }) => sessionInfo(sessionID, f.ctx.location, "project_one", { parentID: "ses_one" });
  f.ctx.session.prompt = async () => assert.fail("A question must never become a newTask");
  const { source } = await start(t, f, vault(), forms);
  const event = http.events.find(event => event.state === "active");
  const body = { dispatchId: `dispatch_${"b".repeat(64)}`, externalId: event.externalId, sourceRef: event.sourceRef,
    action: { type: "answerQuestion", answer: { target: "stable-value", note: "Точный child", checks: ["smoke"] } } };
  const url = `${http.draft.apiBaseUrl}ainbox/v1/connections/${http.callback.routeKey}/actions`;
  const call = () => fetch(url, { method: "POST", headers: { authorization: `Bearer ${http.callback.token}`, "content-type": "application/json" }, body: JSON.stringify(body) });
  assert.deepEqual(await (await call()).json(), { dispatchId: body.dispatchId, state: "accepted" });
  assert.deepEqual(await (await call()).json(), { dispatchId: body.dispatchId, state: "accepted" });
  assert.equal(forms.replies.length, 1);
  assert.deepEqual(forms.replies[0], { sessionID: "ses_child", formID: "frm_child", answer: body.action.answer });
  await f.stream.push(formEvent(forms.forms.get("ses_child:frm_child"), "form.replied")); await source.idle();
  assert.ok(http.events.some(item => item.externalId === event.externalId && item.state === "obsolete"));
});
test("runtime question callback rejects invalid answers and retains unknown without a second native application", async t => {
  const http = await core(t), f = await context(http), forms = nativeForms(nativeForm("ses_one"));
  f.ctx.session.get = async ({ sessionID }) => sessionInfo(sessionID, f.ctx.location);
  f.ctx.session.prompt = async () => assert.fail("Not a task");
  await start(t, f, vault(), forms);
  const event = http.events.find(event => event.state === "active");
  const body = { dispatchId: `dispatch_${"c".repeat(64)}`, externalId: event.externalId, sourceRef: event.sourceRef,
    action: { type: "answerQuestion", answer: { target: "unknown-option" } } };
  const url = `${http.draft.apiBaseUrl}ainbox/v1/connections/${http.callback.routeKey}/actions`;
  const call = () => fetch(url, { method: "POST", headers: { authorization: `Bearer ${http.callback.token}`, "content-type": "application/json" }, body: JSON.stringify(body) });
  assert.equal((await (await call()).json()).state, "rejected"); assert.equal(forms.replies.length, 0);
  body.dispatchId = `dispatch_${"d".repeat(64)}`;
  body.action.answer = { target: "stable-value", note: "Will be applied", checks: [] }; forms.loseReply = true;
  assert.equal((await (await call()).json()).state, "unknown");
  assert.equal((await (await call()).json()).state, "unknown");
  const receipt = await fetch(`${url}/${body.dispatchId}`, { headers: { authorization: `Bearer ${http.callback.token}` } });
  assert.equal((await receipt.json()).state, "unknown"); assert.equal(forms.replies.length, 1);
});

test("startup progress identifies a credential-store failure without opening a native subscription", async t => {
  const http = await core(t);
  const f = await context(http);
  const phases = [];
  await assert.rejects(startCompletionSource(f.ctx, {
    initializationProgress: phase => phases.push(phase),
    openSecrets: async () => { throw Object.assign(new Error("PRIVATE_NATIVE_SECRET"), { code: "AINBOX_SECRET_STORE_UNAVAILABLE" }); },
  }), error => error.code === "AINBOX_SECRET_STORE_UNAVAILABLE");
  assert.deepEqual(phases, ["configuration", "saved_state", "listener", "credential_store"]);
  assert.equal(http.posts, 0);
  await canBind(f.ctx.options.providerPort);
});

test("public setup registers, observes completion, publishes only final text and releases its listener", async t => {
  const http = await core(t);
  const f = await context(http);
  const { source, secrets } = await start(t, f);
  assert.equal(http.posts, 1);
  assert.deepEqual(http.draft, { name: "OpenCode", apiBaseUrl: `http://127.0.0.1:${f.ctx.options.providerPort}/` });
  assert.equal(secrets.opened[0].purpose, "publisher-token");
  await execution(f); await source.idle();
  assert.equal(http.events.length, 1);
  assert.equal(http.events[0].message, "Fixture final");
  assert.deepEqual(f.reads, [{ sessionID: "ses_one" }]);
  assert.equal((await source.status()).pendingEvents, 0);
  assert.ok(!JSON.stringify([...f.ctx.storage.records]).includes(http.token));
  assert.ok(!JSON.stringify([...f.ctx.storage.records]).includes("PRIVATE_REASONING"));
  await source.close();
  assert.equal(f.stream.closed, true);
  await canBind(f.ctx.options.providerPort);
});

test("actual public context surface handles location-less lifecycle and selects exact ID rather than latest assistant", async t => {
  const http = await core(t), f = await context(http);
  assert.equal(f.ctx.session.message, undefined);
  const calls = [];
  const message = (id, text) => ({ id, type: "assistant", finish: "stop", time: { created: 1, completed: 2 }, content: [{ type: "text", text }] });
  f.ctx.session.context = async (input, { signal }) => {
    calls.push(input); assert.ok(signal instanceof AbortSignal);
    return [message("msg_older", "PRIVATE_OTHER_MESSAGE"), message("msg_final", "Exact selected result"),
      message("msg_latest", "PRIVATE_LATEST_MESSAGE")];
  };
  const { source } = await start(t, f);
  for (const event of [native(f.ctx, "session.execution.started", 1),
    native(f.ctx, "session.step.ended", 2, { assistantMessageID: "msg_final", finish: "stop" }), native(f.ctx, "session.execution.succeeded", 3)]) {
    if (event.type !== "session.step.ended") delete event.location;
    await f.stream.push(event);
  }
  await source.idle();
  assert.deepEqual(calls, [{ sessionID: "ses_one" }]);
  assert.equal(http.events.length, 1); assert.equal(http.events[0].message, "Exact selected result");
  assert.equal(http.events[0].sourceRef.messageId, "msg_final");
  assert.doesNotMatch(JSON.stringify([...f.ctx.storage.records]), /PRIVATE_(OTHER|LATEST)_MESSAGE/);
});

test("invalid, compacted-away or duplicated exact native context message retains queue without latest-message fallback", async t => {
  const message = id => ({ id, type: "assistant", finish: "stop", time: { created: 1, completed: 2 }, content: [{ type: "text", text: "Wrong latest" }] });
  for (const result of [null, { data: [message("msg_final")] }, [message("msg_latest")], [message("msg_final"), message("msg_final")]]) {
    const http = await core(t), f = await context(http);
    const read = f.ctx.session.context;
    f.ctx.session.context = async () => result;
    const { source } = await start(t, f);
    await execution(f); await source.idle();
    assert.equal(http.events.length, 0); assert.equal((await source.status()).pendingReads, 1);
    f.ctx.session.context = read;
    await source.setWatchMode({ sessionID: "ses_one", mode: "inherit", expectedRevision: 0 });
    await source.idle();
    assert.equal(http.events.length, 1); assert.equal(http.events[0].sourceRef.messageId, "msg_final");
    assert.equal((await source.status()).pendingReads, 0);
    await source.close();
  }
});

test("two project sources share the configured listener but isolate watch, secrets, reads and unload", async t => {
  const httpA = await core(t);
  const httpB = await core(t);
  const a = await context(httpA);
  const b = await context(httpB);
  for (const f of [a,b]) await f.ctx.storage.set("ainbox/v1/opencode-completion-default", {version:1,enabled:false,revision:0,enabledSinceMillis:null});
  a.ctx.options.sessions = [];
  b.ctx.options.sessions = [];
  b.ctx.options.providerPort = a.ctx.options.providerPort;
  b.ctx.location = { directory: resolve("artifacts/source-location-b"), workspaceID: "work_b", project: { id: "project_b" } };
  b.ctx.session.get = async ({ sessionID }) => sessionInfo(sessionID, b.ctx.location, "project_b");
  const getMessageB = b.readMessage;
  b.readMessage = async (...args) => {
    const message = await getMessageB(...args);
    message.time.completed = Date.now() + 1000;
    return message;
  };
  const secrets = vault();
  let watchA, watchB;
  const sourceA = await startCompletionSource(a.ctx, { openSecrets: secrets.openSecrets, registerWatch: async h => { watchA = h; } });
  t.after(() => sourceA.close());
  const sourceB = await startCompletionSource(b.ctx, { openSecrets: secrets.openSecrets, registerWatch: async h => { watchB = h; } });
  t.after(() => sourceB.close());
  await sourceA.idle(); await sourceB.idle();
  assert.equal(httpA.posts, 1); assert.equal(httpB.posts, 1);
  assert.equal(httpA.draft.apiBaseUrl, httpB.draft.apiBaseUrl);
  assert.equal(secrets.opened.length, 2);
  assert.notEqual(secrets.opened[0].profile, secrets.opened[1].profile);
  assert.equal((await watchA.getWatch({ sessionID: "ses_one" })).enabled, false);
  assert.equal((await watchB.getWatch({ sessionID: "ses_one" })).enabled, false);
  const stateA = await watchA.getWatch({ sessionID: "ses_one" });
  await watchA.setWatch({ sessionID: "ses_one", enabled: true, expectedRevision: stateA.revision });
  assert.equal((await watchB.getWatch({ sessionID: "ses_one" })).enabled, false);
  // Even the same exact session ID must not permit reading an event from another location.
  await a.stream.push(native(b.ctx, "session.execution.started", 1));
  await sourceA.idle();
  assert.equal(a.reads.length, 0); assert.equal(b.reads.length, 0);
  assert.equal(httpA.events.length, 0); assert.equal(httpB.events.length, 0);
  await sourceA.close();
  assert.equal((await fetch(httpB.draft.apiBaseUrl)).status, 401);
  const stateB = await watchB.getWatch({ sessionID: "ses_one" });
  await watchB.setWatch({ sessionID: "ses_one", enabled: true, expectedRevision: stateB.revision });
  assert.equal((await watchB.getWatch({ sessionID: "ses_one" })).enabled, true);
  await execution(b); await sourceB.idle();
  assert.equal(httpA.events.length, 0);
  assert.equal(httpB.events.length, 1);
  assert.equal(httpB.events[0].sourceRef.projectId, "project_b");
  await sourceB.close();
  await canBind(a.ctx.options.providerPort);
});

test("plugin default is shared across two project runtimes, not AInbox policy; session exceptions remain isolated", async t => {
  const httpA=await core(t),httpB=await core(t),a=await context(httpA),b=await context(httpB);
  b.ctx.storage=a.ctx.storage;
  b.ctx.options.providerPort=a.ctx.options.providerPort;
  b.ctx.location={directory:resolve("artifacts/shared-default-b"),project:{id:"project_b"}};
  b.ctx.session.get=async({sessionID})=>sessionInfo(sessionID,b.ctx.location,"project_b");
  const {source:one}=await start(t,a),{source:two}=await start(t,b);
  assert.equal((await one.getGlobalWatch({sessionID:"ses_one"})).enabled,true);
  await one.setGlobalWatch({sessionID:"ses_one",enabled:false,expectedRevision:0});
  assert.equal((await two.getGlobalWatch({sessionID:"ses_one"})).enabled,false);
  assert.equal((await two.getWatch({sessionID:"ses_one"})).enabled,false);
  await one.setWatchMode({sessionID:"ses_one",mode:"on",expectedRevision:0});
  assert.equal((await one.getWatch({sessionID:"ses_one"})).enabled,true);
  assert.equal((await two.getWatch({sessionID:"ses_one"})).mode,"inherit");
  await assert.rejects(two.setGlobalWatch({sessionID:"ses_one",enabled:true,expectedRevision:0}),{code:"watch_conflict"});
  await two.setGlobalWatch({sessionID:"ses_one",enabled:true,expectedRevision:1});
  assert.equal((await one.getGlobalWatch({sessionID:"ses_one"})).revision,2);
  assert.equal((await two.getWatch({sessionID:"ses_one"})).enabled,true);
  assert.equal((await one.getWatch({sessionID:"ses_one"})).mode,"on");
  assert.equal(httpA.retiredPolicyReads+httpB.retiredPolicyReads,0);
});

test("public setup addresses metadata first: selected child and nested child suppressed, independent roots published", async t => {
  const http = await core(t);
  const f = await context(http);
  f.ctx.options.sessions = ["ses_one", "ses_child", "ses_nested", "ses_root"];
  const lookups = [];
  f.ctx.session.get = async ({ sessionID }, { signal }) => {
    assert.equal(signal.aborted, false);
    lookups.push(sessionID);
    return sessionInfo(sessionID, f.ctx.location, "project_one", sessionID === "ses_child" ? { parentID: "ses_one" }
      : sessionID === "ses_nested" ? { parentID: "ses_child" } : {});
  };
  const { source } = await start(t, f);
  for (const sessionID of ["ses_child", "ses_one", "ses_unselected", "ses_nested", "ses_root"]) {
    for (const [type, seq, extra] of [["session.execution.started", 1, {}], ["session.step.ended", 2,
      { assistantMessageID: "msg_final", finish: "stop" }], ["session.execution.succeeded", 3, {}]]) {
      const event = native(f.ctx, type, seq, extra);
      event.id = `evt_${sessionID}_${seq}`; event.data.sessionID = sessionID; event.durable.aggregateID = sessionID;
      await f.stream.push(event);
    }
  }
  await source.idle();
  assert.deepEqual(f.reads.map(r => r.sessionID), ["ses_one", "ses_unselected", "ses_root"]);
  assert.deepEqual(http.events.map(e => e.sourceRef.sessionId), ["ses_one", "ses_unselected", "ses_root"]);
  assert.ok(lookups.includes("ses_unselected"));
});

test("public setup reload rechecks queued active events before any child publication", async t => {
  const http = await core(t); http.unavailable = true;
  const f = await context(http);
  const first = await start(t, f);
  await execution(f); await first.source.idle();
  await first.source.close();
  const before = http.events.length;
  const reloaded = await context(http, { options: f.ctx.options, storage: f.ctx.storage });
  reloaded.ctx.session.get = async ({ sessionID }) => sessionInfo(sessionID, reloaded.ctx.location, "project_one", { parentID: "ses_parent" });
  http.unavailable = false;
  const second = await start(t, reloaded, first.secrets);
  assert.equal(http.events.length, before);
  assert.equal((await second.source.status()).pendingEvents, 1);
  assert.equal(reloaded.reads.length, 0);
  assert.ok(second.diagnostics.includes("child_session_excluded"));
});

test("public setup retains failed metadata reads on reload and excludes restored child tasks", async t => {
  const http = await core(t);
  const f = await context(http);
  f.ctx.session.get = async () => { throw new Error("PRIVATE_LOOKUP_FAILURE"); };
  const first = await start(t, f);
  await execution(f); await first.source.idle();
  assert.equal((await first.source.status()).pendingReads, 1);
  assert.equal(f.reads.length, 0); assert.equal(http.events.length, 0);
  await first.source.close();
  const reloaded = await context(http, { options: f.ctx.options, storage: f.ctx.storage });
  reloaded.ctx.session.get = async ({ sessionID }) => sessionInfo(sessionID, reloaded.ctx.location, "project_one", { parentID: "ses_parent" });
  const second = await start(t, reloaded, first.secrets);
  assert.equal((await second.source.status()).pendingReads, 1);
  assert.equal(reloaded.reads.length, 0); assert.equal(http.events.length, 0);
  assert.ok(!JSON.stringify([...f.ctx.storage.records]).includes("PRIVATE_LOOKUP_FAILURE"));
});

test("public metadata timeout retains the read and later native activity retries successfully", { timeout: 15000 }, async t => {
  const http = await core(t);
  const f = await context(http);
  let recover = false, lookupSignal;
  f.ctx.session.get = async ({ sessionID }, { signal }) => {
    if (recover) return sessionInfo(sessionID, f.ctx.location);
    lookupSignal = signal;
    return new Promise((_, reject) => signal.addEventListener("abort", () => reject(new Error("PRIVATE_TIMEOUT")), { once: true }));
  };
  const { source } = await start(t, f);
  await execution(f); await source.idle();
  assert.equal(lookupSignal.aborted, true);
  assert.equal(f.reads.length, 0); assert.equal(http.events.length, 0);
  assert.equal((await source.status()).pendingReads, 1);
  recover = true;
  await f.stream.push(native(f.ctx, "session.execution.started", 5)); await source.idle();
  assert.equal(f.reads.length, 1);
  assert.deepEqual(http.events.map(e => e.state), ["obsolete", "active"]);
  assert.deepEqual([...http.states.values()], ["obsolete"]);
  assert.equal((await source.status()).pendingReads, 0);
});

test("public metadata lookup is aborted on close without native final read or publication", async t => {
  const http = await core(t);
  const f = await context(http);
  let began, signal;
  const reading = new Promise(resolve => { began = resolve; });
  f.ctx.session.get = async (_input, options) => {
    signal = options.signal; began();
    return new Promise((_, reject) => signal.addEventListener("abort", () => reject(new Error("PRIVATE_ABORT")), { once: true }));
  };
  const { source } = await start(t, f);
  await execution(f); await reading;
  await source.close();
  assert.equal(signal.aborted, true);
  assert.equal(f.reads.length, 0); assert.equal(http.events.length, 0);
  assert.equal((await source.status()).pendingReads, 1);
});

test("reload reuses identity and stored current result; a new execution closes the exact old item", async t => {
  const http = await core(t);
  const f = await context(http);
  const first = await start(t, f);
  await execution(f); await first.source.idle();
  const id = http.events[0].externalId;
  await first.source.close();
  const reloaded = await context(http, { options: f.ctx.options, storage: f.ctx.storage });
  const second = await start(t, reloaded, first.secrets);
  assert.equal(http.posts, 1); assert.equal(http.gets, 1);
  await reloaded.stream.push(native(reloaded.ctx, "session.execution.succeeded", 4));
  await reloaded.stream.push(native(reloaded.ctx, "session.execution.started", 5));
  await second.source.idle();
  assert.equal(http.events.length, 2);
  assert.equal(http.events[1].state, "obsolete");
  assert.equal(http.events[1].externalId, id);
  assert.equal(http.states.get(id), "obsolete");
});

test("foreign session/location cannot trigger native reads or event publication through setup", async t => {
  const http = await core(t);
  const f = await context(http);
  const lookups = [];
  const getSession = f.ctx.session.get;
  f.ctx.session.get = async (...args) => { lookups.push(args[0].sessionID); return getSession(...args); };
  const { source, diagnostics } = await start(t, f);
  const foreign = native(f.ctx, "session.execution.succeeded", 1); foreign.data.sessionID = "ses_other";
  foreign.durable.aggregateID = "ses_other";
  const otherLocation = native(f.ctx, "session.execution.succeeded", 1); otherLocation.location.directory = resolve("artifacts/other-location");
  await f.stream.push(foreign); await f.stream.push(otherLocation); await source.idle();
  assert.deepEqual(lookups, []); assert.equal(f.reads.length, 0); assert.equal(http.events.length, 0);
  assert.equal(f.stream.closed, false); assert.deepEqual(diagnostics, []);
  await execution(f); await source.idle();
  assert.deepEqual(f.reads, [{ sessionID: "ses_one" }]);
  assert.deepEqual(http.events.map(event => event.sourceRef.sessionId), ["ses_one"]);
  assert.ok(lookups.length > 0 && lookups.every(sessionID => sessionID === "ses_one"));
});

test("malformed aggregate for an untracked session is ignored without closing the source or native/HTTP work", async t => {
  const http = await core(t);
  const f = await context(http);
  const lookups = [];
  const getSession = f.ctx.session.get;
  f.ctx.session.get = async (...args) => { lookups.push(args[0].sessionID); return getSession(...args); };
  const { source, diagnostics } = await start(t, f);
  const before = structuredClone([...f.ctx.storage.records]);
  const gets = http.gets;
  const foreign = native(f.ctx, "session.execution.succeeded", 1); foreign.data.sessionID = "ses_other";
  await f.stream.push(foreign); await source.idle();
  assert.equal(f.stream.closed, false); assert.deepEqual(diagnostics, []);
  assert.deepEqual(lookups, []); assert.deepEqual(f.reads, []); assert.deepEqual(http.events, []);
  assert.equal(http.posts, 1); assert.equal(http.gets, gets);
  assert.deepEqual([...f.ctx.storage.records], before);
  await execution(f); await source.idle();
  assert.deepEqual(f.reads, [{ sessionID: "ses_one" }]);
  assert.deepEqual(http.events.map(event => event.sourceRef.sessionId), ["ses_one"]);
  assert.ok(lookups.length > 0 && lookups.every(sessionID => sessionID === "ses_one"));
});

test("malformed aggregate for a tracked session closes the source with a redacted diagnostic and no publication", { timeout: 5000 }, async t => {
  const http = await core(t);
  const f = await context(http);
  const lookups = [];
  f.ctx.session.get = async ({ sessionID }) => { lookups.push(sessionID); throw new Error("must not read metadata"); };
  const diagnostics = [], secrets = vault();
  let disposed = 0, acknowledgeDisposal;
  const automaticClose = new Promise(resolve => { acknowledgeDisposal = resolve; });
  const source = await startCompletionSource(f.ctx, {
    openSecrets: secrets.openSecrets, report: code => diagnostics.push(code),
    registerWatch: async () => ({ async dispose() { disposed++; acknowledgeDisposal(); } }),
  });
  t.after(() => source.close());
  await source.idle();
  const before = structuredClone([...f.ctx.storage.records]);
  const gets = http.gets;
  const malformed = native(f.ctx, "session.execution.succeeded", 1);
  malformed.durable.aggregateID = "PRIVATE_FOREIGN_AGGREGATE";
  malformed.data.privateText = "PRIVATE_EVENT_TEXT";
  // Iterator return acknowledges push before the source catch; disposal follows its diagnostic.
  await f.stream.push(malformed);
  await automaticClose;
  assert.equal(f.stream.closed, true);
  await source.close();
  assert.equal(disposed, 1);
  assert.deepEqual(diagnostics, ["event_stream_or_storage_unavailable"]);
  assert.deepEqual(lookups, []); assert.deepEqual(f.reads, []); assert.deepEqual(http.events, []);
  assert.equal(http.posts, 1); assert.equal(http.gets, gets);
  assert.deepEqual([...f.ctx.storage.records], before);
  await canBind(f.ctx.options.providerPort);
});

test("new execution sends cleanup event while a native final read is still pending", async t => {
  const http = await core(t);
  let release;
  let began;
  const gate = new Promise(resolve => { release = resolve; });
  const reading = new Promise(resolve => { began = resolve; });
  const f = await context(http);
  f.readMessage = async (input, requestOptions) => {
    began();
    await Promise.race([gate, new Promise((_, reject) => {
      requestOptions.signal.addEventListener("abort", () => reject(new Error("Fixture aborted")), { once: true });
    })]);
    return { id: input.messageID, type: "assistant", finish: "stop", time: { created: 1, completed: 2 }, content: [{ type: "text", text: "Late fixture final" }] };
  };
  const { source } = await start(t, f);
  await execution(f); await reading;
  await f.stream.push(native(f.ctx, "session.execution.started", 5));
  // Wait only on the HTTP fixture, not the still pending native read.
  await new Promise((resolve, reject) => {
    const deadline = Date.now() + 2000;
    const check = () => http.events.length ? resolve() : Date.now() > deadline ? reject(new Error("Obsolescence was delayed by native read")) : setImmediate(check);
    check();
  });
  assert.equal(http.events[0].state, "obsolete");
  release(); await source.idle();
  assert.deepEqual(http.events.map(event => event.state), ["obsolete", "active"]);
  assert.deepEqual([...http.states.values()], ["obsolete"]);
});

test("outage keeps the queue and later native activity retries without another registration", async t => {
  const http = await core(t);
  const f = await context(http);
  const { source } = await start(t, f);
  http.unavailable = true;
  await execution(f); await source.idle();
  assert.equal((await source.status()).pendingEvents, 1);
  http.unavailable = false;
  await f.stream.push(native(f.ctx, "session.execution.started", 5)); await source.idle();
  assert.equal((await source.status()).pendingEvents, 0);
  assert.equal(http.posts, 1);
  assert.deepEqual([...http.states.values()], ["obsolete"]);
});

test("rapid consecutive executions drain all pending reads and leave only the newest result active", async t => {
  const http = await core(t);
  const f = await context(http);
  const { source } = await start(t, f);
  for (let run = 0; run < 8; run++) {
    const offset = run * 4;
    for (const event of [native(f.ctx, "session.execution.started", offset + 1), native(f.ctx, "session.step.started", offset + 2),
      native(f.ctx, "session.step.ended", offset + 3, { assistantMessageID: `msg_final_${run}`, finish: "stop" }),
      native(f.ctx, "session.execution.succeeded", offset + 4)]) await f.stream.push(event);
  }
  await source.idle();
  assert.equal(f.reads.length, 8);
  assert.equal(http.states.size, 8);
  assert.equal([...http.states.values()].filter(state => state === "active").length, 1);
  const active = http.events.filter(event => event.state === "active" && http.states.get(event.externalId) === "active");
  assert.equal(active.length, 1);
  assert.equal(active[0].sourceRef.messageId, "msg_final_7");
  assert.equal((await source.status()).pendingReads, 0);
  assert.equal((await source.status()).pendingEvents, 0);
});

test("401 during policy refresh stops the source before final reads instead of auto-enrolling", async t => {
  const http = await core(t);
  const f = await context(http);
  const { source, diagnostics } = await start(t, f);
  http.revoked = true;
  await f.stream.push(native(f.ctx,"session.execution.started",1)); await source.idle();
  await source.close();
  assert.equal(f.stream.closed, true);
  assert.equal(http.posts, 1);
  assert.ok(diagnostics.includes("revoked"));
  assert.equal((await source.status()).pendingEvents, 0); assert.equal(f.reads.length,0);
});

test("lost registration receipt is not retried; inherited completion cannot read without an authenticated policy", async t => {
  const http = await core(t); http.loseRegistration = true;
  const f = await context(http);
  const first = await start(t, f);
  await execution(f); await first.source.idle();
  assert.equal((await first.source.status()).pendingEvents, 0); assert.equal(f.reads.length,0);
  await first.source.close();
  http.loseRegistration = false;
  const reloaded = await context(http, { options: f.ctx.options, storage: f.ctx.storage });
  const second = await start(t, reloaded, first.secrets);
  assert.equal(http.posts, 1); assert.equal(http.events.length, 0);
  assert.ok(second.diagnostics.includes("registration_unknown"));
  assert.equal((await second.source.status()).pendingEvents, 0);
});

test("busy provider port is not taken over and does not create another registration or token", async t => {
  const http = await core(t);
  const f = await context(http);
  const busy = tcpServer(socket => socket.destroy());
  await new Promise(resolve => busy.listen(f.ctx.options.providerPort, "127.0.0.1", resolve));
  t.after(() => new Promise(resolve => busy.close(resolve)));
  const secrets = vault();
  await assert.rejects(() => startCompletionSource(f.ctx, { openSecrets: secrets.openSecrets }), { code: "EADDRINUSE" });
  assert.equal(http.posts, 0); assert.equal(secrets.opened.length, 0);
  assert.equal(busy.listening, true);
});

test("invalid selection or unverified version cannot initialize an enabled plugin", async t => {
  const http = await core(t);
  const valid = await context(http);
  for (const change of [{ app: { version: "2.2.8" } }, { options: { enabled: true, sessions: [] } },
    { options: { ...valid.ctx.options, sessions: ["not_a_session"] } },
    { options: { ...valid.ctx.options, sessions: ["ses_one", "ses_one"] } },
    { options: { ...valid.ctx.options, unknownWatchOption: true } },
    { options: { ...valid.ctx.options, retryIntervalMs: 2147483648 } },
    { options: { ...valid.ctx.options, retryIntervalMs: 0 } }]) {
    const f = await context(http, change);
    const secrets = vault();
    await assert.rejects(() => startCompletionSource(f.ctx, { openSecrets: secrets.openSecrets }), TypeError);
    assert.equal(secrets.opened.length, 0);
  }
  assert.equal(http.posts, 0);
});

test("secret-store initialization failure releases the reserved port without network enrollment", async t => {
  const http = await core(t);
  const f = await context(http);
  await assert.rejects(() => startCompletionSource(f.ctx, { openSecrets: async () => { throw new Error("Store unavailable"); } }));
  assert.equal(http.posts, 0);
  await canBind(f.ctx.options.providerPort);
});

test("public setup child policy uses authenticated reader before text and again before publication", async t => {
  const http = await core(t); http.policy = { includeChildSessions: true, enabledSinceMillis: 1 };
  const f = await context(http);
  f.ctx.session.get = async ({ sessionID }) => sessionInfo(sessionID, f.ctx.location, "project_one", { parentID: "ses_nested_parent" });
  const read = f.readMessage;
  f.readMessage = async (...args) => {
    assert.ok(http.gets >= 1); assert.equal(http.events.length, 0);
    return read(...args);
  };
  const { source } = await start(t, f);
  await execution(f); await source.idle();
  assert.equal(http.posts, 1); assert.ok(http.gets >= 2);
  assert.equal(http.events.length, 1); assert.equal(f.reads.length, 1);
  assert.ok(!JSON.stringify([...f.ctx.storage.records]).includes(http.token));
  assert.ok(!Object.hasOwn(http.events[0], "completedAtMillis"));
});

test("public setup OFF after final read prevents active POST; reenable fresh cutoff suppresses queued history", async t => {
  const http = await core(t); http.policy = { includeChildSessions: true, enabledSinceMillis: 1 };
  const f = await context(http);
  f.ctx.session.get = async ({ sessionID }) => sessionInfo(sessionID, f.ctx.location, "project_one", { parentID: "ses_parent" });
  const read = f.readMessage;
  f.readMessage = async (...args) => {
    http.policy = { includeChildSessions: false, enabledSinceMillis: null };
    return read(...args);
  };
  const first = await start(t, f); await execution(f); await first.source.idle();
  assert.equal(http.events.length, 0); assert.equal((await first.source.status()).pendingEvents, 1);
  const saved = [...f.ctx.storage.records].find(([key]) => key.endsWith("/completion"))[1].outbox[0].event;
  await first.source.close();
  http.policy = { includeChildSessions: true, enabledSinceMillis: 2 };
  const reloaded = await context(http, { options: f.ctx.options, storage: f.ctx.storage });
  reloaded.ctx.session.get = f.ctx.session.get;
  const second = await start(t, reloaded, first.secrets);
  assert.equal(http.events.length, 0); assert.equal(reloaded.reads.length, 0);
  const item = [...f.ctx.storage.records].find(([key]) => key.endsWith("/completion"))[1].outbox[0];
  assert.equal(item.suppressed, true); assert.deepEqual(item.event, saved);
  assert.equal((await second.source.status()).pendingEvents, 1); assert.equal(http.posts, 1);
});

test("public setup actual policy OFF, missing old-server fields, wrong ID and inconsistent fields fail closed", async t => {
  for (const policy of [{ includeChildSessions: false, enabledSinceMillis: null }, {},
    { id: 2, includeChildSessions: true, enabledSinceMillis: 1 }, { includeChildSessions: true, enabledSinceMillis: null },
    { includeChildSessions: false, enabledSinceMillis: 1 }]) {
    const http = await core(t); http.policy = policy;
    const f = await context(http);
    f.ctx.session.get = async ({ sessionID }) => sessionInfo(sessionID, f.ctx.location, "project_one", { parentID: "ses_parent" });
    const { source } = await start(t, f);
    await execution(f); await source.idle();
    assert.equal(f.reads.length, 0); assert.equal(http.events.length, 0);
    assert.equal((await source.status()).pendingReads, 1); assert.equal(http.posts, 1);
    await source.close();
  }
});

test("public setup child policy revocation closes source, never registers again", async t => {
  const http = await core(t);
  const f = await context(http);
  f.ctx.session.get = async ({ sessionID }) => sessionInfo(sessionID, f.ctx.location, "project_one", { parentID: "ses_parent" });
  const { source, diagnostics } = await start(t, f);
  http.policyStatus = 401;
  await execution(f); await source.idle(); await source.close();
  assert.equal(f.stream.closed, true); assert.ok(diagnostics.includes("revoked"));
  assert.equal(http.posts, 1); assert.equal(http.events.length, 0); assert.equal(f.reads.length, 0);
  assert.equal((await source.status()).pendingReads, 1);
});

test("public setup child policy disconnect retains read; later native event uses fresh cutoff, no history release", async t => {
  const http = await core(t); http.policyDisconnect = true;
  const f = await context(http);
  f.ctx.session.get = async ({ sessionID }) => sessionInfo(sessionID, f.ctx.location, "project_one", { parentID: "ses_parent" });
  const { source } = await start(t, f);
  await execution(f); await source.idle();
  assert.equal((await source.status()).pendingReads, 1); assert.equal(f.reads.length, 0);
  http.policyDisconnect = false; http.policy = { includeChildSessions: true, enabledSinceMillis: 2 };
  await f.stream.push(native(f.ctx, "session.step.ended", 5, { assistantMessageID: "msg_fresh", finish: "stop" }));
  await source.idle();
  // Only actual continuation authorizes this obsolete; the old final is never active.
  assert.ok(http.events.every(event => event.state === "obsolete"));
  assert.equal((await source.status()).pendingReads, 0);
  assert.equal(http.posts, 1);
});

test("public setup child policy timeout is bounded, roots remain publishable without policy", { timeout: 15000 }, async t => {
  const http = await core(t); http.policyHang = true;
  const f = await context(http); f.ctx.options.sessions.push("ses_root");
  f.ctx.session.get = async ({ sessionID }) => sessionInfo(sessionID, f.ctx.location, "project_one",
    sessionID === "ses_one" ? { parentID: "ses_parent" } : {});
  const { source } = await start(t, f);
  await execution(f);
  for (const [type, seq, data] of [["session.step.ended", 1, { assistantMessageID: "msg_root", finish: "stop" }],
    ["session.execution.succeeded", 2, {}]]) {
    const event = native(f.ctx, type, seq, data);
    event.id = `evt_root_${seq}`; event.data.sessionID = "ses_root"; event.durable.aggregateID = "ses_root";
    await f.stream.push(event);
  }
  await source.idle();
  assert.deepEqual(f.reads.map(item => item.sessionID), ["ses_root"]);
  assert.deepEqual(http.events.map(event => event.sourceRef.sessionId), ["ses_root"]);
  assert.equal((await source.status()).pendingReads, 1); assert.equal(http.posts, 1);
});

test("public setup closes an in-progress policy HTTP request without reading child text", async t => {
  const http = await core(t); http.policyHang = true;
  const f = await context(http);
  f.ctx.session.get = async ({ sessionID }) => sessionInfo(sessionID, f.ctx.location, "project_one", { parentID: "ses_parent" });
  let began;
  const started = new Promise(resolve => { began = resolve; });
  http.beforePolicy = async () => { began(); };
  const { source } = await start(t, f);
  await execution(f); await started;
  await source.close();
  assert.equal(f.reads.length, 0); assert.equal(http.events.length, 0); assert.equal(f.stream.closed, true);
  assert.equal((await source.status()).pendingReads, 1);
});

test("public fresh enrollment retries restored child read without timer or new native event", async t => {
  const http = await core(t);
  const f = await context(http);
  f.ctx.session.get = async () => { throw new Error("offline"); };
  const first = await start(t, f); await execution(f); await first.source.idle(); await first.source.close();
  // Simulate a distinct fresh installation retaining only this bound source snapshot,
  // not a lost-token recovery: new in-memory vault and no registration state/secret.
  const sourceEntry = [...f.ctx.storage.records].find(([key]) => key.endsWith("/completion"));
  const storage = memory(); await storage.set(...sourceEntry);
  const reloaded = await context(http, { options: f.ctx.options, storage });
  reloaded.ctx.session.get = async ({ sessionID }) => sessionInfo(sessionID, reloaded.ctx.location, "project_one", { parentID: "ses_parent" });
  http.policy = { includeChildSessions: true, enabledSinceMillis: 1 };
  const second = await start(t, reloaded);
  assert.equal(http.posts, 2); assert.equal(http.events.length, 1);
  assert.equal(reloaded.reads.length, 1); assert.equal((await second.source.status()).pendingReads, 0);
});

test("enabled source permits absent/empty seed and owns watch RPC registration disposal", async t => {
  for (const sessions of [undefined, []]) {
    const http = await core(t), f = await context(http), secrets = vault();
    await f.ctx.storage.set("ainbox/v1/opencode-completion-default", {version:1,enabled:false,revision:0,enabledSinceMillis:null});
    f.ctx.options.sessions = sessions;
    let handlers, disposed = 0;
    const source = await startCompletionSource(f.ctx, { openSecrets: secrets.openSecrets, registerWatch: async methods => {
      handlers = methods; return { async dispose() { disposed++; } };
    } });
    t.after(() => source.close()); await source.idle();
    assert.equal((await handlers.getWatch({ sessionID: "ses_one" })).enabled, false);
    await execution(f); await source.idle(); assert.equal(http.events.length, 0);
    const ack = await handlers.setWatch({ sessionID: "ses_one", enabled: true, expectedRevision: 0 });
    assert.equal(ack.revision, 1); assert.ok(ack.enabledSinceMillis > 0);
    await source.idle(); await source.close(); await source.close();
    assert.equal(disposed, 1); assert.equal(f.stream.closed, true); await canBind(f.ctx.options.providerPort);
    await assert.rejects(() => handlers.setWatch({ sessionID: "ses_one", enabled: false, expectedRevision: 1 }));
    assert.equal(http.posts, 1);
  }
});
