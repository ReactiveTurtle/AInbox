import test from "node:test";
import assert from "node:assert/strict";
import { createNativeAnswerQuestion } from "../src/native-answer-question.mjs";
import { normalizeQuestion } from "../src/question-normalizer.mjs";

function fixture() {
  const form = { id: "frm_exact", sessionID: "ses_exact", title: "Question", state: { status: "pending" }, fields: [
    { key: "target", type: "string", title: "Target", required: true, options: [{ value: "test", label: "Тест" }], custom: false },
    { key: "comment", type: "string", title: "Comment", required: false },
    { key: "checks", type: "multiselect", title: "Checks", required: true, options: [{ value: "smoke", label: "Короткая" }], custom: false },
  ] };
  const normalized = normalizeQuestion(form, "2.2.7");
  const known = { externalId: "question_exact", title: normalized.title, question: normalized.question };
  const frame = { externalId: known.externalId, sourceRef: normalized.sourceRef,
    action: { type: "answerQuestion", answer: { target: "test", comment: "Как есть\n😀", checks: ["smoke"] } } };
  const f = { form, known, frame, current: true, reads: 0, replies: [], loseReply: false, failConfirmation: false };
  f.native = createNativeAnswerQuestion({ getQuestion: async input => f.current && input.externalId === known.externalId ? structuredClone(known) : null,
    getForm: async ref => { f.reads++; assert.deepEqual(ref, { sessionID: "ses_exact", formID: "frm_exact" });
      if (f.failConfirmation && f.replies.length) throw new Error("Unconfirmed result"); return structuredClone(form); },
    reply: async input => { f.replies.push(structuredClone(input)); form.state = { status: "answered", answer: structuredClone(input.answer) };
      if (f.loseReply) throw new Error("Uncertain"); },
  });
  return f;
}
test("native question adapter submits unchanged values to the exact form and confirms the settled answer", async () => {
  const f = fixture(); assert.equal(await f.native.checkCurrent(f.frame), "current");
  assert.deepEqual(await f.native.perform(f.frame), { state: "accepted" });
  assert.deepEqual(f.replies, [{ sessionID: "ses_exact", formID: "frm_exact", answer: f.frame.action.answer }]);
});
for (const answer of [{}, { target: "label not value", checks: ["smoke"] }, { target: "test", checks: [] },
  { target: "test", checks: ["unknown"] }, { target: "test", checks: ["smoke", "smoke"] },
  { target: "test", checks: ["smoke"], foreign: "hidden field" }, { target: "test", checks: ["smoke"], comment: 123 }]) {
  test(`invalid answer is rejected without a native call: ${JSON.stringify(answer)}`, async () => {
    const f = fixture(); f.frame.action.answer = answer;
    assert.deepEqual(await f.native.perform(f.frame), { state: "rejected" }); assert.equal(f.replies.length, 0);
  });
}
test("missing/terminal source cannot become a native reply", async () => {
  const f = fixture(); f.current = false;
  assert.deepEqual(await f.native.perform(f.frame), { state: "stale" }); assert.equal(f.reads, 0);
  f.current = true; f.form.state = { status: "cancelled" };
  assert.deepEqual(await f.native.perform(f.frame), { state: "stale" }); assert.equal(f.replies.length, 0);
});
test("changed native content or returned address is unavailable, not a new question target", async () => {
  const f = fixture(); f.form.fields[0].options[0].value = "changed";
  assert.equal(await f.native.checkCurrent(f.frame), "unavailable");
  f.form.sessionID = "ses_foreign";
  assert.equal(await f.native.checkCurrent(f.frame), "unavailable"); assert.equal(f.replies.length, 0);
});
test("uncertain reply or failed exact confirmation remains unknown", async () => {
  for (const kind of ["loseReply", "failConfirmation"]) {
    const f = fixture(); f[kind] = true;
    assert.deepEqual(await f.native.perform(f.frame), { state: "unknown" }); assert.equal(f.replies.length, 1);
  }
});
