import { createServer } from "node:http";
import { createHash, timingSafeEqual } from "node:crypto";

const MAX_BODY_BYTES = 2 * 1024 * 1024;
const digest = (value) => createHash("sha256").update(value).digest();

/** Transport only: dispatch owns routes, DTO validation, receipts and native actions. */
export async function startProviderHttp({ key, port = 0, dispatch }) {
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
          !timingSafeEqual(expectedAuth, digest(request.headers.authorization ?? ""))) {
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
