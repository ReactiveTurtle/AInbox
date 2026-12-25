import assert from "node:assert/strict";
import { test } from "node:test";
import { normalizeQuestion, QuestionMappingError } from "../src/question-normalizer.mjs";

const version = "2.2.7";
const textField = () => ({ key: " text ", type: "string", title: " Точный вопрос ", description: "  Текст\n😀  ", required: false });
const choice = type => ({ key: type, type, title: "Выбор", required: true, custom: true,
  options: [{ value: " a ", label: " Первый ", description: "Подсказка\n😀" }, { value: "b", label: "Второй" }] });
const form = () => ({ id: "frm_one", sessionID: "ses_one", title: "  Вопрос источника  ", fields: [textField(), choice("string"), choice("multiselect")],
  metadata: { messageID: "UNVERIFIED_MESSAGE", executionID: "UNVERIFIED_EXECUTION", url: "https://never-fetch.invalid/", private: "NATIVE_METADATA_SECRET" } });
const error = (value, code) => assert.throws(() => normalizeQuestion(value, version), e => e instanceof QuestionMappingError && e.code === code && !e.message.includes("NATIVE_METADATA_SECRET"));

test("maps three supported types, preserves exact values/order and only verified addresses", () => {
  const source = form();
  const result = normalizeQuestion(source, version);
  assert.equal(result.title, "Вопрос источника");
  assert.deepEqual(result.sourceRef, { sessionId: "ses_one", requestId: "frm_one" });
  assert.deepEqual(result.question.fields, [
    { key: " text ", type: "text", title: " Точный вопрос ", description: "  Текст\n😀  ", required: false },
    { key: "string", type: "singleChoice", title: "Выбор", required: true, options: source.fields[1].options, allowCustom: true },
    { key: "multiselect", type: "multipleChoice", title: "Выбор", required: true, options: source.fields[2].options, allowCustom: true },
  ]);
  for (const hidden of ["UNVERIFIED_MESSAGE", "UNVERIFIED_EXECUTION", "never-fetch", "NATIVE_METADATA_SECRET", "metadata", "externalId", "messageId"]) {
    assert.ok(!JSON.stringify(result).includes(hidden));
  }
  assert.deepEqual(Object.keys(result).sort(), ["question", "sourceRef", "title"]);
});

test("mapping does not mutate or retain aliases to a native snapshot", () => {
  const source = form(), before = structuredClone(source);
  const first = normalizeQuestion(source, version);
  assert.deepEqual(source, before);
  assert.deepEqual(first, normalizeQuestion(source, version));
  source.fields[1].options[0].label = "Changed after normalization";
  assert.equal(first.question.fields[1].options[0].label, " Первый ");
  first.question.fields[2].options.push({ value: "other", label: "Other" });
  assert.equal(source.fields[2].options.length, 2);
});

test("parallel source requests keep their own session and request, independent of completion metadata", () => {
  for (const [session, request] of [["ses_root", "frm_same"], ["ses_child", "frm_same"], ["ses_root", "frm_next"]]) {
    const source = form(); source.sessionID = session; source.id = request;
    source.metadata = { completionEnabled: false, includeChildSessions: false, parentID: "ses_parent" };
    assert.deepEqual(normalizeQuestion(source, version).sourceRef, { sessionId: session, requestId: request });
  }
});

test("explicit choice custom false is retained, no custom answer inferred", () => {
  const source = form();
  source.fields[1].custom = false;
  assert.equal(normalizeQuestion(source, version).question.fields[1].allowCustom, false);
});

test("native 2.2.7 omitted required uses verified optional semantics for all supported fields", () => {
  const source=form(),before=structuredClone(source);
  for(const field of source.fields)delete field.required;
  const snapshot=structuredClone(source);
  const mapped=normalizeQuestion(source,version);
  assert.deepEqual(mapped.question.fields.map(field=>field.required),[false,false,false]);
  assert.deepEqual(source,snapshot);
  assert.deepEqual(mapped.question.fields.map(field=>field.type),["text","singleChoice","multipleChoice"]);
  assert.equal(normalizeQuestion(before,version).question.fields[1].required,true);
});

test("unverified native title/custom omissions remain unsupported", () => {
  for (const name of ["title"]) {
    const source = form(); delete source.fields[0][name];
    error(source, "unsupported_native_question");
  }
  for (const index of [1, 2]) {
    const source = form(); delete source.fields[index].custom;
    error(source, "unsupported_native_question");
  }
});

