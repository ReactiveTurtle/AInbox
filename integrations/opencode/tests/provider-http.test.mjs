import assert from "node:assert/strict";
import { request } from "node:http";
import { randomBytes } from "node:crypto";
import { test } from "node:test";
import { startProviderHttp } from "../src/provider-http.mjs";

function send(baseUrl, { method = "POST", path = "/fixture", headers = {}, body = "{}" } = {}) {
  return new Promise((resolve, reject) => {
    const url = new URL(baseUrl);
    const req = request({ hostname: url.hostname, port: url.port, method, path,
      headers: { "content-type": "application/json", ...headers } }, (res) => {
      let data = "";
      res.setEncoding("utf8");
      res.on("data", (part) => { data += part; });
      res.on("end", () => resolve({ status: res.statusCode, headers: res.headers, body: JSON.parse(data) }));
    });
    req.setTimeout(5000, () => req.destroy(new Error("Fixture timeout")));
    req.on("error", reject);
    req.end(body);
  });
}

async function fixture(t, dispatch) {
  const key = randomBytes(32).toString("hex");
  let calls = 0;
  const server = await startProviderHttp({ key, dispatch: dispatch ?? (async (input) => {
    calls++;
    return { status: 200, body: { method: input.method, path: input.path, body: input.body ?? null } };
  }) });
  t.after(() => server.close());
  return { ...server, key, headers: { authorization: `Bearer ${key}` }, calls: () => calls };
}

test("authenticated loopback request reaches dispatch; responses are not cacheable", async (t) => {
  const f = await fixture(t);
  const result = await send(f.baseUrl, { headers: f.headers, body: '{"text":"fixture"}' });
  assert.equal(result.status, 200);
  assert.deepEqual(result.body, { method: "POST", path: "/fixture", body: { text: "fixture" } });
  assert.equal(result.headers["cache-control"], "no-store");
  assert.equal(f.calls(), 1);
});

test("absent, wrong and repeated Authorization never reach dispatch", async (t) => {
  const f = await fixture(t);
  for (const authorization of [undefined, "Bearer wrong", `Bearer ${f.key}-extra`, [`Bearer ${f.key}`, `Bearer ${f.key}`]]) {
    const result = await send(f.baseUrl, { headers: authorization === undefined ? {} : { authorization } });
    assert.equal(result.status, 401);
  }
  assert.equal(f.calls(), 0);
});

test("browser and rebinding Host requests are refused even with a valid key", async (t) => {
  const f = await fixture(t);
  for (const extra of [{ origin: "null" }, { "sec-fetch-site": "same-origin" },
    { host: "evil.invalid" }, { host: "localhost" }, { host: "127.0.0.1:1" }]) {
    assert.equal((await send(f.baseUrl, { headers: { ...f.headers, ...extra } })).status, 403);
  }
  assert.equal(f.calls(), 0);
});

test("JSON/method/target validation happens before dispatch", async (t) => {
  const f = await fixture(t);
  for (const [options, expected] of [
    [{ method: "DELETE" }, 405], [{ path: "http://evil.invalid/" }, 400], [{ path: "//evil.invalid/" }, 400],
    [{ body: "not-json" }, 400], [{ headers: { "content-type": "text/plain" } }, 415],
    [{ headers: { "content-length": String(2 * 1024 * 1024 + 1) }, body: "" }, 413],
  ]) {
    const result = await send(f.baseUrl, { ...options, headers: { ...f.headers, ...options.headers } });
    assert.equal(result.status, expected);
  }
  assert.equal(f.calls(), 0);
});

test("chunked oversized input is refused", async (t) => {
  const f = await fixture(t);
  assert.equal((await send(f.baseUrl, { headers: f.headers, body: "x".repeat(2 * 1024 * 1024 + 1) })).status, 413);
  assert.equal(f.calls(), 0);
});

test("GET status requests can be routed without changing actions", async (t) => {
  const f = await fixture(t);
  const result = await send(f.baseUrl, { method: "GET", path: "/fixture/status", headers: f.headers, body: "" });
  assert.equal(result.status, 200);
  assert.equal(result.body.body, null);
});

test("independent locations cannot reuse another listener's key", async (t) => {
  const one = await fixture(t);
  const two = await fixture(t);
  assert.notEqual(one.baseUrl, two.baseUrl);
  const results = await Promise.all([
    send(one.baseUrl, { headers: two.headers }), send(two.baseUrl, { headers: one.headers }),
    send(one.baseUrl, { headers: one.headers }), send(two.baseUrl, { headers: two.headers }),
  ]);
  assert.deepEqual(results.map((result) => result.status), [401, 401, 200, 200]);
  assert.equal(one.calls(), 1); assert.equal(two.calls(), 1);
});

test("dispatch exceptions do not leak private payloads or keys", async (t) => {
  const f = await fixture(t, async () => { throw new Error("private-fixture-payload"); });
  const result = await send(f.baseUrl, { headers: f.headers });
  assert.equal(result.status, 500);
  assert.deepEqual(result.body, { error: "provider_failure" });
});

test("cannot configure a weak key or an invalid port", async () => {
  for (const options of [{ key: "weak" }, { key: "a".repeat(64), port: -1 }, { key: "a".repeat(64), port: 65536 }]) {
    await assert.rejects(() => startProviderHttp({ dispatch: async () => ({}), ...options }), TypeError);
  }
});

test("closing the owned listener releases its port for a reload", async () => {
  const key = randomBytes(32).toString("hex");
  const dispatch = async () => ({ status: 200, body: { ok: true } });
  const first = await startProviderHttp({ key, dispatch });
  const port = Number(new URL(first.baseUrl).port);
  await assert.rejects(() => startProviderHttp({ key, port, dispatch }), { code: "EADDRINUSE" });
  await first.close();
  const reloaded = await startProviderHttp({ key, port, dispatch });
  try {
    assert.equal((await send(reloaded.baseUrl, { headers: { authorization: `Bearer ${key}` } })).status, 200);
  } finally { await reloaded.close(); }
});
