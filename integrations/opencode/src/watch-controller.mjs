// One mounted exact-session control. No durable or optimistic client-owned watch state.
export function createWatchController({ call, changed = () => {} }) {
  let state = { scope: null, value: null, status: "unavailable", notice: "" };
  let generation = 0;
  let operation = 0;
  let disposed = false;
  let request;
  const emit = update => { state = { ...state, ...update }; changed(structuredClone(state)); };
  const valid = (value, scope) => value?.sessionID === scope.sessionID && typeof value.enabled === "boolean" &&
    ["inherit", "on", "off"].includes(value.mode) && (value.globalEnabled === null || typeof value.globalEnabled === "boolean") &&
    Number.isSafeInteger(value.revision) && value.revision >= 0 && (value.enabled
      ? Number.isSafeInteger(value.enabledSinceMillis) && value.enabledSinceMillis >= 0 : value.enabledSinceMillis === null);
  function begin() {
    request?.abort();
    request = new AbortController();
    return { scope: structuredClone(state.scope), generation, operation: ++operation,
      signal: AbortSignal.any([request.signal, AbortSignal.timeout(5000)]) };
  }
  const current = token => !disposed && token.generation === generation && token.operation === operation;
  async function read(notice = "") {
    if (disposed || !state.scope || state.status === "pending") return;
    const token = begin();
    emit({ status: "loading", notice });
    try {
      const value = await call("getWatch", { sessionID: token.scope.sessionID }, { location: token.scope.location, signal: token.signal });
      if (!valid(value, token.scope)) throw new Error("invalid_watch_response");
      if (current(token)) emit({ value, status: "ready", notice });
    } catch {
      if (current(token)) emit({ status: "failed", value: null, notice: "Состояние недоступно; повторите чтение через палитру" });
    }
  }
  return Object.freeze({
    snapshot: () => structuredClone(state),
    select(scope) {
      if (disposed || JSON.stringify(scope) === JSON.stringify(state.scope)) return;
      generation++; operation++; request?.abort();
      emit({ scope: scope ? structuredClone(scope) : null, value: null, status: "unavailable", notice: "" });
      if (scope) return read();
    },
    refresh: () => read(),
    async toggle() {
      if (disposed || state.status !== "ready" || !state.value || !state.scope) return;
      const value = state.value;
      const mode = ({ inherit: "on", on: "off", off: "inherit" })[value.mode];
      const token = begin();
      emit({ status: "pending", notice: "Ожидаем подтверждение сервера" });
      try {
        const ack = await call("setWatchMode", { sessionID: token.scope.sessionID, mode,
          expectedRevision: value.revision }, { location: token.scope.location, signal: token.signal });
        if (!valid(ack, token.scope) || ack.mode !== mode || ack.revision <= value.revision) {
          throw new Error("invalid_watch_response");
        }
        if (current(token)) emit({ value: ack, status: "ready", notice: "Подтверждено сервером" });
      } catch {
        if (!current(token)) return;
        // A timeout/conflict can conceal a committed mutation. Reconcile only; NEVER retry SET.
        emit({ value: null, status: "failed", notice: "Изменение не подтверждено" });
        await read("Изменение не подтверждено; показано повторно прочитанное состояние");
      }
    },
    dispose() { disposed = true; generation++; operation++; request?.abort(); },
  });
}
