import assert from "node:assert/strict";
import { test } from "node:test";
import { createServer } from "node:http";
import { randomBytes, randomUUID } from "node:crypto";
import { resolve, join } from "node:path";
import { fileURLToPath } from "node:url";
import { mkdir, readFile } from "node:fs/promises";
import { spawn } from "node:child_process";
import { createCompletionBridge, CompletionBridgeError } from "../src/completion-bridge.mjs";
import { createEventPublisher, EventPublishError } from "../src/event-publisher.mjs";
import { fileStorage } from "./fixtures/completion-storage.mjs";
import { sessionInfo } from "./fixtures/session-info.mjs";

const directory = resolve("artifacts/completion-selected");
const location = { directory, workspaceID: "workspace_one", project: { id: "project_one" } };
const options = { connectionKey: "fixture-one", stateKey: "completion/fixture", location,
  sessionIDs: ["ses_one", "ses_two"] };
function native(type, sequence, sessionID = "ses_one", data = {}) {
  return { type, id: `evt_${sessionID}_${sequence}`, location: { directory, workspaceID: "workspace_one" },
    durable: { aggregateID: sessionID, seq: sequence }, data: { sessionID, ...data },
    metadata: { neverPublish: "RAW_EVENT_SECRET" } };
}
function message(id = "msg_final", text = "Exact result 😀") {
  return { id, type: "assistant", finish: "stop", time: { created: 1, completed: 2 }, content: [
    { type: "reasoning", text: "REASONING_SECRET" }, { type: "text", text },
    { type: "tool", state: { output: "TOOL_SECRET" } },
  ] };
}
function memory() {
  const data = new Map();
  return { data,
    async get(key) { return structuredClone(data.get(key)); },
    async set(key, value) { data.set(key, structuredClone(value)); },
  };
}
function fixture(override = {}) {
  const storage = override.storage ?? memory();
  const reads = [];
  const getMessage = override.getMessage ?? (async args => { reads.push(args); return message(args.messageID); });
  const source = createCompletionBridge({ ...options,
    getCompletionPolicy: async () => ({ enabled: true, revision: 0, enabledSinceMillis: 0 }),
    getSession: async ({ sessionID }) => sessionInfo(sessionID, location), ...override, storage, getMessage });
  return { source, storage, reads };
}
async function complete(source, sessionID = "ses_one", offset = 0, messageID = "msg_final") {
  await source.observe(native("session.execution.started", offset + 1, sessionID));
  await source.observe(native("session.step.started", offset + 2, sessionID));
  await source.observe(native("session.step.ended", offset + 3, sessionID, { assistantMessageID: messageID, finish: "stop" }));
  await source.observe(native("session.execution.succeeded", offset + 4, sessionID));
}
const receipt = event => ({ externalId: event.externalId, state: event.state, changed: true });

test("selected children (including nested parents) never read or publish; parallel root forks still complete", async () => {
  const lookups = [];
  const f = fixture({ sessionIDs: ["ses_one", "ses_two", "ses_nested"], getSession: async ({ sessionID }) => {
    lookups.push(sessionID);
    return sessionInfo(sessionID, location, "project_one", sessionID === "ses_one"
      ? { fork: { sessionID: "ses_origin", boundary: { type: "fixture" } } }
      : { parentID: sessionID === "ses_two" ? "ses_one" : "ses_two" });
  } });
  await Promise.all([complete(f.source), complete(f.source, "ses_two"), complete(f.source, "ses_nested"), complete(f.source, "ses_unselected")]);
  await f.source.resolvePending();
  const sent = [];
  await f.source.flush(async event => { sent.push(event); return receipt(event); });
  assert.deepEqual(f.reads, [{ sessionID: "ses_one", messageID: "msg_final" }]);
  assert.deepEqual(sent.map(e => e.sourceRef.sessionId), ["ses_one"]);
  assert.ok(lookups.includes("ses_unselected")); // Default inherit discovers only verified live events.
  assert.equal((await f.source.status()).pendingReads, 3);
});

