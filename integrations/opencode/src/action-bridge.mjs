// Durable, one-owner source action ledger. Native calls are injected at the adapter boundary.
import { isAbsolute, normalize } from "node:path";

const MAX_BYTES = 1024 * 1024;
const record = value => value !== null && typeof value === "object" && !Array.isArray(value) &&
  [Object.prototype, null].includes(Object.getPrototypeOf(value));
const only = (value, names) => record(value) && Object.keys(value).every(key => names.includes(key));
const text = value => typeof value === "string" && value.isWellFormed();
const line = (value, max = 200) => text(value) && value.trim() && [...value].length <= max && !/\p{Cc}/u.test(value);
const identifier = (value, prefix) => line(value) && value.startsWith(prefix) && value.length > prefix.length && /^[A-Za-z0-9_-]+$/.test(value);
const dispatchID = value => typeof value === "string" && /^dispatch_[a-f0-9]{64}$/.test(value);
const states = new Set(["pending", "dispatching", "accepted", "stale", "rejected", "unknown"]);
const terminal = new Set(["accepted", "stale", "rejected", "unknown"]);
const canonical = value => JSON.stringify(sort(value));
const sort = value => Array.isArray(value) ? value.map(sort) : record(value)
  ? Object.fromEntries(Object.keys(value).sort().map(key => [key, sort(value[key])])) : value;

export class ActionBridgeError extends Error {
  constructor(code) { super(`AInbox action source: ${code}`); this.name = "ActionBridgeError"; this.code = code; }
}
const fail = code => { throw new ActionBridgeError(code); };

function validFrame(frame) {
  if (!only(frame, ["dispatchId", "externalId", "sourceRef", "action"]) || !dispatchID(frame.dispatchId) || !line(frame.externalId) ||
      !only(frame.sourceRef, ["projectId", "sessionId", "executionId", "messageId", "requestId"]) ||
      !identifier(frame.sourceRef.sessionId, "ses_") || Object.values(frame.sourceRef).some(value => !line(value))) return false;
  const action = frame.action;
  if (action?.type === "newTask") {
    return only(action, ["type", "text"]) && identifier(frame.sourceRef.messageId, "msg_") &&
      frame.sourceRef.requestId === undefined && text(action.text) && action.text.trim().length > 0 &&
      !action.text.includes("\0") && Buffer.byteLength(action.text, "utf8") <= MAX_BYTES;
  }
  if (action?.type !== "answerQuestion" || !only(action, ["type", "answer"]) ||
      !identifier(frame.sourceRef.requestId, "frm_") || !record(action.answer)) return false;
  let bytes = 0;
  for (const [key, value] of Object.entries(action.answer)) {
    if (!line(key)) return false;
    const values = Array.isArray(value) ? value : [value];
    if (!values.every(item => text(item) && !item.includes("\0")) || new Set(values).size !== values.length) return false;
    bytes += Buffer.byteLength(key, "utf8") + values.reduce((sum, item) => sum + Buffer.byteLength(item, "utf8"), 0);
  }
  return bytes <= MAX_BYTES;
}

