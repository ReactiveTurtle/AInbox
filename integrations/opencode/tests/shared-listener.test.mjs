import assert from "node:assert/strict";
import { createServer } from "node:net";
import { test } from "node:test";
import { acquireCompletionListener } from "../src/provider-http.mjs";

async function listen(server, port = 0) {
  await new Promise((ok, fail) => { server.once("error", fail); server.listen(port, "127.0.0.1", ok); });
  return server.address().port;
}
const close = server => new Promise(ok => server.close(ok));
async function unusedPort() { const s = createServer(); const port = await listen(s); await close(s); return port; }
const scope = char => char.repeat(64);

test("different module instances/locations share one transport; last idempotent lease releases it", async t => {
  const port = await unusedPort();
  const otherModule = await import(`../src/provider-http.mjs?isolated=${port}`);
  const [a, b] = await Promise.all([
    acquireCompletionListener({ port, scope: scope("a") }),
    otherModule.acquireCompletionListener({ port, scope: scope("b") }),
  ]);
  t.after(() => Promise.all([a.close(), b.close()]));
  assert.equal(a.baseUrl, b.baseUrl);
  assert.equal((await fetch(a.baseUrl)).status, 401);
  await assert.rejects(acquireCompletionListener({ port, scope: scope("a") }), /already owns/);
  await a.close(); await a.close();
  assert.equal((await fetch(b.baseUrl)).status, 401, "first unload must not close second transport");
  const replacement = await acquireCompletionListener({ port, scope: scope("a") });
  t.after(() => replacement.close());
  await b.close();
  assert.equal((await fetch(replacement.baseUrl)).status, 401);
  await replacement.close(); await replacement.close();
  const probe = createServer(); await listen(probe, port); await close(probe);
});

test("foreign occupied port fails without adoption; failed bind does not poison retry after owner exits", async () => {
  const foreign = createServer(); const port = await listen(foreign);
  try {
    const results = await Promise.allSettled([
      acquireCompletionListener({ port, scope: scope("a") }),
      acquireCompletionListener({ port, scope: scope("b") }),
    ]);
    for (const result of results) {
      assert.equal(result.status, "rejected"); assert.equal(result.reason.code, "EADDRINUSE");
    }
    assert.equal(foreign.listening, true);
  } finally { await close(foreign); }
  const lease = await acquireCompletionListener({ port, scope: scope("a") });
  await lease.close();
});

test("acquisition during last release waits for close, then rebinds configured port", async () => {
  const port = await unusedPort();
  const a = await acquireCompletionListener({ port, scope: scope("a") });
  const closing = a.close();
  const b = await acquireCompletionListener({ port, scope: scope("b") });
  try { await closing; assert.equal((await fetch(b.baseUrl)).status, 401); }
  finally { await b.close(); }
});

test("lease refuses automatic port selection and invalid/ambiguous ownership", async () => {
  for (const input of [{ port: 0, scope: scope("a") }, { port: 65536, scope: scope("a") },
    { port: 6000, scope: "session-last-active" }]) {
    await assert.rejects(acquireCompletionListener(input), TypeError);
  }
});

test("shared listener routes each callback only to its exact authenticated owner", async () => {
  const port = await unusedPort();
  const a = await acquireCompletionListener({ port, scope: scope("a") });
  const b = await acquireCompletionListener({ port, scope: scope("b") });
  let callsA = 0, callsB = 0;
  a.setActions({ key: scope("c"), dispatch: async () => { callsA++; return { status: 200, body: { owner: "a" } }; } });
  b.setActions({ key: scope("d"), dispatch: async () => { callsB++; return { status: 200, body: { owner: "b" } }; } });
  const call = (owner, key) => fetch(`${a.baseUrl}ainbox/v1/connections/${scope(owner)}/actions`, {
    method: "POST", headers: { authorization: `Bearer ${scope(key)}`, "content-type": "application/json" }, body: "{}" });
  try {
    assert.equal((await call("a", "d")).status, 401);
    assert.equal((await call("b", "c")).status, 401);
    assert.deepEqual(await (await call("a", "c")).json(), { owner: "a" });
    await a.close();
    assert.equal((await call("a", "c")).status, 401);
    assert.deepEqual(await (await call("b", "d")).json(), { owner: "b" });
    assert.equal(callsA, 1); assert.equal(callsB, 1);
  } finally { await a.close(); await b.close(); }
});

test("legacy transport is refused without stealing or changing its owners; clean release permits the new callback listener", async () => {
  const {startProviderHttp}=await import("../src/provider-http.mjs");
  const port=await unusedPort();
  const old=await startProviderHttp({port,key:scope("c"),dispatch:async()=>({status:404,body:{}})});
  const key=Symbol.for("ainbox.opencode.completion-listeners.v1");
  const registry=globalThis[key]??=new Map();
  const legacy={owners:new Set([scope("a")]),ready:Promise.resolve(old),closing:null};
  registry.set(port,legacy);let attempted;
  try{
    await assert.rejects(async()=>{attempted=await acquireCompletionListener({port,scope:scope("b")});},{code:"legacy_listener_in_use"});
    assert.deepEqual([...legacy.owners],[scope("a")]);assert.equal(registry.get(port),legacy);
    assert.equal((await fetch(old.baseUrl)).status,401);
  }finally{await attempted?.close();registry.delete(port);await old.close();}
  const next=await acquireCompletionListener({port,scope:scope("b")});
  try{next.setActions({key:scope("d"),dispatch:async()=>({status:200,body:{ok:true}})});
    const response=await fetch(`${next.baseUrl}ainbox/v1/connections/${scope("b")}/actions`,{method:"POST",headers:{authorization:`Bearer ${scope("d")}`,"content-type":"application/json"},body:"{}"});
    assert.equal(response.status,200);assert.deepEqual(await response.json(),{ok:true});
  }finally{await next.close();}
});
