// Internal, dependency-free JSON Schema shared by the host adapters (not a public package export).
// OpenCode 2.2.7's RPC JSON Schema validator rejects pattern keywords.
// The bridge validates the exact identifier and native session scope before access.
const sessionID = { type: "string", minLength: 5, maxLength: 200 };
const revision = { type: "integer", minimum: 0, maximum: Number.MAX_SAFE_INTEGER };
const object = properties => ({ type: "object", properties, required: Object.keys(properties), additionalProperties: false });
const mode = { type: "string", enum: ["on", "off", "inherit"] };
const output = object({ sessionID, enabled: { type: "boolean" }, revision, mode,
  globalEnabled: { anyOf: [{ type: "boolean" }, { type: "null" }] },
  enabledSinceMillis: { anyOf: [{ type: "integer", minimum: 0, maximum: Number.MAX_SAFE_INTEGER }, { type: "null" }] } });
const errors = { unavailable: object({ sessionID }), conflict: object({ sessionID }) };
export const watchContract = {
  id: "ainbox.watch",
  methods: {
    getGlobalWatch: { input: object({ sessionID }), output: object({ sessionID, enabled: { type: "boolean" }, revision,
      enabledSinceMillis: { anyOf: [{ type: "integer", minimum: 0, maximum: Number.MAX_SAFE_INTEGER }, { type: "null" }] } }), errors },
    setGlobalWatch: { input: object({ sessionID, enabled: { type: "boolean" }, expectedRevision: revision }),
      output: object({ sessionID, enabled: { type: "boolean" }, revision,
        enabledSinceMillis: { anyOf: [{ type: "integer", minimum: 0, maximum: Number.MAX_SAFE_INTEGER }, { type: "null" }] } }), errors },
    getWatch: { input: object({ sessionID }), output, errors },
    setWatch: { input: object({ sessionID, enabled: { type: "boolean" }, expectedRevision: revision }), output, errors },
    setWatchMode: { input: object({ sessionID, mode, expectedRevision: revision }), output, errors },
  },
  events: {},
};
