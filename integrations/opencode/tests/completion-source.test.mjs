import assert from "node:assert/strict";
import { test } from "node:test";
import { createServer } from "node:http";
import { createServer as tcpServer } from "node:net";
import { randomBytes } from "node:crypto";
import { resolve } from "node:path";
import { startCompletionSource } from "../src/completion-source.mjs";
import { COMPLETION_EVENT_TYPES } from "../src/completion-bridge.mjs";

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
  const f = { posts: 0, gets: 0, events: [], states: new Map(), revoked: false, unavailable: false, loseRegistration: false, draft: null, token };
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
    if (req.url === "/v1/integrations/current" && req.method === "GET") {
      f.gets++; res.end(JSON.stringify({ id: 1, name: "OpenCode", apiBaseUrl: f.draft.apiBaseUrl, createdAtMillis: 1 })); return;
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
  f.baseUrl = `http://127.0.0.1:${server.address().port}/`;
  return f;
}
async function context(core, override = {}) {
  const stream = channel();
  const reads = [];
  const ctx = {
    app: { version: "2.2.7" },
    location: { directory: resolve("artifacts/source-location"), workspaceID: "work_one", project: { id: "project_one" } },
    options: { enabled: true, profileId: "fixture-one", providerPort: await unusedPort(), sessions: ["ses_one"], coreBaseUrl: core.baseUrl },
    storage: memory(),
    session: { message: { async get(input, requestOptions) {
      reads.push(input);
      assert.ok(requestOptions.signal instanceof AbortSignal);
      return { id: input.messageID, type: "assistant", finish: "stop", time: { created: 1, completed: 2 },
        content: [{ type: "reasoning", text: "PRIVATE_REASONING" }, { type: "text", text: "Fixture final" }] };
    } } },
    event: { subscribe(options) {
      assert.deepEqual(options.types, [...COMPLETION_EVENT_TYPES]);
      options.signal.addEventListener("abort", () => stream.close(), { once: true });
      return stream;
    } },
    ...override,
  };
  return { ctx, stream, reads };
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
async function start(t, f, secrets = vault()) {
  const diagnostics = [];
  const source = await startCompletionSource(f.ctx, { openSecrets: secrets.openSecrets, report: code => diagnostics.push(code) });
  t.after(() => source.close());
  await source.idle();
  return { source, secrets, diagnostics };
}

test("disabled setup touches no credentials, listeners, storage or subscriptions", async () => {
  let opened = false;
  const source = await startCompletionSource({ options: {}, app: {} }, { openSecrets: async () => { opened = true; throw new Error("must not run"); } });
  await source.idle(); await source.close();
  assert.equal(opened, false);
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
  assert.deepEqual(f.reads, [{ sessionID: "ses_one", messageID: "msg_final" }]);
  assert.equal((await source.status()).pendingEvents, 0);
  assert.ok(!JSON.stringify([...f.ctx.storage.records]).includes(http.token));
  assert.ok(!JSON.stringify([...f.ctx.storage.records]).includes("PRIVATE_REASONING"));
  await source.close();
  assert.equal(f.stream.closed, true);
  await canBind(f.ctx.options.providerPort);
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
  const { source } = await start(t, f);
  const foreign = native(f.ctx, "session.execution.succeeded", 1); foreign.data.sessionID = "ses_other";
  const otherLocation = native(f.ctx, "session.execution.succeeded", 1); otherLocation.location.directory = resolve("artifacts/other-location");
  await f.stream.push(foreign); await f.stream.push(otherLocation); await source.idle();
  assert.equal(f.reads.length, 0); assert.equal(http.events.length, 0);
});

test("new execution sends cleanup event while a native final read is still pending", async t => {
  const http = await core(t);
  let release;
  let began;
  const gate = new Promise(resolve => { release = resolve; });
  const reading = new Promise(resolve => { began = resolve; });
  const f = await context(http, { session: { message: { async get(input, requestOptions) {
    began();
    await Promise.race([gate, new Promise((_, reject) => {
      requestOptions.signal.addEventListener("abort", () => reject(new Error("Fixture aborted")), { once: true });
    })]);
    return { id: input.messageID, type: "assistant", finish: "stop", time: { created: 1, completed: 2 }, content: [{ type: "text", text: "Late fixture final" }] };
  } } } });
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

test("401 during event publication stops the source instead of auto-enrolling", async t => {
  const http = await core(t);
  const f = await context(http);
  const { source, diagnostics } = await start(t, f);
  http.revoked = true;
  await execution(f); await source.idle();
  await source.close();
  assert.equal(f.stream.closed, true);
  assert.equal(http.posts, 1);
  assert.ok(diagnostics.includes("revoked"));
  assert.equal((await source.status()).pendingEvents, 1);
});

test("lost registration receipt is not retried on plugin reload and queued completion is retained", async t => {
  const http = await core(t); http.loseRegistration = true;
  const f = await context(http);
  const first = await start(t, f);
  await execution(f); await first.source.idle();
  assert.equal((await first.source.status()).pendingEvents, 1);
  await first.source.close();
  http.loseRegistration = false;
  const reloaded = await context(http, { options: f.ctx.options, storage: f.ctx.storage });
  const second = await start(t, reloaded, first.secrets);
  assert.equal(http.posts, 1); assert.equal(http.events.length, 0);
  assert.ok(second.diagnostics.includes("registration_unknown"));
  assert.equal((await second.source.status()).pendingEvents, 1);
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
