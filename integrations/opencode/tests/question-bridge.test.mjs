import assert from "node:assert/strict";
import { test } from "node:test";
import { resolve } from "node:path";
import { createServer } from "node:http";
import { createQuestionBridge, QuestionBridgeError } from "../src/question-bridge.mjs";
import { createEventPublisher } from "../src/event-publisher.mjs";
import { sessionInfo } from "./fixtures/session-info.mjs";

const location = { directory: resolve("artifacts/question-source-location"), workspaceID: "work_questions", project: { id: "project_one" } };
function form(sessionID = "ses_root", id = "frm_one") {
  return { id, sessionID, title: "Выбор окружения", metadata: { private: "NATIVE_METADATA_SECRET" }, state: { status: "pending" }, fields: [
    { key: "target", type: "string", title: "Куда?", required: true, custom: true,
      options: [{ value: " test ", label: "Тест" }, { value: "prod", label: "Рабочее" }] },
    { key: "comment", type: "string", title: "Комментарий", required: false },
    { key: "checks", type: "multiselect", title: "Проверки", required: true, custom: false,
      options: [{ value: "smoke", label: "Короткая" }] },
  ] };
}
function event(value, type = "form.created", extra = {}) {
  const { state, ...info } = value;
  return { id: "evt_question", created: 1, type,
    data: type === "form.created" ? { form: info } : { id: value.id, sessionID: value.sessionID,
      ...(type === "form.replied" ? { answer: { private: "PRIVATE_NATIVE_ANSWER" } } : {}) }, ...extra };
}
function fixture() {
  const records = new Map(), forms = new Map(), sessions = new Map();
  const f = { records, forms, sessions, writes: 0, formReads: 0, metadataReads: 0, failWrite: () => false,
    beforeForm: async () => {}, metadataUnavailable: false };
  const storage = { async get(key) { return structuredClone(records.get(key)); }, async set(key, state) {
    if (f.failWrite(state)) throw new Error("fixture storage unavailable");
    f.writes++; records.set(key, structuredClone(state));
  } };
  const config = { connectionKey: "fixture-question-binding", location, stateKey: "fixture/questions", storage,
    async getSession({ sessionID }) { f.metadataReads++; if (f.metadataUnavailable) throw new Error("unavailable");
      return sessions.get(sessionID) ?? sessionInfo(sessionID, location, "project_one", sessionID === "ses_child" ? { parentID: "ses_root" } : {}); },
    async getForm(input) { f.formReads++; const value = structuredClone(forms.get(`${input.sessionID}:${input.formID}`));
      await f.beforeForm(input); if (!value) throw new Error("404 does not prove closure"); return value; },
  };
  f.remember = value => { forms.set(`${value.sessionID}:${value.id}`, structuredClone(value)); return value; };
  f.bridge = createQuestionBridge(config); f.reopen = overrides => createQuestionBridge({ ...config, ...overrides });
  f.saved = () => records.get(config.stateKey);
  f.add = async value => { f.remember(value); return f.bridge.observe(event(value)); };
  return f;
}
const receipt = (value, state = value.state) => ({ externalId: value.externalId, state, changed: true });
async function publishAll(bridge) {
  const events = [];
  const result = await bridge.flush(async value => { events.push(value); return receipt(value); });
  return { events, result };
}
function gate() {
  let release, enter;
  return { waiting: new Promise(ok => { enter = ok; }), released: new Promise(ok => { release = ok; }),
    enter: () => enter(), release: () => release() };
}

test("root and child questions publish with exact addresses and no completion policy dependency", async () => {
  const f = fixture();
  for (const id of ["ses_root", "ses_child"]) await f.add(form(id, "frm_same"));
  await f.bridge.resolvePending();
  const { events, result } = await publishAll(f.bridge);
  assert.equal(result.blocked, false); assert.equal(events.length, 2);
  assert.notEqual(events[0].externalId, events[1].externalId);
  assert.deepEqual(events.map(item => item.sourceRef), [
    { projectId: "project_one", sessionId: "ses_root", requestId: "frm_same" },
    { projectId: "project_one", sessionId: "ses_child", requestId: "frm_same" },
  ]);
  assert.deepEqual(events[0].question.fields.map(field => field.type), ["singleChoice", "text", "multipleChoice"]);
  assert.equal(events[0].question.fields[0].options[0].value, " test ");
  assert.deepEqual(events.map(item=>item.sessionTitle),["Session ses_root","Session ses_child"]);
  assert.ok(!JSON.stringify([...f.records]).includes("NATIVE_METADATA_SECRET"));
});

