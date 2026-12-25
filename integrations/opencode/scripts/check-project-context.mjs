// Read-only source metadata for one exact location; no ensure/reload, native POST or icon download.
import assert from "node:assert/strict";
import { isAbsolute, normalize, basename } from "node:path";
import { OpenCode } from "@opencode/client";
import { Service } from "@opencode/client/service";
if (!process.env.BOY_SCOUT_VERIFY_SESSION) throw new Error("Use invoke-verify.ps1");
try {
  const [directory] = process.argv.slice(2);
  assert.ok(isAbsolute(directory));
  const endpoint = await Service.discover({ version: "2.2.7" });
  assert.ok(endpoint);
  const origin = new URL(endpoint.url);
  assert.equal(origin.protocol, "http:"); assert.equal(origin.hostname, "127.0.0.1");
  const client = OpenCode.make({ baseUrl: endpoint.url, headers: Service.headers(endpoint),
    fetch: (url, init) => { assert.equal(new URL(url).origin, origin.origin); return fetch(url, { ...init, redirect: "error" }); } });
  const options = { headers: { "x-opencode-directory": encodeURIComponent(directory) }, signal: AbortSignal.timeout(5000) };
  const info = await client.server.info(options);
  assert.equal(info.version, "2.2.7");
  const location = await client.location.get(undefined, options);
  assert.equal(normalize(location.directory).toLowerCase(), normalize(directory).toLowerCase());
  const projects = await client.project.list(undefined, options);
  assert.ok(Array.isArray(projects));
  const matching = projects.filter(project => project.id === location.project.id);
  assert.equal(matching.length, 1);
  const project = matching[0];
  assert.equal(project.canonical, location.project.canonical);
  const kind = value => typeof value !== "string" ? "absent" : value.startsWith("data:") ? "data-uri"
    : /^https?:/i.test(value) ? "remote-url" : value.startsWith("file:") || isAbsolute(value) ? "file-reference" : "text";
  console.log(JSON.stringify({ status: "read-only-verified", version: info.version, hostPid: info.pid,
    exactProjectIdMatch: true, locationHasName: Object.hasOwn(location.project, "name"), locationHasIcon: Object.hasOwn(location.project, "icon"),
    projectName: project.name ?? null, canonicalFolder: basename(project.canonical),
    icon: { urlKind: kind(project.icon?.url), overrideKind: kind(project.icon?.override),
      ...(kind(project.icon?.override) === "text" && [...project.icon.override].length <= 16 ? { text: project.icon.override } : {}), hasColor: typeof project.icon?.color === "string" },
    modelCalls: 0, reloadCalls: 0, nativeWrites: 0, iconDownloads: 0 }));
} catch { console.error("Project metadata read not confirmed; private transport diagnostics redacted"); process.exitCode = 1; }
