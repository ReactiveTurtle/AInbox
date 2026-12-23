import { ActionBridgeError } from "./action-bridge.mjs";

/** Route adapter for an already authenticated, one-scope provider-http listener. */
export function createActionRoutes({ bridge, routeKey }) {
  if (!/^[a-f0-9]{64}$/.test(routeKey ?? "") || typeof bridge?.dispatch !== "function" || typeof bridge?.get !== "function") {
    throw new TypeError("Invalid AInbox action route configuration");
  }
  const path = `/ainbox/v1/connections/${routeKey}/actions`;
  return async ({ method, path: requested, body }) => {
    try {
      let result;
      if (method === "POST" && requested === path) result = await bridge.dispatch(body);
      else if (method === "GET" && requested.startsWith(`${path}/`) && /^dispatch_[a-f0-9]{64}$/.test(requested.slice(path.length + 1))) {
        result = await bridge.get(requested.slice(path.length + 1));
      } else return { status: 404, body: { error: "not_found" } };
      return { status: ["pending", "dispatching"].includes(result.state) ? 202 : 200, body: result };
    } catch (error) {
      const statuses = { invalid_input: 400, conflict: 409, not_found: 404, closed: 503,
        storage_unavailable: 503, state_binding_or_version_mismatch: 503 };
      const code = error instanceof ActionBridgeError && Object.hasOwn(statuses, error.code) ? error.code : "source_failure";
      return { status: statuses[code] ?? 500, body: { error: code } };
    }
  };
}
