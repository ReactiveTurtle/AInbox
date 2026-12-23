import assert from "node:assert/strict";
import { test } from "node:test";
import { createWatchController } from "../src/watch-controller.mjs";

const scope = sessionID => ({ sessionID, location: { directory: "C:\\fixture", workspaceID: "work_one" } });
const value = (sessionID, enabled = false, revision = 0, mode = enabled ? "on" : "inherit") => ({ sessionID, enabled, revision, mode, globalEnabled: false, enabledSinceMillis: enabled ? 100 : null });
function deferred() { let resolve, reject; const promise = new Promise((yes, no) => { resolve = yes; reject = no; }); return { promise, resolve, reject }; }

test("only addressed ACK changes display; pending toggle is not optimistic and uses native second location options", async () => {
  const pending = deferred(), calls = [];
  const controller = createWatchController({ call: async (method, input, options) => {
    calls.push({ method, input, location: options.location });
    assert.ok(options.signal instanceof AbortSignal);
    return method === "getWatch" ? value(input.sessionID) : pending.promise;
  } });
  await controller.select(scope("ses_one"));
  const setting = controller.toggle();
  assert.equal(controller.snapshot().status, "pending"); assert.equal(controller.snapshot().value.enabled, false);
  await controller.toggle(); assert.equal(calls.filter(c => c.method === "setWatchMode").length, 1);
  assert.deepEqual(calls[1], { method: "setWatchMode", input: { sessionID: "ses_one", mode: "on", expectedRevision: 0 }, location: scope("ses_one").location });
  pending.resolve(value("ses_one", true, 1)); await setting;
  assert.equal(controller.snapshot().value.enabled, true); assert.equal(controller.snapshot().status, "ready");
  controller.dispose();
});

test("navigation/unmount invalidates late reads and mutation ACKs; B is never changed by A", async () => {
  const lateRead = deferred(), lateSet = deferred(), calls = [];
  const controller = createWatchController({ call: async (method, input) => {
    calls.push({ method, input });
    if (method === "setWatchMode") return lateSet.promise;
    return input.sessionID === "ses_one" ? lateRead.promise : value(input.sessionID);
  } });
  const first = controller.select(scope("ses_one"));
  await controller.select(scope("ses_two")); lateRead.resolve(value("ses_one", true, 1)); await first;
  assert.deepEqual(controller.snapshot().value, value("ses_two"));
  const setting = controller.toggle();
  await controller.select(scope("ses_three"));
  lateSet.resolve(value("ses_two", true, 1)); await setting;
  assert.deepEqual(controller.snapshot().value, value("ses_three"));
  assert.deepEqual(calls.filter(c => c.method === "setWatchMode").map(c => c.input.sessionID), ["ses_two"]);
  controller.dispose(); const before = controller.snapshot(); await controller.toggle(); await controller.refresh();
  assert.deepEqual(controller.snapshot(), before);
});

test("unknown SET outcome/conflict/invalid ACK reconciles by GET only, no automatic mutating retry", async () => {
  for (const result of [new Error("timeout"), new Error("conflict"), value("ses_other", true, 1), value("ses_one", true, 0)]) {
    const calls = [];
    const controller = createWatchController({ call: async (method, input) => {
      calls.push(method);
      if (method === "getWatch") return value(input.sessionID, calls.length > 1, calls.length > 1 ? 1 : 0);
      if (result instanceof Error) throw result;
      return result;
    } });
    await controller.select(scope("ses_one")); await controller.toggle();
    assert.deepEqual(calls, ["getWatch", "setWatchMode", "getWatch"]);
    assert.equal(controller.snapshot().status, "ready"); assert.equal(controller.snapshot().value.enabled, true);
    assert.match(controller.snapshot().notice, /не подтверждено/);
    controller.dispose();
  }
});

test("unknown scope or failed/misaddressed GET is visibly unavailable and cannot mutate", async () => {
  const calls = [];
  const controller = createWatchController({ call: async method => { calls.push(method); return value("ses_other"); } });
  await controller.select(null); await controller.toggle(); assert.equal(calls.length, 0);
  await controller.select(scope("ses_one"));
  assert.equal(controller.snapshot().value, null); assert.equal(controller.snapshot().status, "failed");
  await controller.toggle(); assert.deepEqual(calls, ["getWatch"]);
  controller.dispose();
});

test("two mounted TUI controllers use CAS; loser reconciles authoritative state, never replays SET", async () => {
  let authoritative = value("ses_one"); const calls = [];
  const call = async (method, input) => {
    calls.push(method);
    if (method === "getWatch") return structuredClone(authoritative);
    if (input.expectedRevision !== authoritative.revision) throw new Error("conflict");
    authoritative = value(input.sessionID, input.mode === "on", authoritative.revision + 1, input.mode);
    return structuredClone(authoritative);
  };
  const a = createWatchController({ call }), b = createWatchController({ call });
  await Promise.all([a.select(scope("ses_one")), b.select(scope("ses_one"))]);
  await a.toggle(); await b.toggle();
  assert.deepEqual(a.snapshot().value, authoritative); assert.deepEqual(b.snapshot().value, authoritative);
  assert.equal(calls.filter(c => c === "setWatchMode").length, 2);
  assert.match(b.snapshot().notice, /не подтверждено/);
  a.dispose(); b.dispose();
});
