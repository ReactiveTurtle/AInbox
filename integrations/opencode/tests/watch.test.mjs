import assert from "node:assert/strict";
import { test } from "node:test";
import { createHash } from "node:crypto";
import { resolve } from "node:path";
import { createCompletionBridge } from "../src/completion-bridge.mjs";
import { sessionInfo } from "./fixtures/session-info.mjs";
import { watchContract } from "../src/watch-contract.mjs";

const location = { directory: resolve("artifacts/watch-fixture"), workspaceID: "work_one", project: { id: "project_one" } };
const binding = JSON.stringify(["watch", location.directory, "work_one", "project_one"]);
const legacyBinding = JSON.stringify([...JSON.parse(binding), ["ses_one", "ses_two"]]);
const id = (namespace, session, event) => "completion_" + createHash("sha256").update(JSON.stringify([namespace, session, event])).digest("hex");
const receipt = event => ({ externalId: event.externalId, state: event.state, changed: true });
function native(type, seq, sessionID = "ses_one", extra = {}) {
  return { type, id: `evt_${sessionID}_${seq}`, location, durable: { aggregateID: sessionID, seq }, data: { sessionID, ...extra } };
}
function fixture(seed = []) {
  let state;
  const f = { completed: 101, child: false, completionPolicy: {enabled:false,revision:0,enabledSinceMillis:null}, policy: { includeChildSessions: false, enabledSinceMillis: null },
    metadata: [], reads: [], sent: [], beforeSession: async () => {}, beforeMessage: async () => {}, beforePolicy: async () => {} };
  f.storage = { async get() { return structuredClone(state); }, async set(_key, value) { state = structuredClone(value); } };
  f.snapshot = () => structuredClone(state);
  f.replace = value => { state = structuredClone(value); };
  f.create = (sessions = seed) => createCompletionBridge({ connectionKey: "watch", location, stateKey: "completion", sessionIDs: sessions,
     storage: f.storage, getSession: async ({ sessionID }) => {
      f.metadata.push(sessionID); await f.beforeSession();
      return sessionInfo(sessionID, location, "project_one", f.child ? { parentID: "ses_parent" } : {});
    }, getMessage: async ({ sessionID, messageID }) => {
      f.reads.push({ sessionID, messageID }); await f.beforeMessage();
      return { id: messageID, type: "assistant", finish: "stop", time: { created: 1, completed: f.completed },
        content: [{ type: "text", text: "Exact final" }] };
    }, getPolicy: async () => { await f.beforePolicy(); return structuredClone(f.policy); },
    getCompletionPolicy: async () => structuredClone(f.completionPolicy) });
  f.source = f.create();
  f.send = async event => { f.sent.push(event); return receipt(event); };
  return f;
}
async function complete(source, offset = 0, session = "ses_one") {
  await source.observe(native("session.execution.started", offset + 1, session));
  await source.observe(native("session.step.ended", offset + 2, session, { assistantMessageID: `msg_final_${offset}`, finish: "stop" }));
  await source.observe(native("session.execution.succeeded", offset + 3, session));
}
const watch = (source, sessionID = "ses_one") => source.getWatch({ sessionID });
const set = (source, enabled, expectedRevision, sessionID = "ses_one") => source.setWatch({ sessionID, enabled, expectedRevision });
test("RPC contract avoids unsupported regex keywords; bridge still rejects malformed session IDs before native reads", async () => {
  assert.doesNotMatch(JSON.stringify(watchContract), /"pattern"/);
  assert.deepEqual(watchContract.methods.getWatch.input.properties.sessionID, { type: "string", minLength: 5, maxLength: 200 });
  const f = fixture();
  for (const sessionID of ["ses_", "other_one", "ses_bad/id", "ses_" + "x".repeat(200)]) {
    await assert.rejects(() => watch(f.source, sessionID), { code: "session_unavailable" });
    await assert.rejects(() => set(f.source, true, 0, sessionID), { code: "session_unavailable" });
  }
  assert.deepEqual(f.metadata, []);
  assert.equal(f.snapshot(), undefined);
});
test("native events without location require addressed metadata only for selected or still-live owned sessions", async t => {
  t.mock.method(Date, "now", () => 100);
  const f = fixture();
  const unlocated = (type, seq, sessionID = "ses_one", extra = {}) => {
    const event = native(type, seq, sessionID, extra); delete event.location; return event;
  };
  assert.deepEqual(await f.source.observe(unlocated("session.execution.started", 1, "ses_unknown")), { accepted: false });
  assert.deepEqual(f.metadata, []); assert.equal(f.snapshot().sessions.ses_unknown, undefined);
  await watch(f.source, "ses_two"); f.metadata.length = 0;
  assert.deepEqual(await f.source.observe(unlocated("session.execution.started", 1, "ses_two")), { accepted: false });
  assert.deepEqual(f.metadata, []);
  await set(f.source, true, 0); f.metadata.length = 0;
  for (const event of [unlocated("session.execution.started", 1), unlocated("session.step.ended", 2, "ses_one", { assistantMessageID: "msg_final", finish: "stop" }), unlocated("session.execution.succeeded", 3)]) {
    assert.deepEqual(await f.source.observe(event), { accepted: true });
  }
  assert.deepEqual(f.metadata, ["ses_one", "ses_one", "ses_one"]);
  await drain(f);
  assert.equal(f.sent.length, 1); assert.equal(f.sent[0].sourceRef.sessionId, "ses_one");
  await set(f.source, false, 1); f.metadata.length = 0;
  assert.deepEqual(await f.source.observe(unlocated("session.execution.started", 4)), { accepted: true });
  assert.deepEqual(f.metadata, ["ses_one"]);
  await f.source.flush(f.send);
  assert.equal(f.sent[1].state, "obsolete");
});
test("missing-location native events cannot advance checkpoint through unavailable or foreign addressed metadata", async () => {
  const f = fixture(); await set(f.source, true, 0);
  const event = native("session.execution.started", 1); delete event.location;
  f.beforeSession = async () => { throw new Error("Native unavailable"); };
  assert.deepEqual(await f.source.observe(event), { accepted: false });
  assert.equal(f.snapshot().sessions.ses_one.lastSeq, -1);
  const foreign = createCompletionBridge({ connectionKey: "watch", location, stateKey: "completion", sessionIDs: [], storage: f.storage,
    getSession: async ({ sessionID }) => sessionInfo(sessionID, { ...location, workspaceID: "other" }), getMessage: async () => { throw new Error("Must not read"); } });
  assert.deepEqual(await foreign.observe(event), { accepted: false });
  assert.equal(f.snapshot().sessions.ses_one.lastSeq, -1);
  assert.equal(f.snapshot().outbox.length, 0);
});
async function drain(f) { await f.source.resolvePending(); return f.source.flush(f.send); }
function legacyState() {
  const current = id(legacyBinding, "ses_one", "evt_old");
  return { version: 1, binding: legacyBinding, sessions: {
    ses_one: { lastSeq: 37, current, finalStep: "msg_running", diagnostic: "source_unavailable" },
    ses_two: { lastSeq: 4, current: null, finalStep: null, diagnostic: null },
  }, reads: [{ sessionID: "ses_two", externalId: id(legacyBinding, "ses_two", "evt_pending"), messageID: "msg_pending" }],
  outbox: [{ sessionID: "ses_one", completedAtMillis: 100, suppressed: true,
    event: { externalId: current, state: "active", title: "Выполнение завершено", message: "Immutable uncertain text",
      sourceRef: { projectId: "project_one", sessionId: "ses_one", messageId: "msg_old" } } },
  { sessionID: "ses_one", event: { externalId: current, state: "obsolete", reason: "sourceContinued" } }] };
}