test("unknown, malformed and misaddressed metadata fails closed and retries without poisoning other roots", async () => {
  for (const bad of [undefined, null, {}, { id: "ses_one" }, { data: sessionInfo("ses_one", location) },
    sessionInfo("ses_other", location), sessionInfo("ses_one", location, "other"),
    sessionInfo("ses_one", { directory: resolve("artifacts/foreign"), workspaceID: "workspace_one" }),
    sessionInfo("ses_one", { ...location, workspaceID: "other" }),
    ...[null, undefined, "", "bad", 1, {}].map(parentID => sessionInfo("ses_one", location, "project_one", { parentID })),
    new Error("PRIVATE_METADATA_ERROR")]) {
    let recover = false;
    const f = fixture({ getSession: async ({ sessionID }) => {
      if (sessionID === "ses_two" || recover) return sessionInfo(sessionID, location);
      if (bad instanceof Error) throw bad;
      return bad;
    } });
    await complete(f.source); await complete(f.source, "ses_two");
    await f.source.resolvePending();
    const sent = [];
    await f.source.flush(async event => { sent.push(event); return receipt(event); });
    assert.deepEqual(sent.map(e => e.sourceRef.sessionId), ["ses_two"]);
    assert.equal((await f.source.status()).pendingReads, 1);
    assert.ok(!JSON.stringify([...f.storage.data]).includes("PRIVATE_METADATA_ERROR"));
    recover = true;
    await f.source.resolvePending();
    await f.source.flush(async event => { sent.push(event); return receipt(event); });
    assert.deepEqual(sent.map(e => e.sourceRef.sessionId), ["ses_two", "ses_one"]);
  }
});

test("restored child reads/active retained but genuine obsolete drains independently of policy", async () => {
  const f = fixture();
  await complete(f.source); await f.source.resolvePending();
  await f.source.observe(native("session.execution.started", 5));
  await complete(f.source, "ses_one", 5, "msg_restored");
  await complete(f.source, "ses_two");
  const saved = structuredClone(f.storage.data.get(options.stateKey));
  const reloaded = fixture({ storage: f.storage, getSession: async ({ sessionID }) => sessionInfo(sessionID, location,
    "project_one", sessionID === "ses_one" ? { parentID: "ses_parent" } : {}) });
  await reloaded.source.resolvePending();
  const sent = [];
  const result = await reloaded.source.flush(async event => { sent.push(event); return receipt(event); });
  assert.equal(result.blocked, true);
  assert.deepEqual(sent.map(e => e.state === "obsolete" ? "obsolete" : e.sourceRef.sessionId), ["obsolete", "ses_two"]);
  assert.deepEqual(reloaded.reads, [{ sessionID: "ses_two", messageID: "msg_final" }]);
  const after = f.storage.data.get(options.stateKey);
  assert.deepEqual(after.reads, saved.reads.filter(r => r.sessionID === "ses_one"));
  assert.deepEqual(after.outbox, saved.outbox.filter(item => item.event.state === "active"));
});

test("unknown metadata retains old active outbox while allowing another root and later retries same ID", async () => {
  const f = fixture();
  await complete(f.source); await complete(f.source, "ses_two"); await f.source.resolvePending();
  let recover = false;
  const reloaded = fixture({ storage: f.storage, getSession: async ({ sessionID }) => {
    if (sessionID === "ses_one" && !recover) throw new Error("private");
    return sessionInfo(sessionID, location);
  } });
  const queued = f.storage.data.get(options.stateKey).outbox[0].event.externalId;
  const sent = [];
  const publish = async e => { sent.push(e); return receipt(e); };
  assert.equal((await reloaded.source.flush(publish)).reason, "session_metadata_unavailable");
  assert.deepEqual(sent.map(e => e.sourceRef.sessionId), ["ses_two"]);
  recover = true;
  assert.equal((await reloaded.source.flush(publish)).blocked, false);
  assert.equal(sent[1].externalId, queued);
});