test("question session title is captured once; renames and pre-title journals do not mutate old events", async () => {
  const f=fixture(),value=form();await f.add(value);await f.bridge.resolvePending();
  f.sessions.set(value.sessionID,sessionInfo(value.sessionID,location,"project_one",{title:"Renamed session"}));
  const first=(await publishAll(f.bridge)).events[0];assert.equal(first.sessionTitle,"Session ses_root");
  await f.bridge.invalidate();await f.bridge.resolvePending();
  assert.deepEqual((await publishAll(f.reopen())).events,[]);
  const old=fixture();await old.add(form());await old.bridge.resolvePending();
  const saved=old.saved();
  for(const record of Object.values(saved.questions))delete record.event.sessionTitle;
  for(const event of saved.outbox)delete event.sessionTitle;
  const events=(await publishAll(old.reopen())).events;
  assert.equal(events.length,1);assert.equal(Object.hasOwn(events[0],"sessionTitle"),false);
});

test("project snapshot is immutable through renames/reopen and metadata outages never block questions",async()=>{
  const f=fixture();let reads=0,context={title:"Exact project",iconText:"🧰"};
  const bridge=f.reopen({getProjectContext:async()=>{reads++;return context;}});
  const value=f.remember(form());await bridge.observe(event(value));await bridge.resolvePending();
  context={title:"Renamed project",iconText:"📁"};
  const first=(await publishAll(bridge)).events[0];assert.deepEqual(first.projectContext,{title:"Exact project",iconText:"🧰"});assert.equal(reads,1);
  const reopened=f.reopen({getProjectContext:async()=>{throw new Error("must not refresh immutable display");}});
  await reopened.invalidate();await reopened.resolvePending();assert.deepEqual((await publishAll(reopened)).events,[]);
  const old=fixture();await old.add(form());await old.bridge.resolvePending();
  const oldBridge=old.reopen({getProjectContext:async()=>({title:"Do not enrich old events",iconText:"📁"})});
  assert.equal(Object.hasOwn((await publishAll(oldBridge)).events[0],"projectContext"),false);
  const unavailable=fixture();const missing=unavailable.reopen({getProjectContext:async()=>{throw new Error("metadata unavailable");}});
  const next=unavailable.remember(form());await missing.observe(event(next));await missing.resolvePending();
  const published=(await publishAll(missing)).events;assert.equal(published.length,1);assert.equal(published[0].sourceRef.projectId,"project_one");
});

test("unrepresentable native session titles are omitted without truncating or changing the exact address", async () => {
  for(const title of ["", "x".repeat(241), "Line\nbreak"]){
    const f=fixture();f.sessions.set("ses_root",sessionInfo("ses_root",location,"project_one",{title}));
    await f.add(form());await f.bridge.resolvePending();
    const event=(await publishAll(f.bridge)).events[0];
    assert.equal(Object.hasOwn(event,"sessionTitle"),false);assert.equal(event.sourceRef.sessionId,"ses_root");
  }
});

test("foreign envelope, native location/project and unavailable scope cannot admit a request", async () => {
  const f = fixture(), value = f.remember(form());
  assert.equal((await f.bridge.observe(event(value, "form.created", { location: { directory: resolve("artifacts/foreign") } }))).accepted, false);
  assert.equal(f.metadataReads, 0);
  f.sessions.set(value.sessionID, sessionInfo(value.sessionID, { ...location, workspaceID: "foreign" }));
  assert.equal((await f.bridge.observe(event(value))).accepted, false);
  f.sessions.set(value.sessionID, sessionInfo(value.sessionID, location, "project_foreign"));
  assert.equal((await f.bridge.observe(event(value))).accepted, false);
  f.sessions.clear(); f.metadataUnavailable = true;
  assert.equal((await f.bridge.observe(event(value))).accepted, false);
  assert.equal((await f.bridge.status()).knownQuestions, 0); assert.equal(f.writes, 0);
});

