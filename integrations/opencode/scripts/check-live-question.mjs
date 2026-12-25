// Read-only diagnostics of one explicitly addressed session/test question. No native writes or secrets in output.
import assert from "node:assert/strict";
import { mkdir, writeFile } from "node:fs/promises";
import { normalize, resolve, sep } from "node:path";
import { OpenCode } from "@opencode/client";
import { Service } from "@opencode/client/service";
import { normalizeQuestion } from "../src/question-normalizer.mjs";
if(!process.env.BOY_SCOUT_VERIFY_SESSION)throw new Error("Use invoke-verify.ps1");
const [sessionID, directory, output] = process.argv.slice(2);
assert.match(sessionID,/^ses_[A-Za-z0-9_-]+$/);
assert.ok(resolve(output).startsWith(resolve(directory,"artifacts/live-question-diagnostic")+sep));
const result={status:"failed",sessionID,nativeWrites:0,modelCalls:0,botCalls:0,credentialsPrinted:false};
const watch=process.argv.includes("--watch-test");
const settledIndex=process.argv.indexOf("--settled-form");
const pidIndex=process.argv.indexOf("--expected-pid");
const expectedPid=pidIndex<0?84416:Number(process.argv[pidIndex+1]);
assert.ok(Number.isSafeInteger(expectedPid)&&expectedPid>0);
const markerIndex=process.argv.indexOf("--marker");
const labelIndex=process.argv.indexOf("--answer-label");
const marker=markerIndex<0?"AInbox R044 diagnostic":process.argv[markerIndex+1];
const answerLabel=labelIndex<0?"Получено в Telegram":process.argv[labelIndex+1];
assert.ok(typeof marker==="string"&&marker.length>0&&typeof answerLabel==="string"&&answerLabel.length>0);
function inspectForm(form){
 const shape={formID:form.id,state:form.state?.status,keys:Object.keys(form),titleLength:[...form.title].length,
  metadataKeys:Object.keys(form.metadata??{}),fields:form.fields.map(field=>({type:field.type,keys:Object.keys(field),
   requiredPresent:Object.hasOwn(field,"required"),required:field.required,titlePresent:Object.hasOwn(field,"title"),
   titleLength:typeof field.title==="string"?[...field.title].length:null,customPresent:Object.hasOwn(field,"custom"),custom:field.custom,
   options:Array.isArray(field.options)?field.options.map(option=>({keys:Object.keys(option)})):null}))};
 try{normalizeQuestion({...form,state:{status:"pending"}},"2.2.7");shape.mapping="supported";}catch(error){shape.mapping=error.code??"unknown";}
 return shape;
}
try{
 const endpoint=await Service.discover({version:"2.2.7"});assert.ok(endpoint);
 const url=new URL(endpoint.url);assert.equal(url.hostname,"127.0.0.1");assert.equal(url.protocol,"http:");
 const client=OpenCode.make({baseUrl:endpoint.url,headers:{...Service.headers(endpoint),"x-opencode-directory":encodeURIComponent(directory)},fetch:(url,init)=>fetch(url,{...init,redirect:"error"})});
 const options={signal:AbortSignal.timeout(10000)};
 const info=await client.server.info(options);assert.equal(info.pid,expectedPid);assert.equal(info.version,"2.2.7");
 const session=await client.session.get({sessionID},options);
 assert.equal(session.id,sessionID);assert.equal(normalize(session.location.directory).toLowerCase(),normalize(directory).toLowerCase());
 const plugins=await client.plugin.list(undefined,options);
 result.plugin=plugins.data.filter(p=>p.id==="ainbox").map(p=>({status:p.state.status,path:p.source.path??null}));
 if(settledIndex>=0){
  const formID=process.argv[settledIndex+1];assert.match(formID,/^frm_[A-Za-z0-9_-]+$/);
  const form=await client.session.form.get({sessionID,formID},{signal:AbortSignal.timeout(10000)});
  assert.equal(form.sessionID,sessionID);assert.equal(form.state.status,"answered");
  assert.ok(JSON.stringify(form.fields).includes(marker));
  assert.equal(form.fields.length,1);
   const field=form.fields[0],option=field.options.find(option=>option.label===answerLabel);
  assert.ok(option);assert.equal(form.state.answer[field.key],option.value);
  result.forms=[inspectForm(form)];result.expectedAnswerConfirmed=true;result.status="exact-test-answer-confirmed";
 }else if(watch){
  const end=Date.now()+120000;result.forms=[];result.pendingReads=0;
  console.log(JSON.stringify({status:"watching-exact-test",sessionID,marker,nativeWrites:0}));
  while(Date.now()<end){
   const pending=await client.session.form.list({sessionID},{signal:AbortSignal.timeout(10000)});result.pendingReads++;
   const test=pending.find(form=>JSON.stringify(form).includes(marker));
   if(test){
    const form=await client.session.form.get({sessionID,formID:test.id},{signal:AbortSignal.timeout(10000)});
    assert.equal(form.sessionID,sessionID);result.forms.push(inspectForm(form));break;
   }
   await new Promise(resolve=>setTimeout(resolve,500));
  }
  result.status=result.forms.length?"pending-test-inspected":"test-not-observed";
  if(!result.forms.length)process.exitCode=1;
 }else{
 const tools=[];let cursor;const seen=new Set();
 result.scannedRecentMessages=0;result.pages=0;
 for(let page=0;page<20;page++){
  const messages=await client.message.list({sessionID,limit:50,order:"desc",...(cursor?{cursor}:{})},{signal:AbortSignal.timeout(10000)});
  result.scannedRecentMessages+=messages.data.length;result.pages++;
  tools.push(...messages.data.flatMap(message=>(message.content??[]).filter(part=>part.type==="tool"&&
    Array.isArray(part.state?.input?.questions)&&part.state.input.questions.some(q=>typeof q.question==="string"&&q.question.includes("Тест AInbox → Telegram")))
    .map(part=>({messageID:message.id,part}))));
  cursor=messages.cursor.next;
  if(tools.length||!cursor)break;
  assert.ok(!seen.has(cursor));seen.add(cursor);
 }
 result.testFound=tools.length>0;
 result.testTools=tools.map(({messageID,part})=>({messageID,toolID:part.id,name:part.name,status:part.state.status,
   metadataKeys:Object.keys(part.state.metadata??{}),nativeKeys:Object.keys(part.native??{}),
   formIDs:[...new Set((JSON.stringify(part.state.metadata??{}).match(/frm_[A-Za-z0-9_-]+/g)??[]))]}));
 const pending=await client.session.form.list({sessionID},options);
 result.pendingCount=pending.length;
 const ids=new Set(result.testTools.flatMap(tool=>tool.formIDs));
 for(const form of pending)if(form.title.includes("Проверка Telegram"))ids.add(form.id);
 result.forms=[];
 for(const formID of ids){
  const form=await client.session.form.get({sessionID,formID},options);
  result.forms.push(inspectForm(form));
 }
 result.status="read-only-inspected";
 }
}catch(error){result.failureKind=error.code??error.name;process.exitCode=1;}
await mkdir(output,{recursive:false});await writeFile(resolve(output,"receipt.json"),JSON.stringify(result,null,2));
console.log(JSON.stringify(result));