test("successful execution reads the exact observed message and stores only final text", async () => {
  const f = fixture({ getMessage: async () => message("msg_final", "  Exact\n😀  ") });
  await complete(f.source);
  assert.equal((await f.source.status()).pendingReads, 1);
  await f.source.resolvePending();
  const sent = [];
  assert.deepEqual(await f.source.flush(async event => { sent.push(event); return receipt(event); }), { acknowledged: 1, blocked: false });
  assert.equal(sent[0].message, "  Exact\n😀  ");
  assert.deepEqual(sent[0].sourceRef, { projectId: "project_one", sessionId: "ses_one", messageId: "msg_final" });
  assert.equal(sent[0].sourceRef.executionId, undefined);
  assert.deepEqual(sent[0].completion, {});
  assert.equal(sent[0].sessionTitle, "Session ses_one");
  const saved = JSON.stringify([...f.storage.data]);
  for (const secret of ["REASONING_SECRET", "TOOL_SECRET", "RAW_EVENT_SECRET"]) assert.ok(!saved.includes(secret));
});

test("unselected sessions and foreign/malformed location or workspace are ignored without native reads", async () => {
  const f = fixture();
  const wrongSession = native("session.execution.succeeded", 1, "ses_other");
  const wrongDirectory = native("session.execution.succeeded", 1); wrongDirectory.location.directory = resolve("artifacts/other-location");
  const wrongWorkspace = native("session.execution.succeeded", 1); wrongWorkspace.location.workspaceID = "other";
  const malformedLocation = native("session.execution.succeeded", 1); malformedLocation.location = {};
  for (const event of [wrongSession, wrongDirectory, wrongWorkspace, malformedLocation]) {
    assert.deepEqual(await f.source.observe(event), { accepted: false });
  }
  await f.source.resolvePending();
  assert.equal(f.reads.length, 0);
  assert.equal((await f.source.status()).pendingEvents, 0);
});

test("two parallel selected sessions retain distinct native addresses and notification IDs", async () => {
  const f = fixture();
  await Promise.all([complete(f.source, "ses_one", 0, "msg_first"), complete(f.source, "ses_two", 0, "msg_second")]);
  await f.source.resolvePending();
  assert.deepEqual(f.reads, [{ sessionID: "ses_one", messageID: "msg_first" }, { sessionID: "ses_two", messageID: "msg_second" }]);
  const sent = [];
  await f.source.flush(async event => { sent.push(event); return receipt(event); });
  assert.notEqual(sent[0].externalId, sent[1].externalId);
  assert.deepEqual(sent.map(event => event.sourceRef.messageId), ["msg_first", "msg_second"]);
});

test("duplicate/out-of-order frames and reload never create another result", async () => {
  const f = fixture();
  await complete(f.source);
  await f.source.resolvePending();
  await f.source.flush(async event => receipt(event));
  const reloaded = fixture({ storage: f.storage });
  for (const event of [native("session.execution.started", 1), native("session.execution.succeeded", 4)]) {
    assert.deepEqual(await reloaded.source.observe(event), { accepted: false });
  }
  assert.equal((await reloaded.source.status()).pendingEvents, 0);
  assert.equal((await reloaded.source.status()).pendingReads, 0);
});

test("wrong native aggregate or sequence is rejected without advancing checkpoint", async () => {
  const f = fixture();
  const wrong = native("session.execution.started", 10); wrong.durable.aggregateID = "ses_other";
  await assert.rejects(() => f.source.observe(wrong), { code: "invalid_native_event" });
  wrong.durable.aggregateID = "ses_one"; wrong.durable.seq = Number.MAX_SAFE_INTEGER + 1;
  await assert.rejects(() => f.source.observe(wrong), { code: "invalid_native_event" });
  await complete(f.source);
  await f.source.resolvePending();
  assert.equal(f.reads.length, 1);
});

test("no final-step fallback, including after a stream reconnect", async () => {
  const f = fixture();
  await f.source.observe(native("session.step.ended", 3, "ses_one", { assistantMessageID: "msg_old", finish: "stop" }));
  await f.source.invalidateCorrelation();
  await f.source.observe(native("session.execution.succeeded", 4));
  await f.source.resolvePending();
  assert.equal(f.reads.length, 0);
  assert.deepEqual((await f.source.status()).diagnostics, ["missing_final_step"]);
});

test("failed/interrupted and non-stop steps never publish a successful result", async () => {
  for (const type of ["session.execution.failed", "session.execution.interrupted", "session.execution.succeeded"]) {
    const f = fixture();
    await f.source.observe(native("session.step.ended", 1, "ses_one", { assistantMessageID: "msg_tool", finish: "tool-calls" }));
    await f.source.observe(native(type, 2));
    await f.source.resolvePending();
    assert.equal(f.reads.length, 0);
    assert.equal((await f.source.status()).pendingEvents, 0);
  }
});

