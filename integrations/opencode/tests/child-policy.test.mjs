import assert from "node:assert/strict";
import { test } from "node:test";
import { resolve } from "node:path";
import { createServer } from "node:http";
import { createCompletionBridge } from "../src/completion-bridge.mjs";
import { createRegistration } from "../src/registration.mjs";
import { createEventPublisher } from "../src/event-publisher.mjs";
import { sessionInfo } from "./fixtures/session-info.mjs";

const location = { directory: resolve("artifacts/child-policy"), project: { id: "project_one" } };
const on = cutoff => ({ includeChildSessions: true, enabledSinceMillis: cutoff });
const off = { includeChildSessions: false, enabledSinceMillis: null };
const receipt = event => ({ externalId: event.externalId, state: event.state, changed: true });
const final = (messageID, completed = 101, text = "Exact final") => ({ id: messageID, type: "assistant", finish: "stop",
  time: { created: 1, completed }, content: [{ type: "text", text }] });
function fixture(override = {}) {
  let state;
  const f = { policy: off, reads: [], policies: 0, sent: [], metadata: true, child: true, completed: 101, text: "Exact final" };
  f.storage = { async get() { return structuredClone(state); }, async set(_key, value) { state = structuredClone(value); } };
  f.create = (extra = {}) => createCompletionBridge({ connectionKey: "child-policy", location, sessionIDs: ["ses_child", "ses_root"],
    stateKey: "source", storage: f.storage,
    getCompletionPolicy: async () => ({ enabled: true, revision: 0, enabledSinceMillis: 0 }),
    getSession: async ({ sessionID }) => {
      if (!f.metadata) throw new Error("PRIVATE_METADATA");
      return sessionInfo(sessionID, location, "project_one", sessionID === "ses_child" && f.child ? { parentID: "ses_nested_parent" } : {});
    },
    getPolicy: async () => { f.policies++; if (f.policy instanceof Error) throw f.policy; return structuredClone(f.policy); },
    getMessage: async input => { f.reads.push(input); return final(input.messageID, f.completed, f.text); }, ...override, ...extra });
  f.source = f.create();
  f.send = async event => { f.sent.push(event); return receipt(event); };
  f.snapshot = () => structuredClone(state);
  f.replace = value => { state = structuredClone(value); };
  return f;
}
function native(type, seq, sessionID = "ses_child", data = {}) {
  return { type, id: `evt_${sessionID}_${seq}`, location, durable: { aggregateID: sessionID, seq }, data: { sessionID, ...data } };
}
async function complete(source, offset = 0, sessionID = "ses_child", messageID = "msg_final") {
  await source.observe(native("session.execution.started", offset + 1, sessionID));
  await source.observe(native("session.step.ended", offset + 2, sessionID, { assistantMessageID: messageID, finish: "stop" }));
  await source.observe(native("session.execution.succeeded", offset + 3, sessionID));
}

test("default OFF and invalid policy never read child text; roots do not consult policy", async () => {
  for (const policy of [off, null, {}, { includeChildSessions: true }, { includeChildSessions: "true", enabledSinceMillis: 1 },
    on(null), on(0), on(-1), on(1.5), on(Number.MAX_SAFE_INTEGER + 1), { ...off, enabledSinceMillis: 1 }, new Error("PRIVATE_POLICY")]) {
    const f = fixture(); f.policy = policy;
    await complete(f.source); await complete(f.source, 0, "ses_root");
    await f.source.resolvePending(); await f.source.flush(f.send);
    assert.deepEqual(f.reads.map(item => item.sessionID), ["ses_root"]);
    assert.deepEqual(f.sent.map(item => item.sourceRef.sessionId), ["ses_root"]);
    assert.equal(f.policies, 1);
    assert.equal((await f.source.status()).pendingReads, 1);
    assert.ok(!JSON.stringify(f.snapshot()).includes("PRIVATE_POLICY"));
  }
});

