import { createHash, randomBytes } from "node:crypto";
import { normalize, isAbsolute } from "node:path";
import { createCompletionBridge, COMPLETION_EVENT_TYPES } from "./completion-bridge.mjs";
import { createRegistration } from "./registration.mjs";
import { createEventPublisher } from "./event-publisher.mjs";
import { startProviderHttp } from "./provider-http.mjs";
import { openSecretStore } from "./secret-store.mjs";

/** Experimental completion-only setup. Does not install itself or perform native actions. */
export async function startCompletionSource(ctx, { openSecrets = openSecretStore, report = code => console.warn(`AInbox source: ${code}`) } = {}) {
  const config = ctx.options ?? {};
  if (config.enabled !== true) return { close: async () => {}, idle: async () => {} };
  const allowed = new Set(["enabled", "coreBaseUrl", "profileId", "providerPort", "sessions", "retryIntervalMs"]);
  if (ctx.app?.version !== "2.2.7" || Object.keys(config).some(key => !allowed.has(key)) ||
      !/^[a-zA-Z0-9_-]{1,128}$/.test(config.profileId ?? "") || typeof config.profileId !== "string" ||
      !Number.isInteger(config.providerPort) || config.providerPort < 1 || config.providerPort > 65535 ||
      !Array.isArray(config.sessions) || config.sessions.length === 0 || !isAbsolute(ctx.location?.directory ?? "") ||
      (config.retryIntervalMs !== undefined && (!Number.isInteger(config.retryIntervalMs) || config.retryIntervalMs < 1000 || config.retryIntervalMs > 2147483647))) {
    throw new TypeError("Invalid or unsupported AInbox completion plugin configuration");
  }
  const core = new URL(config.coreBaseUrl);
  if (core.protocol !== "http:" || core.hostname !== "127.0.0.1" || !core.port || core.username || core.password || core.search || core.hash) {
    throw new TypeError("AInbox requires an explicit loopback HTTP endpoint");
  }
  if (!core.pathname.endsWith("/")) core.pathname += "/";
  const connectionKey = createHash("sha256").update(JSON.stringify([core.href, config.profileId,
    config.providerPort, normalize(ctx.location.directory), ctx.location.workspaceID ?? null, ctx.location.project?.id ?? null])).digest("hex");
  const registrationKey = `ainbox/v1/${connectionKey}/registration`;
  const completionKey = `ainbox/v1/${connectionKey}/completion`;
  const controller = new AbortController();
  let stopped = false;
  let listener;
  let timer;
  let readTask;
  let sendTask;
  let readDirty = false;
  let sendDirty = false;
  let publisher;
  let closing;
  let lastDiagnostic;
  const diagnostic = code => {
    if (lastDiagnostic !== code) { lastDiagnostic = code; report(code); }
  };
  const bridge = createCompletionBridge({ connectionKey, location: ctx.location, sessionIDs: config.sessions,
    storage: ctx.storage, stateKey: completionKey,
    getMessage: input => ctx.session.message.get(input, {
      signal: AbortSignal.any([controller.signal, AbortSignal.timeout(5000)]),
    }) });
  // Validate persisted scope before opening resources or registering a new identity.
  await bridge.status();
  try {
    // Completion-only phase: no reverse action endpoint or credential enrollment yet.
    listener = await startProviderHttp({ port: config.providerPort, key: randomBytes(32).toString("hex"),
      dispatch: async () => ({ status: 404, body: { error: "actions_not_enabled" } }) });
    const secrets = await openSecrets(connectionKey, "publisher-token");
    const registration = createRegistration({ coreBaseUrl: core.href, apiBaseUrl: listener.baseUrl,
      name: "OpenCode", stateKey: registrationKey, storage: ctx.storage, secrets });

    function kickSend() {
      if (stopped) return;
      sendDirty = true;
      if (sendTask) return;
      sendTask = (async () => {
        while (sendDirty && !stopped) {
          sendDirty = false;
          try {
            if (!publisher) {
              const identity = await registration.ensure();
              publisher = createEventPublisher({ coreBaseUrl: core.href, token: identity.token, signal: controller.signal });
            }
            const result = await bridge.flush(async event => {
              try { return await publisher(event); }
              catch (error) {
                if (error.code === "revoked") { diagnostic("revoked"); void close(); }
                throw error;
              }
            });
            if (result.blocked) diagnostic(result.reason);
          } catch (error) {
            if (!stopped) diagnostic(["revoked", "credential_missing", "registration_unknown"].includes(error.code)
              ? error.code : "connection_unavailable");
            if (error.code === "revoked") void close();
          }
        }
      })().finally(() => { sendTask = undefined; if (sendDirty && !stopped) kickSend(); });
    }
    function kickReads() {
      if (stopped) return;
      readDirty = true;
      if (readTask) return;
      readTask = (async () => {
        while (readDirty && !stopped) {
          readDirty = false;
          try { await bridge.resolvePending(); kickSend(); }
          catch {
            if (!stopped) { diagnostic("source_storage_unavailable"); void close(); }
          }
        }
      })().finally(() => { readTask = undefined; if (readDirty && !stopped) kickReads(); });
    }
    await bridge.invalidateCorrelation();
    void (async () => {
      try {
        for await (const event of ctx.event.subscribe({ types: [...COMPLETION_EVENT_TYPES], signal: controller.signal })) {
          if (stopped) break;
          const result = await bridge.observe(event);
          if (result.accepted) { kickReads(); kickSend(); }
        }
        if (!stopped) { diagnostic("event_stream_closed"); void close(); }
      } catch {
        if (!stopped) { diagnostic("event_stream_or_storage_unavailable"); void close(); }
      }
    })();
    if (config.retryIntervalMs !== undefined) {
      timer = setInterval(() => { kickReads(); kickSend(); }, config.retryIntervalMs);
      timer.unref();
    }
    kickReads(); kickSend();
    return {
      close,
      async idle() { while (readTask || sendTask) await Promise.all([readTask, sendTask]); },
      status: () => bridge.status(),
    };
  } catch (error) {
    controller.abort();
    await listener?.close();
    throw error;
  }
  function close() {
    if (!closing) {
      stopped = true;
      controller.abort();
      clearInterval(timer);
      closing = (async () => {
        await listener?.close();
        await Promise.allSettled([readTask, sendTask]);
      })();
    }
    return closing;
  }
}
