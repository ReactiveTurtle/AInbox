import assert from "node:assert/strict";
import { test } from "node:test";
import { resolve, join } from "node:path";
import { mkdtemp } from "node:fs/promises";
import { createActionBridge } from "../src/action-bridge.mjs";
import { createActionRoutes } from "../src/action-provider.mjs";
import { startProviderHttp } from "../src/provider-http.mjs";
import { sessionInfo } from "./fixtures/session-info.mjs";
import { fileStorage } from "./fixtures/completion-storage.mjs";

const location = { directory: resolve("artifacts/action-selected"), workspaceID: "workspace_one", project: { id: "project_one" } };
const id = digit => `dispatch_${digit.repeat(64)}`;
const frame = (digit = "a", sessionID = "ses_one", type = "newTask") => ({ dispatchId: id(digit),
  externalId: `${type === "newTask" ? "completion" : "question"}_${sessionID}`,
  sourceRef: { projectId: "project_one", sessionId: sessionID, ...(type === "newTask" ? { messageId: `msg_${sessionID}` } : { requestId: `frm_${sessionID}` }) },
  action: type === "newTask" ? { type, text: "  Exact task\n😀  " } : { type, answer: { " free ": "  Exact reply\n😀  ", many: [" x ", "y"] } } });
function memory() {
  const data = new Map();
  return { data, async get(key) { return structuredClone(data.get(key)); }, async set(key, value) { data.set(key, structuredClone(value)); } };
}
function fixture(override = {}) {
  const storage = override.storage ?? memory(), applied = [], reads = [];
  const options = { connectionKey: "fixture-one", stateKey: "fixture-actions", location, storage,
    getSession: async input => { reads.push(input); if (!["ses_one", "ses_two"].includes(input.sessionID)) throw new Error("NOT_FOUND_PRIVATE"); return sessionInfo(input.sessionID, location); },
    checkCurrent: async input => input.externalId === `${input.action.type === "newTask" ? "completion" : "question"}_${input.sourceRef.sessionId}` ? "current" : "stale",
    perform: async input => { applied.push(input); return { state: "accepted" }; }, ...override };
  return { storage, applied, reads, options, bridge: createActionBridge(options) };
}
const receipt = (digit, state) => ({ dispatchId: id(digit), state });

test("new task and typed question retain two exact native addresses and no source internals", async () => {
  const f = fixture();
  assert.deepEqual(await f.bridge.dispatch(frame()), receipt("a", "accepted"));
  assert.deepEqual(await f.bridge.dispatch(frame("b", "ses_two", "answerQuestion")), receipt("b", "accepted"));
  assert.deepEqual(f.applied.map(value => value.sourceRef), [frame().sourceRef, frame("b", "ses_two", "answerQuestion").sourceRef]);
  assert.equal(f.applied[0].action.text, "  Exact task\n😀  ");
  assert.deepEqual(f.applied[1].action.answer, frame("b", "ses_two", "answerQuestion").action.answer);
  const before = f.reads.length;
  assert.deepEqual(await f.bridge.get(id("a")), receipt("a", "accepted"));
  assert.equal(f.reads.length, before, "GET must not inspect or execute native state");
  assert.equal(f.applied.length, 2);
});

test("identical dispatch coalesces while active and a different payload is a conflict", async () => {
  let release, entered;
  const gate = new Promise(resolve => { release = resolve; }), began = new Promise(resolve => { entered = resolve; });
  let calls = 0;
  const f = fixture({ perform: async () => { calls++; entered(); await gate; return { state: "accepted" }; } });
  const first = f.bridge.dispatch(frame()); await began;
  const repeated = f.bridge.dispatch(frame());
  const changed = frame(); changed.action.text = "Changed";
  await assert.rejects(f.bridge.dispatch(changed), { code: "conflict" });
  assert.deepEqual(await f.bridge.get(id("a")), receipt("a", "dispatching"));
  release(); assert.deepEqual(await first, await repeated); assert.equal(calls, 1);
  assert.deepEqual(await f.bridge.dispatch(frame()), receipt("a", "accepted")); assert.equal(calls, 1);
});

test("a second dispatch ID cannot bypass an occupied external request", async () => {
  const f = fixture(); await f.bridge.dispatch(frame());
  assert.deepEqual(await f.bridge.dispatch(frame("b")), receipt("b", "rejected"));
  assert.equal(f.applied.length, 1);
});

test("object key order is not a new command but user text and array order stay exact", async () => {
  const f = fixture(); const input = frame("a", "ses_one", "answerQuestion");
  await f.bridge.dispatch(input);
  const reordered = { action: { answer: { many: [" x ", "y"], " free ": "  Exact reply\n😀  " }, type: "answerQuestion" },
    sourceRef: Object.fromEntries(Object.entries(input.sourceRef).reverse()), externalId: input.externalId, dispatchId: input.dispatchId };
  assert.deepEqual(await f.bridge.dispatch(reordered), receipt("a", "accepted"));
  reordered.action.answer.many.reverse();
  await assert.rejects(f.bridge.dispatch(reordered), { code: "conflict" });
  assert.equal(f.applied.length, 1);
});

