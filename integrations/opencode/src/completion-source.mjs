import { createHash, randomBytes } from "node:crypto";
import { normalize, isAbsolute } from "node:path";
import { createCompletionBridge, COMPLETION_EVENT_TYPES } from "./completion-bridge.mjs";
import { createRegistration } from "./registration.mjs";
import { createEventPublisher } from "./event-publisher.mjs";
import { acquireCompletionListener } from "./provider-http.mjs";
import { openSecretStore } from "./secret-store.mjs";
import { createActionBridge } from "./action-bridge.mjs";
import { createActionRoutes } from "./action-provider.mjs";
import { createNativeNewTask } from "./native-new-task.mjs";

/** Experimental completion-only setup. Does not install itself or perform native actions. */
export async function startCompletionSource(ctx, { openSecrets = openSecretStore, report = code => console.warn(`AInbox source: ${code}`),
  registerWatch = async () => undefined, initializationProgress = () => {} } = {}) {
  initializationProgress("configuration");
  const config = ctx.options ?? {};
  if (config.enabled !== true) return { close: async () => {}, idle: async () => {} };
  const allowed = new Set(["enabled", "coreBaseUrl", "profileId", "providerPort", "sessions", "retryIntervalMs"]);
  if (ctx.app?.version !== "2.2.7" || Object.keys(config).some(key => !allowed.has(key)) ||
      !/^[a-zA-Z0-9_-]{1,128}$/.test(config.profileId ?? "") || typeof config.profileId !== "string" ||
      !Number.isInteger(config.providerPort) || config.providerPort < 1 || config.providerPort > 65535 ||
      (config.sessions !== undefined && !Array.isArray(config.sessions)) || !isAbsolute(ctx.location?.directory ?? "") ||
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
  let registration;
  let closing;
  let watchRegistration;
  let lastDiagnostic;
  let actionBridge;
  let actionToken;
  let actionsConnected = false;
  const diagnostic = code => {
    if (lastDiagnostic !== code) { lastDiagnostic = code; report(code); }
  };
  const bridge = createCompletionBridge({ connectionKey, location: ctx.location, sessionIDs: config.sessions ?? [],
    storage: ctx.storage, stateKey: completionKey,
    getCompletionPolicy: async () => {
      try { return await registration.getCompletionPolicy({ signal: controller.signal }); }
      catch (error) { if (error.code === "revoked") { diagnostic("revoked"); void close(); } throw error; }
    },
    getPolicy: async () => {
      try { return await registration.getPolicy({ signal: controller.signal }); }
      catch (error) {
        if (error.code === "revoked") { diagnostic("revoked"); void close(); }
        throw error;
      }
    },
    getSession: input => ctx.session.get(input, {
      signal: AbortSignal.any([controller.signal, AbortSignal.timeout(5000)]),
    }),
    getMessage: async ({ sessionID, messageID }) => {
      // 2.2.7's public plugin context has context(), not session.message.get().
      // Read only the already-selected session; never substitute its latest message.
      const messages = await ctx.session.context({ sessionID }, {
        signal: AbortSignal.any([controller.signal, AbortSignal.timeout(5000)]),
      });
      if (!Array.isArray(messages)) throw new TypeError("Invalid native context");
      const exact = messages.filter(message => message?.id === messageID);
      if (exact.length !== 1) throw new TypeError("Exact native message unavailable");
      return exact[0];
    } });
  // Validate persisted scope before opening resources or registering a new identity.
  initializationProgress("saved_state");
  await bridge.status();
  try {
    // Completion-only phase: no reverse action endpoint or credential enrollment yet.
    initializationProgress("listener");
    listener = await acquireCompletionListener({ port: config.providerPort, scope: connectionKey });
    initializationProgress("credential_store");
    const secrets = await openSecrets(connectionKey, "publisher-token");
    registration = createRegistration({ coreBaseUrl: core.href, apiBaseUrl: listener.baseUrl,
      name: "OpenCode", stateKey: registrationKey, storage: ctx.storage, secrets });
    if (typeof ctx.session.prompt === "function") {
      initializationProgress("callback_credential");
      const callbackSecrets = await openSecrets(connectionKey, "callback-key");
      actionToken = await callbackSecrets.read();
      if (actionToken === null) {
        actionToken = randomBytes(32).toString("hex");
        await callbackSecrets.write(actionToken);
      }
      if (!/^[a-f0-9]{64}$/.test(actionToken)) throw new Error("Invalid protected callback credential");
      initializationProgress("native_actions");
      const native = createNativeNewTask({ session: ctx.session, isCurrent: frame => bridge.isCurrent(frame) });
      initializationProgress("action_ledger");
      actionBridge = createActionBridge({ connectionKey, location: ctx.location, storage: ctx.storage,
        stateKey: `ainbox/v1/${connectionKey}/actions`, getSession: input => ctx.session.get(input), ...native });
      await actionBridge.ready();
      initializationProgress("action_routes");
      listener.setActions({ key: actionToken, dispatch: createActionRoutes({ bridge: actionBridge, routeKey: connectionKey }) });
    }
    const watchHandlers = {
      async getWatch(input) {
        if (stopped) throw new Error("source_closed");
        const result = await bridge.getWatch(input);
        if (stopped) throw new Error("source_closed");
        return result;
      },
      async setWatch(input) {
        if (stopped) throw new Error("source_closed");
        const result = await bridge.setWatch(input);
        if (stopped) throw new Error("source_closed");
        kickReads(); kickSend();
        return result;
      },
      async setWatchMode(input) {
        if (stopped) throw new Error("source_closed");
        const result = await bridge.setWatchMode(input);
        if (stopped) throw new Error("source_closed");
        kickReads(); kickSend();
        return result;
      },
    };
    initializationProgress("watch_rpc");
    watchRegistration = await registerWatch(watchHandlers);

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
              // A child read may have preceded first enrollment. Retry once now,
              // using the existing scheduler rather than a policy refresh timer.
              kickReads();
            }
            if (actionBridge && !actionsConnected) {
              await registration.connectActions({ routeKey: connectionKey, token: actionToken, signal: controller.signal });
              actionsConnected = true;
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
    initializationProgress("subscription");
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
      ...watchHandlers,
    };
  } catch (error) {
    stopped = true;
    controller.abort();
    try { await watchRegistration?.dispose(); }
    finally { await actionBridge?.close(); await listener?.close(); }
    throw error;
  }
  function close() {
    if (!closing) {
      stopped = true;
      controller.abort();
      clearInterval(timer);
      closing = (async () => {
        try { await watchRegistration?.dispose(); }
        finally {
          try { await actionBridge?.close(); await listener?.close(); }
          finally { await Promise.allSettled([readTask, sendTask]); }
        }
      })();
    }
    return closing;
  }
}
