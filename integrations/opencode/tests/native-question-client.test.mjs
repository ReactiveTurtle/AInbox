import test from "node:test";
import assert from "node:assert/strict";
import { createServer } from "node:http";
import { createNativeQuestionClient } from "../src/native-question-client.mjs";

const directory = process.cwd();
const location = { directory, project: { id: "project_fixture" } };
const ref = { sessionID: "ses_one", formID: "frm_one" };
const detail = { id: ref.formID, sessionID: ref.sessionID, title: "Question", fields: [], state: { status: "pending" } };
const json = (body, status = 200) => Response.json(body, { status });
function fixture(override = () => undefined) {
  const calls = [];
  let discovers = 0;
  const bind = () => createNativeQuestionClient({ location, nativeVersion: "2.2.7" }, {
    hostPid: 123,
    discover: async () => { discovers++; return { url: "http://127.0.0.1:12345", auth: { type: "basic", username: "opencode", password: "fixture-only" } }; },
    fetchImpl: async (url, init) => {
      const path = new URL(url).pathname;
      calls.push({ path, init });
      assert.equal(init.redirect, "error");
      assert.equal(init.headers.get("x-opencode-directory"), encodeURIComponent(directory));
      assert.equal(init.headers.get("authorization"), `Basic ${Buffer.from("opencode:fixture-only").toString("base64")}`);
      const custom = await override(path, init, calls);
      if (custom !== undefined) return custom;
      if (path === "/api/info") return json({ pid: 123, version: "2.2.7" });
      if (path === "/api/location") return json(location);
      if (path === "/api/session/ses_one") return json({ data: { id: "ses_one", projectID: location.project.id, location: { directory } } });
      if (path === "/api/form") return json({ location: { directory }, data: [detail] });
      if (path === "/api/session/ses_one/form/frm_one") return json({ data: detail });
      if (path.endsWith("/reply")) return new Response(null, { status: 204 });
      throw new Error("Unexpected request");
    },
  });
  return { bind, calls, discovers: () => discovers };
}
test("official client binds once, scopes list/detail/reply and sends exact answer once", async () => {
  const f = fixture(), client = await f.bind();
  assert.deepEqual(await client.listPending(), [detail]);
  assert.deepEqual(await client.getForm(ref), detail);
  const answer = { target: "stable-value", note: "обычный текст", checks: ["smoke", "full"] };
  await client.reply({ ...ref, answer });
  const posts = f.calls.filter(call => call.init.method === "POST");
  assert.equal(posts.length, 1);
  assert.deepEqual(JSON.parse(posts[0].init.body), { answer });
  assert.equal(f.discovers(), 1);
});