/** Exactly one runtime lease must own this ledger. GET never calls the native executor. */
export function createActionBridge({ connectionKey, location, storage, stateKey, getSession, checkCurrent, perform }) {
  if (!line(connectionKey) || !isAbsolute(location?.directory ?? "") || !line(stateKey, 500) ||
      typeof storage?.get !== "function" || typeof storage?.set !== "function" || typeof getSession !== "function" ||
      typeof checkCurrent !== "function" || typeof perform !== "function") throw new TypeError("Invalid AInbox action source configuration");
  const directory = normalize(location.directory), workspaceID = location.workspaceID ?? null, projectID = location.project?.id;
  if ((workspaceID !== null && !line(workspaceID)) || (projectID !== undefined && !line(projectID))) throw new TypeError("Invalid AInbox action scope");
  const binding = JSON.stringify([connectionKey, directory, workspaceID, projectID ?? null]);
  const initial = () => ({ version: 1, binding, operations: {} });
  const running = new Map(), executing = new Set();
  let lock = Promise.resolve(), closed = false, closing;

  async function load() {
    let saved;
    try { saved = await storage.get(stateKey); } catch { fail("storage_unavailable"); }
    if (saved === undefined) return initial();
    if (!only(saved, ["version", "binding", "operations"]) || saved.version !== 1 || saved.binding !== binding || !record(saved.operations)) fail("state_binding_or_version_mismatch");
    for (const [id, value] of Object.entries(saved.operations)) {
      if (!dispatchID(id) || !only(value, ["payload", "state"]) || !states.has(value.state) || typeof value.payload !== "string") fail("state_binding_or_version_mismatch");
      let payload;
      try { payload = JSON.parse(value.payload); } catch { fail("state_binding_or_version_mismatch"); }
      if (!validFrame(payload) || payload.dispatchId !== id || canonical(payload) !== value.payload) fail("state_binding_or_version_mismatch");
    }
    return structuredClone(saved);
  }
  function edit(action) {
    const result = lock.then(async () => {
      const state = await load();
      for (const [id, value] of Object.entries(state.operations)) if (!executing.has(id)) {
        // A crash before the durable dispatching marker is known-not-started.
        // After it, never infer that a missing native receipt means no application.
        if (value.state === "pending") value.state = "rejected";
        else if (value.state === "dispatching") value.state = "unknown";
      }
      const output = action(state);
      try { await storage.set(stateKey, state); } catch { fail("storage_unavailable"); }
      return output;
    });
    lock = result.catch(() => {});
    return result;
  }
  const receipt = (id, state) => ({ dispatchId: id, state });
  const settle = (id, state) => edit(saved => {
    const operation = saved.operations[id];
    if (!operation) fail("state_binding_or_version_mismatch");
    operation.state = state;
    return receipt(id, state);
  });
  async function sourceState(frame) {
    if (frame.sourceRef.projectId !== undefined && frame.sourceRef.projectId !== projectID) return "rejected";
    let info;
    try { info = await getSession({ sessionID: frame.sourceRef.sessionId }); } catch { return "rejected"; }
    const tokens = info?.tokens;
    if (info?.id !== frame.sourceRef.sessionId || !line(info.projectID) ||
        (projectID !== undefined && info.projectID !== projectID) || !isAbsolute(info.location?.directory ?? "") ||
        normalize(info.location.directory) !== directory || (info.location.workspaceID ?? null) !== workspaceID ||
        !Number.isFinite(info.cost) || info.cost < 0 || !Number.isFinite(info.time?.created) || !Number.isFinite(info.time?.updated) ||
        ![tokens?.input, tokens?.output, tokens?.reasoning, tokens?.cache?.read, tokens?.cache?.write].every(value => Number.isFinite(value) && value >= 0) ||
        (Object.hasOwn(info, "parentID") && !identifier(info.parentID, "ses_"))) return "rejected";
    let current;
    try { current = await checkCurrent(structuredClone(frame)); } catch { return "rejected"; }
    return current === "current" ? "current" : current === "stale" ? "stale" : "rejected";
  }
  async function execute(frame, payload) {
    const id = frame.dispatchId;
    try {
      const admitted = await edit(state => {
        const previous = state.operations[id];
        if (previous) {
          if (previous.payload !== payload) fail("conflict");
          return receipt(id, previous.state);
        }
        const occupied = Object.values(state.operations).some(value => value.state !== "rejected" && value.state !== "stale" &&
          JSON.parse(value.payload).externalId === frame.externalId);
        state.operations[id] = { payload, state: occupied ? "rejected" : "pending" };
        if (occupied) return receipt(id, "rejected");
        executing.add(id);
        return null;
      });
      if (admitted) return admitted;
      let current = await sourceState(frame);
      if (current !== "current" || closed) return settle(id, closed ? "rejected" : current);
      await settle(id, "dispatching");
      // Storage awaits may have raced a native reply/continuation. Recheck before
      // the injected authority performs its own final native admission/settlement.
      current = await sourceState(frame);
      if (current !== "current" || closed) return settle(id, closed ? "rejected" : current);
      let result;
      try { result = await perform(structuredClone(frame)); } catch { result = { state: "unknown" }; }
      return settle(id, only(result, ["state"]) && terminal.has(result.state) ? result.state : "unknown");
    } finally { executing.delete(id); }
  }
  return Object.freeze({
    ready: () => edit(() => undefined),
    dispatch(input) {
      if (closed) return Promise.reject(new ActionBridgeError("closed"));
      if (!validFrame(input)) return Promise.reject(new ActionBridgeError("invalid_input"));
      const payload = canonical(input), frame = JSON.parse(payload), id = frame.dispatchId;
      const previous = running.get(id);
      if (previous) return previous.payload === payload ? previous.promise : Promise.reject(new ActionBridgeError("conflict"));
      const promise = execute(frame, payload).finally(() => running.delete(id));
      running.set(id, { payload, promise });
      return promise;
    },
    async get(id) {
      if (!dispatchID(id)) fail("not_found");
      return edit(state => {
        const operation = state.operations[id];
        if (!operation) fail("not_found");
        return receipt(id, operation.state);
      });
    },
    close() {
      if (!closing) { closed = true; closing = Promise.allSettled([...running.values()].map(item => item.promise)).then(() => undefined); }
      return closing;
    },
  });
}
