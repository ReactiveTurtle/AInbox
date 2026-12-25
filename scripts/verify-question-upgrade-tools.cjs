// Disposable maintenance tests. No installed files, profile or OS credentials.
const {DatabaseSync,backup}=require('node:sqlite');
const {createHash,randomUUID}=require('node:crypto');
const fs=require('node:fs');const path=require('node:path');const assert=require('node:assert/strict');
const {spawnSync}=require('node:child_process');
if(!process.env.BOY_SCOUT_VERIFY_SESSION)throw new Error('Use invoke-verify.ps1');
(async()=>{
 const root=path.resolve(__dirname,'..'),out=path.join(root,'artifacts/question-update-tools',randomUUID());
 const app=path.join(out,'app'),state=path.join(app,'telegram/state'),saved=path.join(out,'backup');
 fs.mkdirSync(state,{recursive:true});fs.mkdirSync(saved);
 const core=new DatabaseSync(path.join(app,'ainbox.sqlite3'));
 core.exec('PRAGMA application_id=1095323202;CREATE TABLE _sqlx_migrations(version INTEGER,description TEXT,success INTEGER,checksum BLOB,execution_time INTEGER,installed_on TEXT);');
 for(const name of fs.readdirSync(path.join(root,'migrations/sqlite')).filter(file=>/^\d+_.*\.sql$/.test(file)).sort()){
  const sql=fs.readFileSync(path.join(root,'migrations/sqlite',name));core.exec(sql.toString());
  core.prepare('INSERT INTO _sqlx_migrations VALUES(?,?,1,?,0,?)').run(Number(name.split('_')[0]),name,createHash('sha384').update(sql).digest(),'fixture');
 }
 core.exec("INSERT INTO consumers(id,name,inbox,key_hash,can_read,can_publish) VALUES(1,'Fixture source','fixture',zeroblob(32),1,1)");
 await backup(core,path.join(saved,'core.sqlite3'));core.close();
 const setup=new DatabaseSync(path.join(state,'telegram-setup.sqlite3'));
 setup.exec("PRAGMA application_id=1413960497;PRAGMA user_version=1;CREATE TABLE setup(id INTEGER PRIMARY KEY,body TEXT);INSERT INTO setup VALUES(1,'fixture recipient and credentials reference')");setup.close();
 const schema=file=>{
  const match=/const SCHEMA: &str = "([\s\S]*?)";/.exec(fs.readFileSync(path.join(root,file),'utf8'));
  assert.ok(match,'Actual adapter schema constant required');return match[1];
 };
 const journal=new DatabaseSync(path.join(state,'telegram-consumer.sqlite3'));
 journal.exec(schema('integrations/telegram/src/journal.rs'));
 journal.exec("INSERT INTO adapter VALUES('fixture-binding',1,123);ALTER TABLE adapter ADD COLUMN send_not_before_millis INTEGER NOT NULL DEFAULT 0;ALTER TABLE adapter ADD COLUMN bot_not_before_millis INTEGER NOT NULL DEFAULT 0;ALTER TABLE adapter ADD COLUMN last_attempt_entry INTEGER NOT NULL DEFAULT 0;PRAGMA user_version=2;");
 journal.exec(schema('integrations/telegram/src/journal/test_delivery.rs'));
 journal.exec(schema('integrations/telegram/src/journal/replies.rs'));
 journal.exec("INSERT INTO items(id,content,obsolete) VALUES(1,'Preserved immutable text',0),(2,'Unknown',1);INSERT INTO parts VALUES(1,0,'Preserved sent text','sent',321),(2,0,'Unknown delivery','unknown',NULL);");
 journal.close();
 const call=(args,status=0)=>{
  const result=spawnSync(process.execPath,[path.join(__dirname,'telegram-upgrade-state.cjs'),...args],{encoding:'utf8'});
  assert.equal(result.status,status,`Maintenance mode ${args[0]} failed`);return result;
 };
 for(const leaf of ['telegram-setup.sqlite3','telegram-consumer.sqlite3'])call(['--backup-adapter',path.join(state,leaf),path.join(saved,leaf)]);
 call(['--backup-adapter',path.join(state,'telegram-consumer.sqlite3'),path.join(saved,'telegram-consumer.sqlite3')],1);
 const upgrade=new DatabaseSync(path.join(state,'telegram-consumer.sqlite3'));
 upgrade.exec(schema('integrations/telegram/src/journal/questions.rs'));upgrade.close();
 assert.equal(JSON.parse(call(['--inspect-questions',app]).stdout).repliesEnabled,false);
 call(['--verify-questions',app,saved]);
 const changed=new DatabaseSync(path.join(state,'telegram-consumer.sqlite3'));
 changed.exec('UPDATE parts SET message_id=999 WHERE entry_id=1');
 call(['--verify-questions',app,saved],1);
 changed.exec("UPDATE parts SET message_id=321 WHERE entry_id=1;UPDATE parts SET status='pending' WHERE entry_id=2");
 call(['--verify-questions',app,saved],1);
  changed.exec("UPDATE parts SET status='unknown' WHERE entry_id=2");changed.close();
  const feedbackSaved=path.join(out,'feedback-backup');fs.mkdirSync(feedbackSaved);
  fs.copyFileSync(path.join(saved,'core.sqlite3'),path.join(feedbackSaved,'core.sqlite3'));
  const draftDb=new DatabaseSync(path.join(state,'telegram-consumer.sqlite3'));
  draftDb.exec("INSERT INTO question_drafts(entry_id,token,question,draft,control_ordinal,operation_id) VALUES(1,'synthetic-token','synthetic-question','synthetic-draft',0,'synthetic-operation');");draftDb.close();
  for(const leaf of ['telegram-setup.sqlite3','telegram-consumer.sqlite3'])call(['--backup-adapter',path.join(state,leaf),path.join(feedbackSaved,leaf)]);
  const feedback=new DatabaseSync(path.join(state,'telegram-consumer.sqlite3'));
  feedback.exec(schema('integrations/telegram/src/journal/question_notices.rs'));feedback.close();
  call(['--verify-feedback',app,feedbackSaved]);
  const corrupted=new DatabaseSync(path.join(state,'telegram-consumer.sqlite3'));
  corrupted.exec("UPDATE question_drafts SET operation_id='changed-operation'");
  call(['--verify-feedback',app,feedbackSaved],1);
  corrupted.exec("UPDATE question_drafts SET operation_id='synthetic-operation'");corrupted.close();
  const ephemeralSaved=path.join(out,'ephemeral-backup');fs.mkdirSync(ephemeralSaved);
  fs.copyFileSync(path.join(saved,'core.sqlite3'),path.join(ephemeralSaved,'core.sqlite3'));
  const oldEphemeral=new DatabaseSync(path.join(state,'telegram-consumer.sqlite3'));
  oldEphemeral.exec("INSERT INTO question_notices(entry_id,outcome,status,message_id) VALUES(1,'accepted','sent',444)");oldEphemeral.close();
  for(const leaf of ['telegram-setup.sqlite3','telegram-consumer.sqlite3'])call(['--backup-adapter',path.join(state,leaf),path.join(ephemeralSaved,leaf)]);
  const ephemeral=new DatabaseSync(path.join(state,'telegram-consumer.sqlite3'));
  ephemeral.exec(schema('integrations/telegram/src/journal/question_cleanup.rs'));
  call(['--verify-ephemeral',app,ephemeralSaved]);
  ephemeral.exec('DELETE FROM question_message_cleanup WHERE message_id=444');
  call(['--verify-ephemeral',app,ephemeralSaved],1);
  ephemeral.exec('INSERT INTO question_message_cleanup(message_id,entry_id,due_at_millis) VALUES(444,1,0)');
  ephemeral.exec("UPDATE question_drafts SET operation_id='PRIVATE_FIXTURE_DO_NOT_PRINT'");
  const identityFailure=call(['--verify-ephemeral',app,ephemeralSaved],1);
  assert.ok(!identityFailure.stderr.includes('PRIVATE_FIXTURE_DO_NOT_PRINT'));
  ephemeral.exec("UPDATE question_drafts SET operation_id='synthetic-operation'");ephemeral.close();
  const extraCore=new DatabaseSync(path.join(app,'ainbox.sqlite3'));
  extraCore.exec("INSERT INTO consumers(id,name,inbox,key_hash,can_read,can_publish) VALUES(2,'New legitimate registration','additional',randomblob(32),1,0)");
  call(['--verify-ephemeral',app,ephemeralSaved]);
   extraCore.exec('DELETE FROM consumers WHERE id=2');extraCore.close();
   const contextSaved=path.join(out,'context-backup');fs.mkdirSync(contextSaved);
   const contextCore=new DatabaseSync(path.join(app,'ainbox.sqlite3'));
   contextCore.exec("INSERT INTO notifications(id,publisher_id,external_id,title,message,session_id,created_at_millis) VALUES(11,1,'context','Immutable title','Exact context','ses_fixture',1);INSERT INTO integrations(consumer_id,api_base_url,created_at_millis) VALUES(1,'http://127.0.0.1:1/',1);INSERT INTO integration_items(publisher_id,external_id,notification_id,source_ref,created_at_millis,question,session_title) VALUES(1,'context',11,'{\"sessionId\":\"ses_fixture\",\"requestId\":\"req_fixture\"}',1,'{\"fields\":[]}','Fixture session');");
   await backup(contextCore,path.join(contextSaved,'core.sqlite3'));
   for(const leaf of ['telegram-setup.sqlite3','telegram-consumer.sqlite3'])call(['--backup-adapter',path.join(state,leaf),path.join(contextSaved,leaf)]);
   call(['--verify-inbox-context',app,contextSaved]);
   contextCore.exec("UPDATE notifications SET message='PRIVATE_FIXTURE_DO_NOT_PRINT' WHERE id=11");
   const contextFailure=call(['--verify-inbox-context',app,contextSaved],1);assert.ok(!contextFailure.stderr.includes('PRIVATE_FIXTURE_DO_NOT_PRINT'));
   contextCore.exec("UPDATE notifications SET message='Exact context' WHERE id=11;UPDATE integration_items SET source_ref='{\"sessionId\":\"changed\"}' WHERE notification_id=11");
   call(['--verify-inbox-context',app,contextSaved],1);
   contextCore.exec("UPDATE integration_items SET source_ref='{\"sessionId\":\"ses_fixture\",\"requestId\":\"req_fixture\"}' WHERE notification_id=11;UPDATE notifications SET read_at_millis=9 WHERE id=11");
   call(['--verify-inbox-context',app,contextSaved]);contextCore.close();
  const changedCore=new DatabaseSync(path.join(app,'ainbox.sqlite3'));changedCore.exec("UPDATE consumers SET name='PRIVATE_FIXTURE_DO_NOT_PRINT'");changedCore.close();
 const failure=call(['--verify-questions',app,saved],1);
 assert.ok(!failure.stderr.includes('PRIVATE_FIXTURE_DO_NOT_PRINT'));
 fs.writeFileSync(path.join(out,'receipt.json'),JSON.stringify({status:'passed',workingInstallationTouched:false,
   additiveActualSchema:true,walAwareBackups:true,refuseOverwrite:true,coreAndPairingPreserved:true,messageMappingChangeDetected:true,
    unknownReplayDetected:true,changedCredentialOwnerDetectedWithoutRowLeak:true,ephemeralV7Preservation:true,
     knownConfirmationsScheduled:true,missingCleanupDetected:true,additionalRegistrationAllowed:true,
     inboxContextHistoryPreserved:true,historyMutationDetectedWithoutRowLeak:true,sourceAddressMutationDetected:true,legitimateNewReadAllowed:true},null,2));
 console.log(`PASS ${out}`);
})().catch(error=>{console.error(error.message);process.exitCode=1;});