test("future-only child strict boundary < = > and native safe positive epoch checks", async () => {
  for (const completed of [99, 100, 101, undefined, null, 0, -1, 1.5, Number.MAX_SAFE_INTEGER + 1, NaN]) {
    const f = fixture(); f.policy = on(100); f.completed = completed;
    // undefined must remain absent rather than trigger the helper default.
    f.source = f.create({ getMessage: async ({ messageID }) => ({ ...final(messageID), time: { created: 1, completed } }) });
    await complete(f.source); await f.source.resolvePending(); await f.source.flush(f.send);
    assert.equal(f.sent.length, completed === 101 ? 1 : 0);
    if (completed === 99 || completed === 100) {
      assert.equal((await f.source.status()).pendingReads, 0);
      assert.ok((await f.source.status()).diagnostics.includes("child_completion_suppressed"));
      f.policy = on(1); await f.source.resolvePending(); await f.source.flush(f.send);
      assert.equal(f.sent.length, 0);
    } else if (completed !== 101) assert.equal((await f.source.status()).pendingReads, 1);
  }
});

test("old pending OFF reload cannot release history on ON; fresh completion in same child still publishes", async () => {
  const f = fixture(); f.completed = 50;
  await complete(f.source); await f.source.resolvePending();
  const id = f.snapshot().reads[0].externalId;
  f.source = f.create(); f.policy = on(100);
  await f.source.resolvePending(); await f.source.flush(f.send);
  assert.equal(f.sent.length, 0); assert.equal((await f.source.status()).pendingReads, 0);
  assert.equal(f.snapshot().sessions.ses_child.current, null);
  f.completed = 101;
  await complete(f.source, 3, "ses_child", "msg_fresh"); await f.source.resolvePending(); await f.source.flush(f.send);
  assert.deepEqual(f.sent.map(item => item.state), ["active"]);
  assert.notEqual(f.sent[0].externalId, id);
});

test("ON OFF ON fresh cutoff permanently suppresses uncertain old active without blocking same-child fresh work", async () => {
  const f = fixture(); f.policy = on(100);
  await complete(f.source); await f.source.resolvePending();
  const immutable = f.snapshot().outbox[0].event;
  await f.source.flush(async () => { throw new Error("unknown delivery"); });
  f.policy = off; f.source = f.create();
  await f.source.flush(f.send); assert.equal(f.sent.length, 0);
  f.policy = on(200); await f.source.flush(f.send);
  assert.equal(f.snapshot().outbox[0].suppressed, true);
  assert.deepEqual(f.snapshot().outbox[0].event, immutable);
  f.policy = on(1); await f.source.flush(f.send); assert.equal(f.sent.length, 0);
  f.policy = on(200); f.completed = 201;
  await complete(f.source, 3, "ses_child", "msg_fresh"); await f.source.resolvePending(); await f.source.flush(f.send);
  assert.deepEqual(f.sent.map(item => item.state), ["obsolete", "active"]);
  assert.equal(f.sent[0].externalId, immutable.externalId);
  assert.equal(f.sent[1].sourceRef.messageId, "msg_fresh");
  assert.deepEqual(f.snapshot().outbox[0].event, immutable); // uncertain old active not deleted
});

test("no-op ON preserves eligibility and event ID; each active retry freshly checks policy", async () => {
  const f = fixture(); f.policy = on(100);
  await complete(f.source); await f.source.resolvePending();
  const id = f.snapshot().outbox[0].event.externalId;
  const failed = [];
  await f.source.flush(async event => { failed.push(event); throw new Error("unknown"); });
  const checks = f.policies;
  f.policy = off; await f.source.flush(f.send); await f.source.flush(f.send);
  assert.equal(f.sent.length, 0); assert.equal(f.policies, checks + 2);
  f.policy = on(100); await f.source.flush(f.send);
  assert.equal(f.sent[0].externalId, id); assert.deepEqual(f.sent[0], failed[0]);
  assert.ok(!Object.hasOwn(f.sent[0], "completedAtMillis"));
});