test("duplicate events, discovery and reopen keep one immutable stable event and no second publication", async () => {
  const f = fixture(), value = form();
  const first = await f.add(value); await f.bridge.observe(event(value)); await f.bridge.discover([value]);
  await f.bridge.resolvePending();
  assert.equal((await f.bridge.status()).pendingEvents, 1);
  const sent = await publishAll(f.bridge); assert.equal(sent.events[0].externalId, first.externalId);
  const reopened = f.reopen(); await reopened.invalidate(); await reopened.discover([value]); await reopened.resolvePending();
  assert.deepEqual((await publishAll(reopened)).events, []);
});

test("terminal-before-created is a tombstone; late pending snapshot cannot resurrect it", async () => {
  const f = fixture(), value = f.remember(form());
  await f.bridge.observe(event(value, "form.cancelled"));
  await f.bridge.observe(event(value)); await f.bridge.discover([value]); await f.bridge.resolvePending();
  const { events } = await publishAll(f.bridge);
  assert.deepEqual(events.map(item => [item.state, item.reason]), [["obsolete", "sourceClosed"]]);
  await f.bridge.observe(event(value, "form.replied")); assert.equal((await f.bridge.status()).pendingEvents, 0);
  assert.ok(!JSON.stringify([...f.records]).includes("PRIVATE_NATIVE_ANSWER"));
});

test("confirmed native closure cancels unsent active and does not need later metadata availability", async () => {
  const f = fixture(), value = form(); await f.add(value); await f.bridge.resolvePending();
  f.metadataUnavailable = true;
  await f.bridge.observe(event(value, "form.replied"));
  const { events } = await publishAll(f.bridge);
  assert.equal(events.length, 1); assert.equal(events[0].reason, "answeredElsewhere");
  assert.ok(!JSON.stringify([...f.records]).includes("PRIVATE_NATIVE_ANSWER"));
});

test("missing/error/foreign form is unconfirmed, never obsolete; restored pending is retried", async () => {
  const f = fixture(), value = form(); await f.add(value);
  f.forms.clear(); await f.bridge.resolvePending();
  assert.equal((await f.bridge.status()).pendingReads, 1); assert.deepEqual((await publishAll(f.bridge)).events, []);
  f.remember({ ...value, sessionID: "ses_other" });
  f.forms.set(`${value.sessionID}:${value.id}`, form("ses_other"));
  await f.bridge.resolvePending(); assert.equal((await f.bridge.status()).pendingEvents, 0);
  f.remember(value); await f.bridge.resolvePending(); assert.equal((await publishAll(f.bridge)).events.length, 1);
});

test("form is rechecked immediately before active; answered/cancelled detail closes it without answer leakage", async () => {
  for (const status of ["answered", "cancelled"]) {
    const f = fixture(), value = form(); await f.add(value); await f.bridge.resolvePending();
    f.remember({ ...value, state: { status, answer: { private: "PRIVATE_NATIVE_ANSWER" }, message: "PRIVATE_CANCEL" } });
    const { events } = await publishAll(f.bridge);
    assert.equal(events.length, 1); assert.equal(events[0].state, "obsolete");
    assert.ok(!JSON.stringify([...f.records]).includes("PRIVATE_"));
  }
});

test("closure during an awaited native read wins over its stale pending result without a held storage lock", async () => {
  const f = fixture(), value = form(); await f.add(value);
  const blocked = gate(); f.beforeForm = async () => { blocked.enter(); await blocked.released; };
  const refreshing = f.bridge.resolvePending(); await blocked.waiting;
  await f.bridge.observe(event(value, "form.cancelled"));
  blocked.release(); await refreshing;
  assert.deepEqual((await publishAll(f.bridge)).events.map(item => item.state), ["obsolete"]);
});

