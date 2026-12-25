// OpenCode-owned setting shared by all locations of this plugin, never an AInbox policy.
const key = "ainbox/v1/opencode-completion-default";
const locks = Symbol.for("ainbox.opencode.completion-default-locks.v1");
const valid = value => value && typeof value.enabled === "boolean" && Number.isSafeInteger(value.revision) && value.revision >= 0 &&
  (value.enabled ? Number.isSafeInteger(value.enabledSinceMillis) && value.enabledSinceMillis >= 0 : value.enabledSinceMillis === null);
const fail = code => Object.assign(new Error("OpenCode completion default unavailable"), { code });

export function createGlobalWatch({ storage }) {
  // Location modules are loaded separately by 2.2.7; a module-local mutex is insufficient.
  const registry = globalThis[locks] ??= new Map();
  function serialized(action) {
    const pending = (registry.get(key) ?? Promise.resolve()).then(action);
    const settled = pending.catch(() => {});
    registry.set(key, settled);
    void settled.then(() => { if (registry.get(key) === settled) registry.delete(key); });
    return pending;
  }
  async function load() {
    const saved = await storage.get(key);
    if (saved !== undefined) {
      if (saved?.version !== 1 || !valid(saved)) throw fail("invalid_global_watch");
      return saved;
    }
    // One-time migration of the last observed old default, not a read of AInbox's DB/API.
    // scan is the public plugin storage API; no access to native storage internals.
    let after, candidates = [];
    do {
      const page = await storage.scan({ prefix: "ainbox/v1/", limit: 100, ...(after ? { after } : {}) });
      for (const { key: journalKey, value } of page.entries) {
        if (!/^ainbox\/v1\/[a-f0-9]{64}\/completion$/.test(journalKey) || value?.version !== 3 || value.completionPolicy === null) continue;
        if (!valid(value.completionPolicy)) throw fail("invalid_global_watch");
        candidates.push(value.completionPolicy);
      }
      if (page.next && page.next === after) throw fail("invalid_global_watch");
      after = page.next;
    } while (after);
    candidates.sort((a, b) => b.revision - a.revision);
    const policy = candidates[0] ?? { enabled: true, revision: 0, enabledSinceMillis: 0 };
    if (candidates.some(value => value.revision === policy.revision &&
        (value.enabled !== policy.enabled || value.enabledSinceMillis !== policy.enabledSinceMillis))) throw fail("invalid_global_watch");
    const initial = { version: 1, enabled: policy.enabled, revision: policy.revision, enabledSinceMillis: policy.enabledSinceMillis };
    await storage.set(key, initial);
    return initial;
  }
  const output = ({ enabled, revision, enabledSinceMillis }) => ({ enabled, revision, enabledSinceMillis });
  return Object.freeze({
    get: () => serialized(async () => output(await load())),
    set({ enabled, expectedRevision }) {
      if (typeof enabled !== "boolean" || !Number.isSafeInteger(expectedRevision) || expectedRevision < 0) return Promise.reject(fail("invalid_global_watch"));
      return serialized(async () => {
        const state = await load();
        if (state.revision !== expectedRevision) throw fail("watch_conflict");
        if (state.enabled === enabled) return output(state);
        if (state.revision === Number.MAX_SAFE_INTEGER) throw fail("watch_conflict");
        const time = Date.now();
        if (!Number.isSafeInteger(time) || time <= 0) throw fail("invalid_global_watch");
        const next = { version: 1, enabled, revision: state.revision + 1, enabledSinceMillis: enabled ? time : null };
        await storage.set(key, next);
        return output(next);
      });
    },
  });
}
