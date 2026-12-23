export class RegistrationError extends Error {
  constructor(code) {
    super(`AInbox connection: ${code}`);
    this.name = "RegistrationError";
    this.code = code;
  }
}

function localCoreBase(value) {
  const url = new URL(value);
  if (url.protocol !== "http:" || url.hostname !== "127.0.0.1" || !url.port ||
      url.username || url.password || url.search || url.hash) {
    throw new TypeError("AInbox core must be an explicit loopback HTTP endpoint");
  }
  if (!url.pathname.endsWith("/")) url.pathname += "/";
  return url.href;
}

/** Use once per plugin setup, not once per published event. StateKey/store must identify one connection. */
export function createRegistration({ coreBaseUrl, name, apiBaseUrl, storage, stateKey, secrets }) {
  const base = localCoreBase(coreBaseUrl);
  if (typeof stateKey !== "string" || !stateKey || typeof name !== "string" || !name.trim()) {
    throw new TypeError("Invalid AInbox connection configuration");
  }
  let running;
  async function call(path, options) {
    try {
      const url = new URL(path, base);
      return await new Promise((resolve, reject) => {
        // A direct, unpooled literal-IP socket: no global fetch/agent/proxy or redirects.
        const req = httpRequest({ hostname: "127.0.0.1", port: url.port, path: url.pathname,
          method: options.method ?? "GET", headers: options.headers, agent: false,
          signal: options.signal ? AbortSignal.any([options.signal, AbortSignal.timeout(5000)]) : AbortSignal.timeout(5000) }, (response) => {
          let length = 0;
          const chunks = [];
          response.on("data", (chunk) => {
            length += chunk.length;
            if (length > 16 * 1024) { response.destroy(new Error("Response too large")); return; }
            chunks.push(chunk);
          });
          response.on("error", reject);
          response.on("end", () => resolve({ status: response.statusCode,
            json: async () => JSON.parse(Buffer.concat(chunks).toString("utf8")) }));
        });
        req.on("error", reject);
        req.end(options.body);
      });
    } catch { throw new RegistrationError("unavailable"); }
  }
  async function json(response) {
    try { return await response.json(); }
    catch { throw new RegistrationError("invalid_response"); }
  }
  async function ensure() {
    const state = await storage.get(stateKey);
    if (state && (state.coreBaseUrl !== base || !["registering", "registered", "revoked"].includes(state.status))) {
      throw new RegistrationError("connection_state_mismatch");
    }
    if (state?.status === "revoked") throw new RegistrationError("revoked");
    const token = await secrets.read();
    if (token !== null) {
      // Do not leak an orphaned secret to a different configured core after JSON-state loss.
      if (!state) throw new RegistrationError("connection_state_missing");
      const response = await call("v1/integrations/current", {
        headers: { authorization: `Bearer ${token}` },
      });
      if (response.status === 401) {
        await storage.set(stateKey, { ...state, status: "revoked" });
        throw new RegistrationError("revoked");
      }
      if (response.status !== 200) throw new RegistrationError("unavailable");
      const info = await json(response);
      if (!Number.isSafeInteger(info.id) || info.id <= 0 ||
          (state.id !== undefined && state.id !== info.id)) {
        throw new RegistrationError("identity_mismatch");
      }
      await storage.set(stateKey, { coreBaseUrl: base, status: "registered", id: info.id });
      return { id: info.id, token };
    }
    if (state) {
      throw new RegistrationError(state.status === "registered" ? "credential_missing" : "registration_unknown");
    }
    // Must persist before issuing a non-idempotent POST, including before any network failure.
    await storage.set(stateKey, { coreBaseUrl: base, status: "registering" });
    let response;
    try {
      response = await call("v1/integrations", {
        method: "POST", headers: { "content-type": "application/json" },
        body: JSON.stringify({ name, apiBaseUrl }),
      });
    } catch { throw new RegistrationError("registration_unknown"); }
    if (response.status !== 201) throw new RegistrationError("registration_unknown");
    const info = await json(response);
    if (!Number.isSafeInteger(info.id) || info.id <= 0 ||
        typeof info.token !== "string" || !/^ainbox_[a-f0-9]{64}$/.test(info.token)) {
      throw new RegistrationError("invalid_response");
    }
    // Write OS secret first; interrupted metadata write can recover via authenticated GET.
    await secrets.write(info.token);
    await storage.set(stateKey, { coreBaseUrl: base, status: "registered", id: info.id });
    return { id: info.id, token: info.token };
  }
  return Object.freeze({
    async connectActions({ routeKey, token, signal }) {
      if (!/^[a-f0-9]{64}$/.test(routeKey ?? "") || !/^[a-f0-9]{64}$/.test(token ?? "")) throw new TypeError("Invalid callback binding");
      const identity = await this.ensure();
      const response = await call("v1/producers/current/action-connection", { method: "PUT", signal,
        headers: { authorization: `Bearer ${identity.token}`, "content-type": "application/json" },
        body: JSON.stringify({ routeKey, token }) });
      if (response.status === 401) throw new RegistrationError("revoked");
      if (response.status === 409) throw new RegistrationError("callback_conflict");
      if (response.status !== 204) throw new RegistrationError("callback_unavailable");
    },
    // Read only: never enroll, refresh identity, mutate state, or cache permission.
    async getCompletionPolicy({ signal } = {}) {
      const state = await storage.get(stateKey);
      if (state?.status === "revoked") throw new RegistrationError("revoked");
      if (state?.coreBaseUrl !== base || state.status !== "registered" || !Number.isSafeInteger(state.id) || state.id <= 0) throw new RegistrationError("connection_state_mismatch");
      const token = await secrets.read();
      if (typeof token !== "string" || !/^ainbox_[a-f0-9]{64}$/.test(token)) throw new RegistrationError("credential_missing");
      const response = await call("v1/producers/current/completion-policy", { signal, headers: { authorization: `Bearer ${token}` } });
      if (response.status === 401) throw new RegistrationError("revoked");
      if (response.status !== 200) throw new RegistrationError("unavailable");
      const policy = await json(response);
      if (typeof policy.enabled !== "boolean" || !Number.isSafeInteger(policy.revision) || policy.revision < 0 ||
          !(policy.enabled ? Number.isSafeInteger(policy.enabledSinceMillis) && policy.enabledSinceMillis >= 0 : policy.enabledSinceMillis === null)) throw new RegistrationError("invalid_policy");
      return { enabled: policy.enabled, revision: policy.revision, enabledSinceMillis: policy.enabledSinceMillis };
    },
    async getPolicy({ signal } = {}) {
      const state = await storage.get(stateKey);
      if (state?.status === "revoked") throw new RegistrationError("revoked");
      if (state?.coreBaseUrl !== base || state.status !== "registered" ||
          !Number.isSafeInteger(state.id) || state.id <= 0) throw new RegistrationError("connection_state_mismatch");
      const token = await secrets.read();
      if (typeof token !== "string" || !/^ainbox_[a-f0-9]{64}$/.test(token)) throw new RegistrationError("credential_missing");
      const response = await call("v1/integrations/current", { signal, headers: { authorization: `Bearer ${token}` } });
      if (response.status === 401) throw new RegistrationError("revoked");
      if (response.status !== 200) throw new RegistrationError("unavailable");
      const info = await json(response);
      if (info.id !== state.id) throw new RegistrationError("identity_mismatch");
      if (!((info.includeChildSessions === false && info.enabledSinceMillis === null) ||
          (info.includeChildSessions === true && Number.isSafeInteger(info.enabledSinceMillis) && info.enabledSinceMillis > 0))) {
        throw new RegistrationError("invalid_policy");
      }
      return { includeChildSessions: info.includeChildSessions, enabledSinceMillis: info.enabledSinceMillis };
    },
    ensure() {
      // Coalesce concurrent calls from this instance; cross-process setup ownership is separate.
      if (!running) running = ensure().finally(() => { running = undefined; });
      return running;
    },
  });
}
import { request as httpRequest } from "node:http";
