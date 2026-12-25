// Public HTTP forms for 2.2.7, bound to this plugin's own process and location.
import { isAbsolute, normalize } from "node:path";
import { OpenCode, isFormAlreadySettledError, isFormInvalidAnswerError, isFormNotFoundError } from "@opencode/client";
import { Service } from "@opencode/client/service";
import { projectContextFor } from "./project-context.mjs";

export class NativeQuestionError extends Error {
  constructor(code) { super(`AInbox native questions: ${code}`); this.name = "NativeQuestionError"; this.code = code; }
}
const fail = code => { throw new NativeQuestionError(code); };
const identifier = (value, prefix) => typeof value === "string" && value.startsWith(prefix) &&
  value.length > prefix.length && value.length <= 200 && /^[A-Za-z0-9_-]+$/.test(value);

/** No ensure/stop, arbitrary endpoint option, credential persistence or native POST retries. */
export async function createNativeQuestionClient({ location, nativeVersion, signal }, {
  discover = () => Service.discover({ version: "2.2.7" }), hostPid = process.pid, fetchImpl = globalThis.fetch,
} = {}) {
  if (nativeVersion !== "2.2.7" || !isAbsolute(location?.directory ?? "") ||
      typeof location.project?.id !== "string" || !location.project.id || !Number.isSafeInteger(hostPid) || hostPid < 1) {
    fail("invalid_binding");
  }
  // 2.2.7's public HTTP Location contract does not establish workspace addressing.
  if (location.workspaceID !== undefined && location.workspaceID !== null) fail("unsupported_workspace");
  const directory = normalize(location.directory), projectID = location.project.id;
  const scoped = info => isAbsolute(info?.directory ?? "") && normalize(info.directory) === directory &&
    (info.workspaceID ?? null) === null;
  let endpoint;
  try { endpoint = await discover(); } catch { fail("native_host_unavailable"); }
  if (!endpoint) fail("native_host_unavailable");
  let origin;
  try {
    const url = new URL(endpoint.url);
    if (url.protocol !== "http:" || url.hostname !== "127.0.0.1" || !url.port || url.username || url.password ||
        url.pathname !== "/" || url.search || url.hash) fail("invalid_binding");
    origin = url.origin;
  } catch { fail("invalid_binding"); }
  const headers = new Headers(Service.headers(endpoint));
  headers.set("x-opencode-directory", encodeURIComponent(directory));
  const client = OpenCode.make({ baseUrl: origin, headers, fetch: (input, init) => {
    const url = new URL(input);
    if (url.origin !== origin) fail("invalid_binding");
    return fetchImpl(input, { ...init, redirect: "error" });
  } });
  const options = () => ({ signal: signal ? AbortSignal.any([signal, AbortSignal.timeout(5000)]) : AbortSignal.timeout(5000) });
  async function safe(action) {
    try { return await action(); }
    catch (error) {
      if (error instanceof NativeQuestionError) throw error;
      if (isFormAlreadySettledError(error)) fail("native_question_stale");
      if (isFormInvalidAnswerError(error)) fail("native_question_invalid_answer");
      // Not found or a connection error does not confirm that an owned question closed.
      if (isFormNotFoundError(error)) fail("native_question_unavailable");
      fail("native_question_unavailable");
    }
  }
  async function checkHost() {
    const info = await client.server.info(options());
    if (info?.pid !== hostPid || info.version !== nativeVersion) fail("native_host_mismatch");
    const current = await client.location.get(undefined, options());
    if (!scoped(current) || current.project?.id !== projectID) fail("native_location_mismatch");
    return current;
  }
  async function checkSession(sessionID) {
    if (!identifier(sessionID, "ses_")) fail("invalid_address");
    const session = await client.session.get({ sessionID }, options());
    if (session?.id !== sessionID || session.projectID !== projectID || !scoped(session.location)) fail("native_location_mismatch");
  }
  function address(input) {
    if (!identifier(input?.sessionID, "ses_") || !identifier(input.formID, "frm_")) fail("invalid_address");
    return { sessionID: input.sessionID, formID: input.formID };
  }
  function exact(form, input) {
    if (form?.id !== input.formID || form.sessionID !== input.sessionID) fail("native_question_address_mismatch");
    return form;
  }
  await safe(checkHost);
  return Object.freeze({
    getProjectContext: () => safe(async () => {
      const current = await checkHost();
      if (!isAbsolute(current.project.canonical ?? "")) fail("native_location_mismatch");
      const projects = await client.project.list(undefined, options());
      if (!Array.isArray(projects)) fail("native_question_unavailable");
      const exact = projects.filter(project => project?.id === projectID);
      if (exact.length !== 1 || exact[0].canonical !== current.project.canonical) fail("native_location_mismatch");
      return projectContextFor(exact[0]);
    }),
    listPending: () => safe(async () => {
      await checkHost();
      const result = await client.form.list({ location: { directory } }, options());
      if (!scoped(result?.location) || !Array.isArray(result.data)) fail("native_location_mismatch");
      for (const form of result.data) {
        address({ sessionID: form.sessionID, formID: form.id });
        await checkSession(form.sessionID);
      }
      return result.data;
    }),
    getForm: input => safe(async () => {
      const ref = address(input);
      await checkHost(); await checkSession(ref.sessionID);
      return exact(await client.session.form.get(ref, options()), ref);
    }),
    reply: input => safe(async () => {
      const ref = address(input);
      await checkHost(); await checkSession(ref.sessionID);
      const form = exact(await client.session.form.get(ref, options()), ref);
      if (["answered", "cancelled"].includes(form.state?.status)) fail("native_question_stale");
      if (form.state?.status !== "pending") fail("native_question_unavailable");
      await client.session.form.reply({ ...ref, answer: input.answer }, options());
    }),
  });
}
