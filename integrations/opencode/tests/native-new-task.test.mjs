import assert from "node:assert/strict";
import { test } from "node:test";
import { createNativeNewTask } from "../src/native-new-task.mjs";

const frame = { dispatchId: `dispatch_${"a".repeat(64)}`, externalId: "completion_one",
  sourceRef: { sessionId: "ses_one", messageId: "msg_final" }, action: { type: "newTask", text: "  Поручение\n😀  " } };
const final = { id: "msg_final", type: "assistant", finish: "stop", time: { completed: 2 } };
test("native task uses exact original session and compares the admitted input rather than a resolved promise", async () => {
  const calls = [];
  const session = { context: async () => [final], prompt: async input => {
    calls.push(input); return { id: input.id, sessionID: input.sessionID, type: "user", delivery: input.delivery,
      payload: { text: input.text, metadata: input.metadata } };
  } };
  const adapter = createNativeNewTask({ session, isCurrent: async () => true });
  assert.equal(await adapter.checkCurrent(frame), "current");
  assert.deepEqual(await adapter.perform(frame), { state: "accepted" });
  assert.equal(calls[0].sessionID, "ses_one"); assert.equal(calls[0].text, frame.action.text);
  assert.equal(calls[0].delivery, "queue"); assert.equal(calls[0].resume, undefined);
  session.prompt = async input => ({ id: input.id, sessionID: input.sessionID, type: "user", delivery: "queue",
    payload: { text: "OLD CONTENT AT SAME ID", metadata: input.metadata } });
  assert.deepEqual(await adapter.perform(frame), { state: "unknown" });
});
test("known continuation blocks a new task; missing compacted context is unavailable, not source closure", async () => {
  for (const [messages, current, expected] of [[[final], false, "stale"],
    [[final, { id: "msg_user", type: "user" }], true, "stale"], [[], true, "unavailable"]]) {
    let calls = 0;
    const adapter = createNativeNewTask({ session: { context: async () => messages, prompt: async () => { calls++; } }, isCurrent: async () => current });
    assert.equal(await adapter.checkCurrent(frame), expected);
    assert.notEqual((await adapter.perform(frame)).state, "accepted"); assert.equal(calls, 0);
  }
});
