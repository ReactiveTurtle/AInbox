// Task-scoped deployment maintenance; never prints rows or credentials.
const { DatabaseSync, backup } = require('node:sqlite');
const fs = require('node:fs');
const path = require('node:path');
const assert = require('node:assert/strict');
const { createHash } = require('node:crypto');
if (!process.env.BOY_SCOUT_VERIFY_SESSION) throw new Error('Use invoke-verify.ps1');
const digest = value => createHash('sha256').update(value).digest('hex');
const rowsHash = (db, table) => {
  const query = db.prepare(`SELECT * FROM "${table}"`); query.setReadBigInts(true);
  return digest(JSON.stringify(query.all().map(row => JSON.stringify(row, (_, v) => typeof v === 'bigint' ? { int64: v.toString() } : v instanceof Uint8Array ? { blob: Buffer.from(v).toString('hex') } : v)).sort()));
};
const open = file => new DatabaseSync(file, {readOnly:true,timeout:5000});
(async()=>{
  const [mode, source, destination] = process.argv.slice(2);
  if(mode==='--verify-ephemeral'||mode==='--verify-inbox-context'){
    const inboxContext=mode==='--verify-inbox-context';
    const app=path.resolve(source),saved=path.resolve(destination);
    const core=open(path.join(app,'ainbox.sqlite3')),before=open(path.join(saved,'core.sqlite3'));
    try{
      for(const table of ['owner_account','consumers','integrations','inbox_clients','inbox_client_grants','producer_action_connections','completion_policy','_sqlx_migrations']){
        const keys=before.prepare(`PRAGMA table_info("${table}")`).all().filter(column=>column.pk).sort((a,b)=>a.pk-b.pk).map(column=>column.name);
        if(!keys.length){assert.equal(rowsHash(core,table),rowsHash(before,table),`Preserved core ${table} changed`);continue;}
        const old=before.prepare(`SELECT * FROM "${table}"`);old.setReadBigInts(true);
        const current=core.prepare(`SELECT * FROM "${table}" WHERE ${keys.map(key=>`"${key}"=?`).join(' AND ')}`);current.setReadBigInts(true);
        const encode=row=>JSON.stringify(row,(_,v)=>typeof v==='bigint'?{int64:v.toString()}:v instanceof Uint8Array?{blob:Buffer.from(v).toString('hex')}:v);
        for(const row of old.all()){
          const now=current.get(...keys.map(key=>row[key]));assert.ok(now,`Preserved core ${table} row missing`);
          assert.equal(digest(encode(now)),digest(encode(row)),`Preserved core ${table} row changed`);
        }
      }
      if(inboxContext){
        const fields='id,publisher_id,external_id,title,message,session_id,created_at_millis,completion_message_id';
        const current=core.prepare(`SELECT ${fields},read_at_millis,superseded_at_millis FROM notifications WHERE id=?`);
        for(const row of before.prepare(`SELECT ${fields},read_at_millis,superseded_at_millis FROM notifications`).all()){
          const now=current.get(row.id);assert.ok(now,'Historical notification missing');
          for(const field of fields.split(','))assert.equal(digest(JSON.stringify(now[field])),digest(JSON.stringify(row[field])),'Historical notification identity/content changed');
          if(row.read_at_millis!==null)assert.equal(now.read_at_millis,row.read_at_millis,'Existing read receipt changed');
          if(row.superseded_at_millis!==null)assert.equal(now.superseded_at_millis,row.superseded_at_millis,'Retired notification revived or changed');
        }
        const item=core.prepare('SELECT * FROM integration_items WHERE publisher_id=? AND external_id=?');
        for(const row of before.prepare('SELECT * FROM integration_items').all()){
          const now=item.get(row.publisher_id,row.external_id);assert.ok(now,'Historical source item missing');
          assert.equal(now.created_at_millis,row.created_at_millis,'Historical source creation changed');
          if(row.notification_id!==null){
            for(const field of ['notification_id','source_ref','question','completion','session_title'])assert.equal(digest(JSON.stringify(now[field])),digest(JSON.stringify(row[field])),'Historical source snapshot/address changed');
          }
          if(row.obsolete_at_millis!==null)assert.equal(now.obsolete_at_millis,row.obsolete_at_millis,'Historical obsolete source revived or changed');
        }
      }
    }finally{core.close();before.close();}
    const setup=open(path.join(app,'telegram/state/telegram-setup.sqlite3')),oldSetup=open(path.join(saved,'telegram-setup.sqlite3'));
    try{assert.equal(rowsHash(setup,'setup'),rowsHash(oldSetup,'setup'),'Setup/pairing/control metadata changed');}
    finally{setup.close();oldSetup.close();}
    const journal=open(path.join(app,'telegram/state/telegram-consumer.sqlite3')),oldJournal=open(path.join(saved,'telegram-consumer.sqlite3'));
    try{
      assert.equal(oldJournal.prepare('PRAGMA user_version').get().user_version,inboxContext?7:6);
      assert.equal(journal.prepare('PRAGMA user_version').get().user_version,7);
      const current=journal.prepare('SELECT binding,enabled,cutoff,replies_enabled,replies_since,reply_offset FROM adapter').get();
      const previous=oldJournal.prepare('SELECT binding,enabled,cutoff,replies_enabled,replies_since,reply_offset FROM adapter').get();
      for(const column of ['binding','enabled','cutoff','replies_enabled','replies_since'])assert.equal(current[column],previous[column],`Adapter ${column} changed`);
      assert.ok(current.reply_offset>=previous.reply_offset,'Polling cursor moved backwards');
      for(const row of oldJournal.prepare('SELECT entry_id,token,question,operation_id,control_ordinal FROM question_drafts').all()){
        const now=journal.prepare('SELECT entry_id,token,question,operation_id,control_ordinal FROM question_drafts WHERE entry_id=?').get(row.entry_id);
        assert.ok(now,'Existing question identity missing');
        assert.equal(digest(JSON.stringify(now)),digest(JSON.stringify(row)),'Existing question identity changed');
      }
      for(const row of oldJournal.prepare('SELECT entry_id,ordinal,text,message_id,status FROM parts').all()){
        const now=journal.prepare('SELECT entry_id,ordinal,text,message_id,status FROM parts WHERE entry_id=? AND ordinal=?').get(row.entry_id,row.ordinal);
        assert.ok(now,'Old delivery mapping missing');assert.equal(digest(now.text),digest(row.text),'Old immutable text changed');
        if(row.message_id!==null)assert.equal(now.message_id,row.message_id,'Known message address changed');
        if(['unknown','rejected','cancelled','cleaned'].includes(row.status))assert.equal(now.status,row.status,'Old terminal send was replayed');
      }
      for(const row of oldJournal.prepare("SELECT entry_id,outcome,message_id FROM question_notices WHERE status='sent' AND message_id IS NOT NULL").all()){
        const history=journal.prepare('SELECT message_id FROM question_notices WHERE entry_id=? AND outcome=?').get(row.entry_id,row.outcome);
        assert.equal(history?.message_id,row.message_id,'Known confirmation history changed');
        assert.ok(journal.prepare('SELECT 1 FROM question_message_cleanup WHERE message_id=? AND entry_id=?').get(row.message_id,row.entry_id),'Known confirmation not scheduled for retirement');
      }
      console.log(JSON.stringify({status:'passed',existingCoreAccountCredentialsGrantsAndMigrationsPreserved:true,setupAndPairingPreserved:true,questionAndDeliveryIdentitiesPreserved:true,...(inboxContext?{notificationAndSourceHistoryPreserved:true}:{}),journalVersion:7,repliesEnabled:current.replies_enabled===1}));return;
    }finally{journal.close();oldJournal.close();}
  }
  if(mode==='--inspect-question-feedback'){
    const sessionID=process.argv[5];assert.match(sessionID,/^ses_[A-Za-z0-9_-]+$/);assert.match(destination,/^frm_[A-Za-z0-9_-]+$/);
    const app=path.resolve(source),core=open(path.join(app,'ainbox.sqlite3'));
    let entry;
    try{
      assert.equal(core.prepare('PRAGMA application_id').get().application_id,0x41494e42);
      entry=core.prepare("SELECT notification_id AS id,obsolete_at_millis IS NOT NULL AS obsolete FROM integration_items WHERE json_extract(source_ref,'$.sessionId')=? AND json_extract(source_ref,'$.requestId')=? AND question IS NOT NULL").get(sessionID,destination);
      assert.ok(entry,'Exact test question not found in core');
    }finally{core.close();}
    const journal=open(path.join(app,'telegram/state/telegram-consumer.sqlite3'));
    try{
      assert.equal(journal.prepare('PRAGMA application_id').get().application_id,0x54474331);
      const question=journal.prepare('SELECT outcome,submitted,session_title IS NOT NULL AS sessionTitlePresent FROM question_drafts WHERE entry_id=?').get(entry.id);
      const receipts=journal.prepare('SELECT outcome,status,message_id AS messageId FROM question_notices WHERE entry_id=?').all(entry.id);
      console.log(JSON.stringify({status:'read-only-inspected',sessionID,formID:destination,entry,question:question??null,receipts}));return;
    }finally{journal.close();}
  }
  if(mode==='--inspect-session-questions'){
    assert.match(destination,/^ses_[A-Za-z0-9_-]+$/);
    const core=open(path.join(path.resolve(source),'ainbox.sqlite3'));
    try{
      assert.equal(core.prepare('PRAGMA application_id').get().application_id,0x41494e42);
      const entries=core.prepare(`SELECT i.notification_id AS notificationId,i.publisher_id AS producerId,
        i.created_at_millis AS createdAtMillis,i.obsolete_at_millis AS obsoleteAtMillis,i.obsolete_reason AS obsoleteReason,
        i.question IS NOT NULL AS typedQuestion,json_extract(i.source_ref,'$.requestId') AS requestId,
        n.superseded_at_millis AS supersededAtMillis
        FROM integration_items i LEFT JOIN notifications n ON n.id=i.notification_id
        WHERE json_extract(i.source_ref,'$.sessionId')=? ORDER BY i.created_at_millis DESC LIMIT 100`).all(destination);
      console.log(JSON.stringify({status:'read-only-inspected',sessionID:destination,limit:100,entries}));return;
    }finally{core.close();}
  }
  if(mode==='--verify-completion'||mode==='--verify-feedback'){
    const app=path.resolve(source),saved=path.resolve(destination);
    const core=open(path.join(app,'ainbox.sqlite3')),before=open(path.join(saved,'core.sqlite3'));
    try{
      for(const table of ['owner_account','consumers','integrations','inbox_clients','inbox_client_grants','producer_action_connections','completion_policy','_sqlx_migrations'])
        assert.equal(rowsHash(core,table),rowsHash(before,table),`Preserved core ${table} changed`);
    }finally{core.close();before.close();}
    const setup=open(path.join(app,'telegram/state/telegram-setup.sqlite3')),oldSetup=open(path.join(saved,'telegram-setup.sqlite3'));
    try{assert.equal(rowsHash(setup,'setup'),rowsHash(oldSetup,'setup'),'Bot/pairing/control metadata changed');}
    finally{setup.close();oldSetup.close();}
    const journal=open(path.join(app,'telegram/state/telegram-consumer.sqlite3')),oldJournal=open(path.join(saved,'telegram-consumer.sqlite3'));
    try{
      const feedback=mode==='--verify-feedback';
      if(feedback){
        assert.equal(oldJournal.prepare('PRAGMA user_version').get().user_version,5);
        assert.equal(journal.prepare('PRAGMA user_version').get().user_version,6);
        for(const row of oldJournal.prepare('SELECT entry_id,token,question,operation_id,control_ordinal FROM question_drafts').all()){
          const current=journal.prepare('SELECT entry_id,token,question,operation_id,control_ordinal FROM question_drafts WHERE entry_id=?').get(row.entry_id);
          assert.ok(current,'Existing question draft missing');
          assert.equal(digest(JSON.stringify(current)),digest(JSON.stringify(row)),'Existing question identity changed');
        }
        for(const row of oldJournal.prepare('SELECT * FROM parts').all()){
          const current=journal.prepare('SELECT * FROM parts WHERE entry_id=? AND ordinal=?').get(row.entry_id,row.ordinal);
          assert.ok(current,'Existing delivery mapping missing');
          assert.equal(digest(current.text),digest(row.text),'Existing immutable delivery text changed');
          if(row.message_id!==null)assert.equal(current.message_id,row.message_id,'Existing Telegram message address changed');
          if(['unknown','rejected','cancelled','cleaned'].includes(row.status))assert.equal(current.status,row.status,'Old terminal send was replayed');
        }
      }else assert.equal(journal.prepare('PRAGMA user_version').get().user_version,oldJournal.prepare('PRAGMA user_version').get().user_version);
      const current=journal.prepare('SELECT * FROM adapter').get(),previous=oldJournal.prepare('SELECT * FROM adapter').get();
      for(const column of ['binding','enabled','cutoff','replies_enabled','replies_since'])
        assert.equal(digest(JSON.stringify(current[column])),digest(JSON.stringify(previous[column])),`Adapter ${column} changed`);
      // The untouched live adapter may legitimately advance polling/delivery cursors.
      console.log(JSON.stringify({status:'passed',coreAccountCredentialsGrantsAndMigrationHistoryPreserved:true,
        historicalCompletionDataPreserved:true,setupAndPairingPreserved:true,journalVersion:journal.prepare('PRAGMA user_version').get().user_version,
        repliesEnabled:current.replies_enabled===1}));return;
    }finally{journal.close();oldJournal.close();}
  }
  if(mode==='--inspect-questions'){
    const app=path.resolve(source),journal=open(path.join(app,'telegram/state/telegram-consumer.sqlite3'));
    try{
      assert.equal(journal.prepare('PRAGMA application_id').get().application_id,0x54474331);
      const version=journal.prepare('PRAGMA user_version').get().user_version;
      const state=journal.prepare('SELECT enabled,replies_enabled FROM adapter').get();
      console.log(JSON.stringify({status:'passed',journalVersion:version,deliveryEnabled:state.enabled===1,repliesEnabled:state.replies_enabled===1}));return;
    }finally{journal.close();}
  }
  if(mode==='--verify-questions'){
    const app=path.resolve(source),saved=path.resolve(destination);
    const core=open(path.join(app,'ainbox.sqlite3')),oldCore=open(path.join(saved,'core.sqlite3'));
    try{
      for(const table of ['owner_account','consumers','integrations','inbox_clients','inbox_client_grants','producer_action_connections','completion_policy']){
        assert.equal(rowsHash(core,table),rowsHash(oldCore,table),`Preserved core ${table} changed`);
      }
      assert.equal(rowsHash(core,'_sqlx_migrations'),rowsHash(oldCore,'_sqlx_migrations'),'Core migration history changed');
    }finally{core.close();oldCore.close();}
    const setup=open(path.join(app,'telegram/state/telegram-setup.sqlite3')),oldSetup=open(path.join(saved,'telegram-setup.sqlite3'));
    try{assert.equal(rowsHash(setup,'setup'),rowsHash(oldSetup,'setup'),'Saved bot/pairing/control metadata changed');}
    finally{setup.close();oldSetup.close();}
    const journal=open(path.join(app,'telegram/state/telegram-consumer.sqlite3')),oldJournal=open(path.join(saved,'telegram-consumer.sqlite3'));
    try{
      assert.equal(journal.prepare('PRAGMA application_id').get().application_id,0x54474331);
      assert.equal(oldJournal.prepare('PRAGMA user_version').get().user_version,4);
      assert.equal(journal.prepare('PRAGMA user_version').get().user_version,5);
      const previous=oldJournal.prepare('SELECT * FROM adapter').get(),current=journal.prepare('SELECT * FROM adapter').get();
      for(const column of ['binding','enabled','cutoff','replies_enabled','replies_since','reply_offset','last_reply_update']){
        assert.equal(digest(JSON.stringify(current[column])),digest(JSON.stringify(previous[column])),`Adapter ${column} was not preserved`);
      }
      for(const column of ['send_not_before_millis','bot_not_before_millis'])assert.ok(current[column]>=previous[column],'Existing flood deadline moved backwards');
      assert.equal(rowsHash(journal,'reply_actions'),rowsHash(oldJournal,'reply_actions'),'Existing reply ledger changed while replies OFF');
      for(const row of oldJournal.prepare('SELECT id,content,obsolete FROM items').all()){
        const now=journal.prepare('SELECT content,obsolete FROM items WHERE id=?').get(row.id);assert.ok(now,'Old item missing');
        if(row.content!==null)assert.equal(digest(now.content),digest(row.content),'Old immutable item changed');
        if(row.obsolete===1)assert.equal(now.obsolete,1,'Old obsolete item revived');
      }
      for(const row of oldJournal.prepare('SELECT * FROM parts').all()){
        const now=journal.prepare('SELECT * FROM parts WHERE entry_id=? AND ordinal=?').get(row.entry_id,row.ordinal);assert.ok(now,'Old delivery mapping missing');
        assert.equal(digest(now.text),digest(row.text),'Old delivery text changed');
        if(row.message_id!==null)assert.equal(now.message_id,row.message_id,'Old Telegram message address changed');
        if(['unknown','rejected','cancelled','cleaned'].includes(row.status))assert.equal(now.status,row.status,'Old terminal send was replayed');
      }
      console.log(JSON.stringify({status:'passed',coreAccountCredentialsGrantsAndMigrationHistoryPreserved:true,setupAndPairingPreserved:true,
        existingDeliveryMappingsPreserved:true,journalVersion:5,repliesEnabled:current.replies_enabled===1}));return;
    }finally{journal.close();oldJournal.close();}
  }
  if (mode === '--backup-adapter') {
    assert.ok(path.isAbsolute(source) && path.isAbsolute(destination));
    const id = {'telegram-setup.sqlite3':0x54475331,'telegram-consumer.sqlite3':0x54474331}[path.basename(source)];
    assert.ok(id); assert.ok(!fs.existsSync(destination));
    const db = open(source);
    try {
      assert.equal(db.prepare('PRAGMA application_id').get().application_id,id);
      assert.deepEqual(db.prepare('PRAGMA integrity_check').all().map(row=>row.integrity_check),['ok']);
      fs.closeSync(fs.openSync(destination,'wx'));
      await backup(db,destination);
      const copy=open(destination);
      try { assert.equal(copy.prepare('PRAGMA application_id').get().application_id,id); assert.deepEqual(copy.prepare('PRAGMA integrity_check').all().map(row=>row.integrity_check),['ok']); }
      finally {copy.close();}
    } finally {db.close();}
    console.log(JSON.stringify({status:'passed',walAwareAdapterBackup:true}));return;
  }
  if (mode === '--verify') {
    const app=path.resolve(source), saved=path.resolve(destination);
    const db=open(path.join(app,'ainbox.sqlite3')), before=open(path.join(saved,'core.sqlite3'));
    try {
      for (const table of ['owner_account','consumers','integrations','inbox_clients','inbox_client_grants']) {
        // Existing tables must survive; new nullable/default columns are migration-owned.
        const columns=before.prepare(`PRAGMA table_info("${table}")`).all().map(row=>row.name);
        const query=connection=>{const statement=connection.prepare(`SELECT ${columns.map(name=>'"'+name+'"').join(',')} FROM "${table}"`);statement.setReadBigInts(true);return statement.all().map(row=>JSON.stringify(row,(_,v)=>typeof v==='bigint'?{int64:v.toString()}:v instanceof Uint8Array?{blob:Buffer.from(v).toString('hex')}:v)).sort();};
        assert.equal(digest(JSON.stringify(query(db))),digest(JSON.stringify(query(before))),`${table} was not preserved`);
      }
      const old=before.prepare('SELECT version,checksum,success,installed_on,execution_time FROM _sqlx_migrations ORDER BY version').all();
      const current=db.prepare('SELECT version,checksum,success,installed_on,execution_time FROM _sqlx_migrations ORDER BY version').all();
      assert.deepEqual(current.slice(0,old.length),old,'Existing migration history changed');
      assert.equal(current.at(-1).version,202612230001);
      assert.equal(db.prepare('SELECT enabled FROM completion_policy WHERE id=1').get().enabled,1);
    } finally {db.close();before.close();}
    const setup=open(path.join(app,'telegram/state/telegram-setup.sqlite3')), oldSetup=open(path.join(saved,'telegram-setup.sqlite3'));
    try {assert.equal(rowsHash(setup,'setup'),rowsHash(oldSetup,'setup'),'Saved bot/pairing/control metadata changed');}
    finally {setup.close();oldSetup.close();}
    const journal=open(path.join(app,'telegram/state/telegram-consumer.sqlite3'));
    try {
      assert.equal(journal.prepare('PRAGMA user_version').get().user_version,4);
      assert.equal(journal.prepare('SELECT replies_enabled FROM adapter').get().replies_enabled,0,'Update must not enable replies');
    } finally {journal.close();}
    console.log(JSON.stringify({status:'passed',accountCredentialsGrantsAndPairingPreserved:true,existingMigrationHistoryPreserved:true,completionDefaultEnabled:true,repliesEnabled:false}));return;
  }
  throw new Error('Select --backup-adapter or --verify');
})().catch(error=>{console.error(error.message);process.exitCode=1;});
