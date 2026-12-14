import { request } from "node:http";

export class EventPublishError extends Error {
  constructor(code) {
    super(`AInbox event publication: ${code}`);
    this.name = "EventPublishError";
    this.code = code;
  }
}

/** Fixed event endpoint, literal loopback socket, no redirect/proxy/native credentials. */
export function createEventPublisher({ coreBaseUrl, token, signal }) {
  const base = new URL(coreBaseUrl);
  if (base.protocol !== "http:" || base.hostname !== "127.0.0.1" || !base.port ||
      base.username || base.password || base.search || base.hash ||
      typeof token !== "string" || !/^ainbox_[a-f0-9]{64}$/.test(token)) {
    throw new TypeError("Invalid AInbox event publisher connection");
  }
  if (!base.pathname.endsWith("/")) base.pathname += "/";
  const path = new URL("v1/integrations/current/events", base).pathname;
  return async event => {
    const payload = JSON.stringify(event);
    if (Buffer.byteLength(payload, "utf8") > 2 * 1024 * 1024) throw new EventPublishError("body_too_large");
    const response = await new Promise((resolve, reject) => {
      const req = request({ hostname: "127.0.0.1", port: base.port, path, method: "POST", agent: false,
        headers: { authorization: `Bearer ${token}`, "content-type": "application/json",
          "content-length": Buffer.byteLength(payload, "utf8") },
        signal: signal ? AbortSignal.any([signal, AbortSignal.timeout(5000)]) : AbortSignal.timeout(5000) }, res => {
        let length = 0;
        const chunks = [];
        res.on("data", chunk => {
          length += chunk.length;
          if (length > 16 * 1024) { res.destroy(); reject(new EventPublishError("invalid_receipt")); return; }
          chunks.push(chunk);
        });
        res.on("error", () => reject(new EventPublishError("unconfirmed")));
        res.on("end", () => resolve({ status: res.statusCode, data: Buffer.concat(chunks).toString("utf8") }));
      });
      req.on("error", () => reject(new EventPublishError("unconfirmed")));
      req.end(payload);
    });
    if (response.status === 401) throw new EventPublishError("revoked");
    if (![200, 201].includes(response.status)) throw new EventPublishError("unconfirmed");
    try { return JSON.parse(response.data); }
    catch { throw new EventPublishError("invalid_receipt"); }
  };
}
