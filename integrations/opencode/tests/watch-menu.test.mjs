import assert from "node:assert/strict";
import { test } from "node:test";
import { createWatchController } from "../src/watch-controller.mjs";
import { openWatchMenu } from "../src/watch-menu.mjs";
const scope=id=>({sessionID:id,location:{directory:"C:\\fixture"}});
function fixture(global=false){
  let revision=0,mode="inherit",enabled=true;const calls=[];
  const controller=createWatchController({global,call:async(method,input)=>{
    calls.push({method,input});
    if(method.startsWith("set")){revision++;mode=input.mode??mode;enabled=input.enabled??mode!=="off";}
    return {sessionID:input.sessionID,revision,enabled,enabledSinceMillis:enabled?100:null,...(global?{}:{mode,globalEnabled:true})};
  }});
  return {controller,calls};
}
test("session popup has exactly three modes/current and explicit selection, not cyclic toggle",async()=>{
  const f=fixture();await f.controller.select(scope("ses_one"));
   await openWatchMenu({...f,active:()=>true,select:async options=>{assert.equal(options.title,"Итоги выполнения — эта сессия");assert.equal(options.current,"inherit");assert.deepEqual(options.options.map(o=>o.value),["inherit","on","off"]);return "off";}});
  assert.equal(f.controller.snapshot().value.mode,"off");assert.equal(f.calls.at(-1).input.mode,"off");
});
test("global popup contains only ON/OFF, never writes session mode",async()=>{
  const f=fixture(true);await f.controller.select(scope("ses_one"));
   await openWatchMenu({...f,global:true,active:()=>true,select:async options=>{assert.equal(options.title,"Итоги выполнения — все проекты");assert.equal(options.current,"on");assert.deepEqual(options.options.map(o=>o.value),["on","off"]);return "off";}});
  assert.equal(f.controller.snapshot().value.enabled,false);assert.equal(f.calls.at(-1).method,"setGlobalWatch");
  assert.equal(f.calls.filter(c=>c.method==="setWatchMode").length,0);
});
test("Escape/current choice and navigation while popup is open do not mutate",async()=>{
  for(const action of ["cancel","same","navigate","inactive"]){
    const f=fixture();await f.controller.select(scope("ses_one"));let active=true;
    await openWatchMenu({...f,active:()=>active,select:async()=>{
      if(action==="navigate")await f.controller.select(scope("ses_two"));
      if(action==="inactive")active=false;
      return action==="cancel"?undefined:action==="same"?"inherit":"off";
    }});
    assert.equal(f.calls.filter(c=>c.method.startsWith("set")).length,0);
  }
});
