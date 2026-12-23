// Public 2.2.7 native adapter. Admission is not model completion or an atomic CAS.
import { isDeepStrictEqual } from "node:util";

export function createNativeNewTask({ session, isCurrent }) {
  if (typeof session?.context !== "function" || typeof session?.prompt !== "function" || typeof isCurrent !== "function") {
    throw new TypeError("Native newTask API unavailable");
  }
  async function checkCurrent(frame) {
    if (frame.action.type !== "newTask") return "unavailable";
    if (!await isCurrent(frame)) return "stale";
    const messages = await session.context({ sessionID: frame.sourceRef.sessionId });
    if (!Array.isArray(messages)) return "unavailable";
    const index = messages.findIndex(message => message?.id === frame.sourceRef.messageId);
    if (index < 0) return "unavailable"; // Compaction/unavailable context is not confirmed closure.
    const exact = messages[index];
    if (exact.type !== "assistant" || exact.finish !== "stop" || !Number.isFinite(exact.time?.completed)) return "unavailable";
    if (messages.slice(index + 1).some(message => message?.type !== "idle" || message.outcome !== "succeeded")) return "stale";
    return await isCurrent(frame) ? "current" : "stale";
  }
  return Object.freeze({ checkCurrent, async perform(frame) {
    const current = await checkCurrent(frame);
    if (current !== "current") return { state: current === "stale" ? "stale" : "rejected" };
    const id = `msg_ainbox_${frame.dispatchId.slice("dispatch_".length)}`;
    const metadata = { ainboxDispatchId: frame.dispatchId, ainboxExternalId: frame.externalId };
    // Keep native request options untouched: a timeout/exception after this call
    // is unknown and the durable action handler never invokes it again.
    const admitted = await session.prompt({ sessionID: frame.sourceRef.sessionId, id,
      text: frame.action.text, metadata, delivery: "queue" });
    return { state: admitted?.id === id && admitted.sessionID === frame.sourceRef.sessionId &&
      admitted.type === "user" && admitted.delivery === "queue" && admitted.payload?.text === frame.action.text &&
      isDeepStrictEqual(admitted.payload?.metadata, metadata) ? "accepted" : "unknown" };
  } });
}