test("unsupported constraints/types reject the entire form instead of dropping a field", () => {
  for (const [name, value] of Object.entries({ minLength: 1, maxLength: 20, pattern: ".*", format: "email", placeholder: "Hint", default: "a", hidden: false, when: [], minItems: 1, maxItems: 2 })) {
    const source = form(); source.fields[1][name] = value;
    error(source, "unsupported_native_question");
  }
  for (const type of ["number", "integer", "boolean", "external", "newType"]) {
    const source = form(); source.fields.push({ key: "unsupported", type, title: "Do not omit", required: true });
    error(source, "unsupported_native_question");
  }
  const source = form(); source.fields[0].custom = false;
  error(source, "unsupported_native_question");
});

test("malformed native shape, identifiers, booleans and options are refused with static diagnostics", () => {
  for (const value of [null, [], {}, { ...form(), id: "not_a_form" }, { ...form(), sessionID: "ses_other/route" }, { ...form(), fields: null }, { ...form(), metadata: [] }]) error(value, "invalid_native_question");
  for (const [key, value] of [["required", "false"], ["title", null], ["key", 1]]) {
    const source = form(); source.fields[0][key] = value;
    error(source, "invalid_native_question");
  }
  for (const value of [null, {}, ["not-option"], [{ value: "a" }]]) {
    const source = form(); source.fields[1].options = value;
    error(source, "invalid_native_question");
  }
  const source = form(); source.fields[1].custom = 1;
  error(source, "invalid_native_question");
});

test("unknown semantic properties and arbitrary callback fields cannot leak into projection", () => {
  const top = form(); top.callback = "https://never-fetch.invalid/";
  error(top, "unsupported_native_question");
  const option = form(); option.fields[1].options[0].command = "GRANT_SECRET";
  error(option, "unsupported_native_question");
});

test("settled native Detail cannot become an active snapshot or reveal its answer", () => {
  const pending = form(); pending.state = { status: "pending" };
  assert.deepEqual(normalizeQuestion(pending, version), normalizeQuestion(form(), version));
  for (const state of [{ status: "answered", answer: { value: "PRIVATE_ANSWER" } }, { status: "cancelled", message: "PRIVATE_CANCEL" }]) {
    const source = form(); source.state = state;
    error(source, "question_not_pending");
  }
  for (const state of [null, {}, { status: "unknown" }, { status: "pending", answer: {} }]) {
    const source = form(); source.state = state;
    error(source, "invalid_native_question");
  }
});

test("target field/option limits and unique exact keys/values are enforced", () => {
  const source = form();
  source.fields = Array.from({ length: 32 }, (_, i) => ({ ...textField(), key: `k${i}` }));
  assert.equal(normalizeQuestion(source, version).question.fields.length, 32);
  source.fields.push({ ...textField(), key: "extra" }); error(source, "question_not_representable");
  const options = form(); options.fields[1].options = Array.from({ length: 100 }, (_, i) => ({ value: `v${i}`, label: "V" }));
  assert.equal(normalizeQuestion(options, version).question.fields[1].options.length, 100);
  options.fields[1].options.push({ value: "extra", label: "V" }); error(options, "question_not_representable");
  for (const values of [[], [textField(), textField()]]) error({ ...form(), fields: values }, "question_not_representable");
  const duplicate = form(); duplicate.fields[1].options[1].value = " a "; error(duplicate, "question_not_representable");
  duplicate.fields[1].options[1].value = "a";
  assert.deepEqual(normalizeQuestion(duplicate, version).question.fields[1].options.map(o => o.value), [" a ", "a"]);
});

test("Unicode lengths and the shared 1 MiB UTF-8 string budget match target semantics", () => {
  for (const [key, max] of [["key", 200], ["title", 240]]) {
    const source = form(); source.fields[0][key] = "😀".repeat(max);
    normalizeQuestion(source, version);
    source.fields[0][key] += "x"; error(source, "question_not_representable");
  }
  const source = { id: "frm_one", sessionID: "ses_one", title: "Title", fields: [{ key: "k", title: "t", type: "string", required: true, description: "я".repeat((1024 * 1024 - 6) / 2) }] };
  normalizeQuestion(source, version);
  source.fields[0].description += "x"; error(source, "question_not_representable");
  for (const value of [" ", "\0", "\ud800"]) {
    const bad = form(); bad.fields[0].description = value;
    error(bad, value === "\ud800" ? "invalid_native_question" : "question_not_representable");
  }
});

test("unsupported native version is explicit and never activates a fallback", () => {
  for (const nativeVersion of [undefined, null, "1.2.7", "2.2.8", "2.2.7-other"]) {
    assert.throws(() => normalizeQuestion(form(), nativeVersion), e => e.code === "unsupported_native_version");
  }
});
