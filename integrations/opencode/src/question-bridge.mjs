// Durable, source-scoped question publication. No completion policy or reply actions.
import { createHash } from "node:crypto";
import { isAbsolute, normalize } from "node:path";
import { isDeepStrictEqual } from "node:util";
import { normalizeQuestion, QuestionMappingError } from "./question-normalizer.mjs";
import { validProjectContext } from "./project-context.mjs";

export const QUESTION_EVENT_TYPES = Object.freeze(["form.created", "form.replied", "form.cancelled"]);
const types = new Set(QUESTION_EVENT_TYPES);
const identifier = (value, prefix) => typeof value === "string" && value.startsWith(prefix) &&
  value.length > prefix.length && value.length <= 200 && /^[a-zA-Z0-9_-]+$/.test(value);
const object = value => value !== null && typeof value === "object" && !Array.isArray(value);
const keys = (value, allowed) => object(value) && Object.keys(value).every(key => allowed.includes(key));
const reasons = new Set(["answeredElsewhere", "sourceClosed"]);
const diagnostics = new Set(["native_question_unavailable", "unsupported_native_question",
  "invalid_native_question", "question_not_representable", "question_content_changed", "core_question_obsolete"]);
const keyOf = event => `${event.externalId}:${event.state}`;

export class QuestionBridgeError extends Error {
  constructor(code) { super(`AInbox question source: ${code}`); this.name = "QuestionBridgeError"; this.code = code; }
}
const fail = code => { throw new QuestionBridgeError(code); };

