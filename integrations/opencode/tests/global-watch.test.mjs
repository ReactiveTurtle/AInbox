import assert from "node:assert/strict";
import { test } from "node:test";
import { createGlobalWatch } from "../src/global-watch.mjs";
const key = "ainbox/v1/opencode-completion-default";
function memory() {
  const entries = new Map();
  return { entries, async get(key) { return structuredClone(entries.get(key)); },
    async set(key,value) { entries.set(key,structuredClone(value)); },
    async scan({prefix}) { return {entries:[...entries].filter(([key])=>key.startsWith(prefix)).map(([key,value])=>({key,value:structuredClone(value)}))}; } };
}
test("shared plugin default starts ON; two location instances use CAS and persist across reopen", async t => {
  t.mock.method(Date,"now",()=>100);
  const storage=memory(), a=createGlobalWatch({storage}),b=createGlobalWatch({storage});
  assert.deepEqual(await a.get(),{enabled:true,revision:0,enabledSinceMillis:0});
  const results=await Promise.allSettled([a.set({enabled:false,expectedRevision:0}),b.set({enabled:false,expectedRevision:0})]);
  assert.equal(results.filter(r=>r.status==="fulfilled").length,1);
  assert.equal(results.find(r=>r.status==="rejected").reason.code,"watch_conflict");
  assert.deepEqual(await b.get(),{enabled:false,revision:1,enabledSinceMillis:null});
  assert.deepEqual(await createGlobalWatch({storage}).set({enabled:true,expectedRevision:1}),{enabled:true,revision:2,enabledSinceMillis:100});
  assert.deepEqual(await a.set({enabled:true,expectedRevision:2}),await a.get());
});
test("migrates newest last-observed old default without changing journals or session overrides",async()=>{
  const storage=memory();
  const journal={version:3,completionPolicy:{enabled:false,revision:4,enabledSinceMillis:null},sessions:{ses_one:{watch:{mode:"on",revision:8}}},outbox:["preserved"]};
  const journalKey=`ainbox/v1/${"a".repeat(64)}/completion`;
  await storage.set(journalKey,journal);
  const watch=createGlobalWatch({storage});
  assert.deepEqual(await watch.get(),journal.completionPolicy);
  assert.deepEqual(await storage.get(journalKey),journal);
  // Migration is one-time: old journals can no longer change this plugin default.
  await storage.set(journalKey,{...journal,completionPolicy:{enabled:true,revision:5,enabledSinceMillis:100}});
  assert.equal((await watch.get()).enabled,false);
});
test("malformed persisted state and contradictory migration values never silently reset to ON",async()=>{
  const storage=memory();
  await storage.set(key,{version:100,enabled:false,revision:1,enabledSinceMillis:null});
  await assert.rejects(createGlobalWatch({storage}).get(),{code:"invalid_global_watch"});
  storage.entries.delete(key);
  for(const [letter,enabled]of [["a",true],["b",false]]) await storage.set(`ainbox/v1/${letter.repeat(64)}/completion`,{version:3,completionPolicy:{enabled,revision:3,enabledSinceMillis:enabled?100:null}});
  await assert.rejects(createGlobalWatch({storage}).get(),{code:"invalid_global_watch"});
  assert.equal(await storage.get(key),undefined);
});
test("unknown storage write outcome is not automatically repeated",async()=>{
  const storage=memory();const watch=createGlobalWatch({storage});await watch.get();
  let writes=0;const set=storage.set;
  storage.set=async(...args)=>{writes++;await set(...args);throw new Error("lost ACK");};
  await assert.rejects(watch.set({enabled:false,expectedRevision:0}));
  assert.equal(writes,1);assert.equal((await watch.get()).enabled,false);
});
