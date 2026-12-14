import { createHash } from "node:crypto";
import { isAbsolute, normalize } from "node:path";

export const COMPLETION_EVENT_TYPES = Object.freeze([
  "session.execution.started", "session.step.started", "session.step.ended",
  "session.execution.succeeded", "session.execution.failed", "session.execution.interrupted",
]);
const types = new Set(COMPLETION_EVENT_TYPES);
const identifier = (value, prefix) => typeof value === "string" && value.startsWith(prefix) &&
  value.length > prefix.length && value.length <= 200 && /^[a-zA-Z0-9_-]+$/.test(value);
const externalId = (binding, sessionID, eventID) => "completion_" + createHash("sha256")
  .update(JSON.stringify([binding, sessionID, eventID])).digest("hex");
const eventKey = (event) => `${event.externalId}:${event.state}`;

export class CompletionBridgeError extends Error {
  constructor(code) {
    super(`AInbox completion source: ${code}`);
    this.name = "CompletionBridgeError";
    this.code = code;
  }
}

function finalText(message, messageID) {
  if (message?.id !== messageID || message.type !== "assistant" || message.error != null ||
      message.finish !== "stop" || !Array.isArray(message.content) ||
      !Number.isFinite(message.time?.created) || message.time.created < 0 ||
      !Number.isFinite(message.time?.completed) || message.time.completed < message.time.created) {
    throw new CompletionBridgeError("invalid_final_message");
  }
  const text = message.content.filter(part => part?.type === "text").map(part => {
    if (typeof part.text !== "string") throw new CompletionBridgeError("invalid_final_message");
    return part.text;
  }).join("\n");
  if (text.includes("\0")) throw new CompletionBridgeError("invalid_final_message");
  if (Buffer.byteLength(text, "utf8") > 1024 * 1024) throw new CompletionBridgeError("final_too_large");
  return text.trim() ? text : null;
}