export function createQuestionBridge({ connectionKey, location, storage, stateKey, getSession, getForm,
  nativeVersion = "2.2.7", getProjectContext = async () => undefined }) {
  if (typeof connectionKey !== "string" || !connectionKey || !isAbsolute(location?.directory ?? "") ||
      typeof stateKey !== "string" || !stateKey || typeof storage?.get !== "function" ||
      typeof storage?.set !== "function" || typeof getSession !== "function" || typeof getForm !== "function" ||
      nativeVersion !== "2.2.7" || typeof getProjectContext !== "function") throw new TypeError("Invalid AInbox question source configuration");
  const directory = normalize(location.directory), workspaceID = location.workspaceID ?? null;
  const projectID = location.project?.id;
  if (projectID !== undefined && (typeof projectID !== "string" || !projectID || projectID.length > 200 || /\p{Cc}/u.test(projectID))) {
    throw new TypeError("Invalid AInbox question project reference");
  }
  const binding = JSON.stringify([connectionKey, directory, workspaceID, projectID ?? null]);
  const externalID = (sessionID, formID) => "question_" + createHash("sha256")
    .update(JSON.stringify([binding, sessionID, formID])).digest("hex");
  const scoped = value => typeof value?.directory === "string" && isAbsolute(value.directory) &&
    normalize(value.directory) === directory && (value.workspaceID ?? null) === workspaceID;
  const initial = () => ({ version: 1, binding, questions: {}, outbox: [] });
  let lock = Promise.resolve(), resolving, flushing;

  function active(form, sessionTitle, projectContext) {
    const projection = normalizeQuestion(form, nativeVersion);
    return { externalId: externalID(form.sessionID, form.id), state: "active", title: projection.title,
      message: "OpenCode ожидает ответ на вопрос.",
      sourceRef: { ...(projectID === undefined ? {} : { projectId: projectID }), ...projection.sourceRef },
      question: projection.question,
      ...(projectID !== undefined && validProjectContext(projectContext) ? { projectContext: structuredClone(projectContext) } : {}),
      ...(typeof sessionTitle === "string" && sessionTitle.trim() && [...sessionTitle].length <= 240 && !/\p{Cc}/u.test(sessionTitle)
        ? { sessionTitle } : {}) };
  }
  function validSavedActive(event, record) {
    try {
      if (!object(event?.question) || !Array.isArray(event.question.fields)) return false;
      // Reuse the proven normalizer to check our saved projection, not raw native state.
      // Exact roundtrip below also refuses extra properties, metadata or stale addresses.
      const fields = event.question.fields.map(field => {
        const { type, allowCustom, ...data } = field;
        if (!["text", "singleChoice", "multipleChoice"].includes(type)) throw new Error("type");
        return { ...data, type: type === "multipleChoice" ? "multiselect" : "string",
          ...(type === "text" ? {} : { custom: allowCustom }) };
      });
      const expected = active({ id: record.formID, sessionID: record.sessionID, title: event.title, fields }, event.sessionTitle, event.projectContext);
      return isDeepStrictEqual(expected, event);
    } catch { return false; }
  }
  async function load() {
    const saved = await storage.get(stateKey);
    if (saved === undefined) return initial();
    let valid = keys(saved, ["version", "binding", "questions", "outbox"]) && saved.version === 1 &&
      saved.binding === binding && object(saved.questions) && Array.isArray(saved.outbox);
    if (valid) for (const [id, record] of Object.entries(saved.questions)) {
      if (!keys(record, ["sessionID", "formID", "generation", "terminal", "event", "published", "needsRefresh", "diagnostic"]) ||
          !identifier(record.sessionID, "ses_") || !identifier(record.formID, "frm_") ||
          id !== externalID(record.sessionID, record.formID) || !Number.isSafeInteger(record.generation) || record.generation < 0 ||
          !(record.terminal === null || reasons.has(record.terminal)) || typeof record.published !== "boolean" ||
          typeof record.needsRefresh !== "boolean" || !(record.diagnostic === null || diagnostics.has(record.diagnostic)) ||
          !(record.event === null || validSavedActive(record.event, record)) || (record.published && record.event === null)) { valid = false; break; }
    }
    const seen = new Set();
    if (valid) for (const item of saved.outbox) {
      const record = saved.questions[item?.externalId];
      if (!record || seen.has(keyOf(item)) || (item.state === "active"
        ? record.terminal !== null || record.published || !isDeepStrictEqual(item, record.event)
        : !keys(item, ["externalId", "state", "reason"]) || item.state !== "obsolete" || item.reason !== record.terminal || !reasons.has(item.reason))) {
        valid = false; break;
      }
      seen.add(keyOf(item));
    }
    if (!valid) fail("state_binding_or_version_mismatch");
    return structuredClone(saved);
  }
  function edit(action, afterSave) {
    const result = lock.then(async () => {
      const state = await load(), value = action(state);
      await storage.set(stateKey, state);
      return afterSave ? afterSave(value) : value;
    });
    lock = result.catch(() => {});
    return result;
  }
  const read = action => lock.then(load).then(action);
  function enqueue(state, event) {
    if (!state.outbox.some(item => keyOf(item) === keyOf(event))) state.outbox.push(structuredClone(event));
  }
  function close(state, id, reason) {
    const record = state.questions[id];
    if (record.terminal !== null) return false;
    if (record.generation === Number.MAX_SAFE_INTEGER) fail("question_revision_exhausted");
    record.generation++; record.terminal = reason; record.needsRefresh = false; record.diagnostic = null;
    state.outbox = state.outbox.filter(item => item.externalId !== id || item.state !== "active");
    enqueue(state, { externalId: id, state: "obsolete", reason });
    return true;
  }
  async function inScope(sessionID) {
    try {
      const info = await getSession({ sessionID });
      return info?.id === sessionID && typeof info.projectID === "string" && info.projectID.length > 0 &&
        (projectID === undefined || info.projectID === projectID) && scoped(info.location) ? info : null;
    } catch { return false; }
  }
  async function track(sessionID, formID, terminal = null) {
    if (!identifier(sessionID, "ses_") || !identifier(formID, "frm_") || !(terminal === null || reasons.has(terminal))) return { accepted: false };
    const id = externalID(sessionID, formID);
    const known = await read(state => Object.hasOwn(state.questions, id));
    // A confirmed terminal event for an already owned address must not depend on
    // a subsequent metadata read (the source may already have removed the session).
    if (!(terminal && known) && !await inScope(sessionID)) return { accepted: false };
    return edit(state => {
      const record = state.questions[id] ??= { sessionID, formID, generation: 0, terminal: null,
        event: null, published: false, needsRefresh: true, diagnostic: null };
      if (terminal) close(state, id, terminal);
      else if (record.terminal === null) record.needsRefresh = true;
      return { accepted: true, externalId: id };
    });
  }
  async function refreshOne(id) {
    const before = await read(state => structuredClone(state.questions[id]));
    if (!before || before.terminal !== null) return { confirmed: true };
    let event, terminal, diagnostic;
    try {
      const session = await inScope(before.sessionID);
      if (!session) throw new Error("scope");
      const form = await getForm({ sessionID: before.sessionID, formID: before.formID });
      if (form?.id !== before.formID || form.sessionID !== before.sessionID || !object(form.state)) throw new Error("address");
      if (form.state.status === "answered") terminal = "answeredElsewhere";
      else if (form.state.status === "cancelled") terminal = "sourceClosed";
      // Capture the verified title once. Renames and upgrades must not mutate
      // an already immutable event, including an old event with no title.
      else if (form.state.status === "pending") {
        let projectContext = before.event?.projectContext;
        if (!before.event) {
          try { projectContext = await getProjectContext(); } catch { /* Decoration cannot block questions. */ }
        }
        event = active(form, before.event ? before.event.sessionTitle : session.title, projectContext);
      }
      else throw new Error("state");
    } catch (error) {
      diagnostic = error instanceof QuestionMappingError && diagnostics.has(error.code) ? error.code : "native_question_unavailable";
    }
    return edit(state => {
      const record = state.questions[id];
      if (record.terminal !== null || record.generation !== before.generation) return { confirmed: false, reason: "question_state_changed" };
      if (terminal) { close(state, id, terminal); return { confirmed: true }; }
      if (diagnostic) { record.diagnostic = diagnostic; return { confirmed: false, reason: diagnostic }; }
      if (record.event && !isDeepStrictEqual(record.event, event)) {
        record.diagnostic = "question_content_changed"; return { confirmed: false, reason: record.diagnostic };
      }
      record.event ??= event; record.needsRefresh = false;
      if (record.diagnostic !== "core_question_obsolete") record.diagnostic = null;
      if (!record.published) enqueue(state, record.event);
      return { confirmed: true };
    });
  }
  async function resolve() {
    const ids = await read(state => Object.keys(state.questions).filter(id => state.questions[id].needsRefresh && state.questions[id].terminal === null));
    for (const id of ids) await refreshOne(id);
    return { checked: ids.length };
  }
  async function drain(publish) {
    let acknowledged = 0, reason;
    const skipped = new Set();
    const nextIn = state => state.outbox.find(item => item.state === "obsolete" && !skipped.has(keyOf(item))) ??
      state.outbox.find(item => !skipped.has(keyOf(item)));
    for (;;) {
      const next = await read(state => structuredClone(nextIn(state)));
      if (!next) return { acknowledged, blocked: !!reason, ...(reason ? { reason } : {}) };
      if (next.state === "active") {
        const refreshed = await refreshOne(next.externalId);
        if (!refreshed.confirmed) { skipped.add(keyOf(next)); reason = refreshed.reason; continue; }
      }
      const started = await edit(state => {
        const current = nextIn(state);
        return current && keyOf(current) === keyOf(next) && isDeepStrictEqual(current, next);
      }, retained => {
        if (!retained) return null;
        // Start, never await, external I/O after persistence while still inside the
        // serial boundary. Closure ordered before this boundary wins.
        try { return { publication: Promise.resolve(publish(structuredClone(next))) }; }
        catch { return { publication: Promise.reject(new QuestionBridgeError("publish_unconfirmed")) }; }
      });
      if (!started) continue;
      let receipt;
      try { receipt = await started.publication; }
      catch { return { acknowledged, blocked: true, reason: "publish_unconfirmed" }; }
      if (receipt?.externalId !== next.externalId || !["active", "obsolete"].includes(receipt.state) ||
          typeof receipt.changed !== "boolean" || (next.state === "obsolete" && receipt.state !== "obsolete")) {
        return { acknowledged, blocked: true, reason: "invalid_receipt" };
      }
      await edit(state => {
        state.outbox = state.outbox.filter(item => keyOf(item) !== keyOf(next));
        if (next.state === "active") {
          state.questions[next.externalId].published = true;
          if (receipt.state === "obsolete") state.questions[next.externalId].diagnostic = "core_question_obsolete";
        }
      });
      acknowledged++;
    }
  }
  return Object.freeze({
    async observe(event) {
      if (!types.has(event?.type) || !identifier(event.id, "evt_") || !Number.isFinite(event.created) ||
          (event.location !== undefined && !scoped(event.location))) return { accepted: false };
      const form = event.type === "form.created" ? event.data?.form : event.data;
      return track(form?.sessionID, form?.id, event.type === "form.created" ? null :
        event.type === "form.replied" ? "answeredElsewhere" : "sourceClosed");
    },
    async discover(forms) {
      if (!Array.isArray(forms)) fail("invalid_pending_questions");
      let accepted = 0;
      for (const form of forms) if ((await track(form?.sessionID, form?.id)).accepted) accepted++;
      return { accepted };
    },
    invalidate() { return edit(state => { for (const record of Object.values(state.questions)) if (record.terminal === null) record.needsRefresh = true; }); },
    resolvePending() {
      if (!resolving) resolving = resolve().finally(() => { resolving = undefined; });
      return resolving;
    },
    flush(publish) {
      if (typeof publish !== "function") throw new TypeError("AInbox event publisher is required");
      if (!flushing) flushing = drain(publish).finally(() => { flushing = undefined; });
      return flushing;
    },
    currentQuestion(frame) {
      return read(state => {
        const record = state.questions[frame?.externalId];
        if (!record?.event || record.terminal !== null || record.diagnostic === "core_question_obsolete" ||
            !isDeepStrictEqual(frame.sourceRef, record.event.sourceRef)) return null;
        return structuredClone(record.event);
      });
    },
    status() { return read(state => ({ knownQuestions: Object.keys(state.questions).length,
      pendingReads: Object.values(state.questions).filter(record => record.needsRefresh && record.terminal === null).length,
      pendingEvents: state.outbox.length, diagnostics: Object.values(state.questions).map(record => record.diagnostic).filter(Boolean) })); },
  });
}
