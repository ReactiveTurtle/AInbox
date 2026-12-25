import { isDeepStrictEqual } from "node:util";
import { normalizeQuestion } from "./question-normalizer.mjs";

function validAnswer(question, answer) {
  if (answer === null || typeof answer !== "object" || Array.isArray(answer)) return false;
  const keys = new Set(question.fields.map(field => field.key));
  if (Object.keys(answer).some(key => !keys.has(key))) return false;
  for (const field of question.fields) {
    if (!Object.hasOwn(answer, field.key)) { if (field.required) return false; else continue; }
    const value = answer[field.key];
    const validText = text => typeof text === "string" && text.isWellFormed() && !text.includes("\0");
    if (field.type === "multipleChoice") {
      if (!Array.isArray(value) || !value.every(validText) || new Set(value).size !== value.length || (field.required && !value.length)) return false;
      if (!field.allowCustom && value.some(item => !field.options.some(option => option.value === item))) return false;
    } else {
      if (!validText(value) || (field.required && !value.trim())) return false;
      if (field.type === "singleChoice" && !field.allowCustom && !field.options.some(option => option.value === value)) return false;
    }
  }
  return true;
}

/** No prompt(), no retry, no lookup of a different/latest question. Ledger owns dedup. */
export function createNativeAnswerQuestion({ getQuestion, getForm, reply }) {
  if (![getQuestion, getForm, reply].every(value => typeof value === "function")) throw new TypeError("Native question API unavailable");
  async function checkCurrent(frame) {
    if (frame.action.type !== "answerQuestion") return "unavailable";
    const known = await getQuestion(frame);
    if (!known) return "stale";
    const form = await getForm({ sessionID: frame.sourceRef.sessionId, formID: frame.sourceRef.requestId });
    if (form?.id !== frame.sourceRef.requestId || form.sessionID !== frame.sourceRef.sessionId) return "unavailable";
    if (["answered", "cancelled"].includes(form.state?.status)) return "stale";
    if (form.state?.status !== "pending") return "unavailable";
    const projection = normalizeQuestion(form, "2.2.7");
    if (projection.title !== known.title || !isDeepStrictEqual(projection.question, known.question)) return "unavailable";
    if (!validAnswer(projection.question, frame.action.answer)) return "invalid";
    // The form read may have raced a native terminal event observed by the source.
    return await getQuestion(frame) ? "current" : "stale";
  }
  return Object.freeze({ checkCurrent, async perform(frame) {
    const current = await checkCurrent(frame);
    if (current !== "current") return { state: current === "stale" ? "stale" : "rejected" };
    const ref = { sessionID: frame.sourceRef.sessionId, formID: frame.sourceRef.requestId };
    try { await reply({ ...ref, answer: frame.action.answer }); }
    catch (error) {
      return { state: error?.code === "native_question_stale" ? "stale" :
        error?.code === "native_question_invalid_answer" ? "rejected" : "unknown" };
    }
    // A native receipt is not a consumer read. Confirm the exact settled answer;
    // failed verification is unknown, never permission to send another POST.
    let settled;
    try { settled = await getForm(ref); } catch { return { state: "unknown" }; }
    return { state: settled?.id === ref.formID && settled.sessionID === ref.sessionID &&
      settled.state?.status === "answered" && isDeepStrictEqual(settled.state.answer, frame.action.answer) ? "accepted" : "unknown" };
  } });
}