test("begun active POST may finish after closure but is followed by obsolete and never retried as new active", async () => {
  const f = fixture(), value = form(); await f.add(value); await f.bridge.resolvePending();
  const blocked = gate(), events = [];
  const flushing = f.bridge.flush(async item => { events.push(item); if (item.state === "active") { blocked.enter(); await blocked.released; } return receipt(item); });
  await blocked.waiting;
  await f.bridge.observe(event(value, "form.replied"));
  blocked.release(); const result = await flushing;
  assert.equal(result.blocked, false); assert.deepEqual(events.map(item => item.state), ["active", "obsolete"]);
  assert.equal(events[0].externalId, events[1].externalId);
  assert.equal((await f.bridge.status()).pendingEvents, 0);
});

test("lost publication receipt and reopen retain the exact event for idempotent retry", async () => {
  const f = fixture(), value = form(); await f.add(value); await f.bridge.resolvePending();
  let first;
  assert.equal((await f.bridge.flush(async item => { first = item; throw new Error("lost receipt"); })).reason, "publish_unconfirmed");
  assert.equal((await f.bridge.status()).pendingEvents, 1);
  const { events } = await publishAll(f.reopen()); assert.deepEqual(events, [first]);
});

test("invalid receipts never acknowledge the queue", async () => {
  for (const wrong of [null, {}, { externalId: "foreign", state: "active", changed: true }, { state: "unknown", changed: true }, { state: "active" }]) {
    const f = fixture(); await f.add(form()); await f.bridge.resolvePending();
    assert.equal((await f.bridge.flush(async item => ({ externalId: item.externalId, ...wrong }))).reason, "invalid_receipt");
    assert.equal((await f.bridge.status()).pendingEvents, 1);
  }
});

test("failed acknowledgement persistence preserves publication for retry, not a second local identity", async () => {
  const f = fixture(); await f.add(form()); await f.bridge.resolvePending();
  const events = [];
  f.failWrite = state => state.outbox.length === 0;
  await assert.rejects(f.bridge.flush(async item => { events.push(item); return receipt(item); }), /storage unavailable/);
  f.failWrite = () => false;
  await f.reopen().flush(async item => { events.push(item); return receipt(item); });
  assert.equal(events.length, 2); assert.deepEqual(events[0], events[1]);
  assert.equal((await f.bridge.status()).knownQuestions, 1);
});

test("unsupported whole question is diagnosed without partial content/metadata or message heuristic fallback", async () => {
  const f = fixture(), value = form(); value.fields.push({ key: "secret", type: "integer", title: "UNSUPPORTED_PRIVATE_FIELD" });
  await f.add(value); await f.bridge.resolvePending();
  assert.deepEqual((await f.bridge.status()).diagnostics, ["unsupported_native_question"]);
  assert.deepEqual((await publishAll(f.bridge)).events, []);
  assert.ok(!JSON.stringify([...f.records]).includes("UNSUPPORTED_PRIVATE_FIELD"));
  assert.equal((await f.bridge.observe({ ...event(form()), type: "session.execution.started" })).accepted, false);
});

test("an empty pending snapshot is not a closure signal and never changes native/consumer state", async () => {
  const f = fixture(), value = form(); await f.add(value); await f.bridge.resolvePending(); await publishAll(f.bridge);
  await f.bridge.discover([]); await f.bridge.invalidate(); await f.bridge.resolvePending();
  assert.deepEqual((await publishAll(f.bridge)).events, []); assert.equal(f.saved().questions[Object.keys(f.saved().questions)[0]].terminal, null);
});

test("changed immutable form content is blocked and not silently rewritten", async () => {
  const f = fixture(), value = form(); await f.add(value); await f.bridge.resolvePending();
  const changed = structuredClone(value); changed.fields[0].options[0].label = "Different"; f.remember(changed);
  const { events, result } = await publishAll(f.bridge);
  assert.deepEqual(events, []); assert.equal(result.reason, "question_content_changed");
  assert.equal(f.saved().outbox[0].question.fields[0].options[0].label, "Тест");
});

