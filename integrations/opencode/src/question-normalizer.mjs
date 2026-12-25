// Pure adapter mapping only. Not subscribed, published or used for native actions yet.
const MAX_BYTES = 1024 * 1024;
const record = value => value !== null && typeof value === "object" && !Array.isArray(value) &&
  [Object.prototype, null].includes(Object.getPrototypeOf(value));
const text = value => typeof value === "string" && value.isWellFormed();
const line = (value, max) => text(value) && value.trim().length > 0 && [...value].length <= max && !/\p{Cc}/u.test(value);
const only = (value, keys) => Object.keys(value).every(key => keys.includes(key));

export class QuestionMappingError extends Error {
  constructor(code) {
    super(`AInbox question mapping: ${code}`);
    this.name = "QuestionMappingError";
    this.code = code;
  }
}
const fail = code => { throw new QuestionMappingError(code); };
const invalid = () => fail("invalid_native_question");
const unsupported = () => fail("unsupported_native_question");
const unrepresentable = () => fail("question_not_representable");

function description(source) {
  if (!Object.hasOwn(source, "description")) return {};
  if (!text(source.description)) invalid();
  if (!source.description.trim() || source.description.includes("\0")) unrepresentable();
  return { description: source.description };
}
function options(source) {
  if (!Array.isArray(source) || source.some(value => !record(value))) invalid();
  if (source.length < 1 || source.length > 100) unrepresentable();
  const seen = new Set();
  return source.map(option => {
    if (!only(option, ["value", "label", "description"])) unsupported();
    if (!text(option.value) || !text(option.label)) invalid();
    if (!line(option.value, 200) || !line(option.label, 240) || seen.has(option.value)) unrepresentable();
    seen.add(option.value);
    return { value: option.value, label: option.label, ...description(option) };
  });
}
function field(source) {
  if (!record(source) || !text(source.key) || !text(source.type)) invalid();
  if (!["string", "multiselect"].includes(source.type)) unsupported();
  if (!only(source, ["key", "type", "title", "description", "required", "options", "custom"])) unsupported();
  // Verified on native 2.2.7: omitted required accepts missing/empty answers,
  // exactly like explicit false. Title/custom omissions remain unverified.
  if (!Object.hasOwn(source, "title")) unsupported();
  const required = Object.hasOwn(source, "required") ? source.required : false;
  if (typeof required !== "boolean" || !text(source.title)) invalid();
  if (!line(source.key, 200) || !line(source.title, 240)) unrepresentable();
  const common = { key: source.key, title: source.title, ...description(source), required };
  if (source.type === "string" && !Object.hasOwn(source, "options")) {
    if (Object.hasOwn(source, "custom")) unsupported();
    return { ...common, type: "text" };
  }
  if (!Object.hasOwn(source, "custom")) unsupported();
  if (typeof source.custom !== "boolean") invalid();
  return { ...common, type: source.type === "string" ? "singleChoice" : "multipleChoice",
    options: options(source.options), allowCustom: source.custom };
}
function stringBytes(value) {
  if (typeof value === "string") return Buffer.byteLength(value, "utf8");
  if (Array.isArray(value)) return value.reduce((sum, item) => sum + stringBytes(item), 0);
  if (record(value)) return Object.values(value).reduce((sum, item) => sum + stringBytes(item), 0);
  return 0;
}

/** Returns content/address attribution only: no externalId/message, liveness or delivery claim. */
export function normalizeQuestion(form, nativeVersion) {
  if (nativeVersion !== "2.2.7") fail("unsupported_native_version");
  if (!record(form) || !text(form.id) || !form.id.startsWith("frm_") ||
      !text(form.sessionID) || !/^ses_[A-Za-z0-9_-]+$/.test(form.sessionID) ||
      !text(form.title) || !Array.isArray(form.fields)) invalid();
  if (!only(form, ["id", "sessionID", "title", "fields", "metadata", "state"])) unsupported();
  if (Object.hasOwn(form, "metadata") && !record(form.metadata)) invalid();
  if (Object.hasOwn(form, "state")) {
    if (!record(form.state) || !text(form.state.status)) invalid();
    if (["answered", "cancelled"].includes(form.state.status)) fail("question_not_pending");
    if (form.state.status !== "pending" || !only(form.state, ["status"])) invalid();
  }
  const title = form.title.trim(); // Existing AInbox envelope-title normalization only.
  if (!line(form.id, 200) || !line(form.sessionID, 200) || !line(title, 240) ||
      form.fields.length < 1 || form.fields.length > 32) unrepresentable();
  const fields = form.fields.map(field);
  if (new Set(fields.map(value => value.key)).size !== fields.length) unrepresentable();
  const question = { fields };
  if (stringBytes(question) > MAX_BYTES) unrepresentable();
  return { title, sourceRef: { sessionId: form.sessionID, requestId: form.id }, question };
}