test("legacy active snapshot without timestamp requires addressed exact valid final after ON", async () => {
  for (const variant of ["exact", "old", "changed", "invalid", "error"]) {
    const f = fixture(); f.child = false;
    await complete(f.source); await f.source.resolvePending();
    const saved = f.snapshot(); delete saved.outbox[0].completedAtMillis; f.replace(saved);
    const immutable = saved.outbox[0].event;
    f.child = true;
    f.source = f.create({ getMessage: async input => {
      f.reads.push(input);
      if (variant === "error") throw new Error("PRIVATE_FINAL");
      return { ...final(input.messageID, variant === "old" ? 100 : 101, variant === "changed" ? "changed" : "Exact final"),
        ...(variant === "invalid" ? { finish: "length" } : {}) };
    } });
    await f.source.flush(f.send); assert.equal(f.reads.length, 1); // OFF does not re-read
    f.policy = on(100); await f.source.flush(f.send);
    assert.deepEqual(f.reads[1], { sessionID: "ses_child", messageID: "msg_final" });
    assert.equal(f.sent.length, variant === "exact" ? 1 : 0);
    if (variant !== "exact") assert.deepEqual(f.snapshot().outbox[0].event, immutable);
    if (["changed", "invalid", "error"].includes(variant)) assert.equal(f.snapshot().outbox[0].completedAtMillis, undefined);
    if (variant === "old") assert.equal(f.snapshot().outbox[0].suppressed, true);
  }
});

test("legacy read rechecks policy after native await and never modifies immutable event", async () => {
  const f = fixture(); f.child = false;
  await complete(f.source); await f.source.resolvePending();
  const saved = f.snapshot(); delete saved.outbox[0].completedAtMillis; f.replace(saved);
  f.child = true; f.policy = on(100);
  f.source = f.create({ getMessage: async ({ messageID }) => { f.policy = off; return final(messageID); } });
  await f.source.flush(f.send);
  assert.equal(f.sent.length, 0); assert.equal(f.snapshot().outbox[0].completedAtMillis, 101);
  assert.deepEqual(f.snapshot().outbox[0].event, saved.outbox[0].event);
});

test("obsolete child cleanup ignores OFF, unavailable policy and unavailable native metadata", async () => {
  for (const policy of [off, new Error("PRIVATE_POLICY")]) {
    const f = fixture(); f.policy = on(100);
    await complete(f.source); await f.source.resolvePending(); await f.source.flush(f.send);
    await f.source.observe(native("session.execution.started", 4));
    f.policy = policy; f.metadata = false;
    const checks = f.policies;
    await f.source.flush(f.send);
    assert.deepEqual(f.sent.map(item => item.state), ["active", "obsolete"]);
    assert.equal(f.policies, checks);
  }
});

test("continuation during policy await reselects obsolete first before active external POST", async () => {
  const f = fixture(); f.policy = on(100);
  await complete(f.source); await f.source.resolvePending();
  let release, began;
  const gate = new Promise(resolve => { release = resolve; });
  const started = new Promise(resolve => { began = resolve; });
  let pause = true;
  f.source = f.create({ getPolicy: async () => { if (pause) { pause = false; began(); await gate; } return on(100); } });
  const task = f.source.flush(f.send); await started;
  await f.source.observe(native("session.execution.started", 4)); release(); await task;
  assert.deepEqual(f.sent.map(item => item.state), ["obsolete", "active"]);
  assert.equal(f.sent[0].externalId, f.sent[1].externalId);
});

test("outbox timestamp corruption rejects only invalid present values; old field omission remains valid", async () => {
  const f = fixture(); f.policy = on(100); await complete(f.source); await f.source.resolvePending();
  const saved = f.snapshot();
  for (const value of [null, 0, -1, 1.5, Number.MAX_SAFE_INTEGER + 1, "101"]) {
    const bad = structuredClone(saved); bad.outbox[0].completedAtMillis = value; f.replace(bad);
    await assert.rejects(() => f.create().status(), { code: "state_binding_or_version_mismatch" });
  }
  delete saved.outbox[0].completedAtMillis; f.replace(saved); await f.create().status();
});

