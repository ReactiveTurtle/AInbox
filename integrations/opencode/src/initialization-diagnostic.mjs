// Only fixed codes leave this boundary. Native exceptions may contain credentials.
const phases = new Set(["configuration", "saved_state", "listener", "credential_store", "callback_credential", "native_actions", "action_ledger", "action_routes", "watch_rpc", "subscription"]);
const codes = new Set(["state_binding_or_version_mismatch", "AINBOX_SECRET_STORE_UNAVAILABLE", "EADDRINUSE", "legacy_listener_in_use"]);
export function initializationDiagnostic(phase, error) {
  return `AInbox initialization failed (${phases.has(phase) ? phase : "unknown"}:${codes.has(error?.code) ? error.code : "unavailable"})`;
}
