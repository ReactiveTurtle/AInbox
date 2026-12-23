// OpenCode provides this public plugin module at runtime. Not auto-installed by this package.
import { Plugin } from "@opencode/plugin";
import { startCompletionSource } from "./completion-source.mjs";
import { Watch } from "./watch-rpc.mjs";
import { initializationDiagnostic } from "./initialization-diagnostic.mjs";

export default Plugin.define({
  id: "ainbox",
  async setup(ctx) {
    let phase = "configuration";
    try {
      const source = await startCompletionSource(ctx, {
        initializationProgress: value => { phase = value; },
        registerWatch: handlers => ctx.rpc.register(Watch, Object.fromEntries(Object.entries(handlers).map(([name, handler]) =>
          [name, async (input, call) => {
            try { return await handler(input); }
            catch (error) {
              return call.error(error?.code === "watch_conflict" ? "conflict" : "unavailable",
                "AInbox watch state unavailable; refresh before changing it", { sessionID: input.sessionID });
            }
          }]))),
      });
      return () => source.close();
    } catch (error) {
      // No raw configuration, tokens, payloads or native error diagnostics in logs.
      // Do not report a successfully active source when initialization failed.
      // No raw message/cause is attached to the public native failed state.
      throw new Error(initializationDiagnostic(phase, error));
    }
  },
});
