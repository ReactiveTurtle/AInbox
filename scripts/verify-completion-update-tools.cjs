// Disposable maintenance-check fixture; never reads installed state or credentials.
const assert=require('node:assert/strict');
const {DatabaseSync}=require('node:sqlite');
const fs=require('node:fs');
const path=require('node:path');
const {spawnSync}=require('node:child_process');
if(!process.env.BOY_SCOUT_VERIFY_SESSION)throw new Error('Use invoke-verify.ps1');
const root=fs.mkdtempSync(path.join(process.env.LOCALAPPDATA,'Temp/opencode/ainbox-update-tools-'));
const app=path.join(root,'app'),saved=path.join(root,'backup');
fs.mkdirSync(path.join(app,'telegram/state'),{recursive:true});fs.mkdirSync(saved);
const tables=['owner_account','consumers','integrations','inbox_clients','inbox_client_grants','producer_action_connections','completion_policy','_sqlx_migrations'];
const coreFile=path.join(app,'ainbox.sqlite3');
const core=new DatabaseSync(coreFile);
for(const name of tables)core.exec(`CREATE TABLE "${name}"(id INTEGER PRIMARY KEY,value TEXT); INSERT INTO "${name}" VALUES(1,'synthetic');`);
core.close();fs.copyFileSync(coreFile,path.join(saved,'core.sqlite3'));
const setupFile=path.join(app,'telegram/state/telegram-setup.sqlite3');
const setup=new DatabaseSync(setupFile);setup.exec("CREATE TABLE setup(id INTEGER,value TEXT); INSERT INTO setup VALUES(1,'synthetic pairing');");setup.close();fs.copyFileSync(setupFile,path.join(saved,'telegram-setup.sqlite3'));
const journalFile=path.join(app,'telegram/state/telegram-consumer.sqlite3');
const journal=new DatabaseSync(journalFile);
journal.exec("PRAGMA user_version=5; CREATE TABLE adapter(binding TEXT,enabled INTEGER,cutoff INTEGER,replies_enabled INTEGER,replies_since INTEGER,reply_offset INTEGER); INSERT INTO adapter VALUES('synthetic',1,10,1,20,30);");
journal.close();fs.copyFileSync(journalFile,path.join(saved,'telegram-consumer.sqlite3'));
const run=()=>spawnSync(process.execPath,[path.join(__dirname,'telegram-upgrade-state.cjs'),'--verify-completion',app,saved],{encoding:'utf8'});
assert.equal(run().status,0);
const live=new DatabaseSync(journalFile);live.exec('UPDATE adapter SET reply_offset=99');live.close();assert.equal(run().status,0,'Live cursor movement must remain allowed');
for(const table of tables){
 const db=new DatabaseSync(coreFile);db.exec(`UPDATE "${table}" SET value='changed'`);db.close();
 assert.notEqual(run().status,0,`Must reject changed ${table}`);
 const restore=new DatabaseSync(coreFile);restore.exec(`UPDATE "${table}" SET value='synthetic'`);restore.close();
}
const changed=new DatabaseSync(journalFile);changed.exec('UPDATE adapter SET replies_enabled=0');changed.close();assert.notEqual(run().status,0);
console.log(JSON.stringify({status:'passed',root,criticalTablesChecked:tables.length,liveCursorAllowed:true,changedReplyFlagRejected:true,workingChanges:false}));