test("v1 migration is lossless at the same key, original namespace survives changed seed and new sessions", async t => {
  t.mock.method(Date, "now", () => 100);
  const f = fixture(["ses_different"]), before = legacyState(); f.replace(before);
  await f.source.status();
  const after = f.snapshot();
  assert.equal(after.version, 3); assert.equal(after.binding, binding); assert.equal(after.eventNamespace, legacyBinding);
  assert.deepEqual(after.reads, before.reads); assert.deepEqual(after.outbox, before.outbox);
  for (const sessionID of ["ses_one", "ses_two"]) {
    const { watch: persistedWatch, ...tracker } = after.sessions[sessionID];
    assert.deepEqual(tracker, before.sessions[sessionID]);
    assert.deepEqual(persistedWatch, { mode: "inherit", revision: 0, enabledSinceMillis: 0 });
  }
  assert.equal(after.sessions.ses_different, undefined);
  await set(f.source, true, 0, "ses_new"); await complete(f.source, 0, "ses_new");
  const queued = f.snapshot().reads.find(item => item.sessionID === "ses_new");
  assert.equal(queued.externalId, id(legacyBinding, "ses_new", "evt_ses_new_3"));
  f.source = f.create([]);
  assert.equal((await watch(f.source, "ses_new")).enabled, true);
  assert.deepEqual(f.snapshot().outbox, before.outbox);
});

