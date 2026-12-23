import assert from "node:assert/strict";
import { test } from "node:test";
import { resolve } from "node:path";
import { createCompletionBridge } from "../src/completion-bridge.mjs";
import { sessionInfo } from "./fixtures/session-info.mjs";

const location = { directory: resolve("artifacts/completion-presentation"), project: { id: "project_one" } };
function fixture() {
  const saved = new Map();
  let title = "Сессия исходного проекта 💬";
  const storage = { async get(key) { return structuredClone(saved.get(key)); },
    async set(key, value) { saved.set(key, structuredClone(value)); } };
  const options = { connectionKey: "presentation", location, sessionIDs: ["ses_original"], storage, stateKey: "fixture",
    getCompletionPolicy: async () => ({ enabled: true, revision: 0, enabledSinceMillis: 0 }),
    getSession: async ({ sessionID }) => sessionInfo(sessionID, location, "project_one", { title }),
    getMessage: async ({ messageID }) => ({ id: messageID, type: "assistant", finish: "stop",
      time: { created: 1, completed: 2 }, content: [{ type: "text", text: "Exact result" }] }) };
  return { saved, options, rename(value) { title = value; }, create: () => createCompletionBridge(options) };
}
async function complete(source) {
  for (const [seq, type, data] of [[1, "session.execution.started", {}],
    [2, "session.step.ended", { assistantMessageID: "msg_original", finish: "stop" }],
    [3, "session.execution.succeeded", {}]]) {
    await source.observe({ id: `evt_${seq}`, type, location: { directory: location.directory },
      durable: { aggregateID: "ses_original", seq }, data: { sessionID: "ses_original", ...data } });
  }
  await source.resolvePending();
}
const ack = event => ({ externalId: event.externalId, state: event.state, changed: false });

test("new completion carries a title snapshot without using it for exact addressing", async () => {
  const f = fixture(); const source = f.create(); await complete(source);
  f.rename("Renamed after enqueue");
  const sent = [];
  await f.create().flush(async event => { sent.push(event); return ack(event); });
  assert.deepEqual(sent[0].completion, {});
  assert.equal(sent[0].sessionTitle, "Сессия исходного проекта 💬");
  assert.equal(sent[0].sourceRef.sessionId, "ses_original");
  assert.equal(sent[0].sourceRef.messageId, "msg_original");
});

test("an already queued legacy event keeps its exact payload after reload", async () => {
  const f = fixture(); await complete(f.create());
  const state = f.saved.get("fixture");
  delete state.outbox[0].event.completion; delete state.outbox[0].event.sessionTitle;
  const original = structuredClone(state.outbox[0].event);
  f.rename("New native title");
  const sent = [];
  await f.create().flush(async event => { sent.push(event); return ack(event); });
  assert.deepEqual(sent, [original]);
});

test("invalid or unavailable native display titles are omitted, never truncated or substituted", async () => {
  for (const title of [undefined, null, "", "  ", "Title\nforged status", "я".repeat(241)]) {
    const f = fixture(); f.rename(title); const source = f.create(); await complete(source);
    const sent = []; await source.flush(async event => { sent.push(event); return ack(event); });
    assert.equal(sent.length, 1);
    assert.deepEqual(sent[0].completion, {});
    assert.equal(Object.hasOwn(sent[0], "sessionTitle"), false);
    assert.equal(sent[0].sourceRef.sessionId, "ses_original");
  }
});