test("new execution closes an already-delivered result without marking it read", async () => {
  const f = fixture();
  await complete(f.source); await f.source.resolvePending();
  const sent = [];
  await f.source.flush(async event => { sent.push(event); return receipt(event); });
  await f.source.observe(native("session.execution.started", 5));
  await f.source.flush(async event => { sent.push(event); return receipt(event); });
  assert.equal(sent[1].state, "obsolete");
  assert.equal(sent[1].externalId, sent[0].externalId);
  assert.equal(sent[1].reason, "sourceContinued");
  assert.ok(!Object.hasOwn(sent[1], "readAtMillis"));
});

test("slow native read does not delay source obsolescence; obsolete drains before late active", async () => {
  let release;
  const gate = new Promise(resolve => { release = resolve; });
  let reading;
  const started = new Promise(resolve => { reading = resolve; });
  const f = fixture({ getMessage: async () => { reading(); await gate; return message(); } });
  await complete(f.source);
  const pending = f.source.resolvePending();
  await started;
  await f.source.observe(native("session.execution.started", 5));
  assert.equal((await f.source.status()).pendingEvents, 1);
  release(); await pending;
  const sent = [];
  await f.source.flush(async event => { sent.push(event); return { ...receipt(event), state: "obsolete" }; });
  assert.deepEqual(sent.map(event => event.state), ["obsolete", "active"]);
  assert.equal(sent[0].externalId, sent[1].externalId);
});

test("continuation committed during active metadata lookup publishes obsolete before retained active", async () => {
  let release, began;
  const gate = new Promise(resolve => { release = resolve; });
  const classifying = new Promise(resolve => { began = resolve; });
  let pause = false, lookups = 0;
  const f = fixture({ getSession: async ({ sessionID }) => {
    lookups++;
    if (pause) { pause = false; began(); await gate; }
    return sessionInfo(sessionID, location);
  } });
  await complete(f.source); await f.source.resolvePending();
  const active = structuredClone(f.storage.data.get(options.stateKey).outbox[0].event);
  pause = true;
  const sent = [];
  const flushing = f.source.flush(async event => {
    sent.push(event);
    return { ...receipt(event), state: "obsolete" };
  });
  await classifying;
  await f.source.observe(native("session.execution.started", 5));
  assert.equal((await f.source.status()).pendingEvents, 2);
  release();
  assert.deepEqual(await flushing, { acknowledged: 2, blocked: false });
  assert.deepEqual(sent.map(event => event.state), ["obsolete", "active"]);
  assert.equal(sent[0].externalId, active.externalId);
  assert.deepEqual(sent[1], active);
  assert.equal(lookups, 4); // Read classification/title, paused active, retained active; obsolete needs no lookup.
  assert.equal((await f.source.status()).pendingEvents, 0);
});

test("failed native reads survive reload and retry the same exact message only", async () => {
  const f = fixture({ getMessage: async () => { throw new Error("PRIVATE_NATIVE_ERROR"); } });
  await complete(f.source); await f.source.resolvePending();
  assert.equal((await f.source.status()).pendingReads, 1);
  assert.deepEqual((await f.source.status()).diagnostics, ["source_unavailable"]);
  assert.ok(!JSON.stringify([...f.storage.data]).includes("PRIVATE_NATIVE_ERROR"));
  const reloaded = fixture({ storage: f.storage });
  await reloaded.source.resolvePending();
  assert.deepEqual(reloaded.reads, [{ sessionID: "ses_one", messageID: "msg_final" }]);
  assert.equal((await reloaded.source.status()).pendingEvents, 1);
});

test("foreign, unfinished and failed assistant messages remain unconfirmed, never borrow older text", async () => {
  for (const value of [message("msg_other"), { ...message(), finish: "length" },
    { ...message(), error: { message: "private failure" } }, { ...message(), time: { created: 2, completed: 1 } },
    { ...message(), time: { created: 1 } }, { data: message() }]) {
    const f = fixture({ getMessage: async () => value });
    await complete(f.source); await f.source.resolvePending();
    assert.equal((await f.source.status()).pendingEvents, 0);
    assert.equal((await f.source.status()).pendingReads, 1);
    assert.deepEqual((await f.source.status()).diagnostics, ["invalid_final_message"]);
  }
});

