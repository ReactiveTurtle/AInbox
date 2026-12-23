import assert from "node:assert/strict";
import { test } from "node:test";
import { initializationDiagnostic } from "../src/initialization-diagnostic.mjs";

test("startup failures expose only fixed phase and code, never the native exception or cause", () => {
  for (const phase of ["configuration", "saved_state", "listener", "credential_store", "watch_rpc", "subscription", "PRIVATE_PHASE"]) {
    for (const code of ["state_binding_or_version_mismatch", "AINBOX_SECRET_STORE_UNAVAILABLE", "EADDRINUSE", "PRIVATE_CODE", undefined]) {
      const error = Object.assign(new Error("PRIVATE_TOKEN"), { code, cause: "PRIVATE_CAUSE" });
      const text = initializationDiagnostic(phase, error);
      assert.equal(text.includes("PRIVATE"), false);
      assert.equal(text.includes("undefined"), false);
      if (code === "EADDRINUSE") assert.ok(text.endsWith(":EADDRINUSE)"));
    }
  }
  assert.equal(initializationDiagnostic(undefined, null), "AInbox initialization failed (unknown:unavailable)");
});
