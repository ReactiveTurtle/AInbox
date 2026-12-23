import { createServer } from "node:http";
import { createHash, randomBytes, timingSafeEqual } from "node:crypto";

const MAX_BODY_BYTES = 2 * 1024 * 1024;
const digest = (value) => createHash("sha256").update(value).digest();

// OpenCode 2.2.7 loads separate module instances for each location in one host.
// Share the transport/lease registry. Each action route retains its own scope,
// credential digest and bound handler; no latest-location or default handler.
const completionListeners = Symbol.for("ainbox.opencode.completion-listeners.v1");
export async function acquireCompletionListener({ port, scope }) {
  if (!Number.isInteger(port) || port < 1 || port > 65535 || !/^[a-f0-9]{64}$/.test(scope ?? "")) {
    throw new TypeError("Invalid completion listener lease");
  }
  const registry = globalThis[completionListeners] ??= new Map();
  if (!(registry instanceof Map)) throw new Error("Incompatible completion listener registry");
  let entry = registry.get(port);
  if (entry?.closing) {
    await entry.closing;
    return acquireCompletionListener({ port, scope });
  }
  if (entry && !(entry.actions instanceof Map)) {
    throw Object.assign(new Error("Previous AInbox transport is still in use; reconnect the plugin before upgrading"),
      { code: "legacy_listener_in_use" });
  }
  if (!entry) {
    entry = { owners: new Set(), actions: new Map(), ready: null, closing: null };
    registry.set(port, entry);
    entry.ready = startProviderHttp({ port, key: randomBytes(32).toString("hex"),
      authorize: ({ path, authorization }) => {
        const scope = /^\/ainbox\/v1\/connections\/([a-f0-9]{64})\/actions(?:\/|$)/.exec(path ?? "")?.[1];
        const action = entry.actions.get(scope);
        return !!action && timingSafeEqual(action.auth, digest(authorization ?? ""));
      },
      dispatch: async input => {
        const scope = /^\/ainbox\/v1\/connections\/([a-f0-9]{64})\/actions(?:\/|$)/.exec(input.path)?.[1];
        return entry.actions.get(scope)?.dispatch(input) ?? { status: 404, body: { error: "actions_not_enabled" } };
      } });
  }
  if (entry.owners.has(scope)) throw new Error("Completion source already owns this location lease");
  entry.owners.add(scope);
  let listener;
  try { listener = await entry.ready; }
  catch (error) {
    entry.owners.delete(scope);
    if (registry.get(port) === entry) registry.delete(port);
    throw error; // An occupied foreign port is never adopted or silently replaced.
  }
  let released;
  return Object.freeze({
    baseUrl: listener.baseUrl, // Preserve existing registration URLs and identities.
    setActions({ key, dispatch }) {
      if (released || !/^[a-f0-9]{64}$/.test(key ?? "") || typeof dispatch !== "function" || !entry.actions) {
        throw new Error("Invalid or incompatible scoped action listener");
      }
      if (entry.actions.has(scope)) throw new Error("Action scope already bound");
      entry.actions.set(scope, { auth: digest(`Bearer ${key}`), dispatch });
    },
    close() {
      if (released) return released;
      entry.owners.delete(scope);
      entry.actions?.delete(scope);
      if (entry.owners.size === 0) {
        entry.closing = listener.close().then(() => {
          if (registry.get(port) === entry) registry.delete(port);
        });
        released = entry.closing;
      } else { released = Promise.resolve(); }
      return released;
    },
  });
}

/** Transport only: dispatch owns routes, DTO validation, receipts and native actions. */
export async function startProviderHttp({ key, port = 0, dispatch, authorize }) {
  if (typeof key !== "string" || !/^[a-f0-9]{64}$/.test(key)) {
    throw new TypeError("Provider key must be 256-bit lowercase hex");
  }
  if (!Number.isInteger(port) || port < 0 || port > 65535 || typeof dispatch !== "function") {
    throw new TypeError("Invalid provider listener configuration");
  }
  const expectedAuth = digest(`Bearer ${key}`);
  let host;
  const server = createServer({ maxHeaderSize: 16 * 1024, requestTimeout: 10000, headersTimeout: 10000 },
    (request, response) => {
      const send = (status, body) => {
        if (response.destroyed || response.writableEnded) return;
        response.writeHead(status, {
          "content-type": "application/json; charset=utf-8", "cache-control": "no-store",
          "x-content-type-options": "nosniff", connection: "close",
        });
        response.end(JSON.stringify(body));
      };
      // Check transport before routing, parsing JSON or starting an action.
      if (request.headersDistinct.host?.length !== 1 || request.headers.host !== host) {
        send(403, { error: "forbidden" }); return;
      }
      if (request.headers.origin !== undefined || request.headers["sec-fetch-site"] !== undefined) {
        send(403, { error: "forbidden" }); return;
      }
      if (request.headersDistinct.authorization?.length !== 1 ||
          !(authorize ? authorize({ path: request.url, authorization: request.headers.authorization }) :
            timingSafeEqual(expectedAuth, digest(request.headers.authorization ?? "")))) {
        send(401, { error: "unauthorized" }); return;
      }
      if (request.method !== "POST" && request.method !== "GET") {
        send(405, { error: "method_not_allowed" }); return;
      }
      if (!request.url?.startsWith("/") || request.url.startsWith("//")) {
        send(400, { error: "invalid_target" }); return;
      }
      const declaredLength = Number(request.headers["content-length"] ?? 0);
      if (!Number.isFinite(declaredLength) || declaredLength > MAX_BODY_BYTES) {
        send(413, { error: "body_too_large" }); return;
      }
      if (request.method === "POST" &&
          !/^application\/json(?:\s*;\s*charset=utf-8)?$/i.test(request.headers["content-type"] ?? "")) {
        send(415, { error: "json_required" }); return;
      }
      const controller = new AbortController();
      response.on("close", () => controller.abort());
      void (async () => {
        let length = 0;
        const chunks = [];
        try {
          for await (const chunk of request) {
            length += chunk.length;
            if (length > MAX_BODY_BYTES) { send(413, { error: "body_too_large" }); return; }
            chunks.push(chunk);
          }
          let body;
          if (request.method === "POST") {
            try { body = JSON.parse(Buffer.concat(chunks).toString("utf8")); }
            catch { send(400, { error: "invalid_json" }); return; }
          } else if (length !== 0) {
            send(400, { error: "unexpected_body" }); return;
          }
          const result = await dispatch({ method: request.method, path: request.url, body, signal: controller.signal });
          send(result.status, result.body);
        } catch {
          // Neither native exception details nor request/response secrets reach the caller.
          send(500, { error: "provider_failure" });
        }
      })();
    });
  // Avoid exposing parser details and keep idle sockets bounded.
  server.on("clientError", (_error, socket) => socket.destroy());
  server.setTimeout(15000, (socket) => socket.destroy());
  await new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen(port, "127.0.0.1", () => { server.off("error", reject); resolve(); });
  });
  host = `127.0.0.1:${server.address().port}`;
  return Object.freeze({
    baseUrl: `http://${host}/`,
    close: () => new Promise((resolve, reject) => {
      server.close((error) => error ? reject(new Error("Provider listener close failed")) : resolve());
      server.closeAllConnections();
    }),
  });
}
