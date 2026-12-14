// OpenCode provides this public plugin module at runtime. Not auto-installed by this package.
import { Plugin } from "@opencode/plugin";
import { startCompletionSource } from "./completion-source.mjs";

export default Plugin.define({
  id: "ainbox",
  async setup(ctx) {
    try {
      const source = await startCompletionSource(ctx);
      return () => source.close();
    } catch {
      // No raw configuration, tokens, payloads or native error diagnostics in logs.
      console.warn("AInbox source: initialization failed; existing OpenCode execution is unchanged");
    }
  },
});