test("corrupt/foreign/future journals are rejected without overwrite", async () => {
  for (const change of [s => { s.version = 4; }, s => { s.binding = JSON.stringify(["foreign", ...JSON.parse(legacyBinding).slice(1)]); },
    s => { s.sessions.ses_one.lastSeq = -2; }, s => { s.sessions.ses_one.finalStep = "other"; },
    s => { s.outbox[0].completedAtMillis = 0; }, s => { s.reads[0].sessionID = "ses_foreign"; },
    s => { s.outbox[0].event.sourceRef.sessionId = "ses_other"; }, s => { s.sessions.ses_one.current = "bad"; }]) {
    const f = fixture(), bad = legacyState(); change(bad); f.replace(bad);
    await assert.rejects(() => f.source.status(), { code: "state_binding_or_version_mismatch" });
    assert.deepEqual(f.snapshot(), bad); assert.deepEqual(f.metadata, []);
  }
  const f = fixture(); await f.source.status();
  for (const change of [s => { s.eventNamespace = legacyBinding.replace("watch", "foreign"); },
    s => { s.sessions.ses_one = { lastSeq: -1, finalStep: null, current: null, diagnostic: null, watch: { enabled: true, revision: -1, enabledSinceMillis: 1 } }; }]) {
    const bad = f.snapshot(); change(bad); f.replace(bad);
    await assert.rejects(() => f.source.status(), { code: "state_binding_or_version_mismatch" });
    assert.deepEqual(f.snapshot(), bad);
    f.replace(undefined); await f.source.status();
  }
});

test("ordinary and old seed sessions inherit; explicit OFF wins over global ON and restart", async t => {
  t.mock.method(Date, "now", () => 100);
  const f = fixture(["ses_one"]);
  assert.deepEqual(await watch(f.source, "ses_two"), { sessionID: "ses_two", enabled: false, revision: 0, mode:"inherit", globalEnabled:false, enabledSinceMillis: null });
  await complete(f.source, 0, "ses_two"); await drain(f); assert.equal(f.sent.length, 0);
  assert.equal((await watch(f.source)).mode, "inherit");
  await set(f.source, false, 0); f.source = f.create(["ses_one", "ses_two", "ses_new"]);
  f.completionPolicy={enabled:true,revision:1,enabledSinceMillis:100};
  assert.equal((await watch(f.source)).enabled, false);
  assert.equal((await watch(f.source, "ses_two")).enabled, true);
  assert.equal((await watch(f.source, "ses_new")).enabled, true);
  const child = await watch(f.source, "ses_child"); assert.equal(child.mode, "inherit"); // Child policy remains a separate gate.
});

test("serialized CAS, ON->ON and OFF->OFF are no-ops; exact sessions/restarts retain revisions and cutoff", async t => {
  let clock = 100; t.mock.method(Date, "now", () => clock);
  const f = fixture();
  const results = await Promise.allSettled([set(f.source, true, 0), set(f.source, false, 0)]);
  assert.equal(results[0].status, "fulfilled"); assert.equal(results[1].reason.code, "watch_conflict");
  const first = await watch(f.source); clock = 200;
  assert.deepEqual(await set(f.source, true, 1), first);
  assert.equal((await watch(f.source, "ses_two")).revision, 0);
  const off = await set(f.source, false, 1); assert.equal(off.revision, 2);
  assert.deepEqual(await set(f.source, false, 2), off);
  const again = await set(f.source, true, 2); assert.equal(again.enabledSinceMillis, 200); assert.equal(again.revision, 3);
  f.source = f.create(["ses_two"]);
  assert.deepEqual(await watch(f.source), again); assert.equal((await watch(f.source, "ses_two")).enabled, false);
  await assert.rejects(() => set(f.source, false, 1), { code: "watch_conflict" });
});

test("strict actual completed-time cutoff: no backlog, mid-running final after enable is eligible", async t => {
  t.mock.method(Date, "now", () => 100);
  for (const completed of [99, 100, 101]) {
    const f = fixture(); f.completed = completed;
    await watch(f.source);
    await f.source.observe(native("session.execution.started", 1));
    await f.source.observe(native("session.step.ended", 2, "ses_one", { assistantMessageID: "msg_final", finish: "stop" }));
    await set(f.source, true, 0); // ON after work/step start, not a session-closure notification.
    await f.source.observe(native("session.execution.succeeded", 3));
    await drain(f);
    assert.equal(f.sent.length, completed === 101 ? 1 : 0);
    const snapshot = f.snapshot();
    if (completed <= 100) assert.equal(snapshot.reads[0].suppressed, true);
  }
});

