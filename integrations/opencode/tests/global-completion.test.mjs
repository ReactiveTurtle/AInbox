import assert from "node:assert/strict";
import { test } from "node:test";
import { resolve } from "node:path";
import { createCompletionBridge } from "../src/completion-bridge.mjs";
import { sessionInfo } from "./fixtures/session-info.mjs";
const on = (revision=0,enabledSinceMillis=0) => ({enabled:true,revision,enabledSinceMillis});
const off = revision => ({enabled:false,revision,enabledSinceMillis:null});
function fixture(shared={policy:on()},project="one") {
  let state;
  const location={directory:resolve(`artifacts/global-${project}`),project:{id:`project_${project}`}};
  const f={shared,reads:[],sent:[],completed:101,child:false,beforeMessage:async()=>{},beforeSession:async()=>{}};
  f.create=()=>createCompletionBridge({connectionKey:project,location,stateKey:"completion",sessionIDs:[],
    storage:{async get(){return structuredClone(state);},async set(_,value){state=structuredClone(value);}},
    getCompletionPolicy:async()=>{if(shared.policy instanceof Error)throw shared.policy;return structuredClone(shared.policy);},
    getPolicy:async()=>({includeChildSessions:false,enabledSinceMillis:null}),
    getSession:async({sessionID})=>{await f.beforeSession();return sessionInfo(sessionID,location,`project_${project}`,f.child?{parentID:"ses_parent"}:{});},
    getMessage:async({messageID,...input})=>{f.reads.push(input);await f.beforeMessage();return {id:messageID,type:"assistant",finish:"stop",time:{created:1,completed:f.completed},content:[{type:"text",text:project}]};}});
  f.snapshot=()=>structuredClone(state);f.replace=value=>{state=structuredClone(value);};f.source=f.create();
  f.complete=async(seq=0,sessionID="ses_one")=>{
    for(const [delta,type,extra] of [[1,"session.execution.started",{}],[2,"session.step.ended",{assistantMessageID:`msg_${seq}`,finish:"stop"}],[3,"session.execution.succeeded",{}]])
      await f.source.observe({id:`evt_${seq+delta}`,type,durable:{aggregateID:sessionID,seq:seq+delta},data:{sessionID,...extra}});
  };
  f.drain=async()=>{await f.source.resolvePending();return f.source.flush(async event=>{f.sent.push(event);return {externalId:event.externalId,state:event.state,changed:true};});};
  return f;
}
test("one shared default controls two projects; explicit on/off override, new sessions inherit and reopen preserves choices",async t=>{
  t.mock.method(Date,"now",()=>100);
  const shared={policy:on()},a=fixture(shared,"a"),b=fixture(shared,"b");
  for(const f of [a,b])assert.equal((await f.source.getWatch({sessionID:"ses_one"})).mode,"inherit");
  await a.source.setWatchMode({sessionID:"ses_one",mode:"off",expectedRevision:0});
  await b.source.setWatchMode({sessionID:"ses_one",mode:"on",expectedRevision:0});
  shared.policy=off(1);
  await a.complete();await b.complete();await a.drain();await b.drain();
  assert.equal(a.sent.length,0);assert.equal(b.sent.length,1);assert.equal(b.sent[0].sourceRef.sessionId,"ses_one");
  for(const f of [a,b]){f.source=f.create();assert.equal((await f.source.getWatch({sessionID:"ses_new"})).mode,"inherit");}
  shared.policy=on(2,100);
  await a.complete(3,"ses_new");await b.complete(3,"ses_new");await a.drain();await b.drain();
  assert.equal(a.sent[0].sourceRef.sessionId,"ses_new");assert.equal(b.sent.at(-1).sourceRef.sessionId,"ses_new");
  assert.equal((await a.source.getWatch({sessionID:"ses_one"})).mode,"off");
  assert.equal((await b.source.getWatch({sessionID:"ses_one"})).mode,"on");
});
test("global OFF during native read suppresses inherited active, ON never replays history; explicit on still works",async t=>{
  t.mock.method(Date,"now",()=>100);const f=fixture();
  await f.complete();f.beforeMessage=async()=>{f.shared.policy=off(1);};await f.drain();
  assert.equal(f.sent.length,0);assert.equal(f.snapshot().reads[0].suppressed,true);
  f.shared.policy=on(2,100);f.beforeMessage=async()=>{};await f.drain();assert.equal(f.sent.length,0);
  f.completed=102;await f.complete(3);await f.drain();assert.equal(f.sent.filter(e=>e.state==="active").length,1);
});
test("unavailable policy is not OFF/source closure, explicit overrides and obsolete cleanup do not depend on it",async t=>{
  t.mock.method(Date,"now",()=>100);const f=fixture();await f.complete();
  f.shared.policy=new Error("PRIVATE_POLICY");await f.drain();assert.equal(f.sent.length,0);assert.notEqual(f.snapshot().reads[0].suppressed,true);
  f.shared.policy=on();await f.drain();assert.equal(f.sent.length,1);
  f.shared.policy=off(1);await f.source.getWatch({sessionID:"ses_one"});
  await f.complete(3);f.shared.policy=new Error("PRIVATE_POLICY");await f.drain();
  assert.deepEqual(f.sent.map(e=>e.state),["active","obsolete"]);
  await f.source.setWatchMode({sessionID:"ses_one",mode:"on",expectedRevision:0});await f.complete(6);await f.drain();
  assert.equal(f.sent.at(-1).state,"active");assert.doesNotMatch(JSON.stringify(f.snapshot()),/PRIVATE_POLICY/);
});
test("legacy v2 default selections migrate to inherit but explicit choices and namespace/current/outbox survive",async()=>{
  const f=fixture();await f.source.getWatch({sessionID:"ses_one"});let state=f.snapshot();
  const tracker=state.sessions.ses_one;state.version=2;delete state.completionPolicy;
  tracker.watch={enabled:true,revision:0,enabledSinceMillis:0};
  state.sessions.ses_on={...structuredClone(tracker),watch:{enabled:true,revision:3,enabledSinceMillis:10}};
  state.sessions.ses_off={...structuredClone(tracker),watch:{enabled:false,revision:2,enabledSinceMillis:null}};
  f.replace(state);f.source=f.create();
  assert.equal((await f.source.getWatch({sessionID:"ses_one"})).mode,"inherit");
  assert.equal((await f.source.getWatch({sessionID:"ses_on"})).mode,"on");
  assert.equal((await f.source.getWatch({sessionID:"ses_off"})).mode,"off");
  assert.equal(f.snapshot().eventNamespace,state.eventNamespace);assert.equal(f.snapshot().version,3);
});
test("child completion remains excluded under global ON and even an explicit session ON",async t=>{
  t.mock.method(Date,"now",()=>100);const f=fixture();f.child=true;
  await f.source.setWatchMode({sessionID:"ses_child",mode:"on",expectedRevision:0});await f.complete(0,"ses_child");await f.drain();
  assert.equal(f.reads.length,0);assert.equal(f.sent.length,0);
});
