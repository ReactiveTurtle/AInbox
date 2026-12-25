// Read-only existing managed host; never ensure/start/reload, never print credentials.
import assert from "node:assert/strict";
import {normalize,isAbsolute} from "node:path";
import {OpenCode} from "@opencode/client";
import {Service} from "@opencode/client/service";
if(!process.env.BOY_SCOUT_VERIFY_SESSION)throw new Error("Use invoke-verify.ps1");
try{
 const [rawPid,expectedPackage,...directories]=process.argv.slice(2);
 const pid=Number(rawPid);assert.ok(Number.isInteger(pid)&&pid>0&&isAbsolute(expectedPackage)&&directories.length===2);
 const endpoint=await Service.discover({version:"2.2.7"});assert.ok(endpoint);
 const base=new URL(endpoint.url);assert.equal(base.protocol,"http:");assert.equal(base.hostname,"127.0.0.1");
 const client=OpenCode.make({baseUrl:endpoint.url,headers:Service.headers(endpoint),fetch:(url,init)=>fetch(url,{...init,redirect:"error"})});
 const info=await client.server.info({signal:AbortSignal.timeout(5000)});assert.equal(info.pid,pid);assert.equal(info.version,"2.2.7");
 const projects=[];let currentWatch;
 for(const directory of directories){
  assert.ok(isAbsolute(directory));const options={headers:{"x-opencode-directory":encodeURIComponent(directory)},signal:AbortSignal.timeout(5000)};
  const location=await client.location.get(undefined,options);assert.equal(normalize(location.directory).toLowerCase(),normalize(directory).toLowerCase());
  const list=await client.plugin.list(undefined,options);const plugins=list.data.filter(plugin=>plugin.id==="ainbox");
  assert.equal(plugins.length,1);assert.equal(plugins[0].state.status,"active");
  assert.equal(normalize(plugins[0].source.path).toLowerCase(),normalize(expectedPackage).toLowerCase());
  projects.push({directory:location.directory,package:plugins[0].source.path,state:"active"});
  if(directory===directories[0]&&/^ses_[A-Za-z0-9_-]+$/.test(process.env.OPENCODE_SESSION_ID??"")){
   const headers={...Service.headers(endpoint),...options.headers,"content-type":"application/json"};
   const response=await fetch(new URL("/api/rpc/ainbox.watch/getWatch",endpoint.url),{method:"POST",redirect:"error",headers,
    body:JSON.stringify({input:{sessionID:process.env.OPENCODE_SESSION_ID}}),signal:AbortSignal.timeout(10000)});
   assert.equal(response.status,200);currentWatch=(await response.json()).output;
   assert.equal(currentWatch.sessionID,process.env.OPENCODE_SESSION_ID);assert.ok(["on","off","inherit"].includes(currentWatch.mode));
  }
 }
 console.log(JSON.stringify({status:"passed",serverPid:info.pid,version:info.version,projects,currentWatch,
  nativeReloadCalls:0,modelCalls:0,watchSetCalls:0,allOldClientWindowsVerified:false}));
}catch{console.error("Addressed native plugin verification failed; private diagnostics redacted");process.exitCode=1;}