test("empty final is not replaced; oversized/NUL finals are retained as explicit errors without truncation", async () => {
  const empty = fixture({ getMessage: async () => message("msg_final", " \n ") });
  await complete(empty.source); await empty.source.resolvePending();
  assert.equal((await empty.source.status()).pendingEvents, 0);
  assert.deepEqual((await empty.source.status()).diagnostics, ["no_user_facing_text"]);
  for (const [text, diagnostic] of [["x".repeat(1024 * 1024 + 1), "final_too_large"], ["text\0", "invalid_final_message"]]) {
    const f = fixture({ getMessage: async () => message("msg_final", text) });
    await complete(f.source); await f.source.resolvePending();
    assert.equal((await f.source.status()).pendingEvents, 0);
    assert.equal((await f.source.status()).pendingReads, 1);
    assert.deepEqual((await f.source.status()).diagnostics, [diagnostic]);
  }
});

test("v2 selection changes are seed-only; foreign connection and corrupted stored addresses fail closed", async () => {
  const f = fixture(); await complete(f.source);
  for (const change of [{ connectionKey: "other" }]) {
    const changed = fixture({ ...change, storage: f.storage });
    await assert.rejects(() => changed.source.resolvePending(), CompletionBridgeError);
    assert.equal(changed.reads.length, 0);
  }
  const reseeded = fixture({ sessionIDs: ["ses_one", "ses_new"], storage: f.storage });
  await reseeded.source.status();
  assert.equal(f.storage.data.get(options.stateKey).sessions.ses_new, undefined);
  assert.equal(reseeded.reads.length, 0);
  const saved = f.storage.data.get(options.stateKey); saved.reads[0].sessionID = "ses_unselected";
  await assert.rejects(() => f.source.resolvePending(), CompletionBridgeError);
  assert.equal(f.reads.length, 0);
});

test("invalid receipts never acknowledge or re-ID queued events", async () => {
  for (const reply of [{}, { externalId: "other", state: "active", changed: true }]) {
    const f = fixture(); await complete(f.source); await f.source.resolvePending();
    assert.equal((await f.source.flush(async () => reply)).reason, "invalid_receipt");
    assert.equal((await f.source.status()).pendingEvents, 1);
  }
  const f = fixture(); await complete(f.source); await f.source.observe(native("session.execution.started", 5));
  assert.equal((await f.source.flush(async event => ({ ...receipt(event), state: "active" }))).reason, "invalid_receipt");
  assert.equal((await f.source.status()).pendingEvents, 1);
});

async function httpFixture(t) {
  const token = `ainbox_${randomBytes(32).toString("hex")}`;
  const f = { token, calls: [], stored: new Map(), loseReply: false, status: null, wrongReceipt: false };
  const server = createServer(async (req, res) => {
    if (req.url !== "/v1/integrations/current/events" || req.method !== "POST" || req.headers.authorization !== `Bearer ${token}`) {
      res.writeHead(401); res.end(); return;
    }
    let raw = ""; for await (const chunk of req) raw += chunk;
    const event = JSON.parse(raw); f.calls.push(event);
    if (f.status) { res.writeHead(f.status); res.end(); return; }
    const before = f.stored.get(event.externalId);
    const state = before === "obsolete" || event.state === "obsolete" ? "obsolete" : "active";
    f.stored.set(event.externalId, state);
    if (f.loseReply) { req.socket.destroy(); return; }
    res.writeHead(before ? 200 : 201, { "content-type": "application/json" });
    res.end(JSON.stringify({ externalId: f.wrongReceipt ? "other" : event.externalId, state, changed: !before }));
  });
  await new Promise(resolve => server.listen(0, "127.0.0.1", resolve));
  t.after(() => new Promise(resolve => { server.close(resolve); server.closeAllConnections(); }));
  f.coreBaseUrl = `http://127.0.0.1:${server.address().port}/`;
  return f;
}

