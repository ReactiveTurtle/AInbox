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
