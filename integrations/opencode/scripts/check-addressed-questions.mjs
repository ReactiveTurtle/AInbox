// GET-only exact-session diagnostics. No native DB/logs, model calls, replies, secrets or question bodies in output.
import assert from "node:assert/strict";
import {mkdir,writeFile} from "node:fs/promises";
import {isAbsolute,resolve,sep} from "node:path";
import {OpenCode} from "@opencode/client";
import {Service} from "@opencode/client/service";
import {normalizeQuestion} from "../src/question-normalizer.mjs";
if(!process.env.BOY_SCOUT_VERIFY_SESSION)throw new Error("Use invoke-verify.ps1");
const [sessionID,output,rawPid="84416"]=process.argv.slice(2);
const expectedPid=Number(rawPid);assert.ok(Number.isSafeInteger(expectedPid)&&expectedPid>0);
assert.match(sessionID,/^ses_[A-Za-z0-9_-]+$/);
assert.ok(resolve(output).startsWith(resolve("artifacts/addressed-question-diagnostic")+sep));
const result={status:"failed",sessionID,nativeWrites:0,modelCalls:0,botCalls:0};
const options=()=>({signal:AbortSignal.timeout(10000)});
try{
 const endpoint=await Service.discover({version:"2.2.7"});assert.ok(endpoint);
 const url=new URL(endpoint.url);assert.equal(url.protocol,"http:");assert.equal(url.hostname,"127.0.0.1");
 const make=directory=>OpenCode.make({baseUrl:endpoint.url,headers:{...Service.headers(endpoint),...(directory?{"x-opencode-directory":encodeURIComponent(directory)}:{})},fetch:(url,init)=>fetch(url,{...init,redirect:"error"})});
 const base=make(),info=await base.server.info(options());assert.equal(info.pid,expectedPid);assert.equal(info.version,"2.2.7");
 const session=await base.session.get({sessionID},options());assert.equal(session.id,sessionID);assert.ok(isAbsolute(session.location.directory));
 result.directory=session.location.directory;
 const client=make(session.location.directory);
 const plugins=await client.plugin.list(undefined,options());
 result.plugins=plugins.data.filter(plugin=>plugin.id==="ainbox").map(plugin=>({status:plugin.state.status,path:plugin.source.path??null}));
 const pending=await client.session.form.list({sessionID},options());result.pendingCount=pending.length;result.forms=[];
 for(const item of pending){
  assert.equal(item.sessionID,sessionID);
  const form=await client.session.form.get({sessionID,formID:item.id},options());assert.equal(form.sessionID,sessionID);
  const shape={formID:form.id,status:form.state.status,keys:Object.keys(form),fields:form.fields.map(field=>({type:field.type,keys:Object.keys(field),
   requiredPresent:Object.hasOwn(field,"required"),titlePresent:Object.hasOwn(field,"title"),customPresent:Object.hasOwn(field,"custom")}))};
  try{normalizeQuestion(form,"2.2.7");shape.mapping="supported";}catch(error){shape.mapping=error.code??error.name;}
  result.forms.push(shape);
 }
 const messages=await client.message.list({sessionID,limit:50,order:"desc"},options());
 result.scannedMessages=messages.data.length;
 result.recentQuestionTools=messages.data.flatMap(message=>(message.content??[]).filter(part=>part.type==="tool"&&part.name==="question")
  .map(part=>({messageID:message.id,toolID:part.id,status:part.state.status,time:part.time,metadataKeys:Object.keys(part.state.metadata??{}),
   questionCount:part.state.input?.questions?.length??null,formIDs:[...new Set(JSON.stringify(part.state.metadata??{}).match(/frm_[A-Za-z0-9_-]+/g)??[])]})));
 result.status="read-only-inspected";
}catch(error){result.failureKind=error.code??error.name;process.exitCode=1;}
await mkdir(output,{recursive:false});await writeFile(resolve(output,"receipt.json"),JSON.stringify(result,null,2));
console.log(JSON.stringify(result));