function worker(input) {
  return new Promise((resolve, reject) => {
    const child = spawn(process.execPath, [fileURLToPath(new URL("./fixtures/completion-flush-worker.mjs", import.meta.url))],
      { stdio: ["pipe", "pipe", "pipe"], timeout: 15000 });
    let output = "";
    child.stdout.on("data", chunk => { output += chunk; }); child.stderr.resume();
    child.stdin.on("error", () => {});
    child.on("error", () => reject(new Error("Fixture worker failed to start")));
    child.on("close", code => code === 0 && output === "ok" ? resolve() : reject(new Error("Fixture worker failed")));
    child.stdin.end(JSON.stringify(input));
  });
}

test("real HTTP lost acknowledgement survives a different process and reuses the same event ID", async t => {
  const http = await httpFixture(t); http.loseReply = true;
  const folder = fileURLToPath(new URL(`../../../artifacts/plugin-completion/${randomUUID()}/`, import.meta.url));
  await mkdir(folder, { recursive: true });
  const path = join(folder, "state.json");
  const f = fixture({ storage: fileStorage(path) });
  await complete(f.source); await f.source.resolvePending();
  const publish = createEventPublisher(http);
  assert.equal((await f.source.flush(publish)).blocked, true);
  assert.equal(http.stored.size, 1);
  http.loseReply = false;
  await worker({ path, options, coreBaseUrl: http.coreBaseUrl, token: http.token });
  assert.equal(http.calls.length, 2);
  assert.equal(http.calls[0].externalId, http.calls[1].externalId);
  assert.equal(http.stored.size, 1);
  assert.ok(!(await readFile(path, "utf8")).includes(http.token));
  assert.equal((await f.source.status()).pendingEvents, 0);
});

test("real HTTP obsolete priority prevents a late result becoming active", async t => {
  const http = await httpFixture(t);
  const f = fixture(); await complete(f.source); await f.source.resolvePending();
  await f.source.observe(native("session.execution.started", 5));
  assert.equal((await f.source.flush(createEventPublisher(http))).acknowledged, 2);
  assert.deepEqual(http.calls.map(event => event.state), ["obsolete", "active"]);
  assert.deepEqual([...http.stored.values()], ["obsolete"]);
});

test("HTTP denial, outage and redirects do not discard pending events or re-register", async t => {
  const http = await httpFixture(t);
  const f = fixture(); await complete(f.source); await f.source.resolvePending();
  for (const status of [401, 409, 503, 307]) {
    http.status = status;
    assert.equal((await f.source.flush(createEventPublisher(http))).blocked, true);
    assert.equal((await f.source.status()).pendingEvents, 1);
  }
  assert.equal(new Set(http.calls.map(event => event.externalId)).size, 1);
  http.status = null;
  assert.equal((await f.source.flush(createEventPublisher(http))).blocked, false);
});

test("acknowledgement-state write failure leaves the event retryable with the same ID", async t => {
  const http = await httpFixture(t);
  const storage = memory();
  const originalSet = storage.set;
  let rejectAck = false;
  storage.set = async (key, value) => {
    if (rejectAck && value.outbox.length === 0) throw new Error("Fixture persistence failure");
    await originalSet(key, value);
  };
  const f = fixture({ storage }); await complete(f.source); await f.source.resolvePending();
  rejectAck = true;
  await assert.rejects(() => f.source.flush(createEventPublisher(http)));
  rejectAck = false;
  const reloaded = fixture({ storage });
  await reloaded.source.flush(createEventPublisher(http));
  assert.equal(http.stored.size, 1);
  assert.equal(http.calls[0].externalId, http.calls[1].externalId);
});

test("publisher rejects non-loopback or secret-bearing URLs and weak/wrong credentials", () => {
  for (const coreBaseUrl of ["http://example.test:1/", "https://127.0.0.1:1/", "http://user:secret@127.0.0.1:1/", "http://127.0.0.1:1/?token=secret"]) {
    assert.throws(() => createEventPublisher({ coreBaseUrl, token: `ainbox_${"a".repeat(64)}` }), TypeError);
  }
  assert.throws(() => createEventPublisher({ coreBaseUrl: "http://127.0.0.1:1/", token: "wrong" }), TypeError);
  assert.ok(new EventPublishError("revoked").message.includes("revoked"));
});