test("future, foreign or damaged storage is preserved and never reset", async () => {
  for (const mutate of [state => { state.version = 2; }, state => { state.binding = "foreign"; },
    state => { state.questions[Object.keys(state.questions)[0]].event.question.fields[0].allowCustom = "false"; }]) {
    const f = fixture(); await f.add(form()); await f.bridge.resolvePending();
    const saved = structuredClone(f.saved()); mutate(saved); f.records.set("fixture/questions", saved);
    const before = JSON.stringify(saved), writes = f.writes;
    await assert.rejects(f.reopen().status(), error => error instanceof QuestionBridgeError && error.code === "state_binding_or_version_mismatch");
    assert.equal(JSON.stringify(f.saved()), before); assert.equal(f.writes, writes);
  }
});

test("core tombstone receipt cannot cause an automatic active replay", async () => {
  const f = fixture(), value = form(); await f.add(value); await f.bridge.resolvePending();
  await f.bridge.flush(async item => receipt(item, "obsolete"));
  assert.deepEqual((await f.bridge.status()).diagnostics, ["core_question_obsolete"]);
  await f.bridge.invalidate(); await f.bridge.resolvePending();
  assert.deepEqual((await f.bridge.status()).diagnostics, ["core_question_obsolete"]);
  assert.deepEqual((await publishAll(f.bridge)).events, []);
});

test("JSON object key order in storage is not a content or binding change", async () => {
  const f = fixture(); await f.add(form()); await f.bridge.resolvePending();
  const reorder = value => Array.isArray(value) ? value.map(reorder) : value !== null && typeof value === "object"
    ? Object.fromEntries(Object.entries(value).reverse().map(([key, item]) => [key, reorder(item)])) : value;
  f.records.set("fixture/questions", reorder(f.saved()));
  const { events, result } = await publishAll(f.reopen());
  assert.equal(result.blocked, false); assert.equal(events.length, 1);
  assert.deepEqual(events[0].question.fields.map(field => field.type), ["singleChoice", "text", "multipleChoice"]);
});

test("existing HTTP publisher carries exact question wire and retries lost acknowledgement with one stable identity", async t => {
  const f = fixture(), value = form(); await f.add(value); await f.bridge.resolvePending();
  const token = "ainbox_" + "0".repeat(64), received = [], admitted = new Map();
  let lost = false;
  const server = createServer(async (req, res) => {
    assert.equal(req.method, "POST"); assert.equal(req.url, "/v1/integrations/current/events");
    assert.equal(req.headers.authorization, `Bearer ${token}`);
    let raw = ""; for await (const chunk of req) raw += chunk;
    const item = JSON.parse(raw); received.push(item);
    const before = admitted.get(item.externalId);
    const state = before === "obsolete" || item.state === "obsolete" ? "obsolete" : "active";
    admitted.set(item.externalId, state);
    if (!lost) { lost = true; req.socket.destroy(); return; }
    res.writeHead(before ? 200 : 201, { "content-type": "application/json" });
    res.end(JSON.stringify({ externalId: item.externalId, state, changed: !before || state !== before }));
  });
  await new Promise(ok => server.listen(0, "127.0.0.1", ok));
  t.after(() => new Promise(ok => { server.close(ok); server.closeAllConnections(); }));
  const publisher = createEventPublisher({ coreBaseUrl: `http://127.0.0.1:${server.address().port}/`, token });
  assert.equal((await f.bridge.flush(publisher)).reason, "publish_unconfirmed");
  assert.equal(admitted.size, 1);
  assert.equal((await f.reopen().flush(publisher)).blocked, false);
  assert.deepEqual(received[0], received[1]);
  assert.equal(received[0].question.fields[0].allowCustom, true);
  assert.ok(!JSON.stringify(received).includes("NATIVE_METADATA_SECRET"));
  await f.bridge.observe(event(value, "form.replied"));
  await f.bridge.flush(publisher);
  assert.deepEqual(received.map(item => item.state), ["active", "active", "obsolete"]);
  assert.equal(admitted.size, 1); assert.equal([...admitted.values()][0], "obsolete");
});
