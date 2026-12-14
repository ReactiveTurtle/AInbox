import assert from "node:assert/strict";
import { createServer } from "node:http";
import { randomBytes } from "node:crypto";
import { test } from "node:test";
import { createRegistration } from "../src/registration.mjs";

async function fixture(t) {
  const token = `ainbox_${randomBytes(32).toString("hex")}`;
  const records = new Map();
  const f = { token, posts: 0, gets: 0, issued: 0, savedToken: null, revoked: false,
    outage: false, loseReply: false, malformed: false, failSecretWrite: false, failRegisteredWrite: false };
  const server = createServer(async (req, res) => {
    res.setHeader("content-type", "application/json");
    if (req.method === "POST" && req.url === "/v1/integrations") {
      f.posts++;
      let raw = ""; for await (const chunk of req) raw += chunk;
      assert.deepEqual(JSON.parse(raw), { name: "Fixture", apiBaseUrl: "http://127.0.0.1:1/provider/" });
      f.issued++;
      if (f.loseReply) { req.socket.destroy(); return; }
      res.writeHead(201);
      res.end(JSON.stringify(f.malformed ? { id: 1, token: "invalid" } : { id: 1, token }));
    } else if (req.method === "GET" && req.url === "/v1/integrations/current") {
      f.gets++;
      if (f.outage) { res.writeHead(503); res.end("{}"); return; }
      if (f.revoked || req.headers.authorization !== `Bearer ${token}`) {
        res.writeHead(401); res.end("{}"); return;
      }
      res.end(JSON.stringify({ id: 1, name: "Fixture", apiBaseUrl: "http://127.0.0.1:1/provider/", createdAtMillis: 1 }));
    } else { res.writeHead(404); res.end("{}"); }
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  t.after(() => new Promise((resolve) => { server.close(resolve); server.closeAllConnections(); }));
  const storage = {
    async get(key) { return records.get(key); },
    async set(key, state) {
      if (f.failRegisteredWrite && state.status === "registered") throw new Error("fixture state write failure");
      records.set(key, structuredClone(state));
    },
  };
  const secrets = {
    async read() { return f.savedToken; },
    async write(secret) {
      if (f.failSecretWrite) throw new Error("fixture secret write failure");
      f.savedToken = secret;
    },
  };
  const options = { coreBaseUrl: `http://127.0.0.1:${server.address().port}/`,
    name: "Fixture", apiBaseUrl: "http://127.0.0.1:1/provider/", stateKey: "fixture/connection", storage, secrets };
  return Object.assign(f, { options, records, create: (override = {}) => createRegistration({ ...options, ...override }) });
}

test("first setup registers once and concurrent calls share the result", async (t) => {
  const f = await fixture(t);
  const client = f.create();
  const results = await Promise.all([client.ensure(), client.ensure(), client.ensure()]);
  assert.ok(results.every((result) => result.id === 1 && result.token === f.token));
  assert.equal(f.posts, 1);
  assert.equal(f.savedToken, f.token);
  assert.ok(!JSON.stringify([...f.records]).includes(f.token));
});

test("reload reuses protected token and checks current identity without POST", async (t) => {
  const f = await fixture(t);
  await f.create().ensure();
  assert.deepEqual(await f.create().ensure(), { id: 1, token: f.token });
  assert.equal(f.posts, 1); assert.equal(f.gets, 1);
});

test("revoked registration is never bypassed by enrolling again", async (t) => {
  const f = await fixture(t);
  await f.create().ensure();
  f.revoked = true;
  await assert.rejects(() => f.create().ensure(), { code: "revoked" });
  await assert.rejects(() => f.create().ensure(), { code: "revoked" });
  assert.equal(f.posts, 1); assert.equal(f.gets, 1);
});

test("temporary core outage does not revoke or register another identity", async (t) => {
  const f = await fixture(t);
  await f.create().ensure();
  f.outage = true;
  await assert.rejects(() => f.create().ensure(), { code: "unavailable" });
  f.outage = false;
  assert.equal((await f.create().ensure()).id, 1);
  assert.equal(f.posts, 1);
});

test("lost registration response leaves a durable unknown marker and no automatic retry", async (t) => {
  const f = await fixture(t);
  f.loseReply = true;
  await assert.rejects(() => f.create().ensure(), { code: "registration_unknown" });
  f.loseReply = false;
  await assert.rejects(() => f.create().ensure(), { code: "registration_unknown" });
  assert.equal(f.posts, 1); assert.equal(f.issued, 1);
});

test("failed OS secret write prevents another POST on reload", async (t) => {
  const f = await fixture(t);
  f.failSecretWrite = true;
  await assert.rejects(() => f.create().ensure());
  f.failSecretWrite = false;
  await assert.rejects(() => f.create().ensure(), { code: "registration_unknown" });
  assert.equal(f.posts, 1);
});

test("crash after token save recovers metadata by GET without registering again", async (t) => {
  const f = await fixture(t);
  f.failRegisteredWrite = true;
  await assert.rejects(() => f.create().ensure());
  assert.equal(f.savedToken, f.token);
  f.failRegisteredWrite = false;
  assert.equal((await f.create().ensure()).id, 1);
  assert.equal(f.posts, 1); assert.equal(f.gets, 1);
});

test("missing token is not interpreted as a fresh connection", async (t) => {
  const f = await fixture(t);
  await f.create().ensure();
  f.savedToken = null;
  await assert.rejects(() => f.create().ensure(), { code: "credential_missing" });
  assert.equal(f.posts, 1);
});

test("orphaned token or mismatched core state never sends it over HTTP", async (t) => {
  const f = await fixture(t);
  f.savedToken = f.token;
  await assert.rejects(() => f.create().ensure(), { code: "connection_state_missing" });
  f.records.set(f.options.stateKey, { coreBaseUrl: "http://127.0.0.1:1/", status: "registered", id: 1 });
  await assert.rejects(() => f.create().ensure(), { code: "connection_state_mismatch" });
  assert.equal(f.posts, 0); assert.equal(f.gets, 0);
});

test("malformed creation response cannot cause automatic registration retries", async (t) => {
  const f = await fixture(t);
  f.malformed = true;
  await assert.rejects(() => f.create().ensure(), { code: "invalid_response" });
  await assert.rejects(() => f.create().ensure(), { code: "registration_unknown" });
  assert.equal(f.posts, 1);
});

test("store/marker failures before POST do not contact core", async (t) => {
  const f = await fixture(t);
  await assert.rejects(() => f.create({ secrets: { async read() { throw new Error("unavailable"); } } }).ensure());
  await assert.rejects(() => f.create({ storage: { async get() {}, async set() { throw new Error("unavailable"); } } }).ensure());
  assert.equal(f.posts, 0);
});

test("redirects are not followed with registration or authentication", async (t) => {
  const f = await fixture(t);
  const redirect = createServer((_req, res) => { res.writeHead(307, { location: f.options.coreBaseUrl }); res.end(); });
  await new Promise((resolve) => redirect.listen(0, "127.0.0.1", resolve));
  t.after(() => new Promise((resolve) => { redirect.close(resolve); redirect.closeAllConnections(); }));
  await assert.rejects(() => f.create({ coreBaseUrl: `http://127.0.0.1:${redirect.address().port}/` }).ensure(), { code: "registration_unknown" });
  assert.equal(f.posts, 0); assert.equal(f.gets, 0);
});