async function httpFixture(t) {
  const token = `ainbox_${"a".repeat(64)}`;
  const state = { coreBaseUrl: null, status: "registered", id: 7 };
  const f = { policy: on(100), requests: [], status: 200, hang: false, disconnect: false, losePublish: false, publishes: 0 };
  const server = createServer(async (req, res) => {
    f.requests.push({ method: req.method, path: req.url });
    assert.equal(req.headers.authorization, `Bearer ${token}`);
    if (req.url === "/v1/integrations/current/events") {
      f.publishes++;
      let raw = ""; for await (const chunk of req) raw += chunk;
      if (f.losePublish) { req.socket.destroy(); return; }
      res.end(JSON.stringify(receipt(JSON.parse(raw)))); return;
    }
    if (f.disconnect) { req.socket.destroy(); return; }
    if (f.hang) return;
    res.writeHead(f.status); res.end(JSON.stringify({ id: 7, ...f.policy }));
  });
  await new Promise(resolve => server.listen(0, "127.0.0.1", resolve));
  t.after(() => new Promise(resolve => { server.close(resolve); server.closeAllConnections(); }));
  state.coreBaseUrl = `http://127.0.0.1:${server.address().port}/`;
  f.state = state; f.writes = 0; f.secretReads = 0;
  f.registration = createRegistration({ coreBaseUrl: state.coreBaseUrl, name: "fixture", apiBaseUrl: "http://127.0.0.1:1/",
    stateKey: "registration", storage: { async get() { return structuredClone(f.state); }, async set() { f.writes++; } },
    secrets: { async read() { f.secretReads++; return token; }, async write() { throw new Error("must not write"); } } });
  f.publisher = createEventPublisher({ coreBaseUrl: state.coreBaseUrl, token });
  return f;
}

test("authenticated current-policy reader validates identity and literal consistent fields with no writes or POST", async t => {
  const f = await httpFixture(t);
  assert.deepEqual(await f.registration.getPolicy(), on(100));
  f.policy = off; assert.deepEqual(await f.registration.getPolicy(), off);
  for (const policy of [{}, { id: 8, ...on(100) }, { ...off, enabledSinceMillis: 100 }, on(null), on(0), on(1.1),
    on(Number.MAX_SAFE_INTEGER + 1), { includeChildSessions: "true", enabledSinceMillis: 100 }]) {
    f.policy = policy; await assert.rejects(() => f.registration.getPolicy());
  }
  f.status = 401; await assert.rejects(() => f.registration.getPolicy(), { code: "revoked" });
  f.status = 307; await assert.rejects(() => f.registration.getPolicy(), { code: "unavailable" });
  f.status = 200; f.disconnect = true; await assert.rejects(() => f.registration.getPolicy(), { code: "unavailable" });
  assert.equal(f.writes, 0); assert.ok(f.requests.every(item => item.method === "GET" && item.path === "/v1/integrations/current"));
  const count = f.requests.length;
  for (const state of [undefined, { ...f.state, status: "registering" }, { ...f.state, status: "revoked" }, { ...f.state, id: undefined }]) {
    const original = f.state; f.state = state; await assert.rejects(() => f.registration.getPolicy()); f.state = original;
  }
  assert.equal(f.requests.length, count);
});

test("policy HTTP timeout and owner cancellation are bounded and non-mutating", { timeout: 15000 }, async t => {
  const f = await httpFixture(t); f.hang = true;
  const started = Date.now();
  await assert.rejects(() => f.registration.getPolicy(), { code: "unavailable" });
  assert.ok(Date.now() - started >= 4500); assert.ok(Date.now() - started < 10000);
  const controller = new AbortController(); controller.abort();
  await assert.rejects(() => f.registration.getPolicy({ signal: controller.signal }), { code: "unavailable" });
  assert.equal(f.writes, 0); assert.ok(f.requests.every(item => item.method === "GET"));
});

test("actual unknown HTTP child publish is never retried under OFF, retains ID and resumes only with eligible cutoff", async t => {
  const http = await httpFixture(t);
  const f = fixture({ getPolicy: () => http.registration.getPolicy() });
  await complete(f.source); await f.source.resolvePending();
  const id = f.snapshot().outbox[0].event.externalId;
  http.losePublish = true; await f.source.flush(http.publisher); assert.equal(http.publishes, 1);
  http.policy = off; http.losePublish = false;
  await f.source.flush(http.publisher); await f.source.flush(http.publisher); assert.equal(http.publishes, 1);
  assert.equal(f.snapshot().outbox[0].event.externalId, id);
  http.policy = on(100); await f.source.flush(http.publisher); assert.equal(http.publishes, 2);
  assert.equal((await f.source.status()).pendingEvents, 0);
});
