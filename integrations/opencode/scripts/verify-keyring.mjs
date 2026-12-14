// Opt-in OS-store check: unique fixture only, no real token/config or OpenCode server.
import { spawn } from "node:child_process";
import { randomBytes, randomUUID } from "node:crypto";
import { fileURLToPath } from "node:url";
import { openSecretStore } from "../src/secret-store.mjs";

async function worker(phase) {
  let input = "";
  for await (const chunk of process.stdin) input += chunk;
  const { profile, secret } = JSON.parse(input);
  if (!profile.startsWith("verify_")) throw new Error("Invalid fixture reference");
  const store = await openSecretStore(profile, "publisher-token");
  if (phase === "write") {
    if (await store.read() !== null) throw new Error("Fixture entry unexpectedly exists");
    await store.write(secret);
  } else if (phase === "read") {
    if (await store.read() !== secret) throw new Error("Cross-process value differs");
  } else if (phase === "remove") {
    await store.remove();
    if (await store.read() !== null) throw new Error("Fixture removal failed");
  } else if (phase === "absent") {
    if (await store.read() !== null) throw new Error("Fixture is not absent");
  } else throw new Error("Unknown fixture phase");
  process.stdout.write("ok");
}

function run(phase, fixture) {
  return new Promise((resolve, reject) => {
    // Secret travels over stdin, never argv/env/stdout/stderr or files.
    const child = spawn(process.execPath, [fileURLToPath(import.meta.url), "--worker", phase], {
      stdio: ["pipe", "pipe", "pipe"], timeout: 15000,
    });
    let output = "";
    child.stdout.on("data", (data) => { output += data; });
    child.stderr.resume();
    child.stdin.on("error", () => {});
    child.on("error", () => reject(new Error(`Keyring fixture ${phase} could not start`)));
    child.on("close", (code) => code === 0 && output === "ok"
      ? resolve() : reject(new Error(`Keyring fixture ${phase} failed (native diagnostics redacted)`)));
    child.stdin.end(JSON.stringify(fixture));
  });
}

async function main() {
  const fixture = { profile: `verify_${randomUUID()}`, secret: randomBytes(32).toString("hex") };
  try {
    await run("write", fixture);
    await run("read", fixture);
  } finally {
    // Only the unique entry owned by this invocation, even after a failed write/read.
    await run("remove", fixture);
  }
  await run("absent", fixture);
  console.log("PASS: protected store write, cross-process read, removal, independent absence check");
}

try {
  if (process.argv[2] === "--worker") await worker(process.argv[3]);
  else await main();
} catch {
  console.error("FAIL: keyring verification; native diagnostics redacted. Check OS store availability.");
  process.exitCode = 1;
}