test("OFF during native metadata/message or child policy awaits prevents active publication and old history resurrection", async t => {
  let clock = 100; t.mock.method(Date, "now", () => clock);
  for (const stage of ["beforeSession", "beforeMessage", "beforePolicy"]) {
    const f = fixture(); f.child = stage === "beforePolicy";
    f.policy = { includeChildSessions: true, enabledSinceMillis: 1 };
    await set(f.source, true, 0); await complete(f.source);
    let release, began;
    const gate = new Promise(resolve => { release = resolve; }), started = new Promise(resolve => { began = resolve; });
    let once = true;
    f[stage] = async () => { if (once) { once = false; began(); await gate; } };
    const pending = f.source.resolvePending(); await started;
    await set(f.source, false, 1); release(); await pending;
    assert.equal(f.snapshot().outbox.length, 0); assert.equal(f.snapshot().reads[0].suppressed, true);
    clock = 200; await set(f.source, true, 2); await drain(f);
    assert.equal(f.sent.length, 0);
    clock = 100;
  }
});

test("OFF during outbox metadata await is final-gated, no fake obsolete, uncertain event remains immutable on reenable", async t => {
  let clock = 100; t.mock.method(Date, "now", () => clock);
  const f = fixture(); await set(f.source, true, 0); await complete(f.source); await f.source.resolvePending();
  const original = f.snapshot().outbox[0].event;
  await f.source.flush(async () => { throw new Error("unknown HTTP outcome"); });
  let release, began;
  const gate = new Promise(resolve => { release = resolve; }), started = new Promise(resolve => { began = resolve; });
  let once = true;
  f.beforeSession = async () => { if (once) { once = false; began(); await gate; } };
  const pending = f.source.flush(f.send); await started;
  await set(f.source, false, 1); release(); await pending;
  assert.equal(f.sent.length, 0);
  assert.deepEqual(f.snapshot().outbox[0].event, original); assert.equal(f.snapshot().outbox[0].suppressed, true);
  assert.equal(f.snapshot().outbox.length, 1); // OFF alone never invents sourceContinued.
  clock = 200; await set(f.source, true, 2); f.source = f.create(); await drain(f);
  assert.equal(f.sent.length, 0); assert.deepEqual(f.snapshot().outbox[0].event, original);
  f.completed = 201; await complete(f.source, 3); await drain(f);
  assert.deepEqual(f.sent.map(e => e.state), ["obsolete", "active"]);
  assert.equal(f.sent[0].externalId, original.externalId); assert.notEqual(f.sent[1].externalId, original.externalId);
  assert.deepEqual(f.snapshot().outbox[0].event, original);
});

test("already begun HTTP may finish after OFF; genuine continuation cleans exact old ID even with both switches OFF", async t => {
  t.mock.method(Date, "now", () => 100);
  const f = fixture(); f.child = true; f.policy = { includeChildSessions: true, enabledSinceMillis: 1 };
  await set(f.source, true, 0); await complete(f.source); await f.source.resolvePending();
  let release, began;
  const gate = new Promise(resolve => { release = resolve; }), started = new Promise(resolve => { began = resolve; });
  const pending = f.source.flush(async event => { began(); await gate; return f.send(event); });
  await started; await set(f.source, false, 1); f.policy = { includeChildSessions: false, enabledSinceMillis: null };
  release(); await pending;
  assert.equal(f.sent.length, 1); assert.equal(f.sent[0].state, "active");
  await f.source.observe(native("session.execution.started", 4));
  f.beforeSession = async () => { throw new Error("metadata unavailable"); };
  await f.source.flush(f.send);
  assert.deepEqual(f.sent.map(e => e.state), ["active", "obsolete"]);
  assert.equal(f.sent[0].externalId, f.sent[1].externalId);
});

test("child watch ON never overrides core OFF/cutoff; separate session is unaffected", async t => {
  t.mock.method(Date, "now", () => 100);
  const f = fixture(); f.child = true;
  await set(f.source, true, 0); await complete(f.source); await drain(f);
  assert.equal(f.reads.length, 0); assert.equal(f.sent.length, 0);
  f.policy = { includeChildSessions: true, enabledSinceMillis: 101 }; await drain(f);
  assert.equal(f.sent.length, 0);
  f.completed = 102; await complete(f.source, 3); await drain(f);
  assert.equal(f.sent.filter(e => e.state === "active").length, 1);
  assert.equal((await watch(f.source, "ses_two")).enabled, false);
});

test("watch RPC boundary verifies exact native scope and fails closed before touching journal", async () => {
  const f = fixture();
  const bridge = createCompletionBridge({ connectionKey: "watch", location, sessionIDs: [], stateKey: "completion", storage: f.storage,
    getSession: async ({ sessionID }) => sessionInfo(sessionID, { ...location, directory: resolve("artifacts/foreign") }), getMessage: async () => {} });
  for (const call of [() => bridge.getWatch({ sessionID: "ses_one" }), () => bridge.setWatch({ sessionID: "ses_one", enabled: true, expectedRevision: 0 })]) {
    await assert.rejects(call, { code: "session_unavailable" }); assert.equal(f.snapshot(), undefined);
  }
});
