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
export function createCompletionBridge({ connectionKey, location, sessionIDs, storage, stateKey, getMessage, getSession, getPolicy = async () => null,
  getCompletionPolicy = async () => null }) {
  if (typeof connectionKey !== "string" || !connectionKey || !isAbsolute(location?.directory ?? "") ||
      typeof stateKey !== "string" || !stateKey || !Array.isArray(sessionIDs) ||
      !sessionIDs.every(id => identifier(id, "ses_")) || new Set(sessionIDs).size !== sessionIDs.length ||
      typeof getMessage !== "function" || typeof getSession !== "function" || typeof getPolicy !== "function" || typeof getCompletionPolicy !== "function") throw new TypeError("Invalid AInbox completion source configuration");
  const directory = normalize(location.directory);
  const workspaceID = location.workspaceID ?? null;
  const projectID = location.project?.id;
  if (projectID !== undefined && (typeof projectID !== "string" || !projectID || projectID.length > 200 || /[\p{Cc}]/u.test(projectID))) {
    throw new TypeError("Invalid AInbox project reference");
  }
  const selected = new Set(sessionIDs);
  const scope = [connectionKey, directory, workspaceID, projectID ?? null];
  const binding = JSON.stringify(scope);
  let lock = Promise.resolve();
  let resolving;
  let flushing;
  let policyAvailable = false;
  const tracker = () => ({ lastSeq: -1, finalStep: null, current: null, diagnostic: null,
    watch: { mode: "inherit", revision: 0, enabledSinceMillis: 0 } });
  const initial = () => ({ version: 3, binding, eventNamespace: binding, completionPolicy: null,
    sessions: Object.fromEntries([...selected].map(id => [id, tracker()])), reads: [], outbox: [] });
  function namespaceSessions(value) {
    try {
      const parts = JSON.parse(value);
      if (!Array.isArray(parts) || JSON.stringify(parts) !== value || JSON.stringify(parts.slice(0, 4)) !== binding) return null;
      if (parts.length === 4) return [];
      const ids = parts[4];
      if (parts.length !== 5 || !Array.isArray(ids) || !ids.every(id => identifier(id, "ses_")) ||
          new Set(ids).size !== ids.length || JSON.stringify([...ids].sort()) !== JSON.stringify(ids)) return null;
      return ids;
    } catch { return null; }
  }
  const validWatch = watch => watch && typeof watch.enabled === "boolean" && Number.isSafeInteger(watch.revision) &&
    watch.revision >= 0 && (watch.enabled ? Number.isSafeInteger(watch.enabledSinceMillis) && watch.enabledSinceMillis >= 0
      && (watch.enabledSinceMillis !== 0 || watch.revision === 0)
      : watch.enabledSinceMillis === null);
  const validMode = mode => ["on", "off", "inherit"].includes(mode);
  const validPolicy = policy => policy && typeof policy.enabled === "boolean" && Number.isSafeInteger(policy.revision) && policy.revision >= 0 &&
    (policy.enabled ? Number.isSafeInteger(policy.enabledSinceMillis) && policy.enabledSinceMillis >= 0 : policy.enabledSinceMillis === null);
  const effective = (state, sessionID) => {
    const watch = state.sessions[sessionID].watch;
    const enabled = watch.mode === "on" || (watch.mode === "inherit" && policyAvailable && state.completionPolicy?.enabled === true);
    return { enabled, enabledSinceMillis: enabled ? Math.max(watch.enabledSinceMillis ?? 0,
      watch.mode === "inherit" ? state.completionPolicy.enabledSinceMillis : 0) : null };
  };
  async function load() {
    const saved = await storage.get(stateKey);
    if (saved === undefined) return initial();
    const legacy = saved?.version === 1;
    const namespace = namespaceSessions(legacy ? saved.binding : saved?.eventNamespace);
    const ids = saved?.sessions && typeof saved.sessions === "object" && !Array.isArray(saved.sessions) ? Object.keys(saved.sessions) : [];
    const known = new Set(ids);
    if (saved === null || ![1, 2, 3].includes(saved.version) || namespace === null ||
        (legacy ? JSON.parse(saved.binding).length !== 5 || namespace.length !== ids.length || !namespace.every(id => known.has(id)) : saved.binding !== binding) ||
        !saved.sessions || typeof saved.sessions !== "object" || Array.isArray(saved.sessions) ||
        !Array.isArray(saved.reads) || !Array.isArray(saved.outbox) ||
        !ids.every(id => identifier(id, "ses_") && Number.isSafeInteger(saved.sessions[id]?.lastSeq) && saved.sessions[id].lastSeq >= -1 &&
          (saved.sessions[id].finalStep === null || identifier(saved.sessions[id].finalStep, "msg_")) &&
          (saved.sessions[id].current === null || /^completion_[a-f0-9]{64}$/.test(saved.sessions[id].current)) &&
          (saved.sessions[id].diagnostic === null || typeof saved.sessions[id].diagnostic === "string") &&
          (legacy || (saved.version === 2 ? validWatch(saved.sessions[id].watch) :
            validMode(saved.sessions[id].watch?.mode) && Number.isSafeInteger(saved.sessions[id].watch.revision) && saved.sessions[id].watch.revision >= 0 &&
            (saved.sessions[id].watch.mode === "off" ? saved.sessions[id].watch.enabledSinceMillis === null :
              Number.isSafeInteger(saved.sessions[id].watch.enabledSinceMillis) && saved.sessions[id].watch.enabledSinceMillis >= 0)))) ||
        (saved.version === 3 && saved.completionPolicy !== null && !validPolicy(saved.completionPolicy)) ||
        !saved.reads.every(item => known.has(item?.sessionID) && identifier(item.messageID, "msg_") &&
          (item.suppressed === undefined || item.suppressed === true) &&
          /^completion_[a-f0-9]{64}$/.test(item.externalId)) ||
        !saved.outbox.every(item => known.has(item?.sessionID) && /^completion_[a-f0-9]{64}$/.test(item.event?.externalId) &&
          (item.completedAtMillis === undefined || (Number.isSafeInteger(item.completedAtMillis) && item.completedAtMillis > 0)) &&
          (item.suppressed === undefined || item.suppressed === true) &&
          (item.event.state === "obsolete" ? item.event.reason === "sourceContinued" :
            item.event.state === "active" && item.event.sourceRef?.sessionId === item.sessionID &&
            identifier(item.event.sourceRef.messageId, "msg_") && typeof item.event.title === "string" && typeof item.event.message === "string" &&
            (item.event.sourceRef.projectId === undefined || item.event.sourceRef.projectId === projectID)))) {
      throw new CompletionBridgeError("state_binding_or_version_mismatch");
    }
    const state = structuredClone(saved);
    if (legacy) {
      state.version = 2;
      state.eventNamespace = state.binding; // Immutable: includes ORIGINAL v1 selection, not today's seed.
      state.binding = binding;
      for (const session of Object.values(state.sessions)) session.watch = { enabled: true, revision: 0, enabledSinceMillis: 0 };
    }
    if (state.version === 2) {
      state.version = 3; state.completionPolicy = null;
      for (const session of Object.values(state.sessions)) {
        const old = session.watch;
        session.watch = { mode: old.revision === 0 ? "inherit" : old.enabled ? "on" : "off",
          revision: old.revision, enabledSinceMillis: old.revision === 0 ? 0 : old.enabledSinceMillis };
      }
    }
    return state;
  }
  function edit(action, afterSave) {
    const result = lock.then(async () => {
      const state = await load();
      const value = action(state);
      await storage.set(stateKey, state);
      return afterSave ? afterSave(value) : value;
    });
    lock = result.catch(() => {});
    return result;
  }
  function suppress(state, sessionID) {
    for (const read of state.reads) if (read.sessionID === sessionID) read.suppressed = true;
    for (const item of state.outbox) if (item.sessionID === sessionID && item.event.state === "active") item.suppressed = true;
  }
  async function refreshCompletionPolicy() {
    let policy;
    try { policy = await getCompletionPolicy(); } catch { /* No fallback to cached permission. */ }
    if (!validPolicy(policy)) { policyAvailable = false; return; }
    await edit(state => {
      if (state.completionPolicy && policy.revision < state.completionPolicy.revision) return;
      if (state.completionPolicy && policy.revision === state.completionPolicy.revision &&
          (policy.enabled !== state.completionPolicy.enabled || policy.enabledSinceMillis !== state.completionPolicy.enabledSinceMillis)) { policyAvailable = false; return; }
      state.completionPolicy = { enabled: policy.enabled, revision: policy.revision, enabledSinceMillis: policy.enabledSinceMillis };
      policyAvailable = true;
      if (!policy.enabled) for (const [id, session] of Object.entries(state.sessions))
        if (session.watch.mode === "inherit") suppress(state, id);
    });
  }
  function enqueue(state, sessionID, event, completedAtMillis) {
    const key = eventKey(event);
    if (!state.outbox.some(item => eventKey(item.event) === key)) {
      state.outbox.push({ sessionID, event, ...(Number.isSafeInteger(completedAtMillis) && completedAtMillis > 0 ? { completedAtMillis } : {}) });
    }
  }
  function closeCurrent(state, sessionID) {
    const session = state.sessions[sessionID];
    if (session.current) {
      enqueue(state, sessionID, { externalId: session.current, state: "obsolete", reason: "sourceContinued" });
      session.current = null;
    }
  }
  async function inspectSession(sessionID, includeInfo = false) {
    let code = "session_metadata_unavailable";
    try {
      // 2.2.7 public ctx.session.get returns Session.Info, not the HTTP {data} envelope.
      // Require the addressed Info's mandatory shape before interpreting parentID omission.
      const info = await getSession({ sessionID });
      const tokens = info?.tokens;
      if (info?.id !== sessionID || !identifier(info.id, "ses_") ||
          typeof info.projectID !== "string" || !info.projectID || (projectID !== undefined && info.projectID !== projectID) ||
          typeof info.location?.directory !== "string" || !isAbsolute(info.location.directory) ||
          normalize(info.location.directory) !== directory || (info.location.workspaceID ?? null) !== workspaceID ||
          !Number.isFinite(info.cost) || info.cost < 0 ||
          !Number.isFinite(info.time?.created) || !Number.isFinite(info.time?.updated) ||
          ![tokens?.input, tokens?.output, tokens?.reasoning, tokens?.cache?.read, tokens?.cache?.write]
            .every(value => Number.isFinite(value) && value >= 0)) {
        throw new CompletionBridgeError(code);
      }
      if (!Object.hasOwn(info, "parentID")) return includeInfo ? info : "root";
      if (identifier(info.parentID, "ses_")) return includeInfo ? info : "child";
    } catch { /* Unknown classification is retryable; never persist native diagnostics. */ }
    return code;
  }
  async function classify(sessionID) {
    const classification = await inspectSession(sessionID);
    await edit(state => {
      const session = state.sessions[sessionID];
      if (classification === "session_metadata_unavailable") session.diagnostic = classification;
      else if (["session_metadata_unavailable", "child_session_excluded"].includes(session.diagnostic)) session.diagnostic = null;
    });
    return classification;
  }
  async function verifyWatchSession(sessionID) {
    if (!identifier(sessionID, "ses_") || !["root", "child"].includes(await inspectSession(sessionID))) {
      throw new CompletionBridgeError("session_unavailable");
    }
  }
  const watchResult = (state, sessionID) => ({ sessionID, mode: state.sessions[sessionID].watch.mode,
    revision: state.sessions[sessionID].watch.revision, ...effective(state, sessionID),
    globalEnabled: policyAvailable ? state.completionPolicy?.enabled ?? null : null });
  async function getWatch({ sessionID }) {
    await verifyWatchSession(sessionID);
    await refreshCompletionPolicy();
    return edit(state => {
      if (!Object.hasOwn(state.sessions, sessionID)) state.sessions[sessionID] = tracker();
      return watchResult(state, sessionID);
    });
  }
  async function setWatch({ sessionID, enabled, expectedRevision }) {
    if (typeof enabled !== "boolean") throw new CompletionBridgeError("invalid_watch");
    return setWatchMode({ sessionID, mode: enabled ? "on" : "off", expectedRevision });
  }
  async function setWatchMode({ sessionID, mode, expectedRevision }) {
    if (!validMode(mode) || !Number.isSafeInteger(expectedRevision) || expectedRevision < 0) {
      throw new CompletionBridgeError("invalid_watch");
    }
    await verifyWatchSession(sessionID);
    await refreshCompletionPolicy();
    return edit(state => {
      const session = state.sessions[sessionID] ?? tracker();
      if (session.watch.revision !== expectedRevision) throw new CompletionBridgeError("watch_conflict");
      state.sessions[sessionID] = session;
      if (session.watch.mode !== mode) {
        if (session.watch.revision === Number.MAX_SAFE_INTEGER) throw new CompletionBridgeError("watch_revision_exhausted");
        session.watch = { mode, revision: session.watch.revision + 1, enabledSinceMillis: mode === "off" ? null : Date.now() };
        if (!effective(state, sessionID).enabled) suppress(state, sessionID);
      }
      return watchResult(state, sessionID);
    });
  }
  async function childPolicy(sessionID) {
    let policy;
    try { policy = await getPolicy(); } catch { /* Do not persist transport errors or credentials. */ }
    if (policy?.includeChildSessions === true && Number.isSafeInteger(policy.enabledSinceMillis) && policy.enabledSinceMillis > 0) {
      await edit(state => {
        if (state.sessions[sessionID].diagnostic === "child_session_excluded") state.sessions[sessionID].diagnostic = null;
      });
      return policy;
    }
    await edit(state => { state.sessions[sessionID].diagnostic = "child_session_excluded"; });
    return null;
  }
  function completionTime(message) {
    if (!Number.isSafeInteger(message?.time?.created) || message.time.created <= 0 ||
        !Number.isSafeInteger(message.time.completed) || message.time.completed <= 0 || message.time.completed < message.time.created) {
      throw new CompletionBridgeError("invalid_final_message");
    }
    return message.time.completed;
  }
  async function observe(event) {
    // Native 2.2.7 durable events may omit location. Never guess its scope:
    // only an already selected/live-owned session may use an addressed metadata check.
    const sessionID = event?.data?.sessionID;
    if (!types.has(event?.type) || !identifier(sessionID, "ses_")) {
      return { accepted: false };
    }
    if (event.location !== undefined && (typeof event.location?.directory !== "string" || !isAbsolute(event.location.directory) ||
        normalize(event.location.directory) !== directory || (event.location.workspaceID ?? null) !== workspaceID)) return { accepted: false };
    const before = await lock.then(load);
    if (!before.sessions[sessionID] && (event.type === "session.execution.succeeded" ||
        !identifier(event.id, "evt_") || event.durable?.aggregateID !== sessionID ||
        !Number.isSafeInteger(event.durable?.seq) || event.durable.seq < 0 ||
        (event.type === "session.step.ended" && !identifier(event.data.assistantMessageID, "msg_")))) return { accepted: false };
    await refreshCompletionPolicy();
    if (event.location === undefined) {
      const state = await lock.then(load);
      const session = state.sessions[sessionID];
      if ((!session && !(policyAvailable && state.completionPolicy?.enabled)) ||
          (session && !effective(state, sessionID).enabled && !session.current) ||
          !["root", "child"].includes(await inspectSession(sessionID))) return { accepted: false };
    } else if (typeof event.location?.directory !== "string" || !isAbsolute(event.location.directory) ||
        normalize(event.location.directory) !== directory || (event.location.workspaceID ?? null) !== workspaceID) {
      return { accepted: false };
    }
    // Default ON may discover a session from a live event, never from a session scan.
    const known = await lock.then(load);
    if (!known.sessions[sessionID]) {
      if (!(policyAvailable && known.completionPolicy?.enabled) || !["root", "child"].includes(await inspectSession(sessionID))) return { accepted: false };
      await edit(state => { state.sessions[sessionID] ??= tracker(); });
    }
    return edit(state => {
      const session = state.sessions[sessionID];
      if (!session) return { accepted: false };
      // Untracked sessions are outside this source's boundary, even when malformed.
      if (!identifier(event.id, "evt_") || event.durable?.aggregateID !== sessionID ||
          !Number.isSafeInteger(event.durable?.seq) || event.durable.seq < 0 ||
          (event.type === "session.step.ended" && !identifier(event.data.assistantMessageID, "msg_"))) {
        throw new CompletionBridgeError("invalid_native_event");
      }
      const type = event.type;
      const sequence = event.durable.seq;
      const eventID = event.id;
      const finalStep = event.data.finish === "stop" ? event.data.assistantMessageID : null;
      if (sequence <= session.lastSeq) return { accepted: false };
      session.lastSeq = sequence;
      session.diagnostic = null;
      if (type === "session.step.ended") {
        closeCurrent(state, sessionID);
        session.finalStep = finalStep;
      } else if (type === "session.execution.succeeded") {
        closeCurrent(state, sessionID);
        if (session.finalStep && effective(state, sessionID).enabled) {
          const id = externalId(state.eventNamespace, sessionID, eventID);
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
    await refreshCompletionPolicy();
    const pending = await edit(state => structuredClone(state.reads));
    let resolved = 0;
    for (const read of pending) {
      if (read.suppressed || !await edit(state => effective(state, read.sessionID).enabled &&
          state.reads.some(item => item.externalId === read.externalId && !item.suppressed))) continue;
      const classification = await classify(read.sessionID);
      if (!["root", "child"].includes(classification)) continue;
      const policy = classification === "child" ? await childPolicy(read.sessionID) : null;
      if (classification === "child" && !policy) continue;
      let text, completedAtMillis, sessionTitle;
      try {
        const message = await getMessage({ sessionID: read.sessionID, messageID: read.messageID });
        text = finalText(message, read.messageID);
        completedAtMillis = completionTime(message);
        const info = await inspectSession(read.sessionID, true);
        if (typeof info !== "object" || info === null) throw new CompletionBridgeError("session_metadata_unavailable");
        // Optional display snapshot only; an invalid/too-long title is not truncated
        // or used as an address. Consumers can fall back to the exact session ID.
        if (typeof info.title === "string" && info.title.trim() && [...info.title].length <= 240 &&
            !/[\p{Cc}]/u.test(info.title)) sessionTitle = info.title;
      } catch (error) {
        const code = error instanceof CompletionBridgeError ? error.code : "source_unavailable";
        await edit(state => { state.sessions[read.sessionID].diagnostic = code; });
        continue;
      }
      await refreshCompletionPolicy();
      await edit(state => {
        const index = state.reads.findIndex(item => item.externalId === read.externalId);
        if (index < 0) return;
        const session = state.sessions[read.sessionID];
        const watch = effective(state, read.sessionID);
        if (session.watch.mode === "inherit" && !policyAvailable) return;
        if (!watch.enabled || state.reads[index].suppressed || completedAtMillis <= watch.enabledSinceMillis) {
          state.reads[index].suppressed = true;
          session.diagnostic = "watch_completion_suppressed";
          return;
        }
        if (policy && completedAtMillis <= policy.enabledSinceMillis) {
          // Never published: safe to retire this read, not an external obsolete action.
          if (session.current === read.externalId) session.current = null;
          session.diagnostic = "child_completion_suppressed";
        } else if (text !== null) {
          enqueue(state, read.sessionID, { externalId: read.externalId, state: "active", title: "Выполнение завершено",
            completion: {}, ...(sessionTitle === undefined ? {} : { sessionTitle }),
            message: text, sourceRef: { ...(projectID ? { projectId: projectID } : {}),
              sessionId: read.sessionID, messageId: read.messageID } }, completedAtMillis);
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
    const skipped = new Set();
    let reason;
    const nextQueued = state => {
      const eligible = state.outbox.filter(item => !skipped.has(eventKey(item.event)));
      return eligible.find(item => item.event.state === "obsolete") ?? eligible[0] ?? null;
    };
    for (;;) {
      await refreshCompletionPolicy();
      const next = await edit(state => structuredClone(nextQueued(state)));
      if (!next) return reason ? { acknowledged, blocked: true, reason } : { acknowledged, blocked: false };
      if (next.event.state === "active" && next.suppressed) {
        skipped.add(eventKey(next.event)); reason = "child_completion_suppressed"; continue;
      }
      if (next.event.state === "active" && !await edit(state => effective(state, next.sessionID).enabled)) {
        skipped.add(eventKey(next.event)); reason = "watch_disabled"; continue;
      }
      // Genuine obsolescence is already confirmed and scope-validated on load;
      // cleanup must not depend on child permission or native availability.
      const classification = next.event.state === "obsolete" ? "obsolete" : await classify(next.sessionID);
      if (!["root", "child", "obsolete"].includes(classification)) {
        // Retain old reads/events unchanged for retry, including ambiguous delivery outcomes.
        // Never retroactively clean up child history or let it block independent roots.
        skipped.add(eventKey(next.event));
        reason = classification;
        continue;
      }
      if (classification === "child") {
        const policy = await childPolicy(next.sessionID);
        if (!policy || next.suppressed) {
          skipped.add(eventKey(next.event)); reason = "child_session_excluded"; continue;
        }
        let completedAtMillis = next.completedAtMillis;
        if (completedAtMillis === undefined) {
          try {
            const message = await getMessage({ sessionID: next.sessionID, messageID: next.event.sourceRef.messageId });
            if (finalText(message, next.event.sourceRef.messageId) !== next.event.message) throw new CompletionBridgeError("invalid_final_message");
            completedAtMillis = completionTime(message);
            await edit(state => {
              const item = state.outbox.find(item => eventKey(item.event) === eventKey(next.event));
              if (item) item.completedAtMillis = completedAtMillis;
            });
          } catch {
            skipped.add(eventKey(next.event)); reason = "invalid_final_message"; continue;
          }
          // The addressed native read is another await: do not use its earlier permission.
          const currentPolicy = await childPolicy(next.sessionID);
          if (!currentPolicy) { skipped.add(eventKey(next.event)); reason = "child_session_excluded"; continue; }
          policy.enabledSinceMillis = currentPolicy.enabledSinceMillis;
        }
        if (completedAtMillis <= policy.enabledSinceMillis) {
          // Retain uncertain external delivery and immutable event, but permanently
          // suppress this active event key. Later ON must not release old history.
          await edit(state => {
            const item = state.outbox.find(item => eventKey(item.event) === eventKey(next.event));
            if (item) item.suppressed = true;
            state.sessions[next.sessionID].diagnostic = "child_completion_suppressed";
          });
          skipped.add(eventKey(next.event)); reason = "child_completion_suppressed"; continue;
        }
      }
      // Metadata is awaited outside the mutation lock. A continuation may have
      // committed obsolescence meanwhile: reselect before starting publication.
      if (next.event.state === "active") await refreshCompletionPolicy();
      const started = await edit(state => {
        const current = nextQueued(state);
        if (current?.sessionID !== next.sessionID || eventKey(current.event) !== eventKey(next.event)) return "reselect";
        if (current.event.state === "active") {
          const watch = effective(state, current.sessionID);
          if (!watch.enabled || current.suppressed) return false;
           // A missed global OFF/ON cycle is gated by the latest ON cutoff too.
           // Legacy queued roots with no timestamp retain their prior eligibility at seed cutoff 0.
          if (watch.enabledSinceMillis > 0 && (!Number.isSafeInteger(current.completedAtMillis) ||
              current.completedAtMillis <= watch.enabledSinceMillis)) {
            current.suppressed = true;
            return false;
          }
        }
        return true;
      }, retained => {
        // Start (but never await) HTTP inside the serialized boundary AFTER persistence.
        // OFF ordered before this boundary wins. An already begun POST cannot be cancelled reliably.
        if (retained === "reselect") return { reselect: true };
        if (!retained) return null;
        try { return { publication: Promise.resolve(publish(structuredClone(next.event))) }; }
        catch { return { publication: Promise.reject(new CompletionBridgeError("publish_unconfirmed")) }; }
      });
      if (started?.reselect) continue;
      if (!started) { skipped.add(eventKey(next.event)); reason = "watch_completion_suppressed"; continue; }
      let receipt;
      try { receipt = await started.publication; }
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
    getWatch,
    setWatch,
    setWatchMode,
    isCurrent(frame) {
      return edit(state => state.sessions[frame.sourceRef.sessionId]?.current === frame.externalId);
    },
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
