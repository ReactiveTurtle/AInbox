// Reproduce a mixed-version transport with disposable local listeners only.
import assert from "node:assert/strict";
import {createServer} from "node:net";
import {pathToFileURL} from "node:url";
import {resolve} from "node:path";
if(!process.env.BOY_SCOUT_VERIFY_SESSION)throw new Error("Use invoke-verify.ps1");
const {acquireCompletionListener:old}=await import(pathToFileURL(resolve(process.argv[2],"src/provider-http.mjs")));
const {acquireCompletionListener:next}=await import("../integrations/opencode/src/provider-http.mjs");
const socket=createServer();await new Promise(ok=>socket.listen(0,"127.0.0.1",ok));
const port=socket.address().port;await new Promise(ok=>socket.close(ok));
const legacy=await old({port,scope:"a".repeat(64)});let modern;
try{
 await assert.rejects(async()=>{modern=await next({port,scope:"b".repeat(64)});},{code:"legacy_listener_in_use"});
 console.log(JSON.stringify({status:"legacy-explicitly-refused",cause:"r020 requires plugin-only quiescence before callback transport upgrade",workingOpenCodeTouched:false}));
}finally{await modern?.close();await legacy.close();}
