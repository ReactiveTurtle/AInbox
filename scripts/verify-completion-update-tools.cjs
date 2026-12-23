// Disposable maintenance-helper checks; no installed files or real credentials.
const {DatabaseSync,backup}=require('node:sqlite');
const fs=require('node:fs');const path=require('node:path');const assert=require('node:assert/strict');
const {createHash,randomUUID}=require('node:crypto');const {spawnSync}=require('node:child_process');
if(!process.env.BOY_SCOUT_VERIFY_SESSION)throw new Error('Use invoke-verify.ps1');
(async()=>{
 const root=path.resolve(__dirname,'..'),out=path.join(root,'artifacts/completion-update-tools',randomUUID());
 const app=path.join(out,'app'),saved=path.join(out,'backup'),state=path.join(app,'telegram/state');
 fs.mkdirSync(state,{recursive:true});fs.mkdirSync(saved);
 const coreFile=path.join(app,'ainbox.sqlite3'),core=new DatabaseSync(coreFile);
 core.exec('PRAGMA application_id=1095323202;CREATE TABLE _sqlx_migrations(version INTEGER,description TEXT,success INTEGER,checksum BLOB,execution_time INTEGER,installed_on TEXT);');
 for(const name of fs.readdirSync(path.join(root,'migrations/sqlite')).filter(file=>/^\d+_.*\.sql$/.test(file)).sort()){
  const sql=fs.readFileSync(path.join(root,'migrations/sqlite',name));core.exec(sql.toString());
  core.prepare('INSERT INTO _sqlx_migrations VALUES(?,?,1,?,0,?)').run(Number(name.split('_')[0]),name,createHash('sha384').update(sql).digest(),'fixture');
 }
 core.exec("INSERT INTO consumers(id,name,inbox,key_hash,can_read,can_publish) VALUES(1,'Fixture source','fixture',zeroblob(32),1,1)");
 await backup(core,path.join(saved,'core.sqlite3'));core.close();
 const setup=new DatabaseSync(path.join(state,'telegram-setup.sqlite3'));
 setup.exec("PRAGMA application_id=1413960497;PRAGMA user_version=1;CREATE TABLE setup(id INTEGER PRIMARY KEY,body TEXT);INSERT INTO setup VALUES(1,'fixture binding')");setup.close();
 const journal=new DatabaseSync(path.join(state,'telegram-consumer.sqlite3'));
 journal.exec('PRAGMA application_id=1413956401;PRAGMA user_version=3;CREATE TABLE adapter(id INTEGER PRIMARY KEY,enabled INTEGER);INSERT INTO adapter VALUES(1,1)');journal.close();
 const call=(args,expected=0)=>{const result=spawnSync(process.execPath,[path.join(__dirname,'telegram-upgrade-state.cjs'),...args],{encoding:'utf8'});assert.equal(result.status,expected);return result.stdout;};
 for(const leaf of ['telegram-setup.sqlite3','telegram-consumer.sqlite3'])call(['--backup-adapter',path.join(state,leaf),path.join(saved,leaf)]);
 call(['--backup-adapter',path.join(state,'telegram-consumer.sqlite3'),path.join(saved,'telegram-consumer.sqlite3')],1);
 const upgrade=new DatabaseSync(path.join(state,'telegram-consumer.sqlite3'));
 upgrade.exec('ALTER TABLE adapter ADD COLUMN replies_enabled INTEGER NOT NULL DEFAULT 0;PRAGMA user_version=4;');upgrade.close();
 call(['--verify',app,saved]);
 const changed=new DatabaseSync(coreFile);changed.exec("UPDATE consumers SET name='CHANGED_PRIVATE_FIXTURE'");changed.close();
 const result=spawnSync(process.execPath,[path.join(__dirname,'telegram-upgrade-state.cjs'),'--verify',app,saved],{encoding:'utf8'});
 assert.equal(result.status,1);assert.ok(!result.stderr.includes('CHANGED_PRIVATE_FIXTURE'));
 fs.writeFileSync(path.join(out,'receipt.json'),JSON.stringify({status:'passed',workingInstallationTouched:false,walAwareBackups:true,refusesOverwrite:true,preservationChecked:true,changedCredentialOwnerDetectedWithoutRowLeak:true},null,2));
 console.log(`PASS ${out}`);
})().catch(error=>{console.error(error.message);process.exitCode=1;});