test("foreign session project location workspace and wrong native envelope never execute", async () => {
  const infos = [null, {}, { data: sessionInfo("ses_one", location) }, sessionInfo("ses_two", location),
    sessionInfo("ses_one", location, "foreign"), sessionInfo("ses_one", { directory: resolve("artifacts/foreign"), workspaceID: "workspace_one" }),
    sessionInfo("ses_one", { ...location, workspaceID: "foreign" }), sessionInfo("ses_one", location, "project_one", { parentID: "wrong" })];
  for (const info of infos) {
    const f = fixture({ getSession: async () => info });
    assert.deepEqual(await f.bridge.dispatch(frame()), receipt("a", "rejected")); assert.equal(f.applied.length, 0);
  }
  const f = fixture(); const foreign = frame(); foreign.sourceRef.projectId = "other";
  await f.bridge.dispatch(foreign); assert.equal(f.reads.length, 0); assert.equal(f.applied.length, 0);
  assert.deepEqual(await fixture().bridge.dispatch(frame("a", "ses_unknown")), receipt("a", "rejected"));
});

test("child ownership does not inherit completion filtering or suppress an addressed answer", async () => {
  const f = fixture({ getSession: async ({ sessionID }) => sessionInfo(sessionID, location, "project_one", { parentID: "ses_parent" }) });
  assert.equal((await f.bridge.dispatch(frame("a", "ses_two", "answerQuestion"))).state, "accepted");
  assert.equal(f.applied[0].sourceRef.sessionId, "ses_two");
});

test("known stale is distinct from metadata or checker unavailability", async () => {
  for (const [checkCurrent, expected] of [[async () => "stale", "stale"], [async () => "unavailable", "rejected"],
    [async () => { throw new Error("NATIVE_PRIVATE_SECRET"); }, "rejected"]]) {
    const f = fixture({ checkCurrent });
    assert.equal((await f.bridge.dispatch(frame())).state, expected); assert.equal(f.applied.length, 0);
    assert.ok(!JSON.stringify([...f.storage.data]).includes("NATIVE_PRIVATE_SECRET"));
  }
});

test("a terminal change committed during dispatch-marker persistence prevents the native action", async () => {
  const storage = memory(), original = storage.set; let stale = false;
  storage.set = async (key, state) => { await original(key, state); if (state.operations[id("a")]?.state === "dispatching") stale = true; };
  const f = fixture({ storage, checkCurrent: async () => stale ? "stale" : "current" });
  assert.equal((await f.bridge.dispatch(frame())).state, "stale"); assert.equal(f.applied.length, 0);
});

test("failure before admission never calls native and does not expose storage diagnostics", async () => {
  const f = fixture({ storage: { async get() { return undefined; }, async set() { throw new Error("STORAGE_PRIVATE_SECRET"); } } });
  await assert.rejects(f.bridge.dispatch(frame()), error => error.code === "storage_unavailable" && !error.message.includes("PRIVATE"));
  assert.equal(f.applied.length, 0);
});

test("restored pending is cancelled and restored dispatching is unknown, never re-executed", async () => {
  for (const [phase, expected] of [["pending", "rejected"], ["dispatching", "unknown"]]) {
    const storage = memory(), original = storage.set; let failed = false;
    storage.set = async (key, state) => { await original(key, state); if (!failed && state.operations[id("a")]?.state === phase) { failed = true; throw new Error("lost-store-response"); } };
    const f = fixture({ storage }); await assert.rejects(f.bridge.dispatch(frame()), { code: "storage_unavailable" }); assert.equal(f.applied.length, 0); await f.bridge.close();
    const restored = fixture({ storage });
    assert.deepEqual(await restored.bridge.get(id("a")), receipt("a", expected));
    assert.deepEqual(await restored.bridge.dispatch(frame()), receipt("a", expected)); assert.equal(restored.applied.length, 0);
  }
});

test("native exception after application is unknown and a new ID cannot repeat it", async () => {
  let applied = 0;
  const f = fixture({ perform: async () => { applied++; throw new Error("NATIVE_PRIVATE_SECRET"); } });
  assert.deepEqual(await f.bridge.dispatch(frame()), receipt("a", "unknown")); await f.bridge.close();
  const restored = fixture({ storage: f.storage });
  assert.deepEqual(await restored.bridge.dispatch(frame()), receipt("a", "unknown"));
  assert.deepEqual(await restored.bridge.dispatch(frame("b")), receipt("b", "rejected"));
  assert.equal(applied, 1); assert.equal(restored.applied.length, 0); assert.ok(!JSON.stringify([...f.storage.data]).includes("NATIVE_PRIVATE_SECRET"));
});