/** One owned plugin instance. Network operations never run inside the state mutation lock. */
export function createCompletionBridge({ connectionKey, location, sessionIDs, storage, stateKey, getMessage }) {
  if (typeof connectionKey !== "string" || !connectionKey || !isAbsolute(location?.directory ?? "") ||
      typeof stateKey !== "string" || !stateKey || !Array.isArray(sessionIDs) ||
      !sessionIDs.every(id => identifier(id, "ses_")) || new Set(sessionIDs).size !== sessionIDs.length ||
      typeof getMessage !== "function") throw new TypeError("Invalid AInbox completion source configuration");
  const directory = normalize(location.directory);
  const workspaceID = location.workspaceID ?? null;
  const projectID = location.project?.id;
  if (projectID !== undefined && (typeof projectID !== "string" || !projectID || projectID.length > 200 || /[\p{Cc}]/u.test(projectID))) {
    throw new TypeError("Invalid AInbox project reference");
  }
  const selected = new Set(sessionIDs);
  const binding = JSON.stringify([connectionKey, directory, workspaceID, projectID ?? null, [...selected].sort()]);
  let lock = Promise.resolve();
  let resolving;
  let flushing;
  const initial = () => ({ version: 1, binding, sessions: Object.fromEntries([...selected].map(id =>
    [id, { lastSeq: -1, finalStep: null, current: null, diagnostic: null }])), reads: [], outbox: [] });
  async function load() {
    const saved = await storage.get(stateKey);
    if (saved === undefined) return initial();
    if (saved === null || saved.version !== 1 || saved.binding !== binding || !saved.sessions ||
        !Array.isArray(saved.reads) || !Array.isArray(saved.outbox) ||
        Object.keys(saved.sessions).length !== selected.size ||
        !sessionIDs.every(id => Number.isSafeInteger(saved.sessions[id]?.lastSeq) && saved.sessions[id].lastSeq >= -1 &&
          (saved.sessions[id].finalStep === null || identifier(saved.sessions[id].finalStep, "msg_")) &&
          (saved.sessions[id].current === null || /^completion_[a-f0-9]{64}$/.test(saved.sessions[id].current))) ||
        !saved.reads.every(item => selected.has(item?.sessionID) && identifier(item.messageID, "msg_") &&
          /^completion_[a-f0-9]{64}$/.test(item.externalId)) ||
        !saved.outbox.every(item => selected.has(item?.sessionID) && /^completion_[a-f0-9]{64}$/.test(item.event?.externalId) &&
          (item.event.state === "obsolete" ? item.event.reason === "sourceContinued" :
            item.event.state === "active" && item.event.sourceRef?.sessionId === item.sessionID &&
            identifier(item.event.sourceRef.messageId, "msg_") && typeof item.event.message === "string"))) {
      throw new CompletionBridgeError("state_binding_or_version_mismatch");
    }
    return structuredClone(saved);
  }
  function edit(action) {
    const result = lock.then(async () => {
      const state = await load();
      const value = action(state);
      await storage.set(stateKey, state);
      return value;
    });
    lock = result.catch(() => {});
    return result;
  }
  function enqueue(state, sessionID, event) {
    const key = eventKey(event);
    if (!state.outbox.some(item => eventKey(item.event) === key)) {
      state.outbox.push({ sessionID, event });
    }
  }
  function closeCurrent(state, sessionID) {
    const session = state.sessions[sessionID];
    if (session.current) {
      enqueue(state, sessionID, { externalId: session.current, state: "obsolete", reason: "sourceContinued" });
      session.current = null;
    }
  }
  async function observe(event) {
    // Fail closed on absent/foreign location; never discover or read an unselected session.
    const sessionID = event?.data?.sessionID;
    if (!types.has(event?.type) || !selected.has(sessionID) ||
        typeof event.location?.directory !== "string" || !isAbsolute(event.location.directory) ||
        normalize(event.location.directory) !== directory || (event.location.workspaceID ?? null) !== workspaceID) {
      return { accepted: false };
    }
    if (!identifier(event.id, "evt_") || event.durable?.aggregateID !== sessionID ||
        !Number.isSafeInteger(event.durable?.seq) || event.durable.seq < 0 ||
        (event.type === "session.step.ended" && !identifier(event.data.assistantMessageID, "msg_"))) {
      throw new CompletionBridgeError("invalid_native_event");
    }
    const type = event.type;
    const sequence = event.durable.seq;
    const eventID = event.id;
    const finalStep = event.data.finish === "stop" ? event.data.assistantMessageID : null;
    return edit(state => {
      const session = state.sessions[sessionID];
      if (sequence <= session.lastSeq) return { accepted: false };
      session.lastSeq = sequence;
      session.diagnostic = null;
      if (type === "session.step.ended") {
        closeCurrent(state, sessionID);
        session.finalStep = finalStep;
      } else if (type === "session.execution.succeeded") {
        closeCurrent(state, sessionID);
        if (session.finalStep) {
          const id = externalId(binding, sessionID, eventID);
          state.reads.push({ sessionID, externalId: id, messageID: session.finalStep });
          session.current = id;
        } else session.diagnostic = "missing_final_step";
        session.finalStep = null;
      } else {
        closeCurrent(state, sessionID);
        session.finalStep = null;
      }
      return { accepted: true };
    });
  }
  async function resolveReads() {
    const pending = await edit(state => structuredClone(state.reads));
    let resolved = 0;
    for (const read of pending) {
      let text;
      try {
        text = finalText(await getMessage({ sessionID: read.sessionID, messageID: read.messageID }), read.messageID);
      } catch (error) {
        const code = error instanceof CompletionBridgeError ? error.code : "source_unavailable";
        await edit(state => { state.sessions[read.sessionID].diagnostic = code; });
        continue;
      }
      await edit(state => {
        const index = state.reads.findIndex(item => item.externalId === read.externalId);
        if (index < 0) return;
        if (text !== null) {
          enqueue(state, read.sessionID, { externalId: read.externalId, state: "active", title: "Выполнение завершено",
            message: text, sourceRef: { ...(projectID ? { projectId: projectID } : {}),
              sessionId: read.sessionID, messageId: read.messageID } });
        } else {
          const session = state.sessions[read.sessionID];
          if (session.current === read.externalId) session.current = null;
          session.diagnostic = "no_user_facing_text";
        }
        state.reads.splice(index, 1);
      });
      resolved++;
    }
    return { resolved };
  }
  async function drain(publish) {
    let acknowledged = 0;
    for (;;) {
      const next = await edit(state => structuredClone(state.outbox.find(item => item.event.state === "obsolete") ?? state.outbox[0] ?? null));
      if (!next) return { acknowledged, blocked: false };
      let receipt;
      try { receipt = await publish(structuredClone(next.event)); }
      catch { return { acknowledged, blocked: true, reason: "publish_unconfirmed" }; }
      if (receipt?.externalId !== next.event.externalId || !["active", "obsolete"].includes(receipt.state) ||
          typeof receipt.changed !== "boolean" || (next.event.state === "obsolete" && receipt.state !== "obsolete")) {
        return { acknowledged, blocked: true, reason: "invalid_receipt" };
      }
      await edit(state => {
        const index = state.outbox.findIndex(item => eventKey(item.event) === eventKey(next.event));
        if (index >= 0) state.outbox.splice(index, 1);
      });
      acknowledged++;
    }
  }
  return Object.freeze({
    observe,
    resolvePending() {
      if (!resolving) resolving = resolveReads().finally(() => { resolving = undefined; });
      return resolving;
    },
    flush(publish) {
      if (typeof publish !== "function") throw new TypeError("AInbox event publisher is required");
      if (!flushing) flushing = drain(publish).finally(() => { flushing = undefined; });
      return flushing;
    },
    // Call on a new live subscription; no assumption of replay or complete event continuity.
    invalidateCorrelation() {
      return edit(state => { for (const session of Object.values(state.sessions)) session.finalStep = null; });
    },
    status() {
      return edit(state => ({ pendingReads: state.reads.length, pendingEvents: state.outbox.length,
        diagnostics: Object.values(state.sessions).map(session => session.diagnostic).filter(Boolean) }));
    },
  });
}
