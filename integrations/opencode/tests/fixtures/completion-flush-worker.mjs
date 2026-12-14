import { fileStorage } from "./completion-storage.mjs";
import { createCompletionBridge } from "../../src/completion-bridge.mjs";
import { createEventPublisher } from "../../src/event-publisher.mjs";

try {
  if (!process.env.BOY_SCOUT_VERIFY_SESSION) throw new Error("Verification guard is required");
  let input = "";
  for await (const chunk of process.stdin) input += chunk;
  const { path, options, coreBaseUrl, token } = JSON.parse(input);
  const bridge = createCompletionBridge({ ...options, storage: fileStorage(path),
    getMessage: async () => { throw new Error("Unexpected native read"); } });
  const result = await bridge.flush(createEventPublisher({ coreBaseUrl, token }));
  const status = await bridge.status();
  if (result.blocked || status.pendingEvents !== 0) throw new Error("Queue was not acknowledged");
  process.stdout.write("ok");
} catch {
  console.error("Completion fixture worker failed; private diagnostics redacted");
  process.exitCode = 1;
}