test("project display is read from the exact bound project, never the first project or an icon URL", async () => {
  const canonical=directory;
  const f=fixture(path=>path==="/api/location"?json({...location,project:{...location.project,canonical}}):path==="/api/project"?json([
    {id:"foreign",canonical,name:"WRONG PROJECT",icon:{override:"❌"}},
    {id:location.project.id,canonical,name:"Selected project",icon:{url:"https://invalid.example/private.png"}},
  ]):undefined);
  const client=await f.bind();assert.deepEqual(await client.getProjectContext(),{title:"Selected project",iconText:"📁"});
  assert.ok(f.calls.every(call=>call.init.method!=="POST"));
  assert.equal(f.calls.filter(call=>call.path==="/api/project").length,1);
});
for(const mismatch of ["foreign","duplicate","canonical"]){
  test(`project metadata ${mismatch} cannot substitute another project's display`,async()=>{
    const project={id:location.project.id,canonical:directory,name:"Selected"};
    const f=fixture(path=>path==="/api/location"?json({...location,project:{...location.project,canonical:directory}}):path==="/api/project"?json(
      mismatch==="foreign"?[{...project,id:"foreign"}]:mismatch==="duplicate"?[project,project]:[{...project,canonical:directory+"-other"}]
    ):undefined);
    const client=await f.bind();await assert.rejects(client.getProjectContext(),{code:"native_location_mismatch"});
  });
}
for (const [label, info] of [["foreign process", { pid: 456, version: "2.2.7" }], ["foreign version", { pid: 123, version: "2.2.8" }]]) {
  test(`${label} refuses binding before any forms/session access`, async () => {
    const f = fixture(path => path === "/api/info" ? json(info) : undefined);
    await assert.rejects(f.bind(), { code: "native_host_mismatch" });
    assert.deepEqual(f.calls.map(call => call.path), ["/api/info"]);
  });
}
test("missing discovery never starts a service or constructs a fallback endpoint", async () => {
  await assert.rejects(createNativeQuestionClient({ location, nativeVersion: "2.2.7" }, {
    discover: async () => undefined, fetchImpl: () => assert.fail("No request allowed"),
  }), { code: "native_host_unavailable" });
});
for (const url of ["http://example.com:123/", "https://127.0.0.1:123/", "http://user:pass@127.0.0.1:123/", "http://127.0.0.1:123/other", "http://127.0.0.1:123/?q=1"]) {
  test(`invalid discovered endpoint is refused: ${url.replace("user:pass@", "REDACTED@")}`, async () => {
    await assert.rejects(createNativeQuestionClient({ location, nativeVersion: "2.2.7" }, {
      discover: async () => ({ url }), fetchImpl: () => assert.fail("No request allowed"),
    }), { code: "invalid_binding" });
  });
}
test("foreign location refuses binding without sessions/forms", async () => {
  const f = fixture(path => path === "/api/location" ? json({ ...location, project: { id: "foreign" } }) : undefined);
  await assert.rejects(f.bind(), { code: "native_location_mismatch" });
  assert.equal(f.calls.length, 2);
});
test("replaced host after binding is rechecked before a reply; no rediscovery", async () => {
  let replaced = false;
  const f = fixture(path => path === "/api/info" && replaced ? json({ pid: 456, version: "2.2.7" }) : undefined);
  const client = await f.bind(); replaced = true;
  await assert.rejects(client.reply({ ...ref, answer: {} }), { code: "native_host_mismatch" });
  assert.equal(f.calls.filter(call => call.init.method === "POST").length, 0);
  assert.equal(f.discovers(), 1);
});
test("foreign session is rejected before detail or native reply", async () => {
  const f = fixture(path => path === "/api/session/ses_one" ? json({ data: { id: "ses_one", projectID: "foreign", location } }) : undefined);
  const client = await f.bind();
  await assert.rejects(client.reply({ ...ref, answer: {} }), { code: "native_location_mismatch" });
  assert.equal(f.calls.some(call => call.path.includes("/form/")), false);
});
test("foreign form ID/session ID cannot redirect an action", async () => {
  const f = fixture(path => path.endsWith("/frm_one") ? json({ data: { ...detail, sessionID: "ses_other" } }) : undefined);
  const client = await f.bind();
  await assert.rejects(client.reply({ ...ref, answer: {} }), { code: "native_question_address_mismatch" });
  assert.equal(f.calls.some(call => call.init.method === "POST"), false);
});
test("a terminal native form is stale before any POST", async () => {
  const f = fixture(path => path.endsWith("/frm_one") ? json({ data: { ...detail, state: { status: "answered", answer: {} } } }) : undefined);
  const client = await f.bind();
  await assert.rejects(client.reply({ ...ref, answer: {} }), { code: "native_question_stale" });
  assert.equal(f.calls.some(call => call.init.method === "POST"), false);
});
test("unknown native state is unavailable, not proof that the question closed", async () => {
  const f = fixture(path => path.endsWith("/frm_one") ? json({ data: { ...detail, state: { status: "unexpected" } } }) : undefined);
  const client = await f.bind();
  await assert.rejects(client.reply({ ...ref, answer: {} }), { code: "native_question_unavailable" });
  assert.equal(f.calls.some(call => call.init.method === "POST"), false);
});
for (const [tag, code] of [["FormAlreadySettledError", "native_question_stale"], ["FormInvalidAnswerError", "native_question_invalid_answer"]]) {
  test(`official declared ${tag} is redacted and classified without retry`, async () => {
    const f = fixture(path => path.endsWith("/reply") ? json({ _tag: tag, message: "PRIVATE_FIXTURE_DIAGNOSTIC" }, 400) : undefined);
    const client = await f.bind();
    await assert.rejects(client.reply({ ...ref, answer: {} }), { code });
    assert.equal(f.calls.filter(call => call.init.method === "POST").length, 1);
  });
}
test("uncertain POST is not retried and raw diagnostics/credentials never escape", async () => {
  const f = fixture(path => { if (path.endsWith("/reply")) throw new Error("SECRET_FIXTURE_DO_NOT_EXPOSE"); });
  const client = await f.bind();
  await assert.rejects(client.reply({ ...ref, answer: {} }), error => {
    assert.equal(error.code, "native_question_unavailable");
    assert.equal(error.cause, undefined);
    assert.ok(!String(error.stack).includes("SECRET_FIXTURE"));
    return true;
  });
  assert.equal(f.calls.filter(call => call.init.method === "POST").length, 1);
});
test("workspace binding unsupported by the established HTTP contract is explicit", async () => {
  await assert.rejects(createNativeQuestionClient({ location: { ...location, workspaceID: "workspace_other" }, nativeVersion: "2.2.7" }), { code: "unsupported_workspace" });
});
test("invalid IDs are refused before addressed network I/O", async () => {
  const f = fixture(), client = await f.bind();
  await assert.rejects(client.getForm({ sessionID: "ses_one", formID: "frm_one/../other" }), { code: "invalid_address" });
  assert.equal(f.calls.length, 2);
});
test("actual HTTP redirect cannot forward forms/auth to another endpoint", async () => {
  let targetCalls = 0;
  const target = createServer((_req, res) => { targetCalls++; res.end("should not be called"); });
  const origin = createServer((_req, res) => { res.writeHead(307, { location: `http://127.0.0.1:${target.address().port}/stolen` }); res.end(); });
  try {
    await new Promise(ok => target.listen(0, "127.0.0.1", ok));
    await new Promise(ok => origin.listen(0, "127.0.0.1", ok));
    await assert.rejects(createNativeQuestionClient({ location, nativeVersion: "2.2.7" }, {
      discover: async () => ({ url: `http://127.0.0.1:${origin.address().port}`, auth: { type: "basic", username: "opencode", password: "fixture" } }),
    }), { code: "native_question_unavailable" });
    assert.equal(targetCalls, 0);
  } finally {
    await Promise.all([origin, target].map(server => new Promise(ok => { server.close(ok); server.closeAllConnections(); })));
  }
});
