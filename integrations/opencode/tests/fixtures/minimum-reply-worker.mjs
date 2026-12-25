// Test-only native boundary: real plugin runtime/core callback, no OpenCode/model or OS secrets.
import { createInterface } from "node:readline";
import { writeFile } from "node:fs/promises";
import { resolve, isAbsolute } from "node:path";
import { startCompletionSource } from "../../src/completion-source.mjs";
import { sessionInfo } from "./session-info.mjs";
if (!process.env.BOY_SCOUT_VERIFY_SESSION) throw new Error("Use invoke-verify.ps1");
const [coreBaseUrl, rawPort, output, mode] = process.argv.slice(2);
const questionsMode=mode?.startsWith("--questions")??false;
if (!isAbsolute(output)) throw new Error("Own fixture output required");
const location = { directory: resolve("artifacts/minimum-native-source"), project: { id: "fixture_project" } };
const projectTitle="Project A <b>literal</b>";
const records = new Map(), secrets = new Map(), pending = [], calls = [];
const forms=new Map(questionsMode?["ses_one","ses_two"].map((sessionID,index)=>[`${sessionID}:frm_${index+1}`,{
  id:`frm_${index+1}`,sessionID,title:`Question ${sessionID}`,state:{status:"pending"},fields:[
    {key:"target",type:"string",title:"Куда?",required:true,custom:true,options:[{value:"stable-test",label:"Тест"},{value:"stable-prod",label:"Рабочее"}]},
    {key:"note",type:"string",title:"Комментарий",required:false},
    {key:"checks",type:"multiselect",title:"Проверки",required:true,custom:true,options:[{value:"smoke",label:"Короткая"},{value:"full",label:"Полная"}]}
  ]} ]):[]);
let waiting, closed = false, previous;
const stream = {
  push(event) { return new Promise(processed => { const entry = { event, processed }; if (waiting) { const take = waiting; waiting = undefined; take(entry); } else pending.push(entry); }); },
  close() { closed = true; previous?.(); waiting?.(null); for (const entry of pending.splice(0)) entry.processed(); },
  [Symbol.asyncIterator]() { return this; },
  async next() { previous?.(); previous = undefined; if (closed) return { done: true };
    const entry = pending.shift() ?? await new Promise(resolve => { waiting = resolve; });
    if (!entry) return { done: true }; previous = entry.processed; return { value: entry.event, done: false }; },
};
const source = await startCompletionSource({ app: { version: "2.2.7" }, location,
  options: { enabled: true, profileId: "minimum-reply", coreBaseUrl, providerPort: Number(rawPort), sessions: ["ses_one", "ses_two"] },
  storage: { async get(key) { return structuredClone(records.get(key)); }, async set(key, value) { records.set(key, structuredClone(value)); },
    async scan({prefix}) { return {entries:[...records].filter(([key])=>key.startsWith(prefix)).map(([key,value])=>({key,value:structuredClone(value)}))}; } },
  session: { get: async ({ sessionID }) => sessionInfo(sessionID, location, "fixture_project",questionsMode&&sessionID==="ses_two"?{parentID:"ses_one"}:{}),
    context: async ({ sessionID }) => [{ id: `msg_${sessionID}`, type: "assistant", finish: "stop", time: { created: 1, completed: 2 }, content: [{ type: "text", text: `Exact final ${sessionID}` }] }],
    prompt: async input => { if(questionsMode)throw new Error("Question must not prompt");calls.push(input); await writeFile(output, JSON.stringify(calls));
      if (mode === "--lose-native-result") throw new Error("fixture outcome unknown");
      return { id: input.id, sessionID: input.sessionID, type: "user", delivery: input.delivery, payload: { text: input.text, metadata: input.metadata } }; } },
  event: { subscribe({ signal }) { signal.addEventListener("abort", () => stream.close(), { once: true }); return stream; } },
}, { openQuestions: async () => ({ listPending: async () => [...forms.values()].filter(form=>form.state.status==="pending"),
    ...(mode==="--questions-project"?{getProjectContext:async()=>({title:projectTitle,iconText:"🧰"})}:{}),
    getForm: async ({sessionID,formID})=>{const form=forms.get(`${sessionID}:${formID}`);if(!form)throw new Error("Missing fixture form");return structuredClone(form);},
    reply:async input=>{const form=forms.get(`${input.sessionID}:${input.formID}`);if(!form||form.state.status!=="pending")throw new Error("Not pending");
      calls.push(input);form.state={status:"answered",answer:structuredClone(input.answer)};await writeFile(output,JSON.stringify(calls));
      if(mode==="--questions-lose-result")throw new Error("Fixture outcome unknown");
      void stream.push({id:`evt_${form.id}_replied`,created:Date.now(),type:"form.replied",data:{id:form.id,sessionID:form.sessionID}});
    } }),
  openSecrets: async (scope, purpose) => ({ read: async () => secrets.get(`${scope}/${purpose}`) ?? null,
  write: async value => { secrets.set(`${scope}/${purpose}`, value); } }), report: code => { process.stderr.write(`fixture source: ${code}\n`); } });
try {
  // Emit the test completion only after enrollment/first authenticated policy read.
  // A just-starting source cannot assume global ON before its core identity exists.
  await source.idle();
  const watch = await source.getWatch({sessionID:"ses_one"});
  if (watch.mode !== "inherit" || watch.enabled !== true) throw new Error("Fixture completion policy not ready");
  await writeFile(output, "[]");
  for (const sessionID of questionsMode?[]:["ses_one", "ses_two"]) {
    for (const [seq, type, extra] of [[1, "session.execution.started", {}], [2, "session.step.ended", { assistantMessageID: `msg_${sessionID}`, finish: "stop" }], [3, "session.execution.succeeded", {}]]) {
      await stream.push({ id: `evt_${sessionID}_${seq}`, type, durable: { aggregateID: sessionID, seq }, location: { directory: location.directory }, data: { sessionID, ...extra } });
    }
  }
  await source.idle();
  if ([...records.values()].some(value => value?.status === "registering")) throw new Error("Fixture enrollment failed");
  process.stdout.write("AINBOX_MINIMUM_READY\n");
  for await (const line of createInterface({ input: process.stdin })) {
    if (line === "quit") break;
    if (questionsMode&&line==="cancel:ses_one"){
      const form=forms.get("ses_one:frm_1");form.state={status:"cancelled"};
      await stream.push({id:"evt_fixture_cancelled",created:Date.now(),type:"form.cancelled",data:{id:form.id,sessionID:form.sessionID}});
      await source.idle();
    }
  }
} finally { await source.close(); }