test("lost result commit remains unknown rather than calling native again", async () => {
  const storage = memory(), original = storage.set; let failResult = true;
  storage.set = async (key, state) => { if (state.operations[id("a")]?.state === "accepted" && failResult) { failResult = false; throw new Error("commit failure"); } await original(key, state); };
  const f = fixture({ storage }); await assert.rejects(f.bridge.dispatch(frame()), { code: "storage_unavailable" }); assert.equal(f.applied.length, 1);
  assert.deepEqual(await f.bridge.get(id("a")), receipt("a", "unknown"));
  assert.deepEqual(await f.bridge.dispatch(frame()), receipt("a", "unknown")); assert.equal(f.applied.length, 1);
});

test("foreign binding and corrupted receipts are not adopted or reset", async () => {
  const f = fixture(); await f.bridge.dispatch(frame()); const before = structuredClone([...f.storage.data]);
  const foreign = fixture({ storage: f.storage, connectionKey: "other" });
  await assert.rejects(foreign.bridge.get(id("a")), { code: "state_binding_or_version_mismatch" });
  assert.deepEqual([...f.storage.data], before); assert.equal(foreign.applied.length, 0);
  f.storage.data.get(f.options.stateKey).operations[id("a")].state = "future";
  await assert.rejects(f.bridge.get(id("a")), { code: "state_binding_or_version_mismatch" });
});

test("unsupported permissions forged callbacks invalid Unicode and text bounds fail before native", async () => {
  const variants = [];
  for (const field of ["callbackUrl", "token", "sessionID"]) { const input = frame(); input[field] = "forged"; variants.push(input); }
  for (const type of ["permission", "reply", "synthetic"]) { const input = frame(); input.action.type = type; variants.push(input); }
  for (const value of ["", " \n ", "text\0", "\ud800", "x".repeat(1024 * 1024 + 1)]) { const input = frame(); input.action.text = value; variants.push(input); }
  const permission = frame("a", "ses_one", "answerQuestion"); permission.sourceRef.requestId = "perm_one"; variants.push(permission);
  const invalidArray = frame("a", "ses_one", "answerQuestion"); invalidArray.action.answer.many = ["x", "x"]; variants.push(invalidArray);
  const f = fixture();
  for (const input of variants) await assert.rejects(f.bridge.dispatch(input), { code: "invalid_input" });
  assert.equal(f.applied.length, 0); assert.equal(f.reads.length, 0);
});

test("durable file receipt is reused after closing and reopening the owned bridge", async () => {
  const directory = await mkdtemp(join(process.env.LOCALAPPDATA, "Temp/opencode/ainbox-actions-"));
  const storage = fileStorage(join(directory, "actions.json")); const f = fixture({ storage });
  await f.bridge.dispatch(frame()); await f.bridge.close();
  const restored = fixture({ storage }); assert.deepEqual(await restored.bridge.dispatch(frame()), receipt("a", "accepted")); assert.equal(restored.applied.length, 0);
});

test("close drains an already-started action but does not permit another command", async () => {
  let release, entered; const gate = new Promise(resolve => { release = resolve; }), began = new Promise(resolve => { entered = resolve; });
  const f = fixture({ perform: async () => { entered(); await gate; return { state: "accepted" }; } });
  const pending = f.bridge.dispatch(frame()); await began; let drained = false;
  const closing = f.bridge.close().then(() => { drained = true; });
  await assert.rejects(f.bridge.dispatch(frame("b", "ses_two")), { code: "closed" }); assert.equal(drained, false);
  release(); assert.equal((await pending).state, "accepted"); await closing; assert.equal(drained, true);
});

test("authenticated HTTP routes return the exact receipt and isolate other scopes", async () => {
  const f = fixture(), key = "e".repeat(64), routeKey = "a".repeat(64);
  const server = await startProviderHttp({ key, dispatch: createActionRoutes({ bridge: f.bridge, routeKey }) });
  try {
    const path = `${server.baseUrl}ainbox/v1/connections/${routeKey}/actions`;
    const request = async (url, method, body, headers = {}) => fetch(url, { method, redirect: "error", headers: {
      authorization: `Bearer ${key}`, ...(body === undefined ? {} : { "content-type": "application/json" }), ...headers },
      body: body === undefined ? undefined : JSON.stringify(body) });
    let response = await request(path, "POST", frame()); assert.equal(response.status, 200); assert.equal(response.headers.get("cache-control"), "no-store"); assert.deepEqual(await response.json(), receipt("a", "accepted"));
    response = await request(`${path}/${id("a")}`, "GET"); assert.deepEqual(await response.json(), receipt("a", "accepted"));
    assert.equal((await request(path, "POST", frame("b"), { authorization: `Bearer ${"f".repeat(64)}` })).status, 401);
    assert.equal((await request(path, "POST", frame("b"), { origin: "http://127.0.0.1" })).status, 403);
    assert.equal((await request(path.replace(routeKey, "b".repeat(64)), "POST", frame("b"))).status, 404);
    assert.equal((await request(`${path}/${id("b")}`, "GET")).status, 404);
    const changed = frame(); changed.action.text = "Changed"; assert.equal((await request(path, "POST", changed)).status, 409);
    assert.equal(f.applied.length, 1);
  } finally { await f.bridge.close(); await server.close(); }
});
