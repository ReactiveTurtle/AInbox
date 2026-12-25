// Read-only existing host inventory. Never ensure/start/reload, enumerate old sessions, or print credentials.
import assert from "node:assert/strict";
import { normalize, isAbsolute } from "node:path";
import { OpenCode } from "@opencode/client";
import { Service } from "@opencode/client/service";
if (!process.env.BOY_SCOUT_VERIFY_SESSION) throw new Error("Use invoke-verify.ps1");
try {
  const [rawPid, expectedPackage, ...directories] = process.argv.slice(2);
  assert.ok(Number.isInteger(Number(rawPid)) && isAbsolute(expectedPackage));
  const endpoint = await Service.discover({ version: "2.2.7" });
  assert.ok(endpoint);
  const url = new URL(endpoint.url);
  assert.equal(url.protocol,"http:"); assert.equal(url.hostname,"127.0.0.1");
  const client = OpenCode.make({ baseUrl:endpoint.url, headers:Service.headers(endpoint), fetch:(url,init)=>fetch(url,{...init,redirect:"error"}) });
  const options = { signal:AbortSignal.timeout(10000) };
  const info = await client.server.info(options);
  assert.equal(info.pid,Number(rawPid)); assert.equal(info.version,"2.2.7");
  for(const directory of directories)assert.ok(isAbsolute(directory));
  const loaded = directories.length ? directories.map(directory=>({directory:normalize(directory)})) : await client.debug.location.list(options);
  const projects = await Promise.all(loaded.map(async ({directory})=>{
    assert.ok(isAbsolute(directory));
    const list = await client.plugin.list(undefined,{headers:{"x-opencode-directory":encodeURIComponent(directory)},signal:AbortSignal.timeout(10000)});
    const plugins=list.data.filter(p=>p.id==="ainbox");
    return {directory,plugins:plugins.map(p=>({state:p.state.status,path:p.source.path??null,
      expectedPackage:typeof p.source.path==="string"&&normalize(p.source.path).toLowerCase()===normalize(expectedPackage).toLowerCase()})),
      ...(directories.length?{nativePlugins:list.data.map(p=>({id:p.id??null,status:p.state.status,path:p.source.path??null}))}:{})};
  }));
  console.log(JSON.stringify({status:"preview-only",serverPid:info.pid,version:info.version,projects,
    allActiveSourcesMatch:projects.every(p=>p.plugins.length===1&&p.plugins.every(plugin=>plugin.state==="active"&&plugin.expectedPackage)),
    nativeReloadCalls:0,modelCalls:0,watchSetCalls:0,allOldClientWindowsVerified:false}));
} catch {
  console.error("Read-only completion preview failed; private diagnostics redacted");process.exitCode=1;
}
