// Schema-only diagnostic. This does not execute Rust, SQLx or the HTTP handlers.
// Node's SQLite is a development tool here, not an alternative AInbox runtime.
const assert = require('node:assert/strict');
const { DatabaseSync } = require('node:sqlite');
const { readFileSync, mkdirSync, writeFileSync } = require('node:fs');
const { resolve, join } = require('node:path');
const { randomUUID, createHash } = require('node:crypto');

if (!process.env.BOY_SCOUT_VERIFY_SESSION) throw new Error('Run through invoke-verify.ps1.');
const root = resolve(__dirname, '..');
const names = ['202611240001_inbox.sql', '202612080001_inbox_requests.sql',
  '202612110001_integrations.sql', '202612110002_integration_events.sql', '202612130001_inbox_clients.sql',
  '202612140001_inbox_client_creations.sql', '202612160001_integration_notification_policy.sql',
  '202612170001_integration_questions.sql', '202612190001_owner_account.sql',
  '202612220001_completion_presentation.sql', '202612220002_consumer_actions.sql',
  '202612230001_completion_policy.sql', '202612240001_project_context.sql'];
const migrations = names.map(name => ({ name, sql: readFileSync(join(root, 'migrations/sqlite', name), 'utf8') }));
const consumerQueryPath = 'src/sqlite/consumer_entries.sql';
const consumerQuery = readFileSync(join(root, consumerQueryPath), 'utf8');
const checks = [];
const check = (name, action) => { action(); checks.push(name); };
const db = new DatabaseSync(':memory:', { enableForeignKeyConstraints: true, allowExtension: false });
const rollbackDb = new DatabaseSync(':memory:', { enableForeignKeyConstraints: true, allowExtension: false });
let version;

function migrate(database, files) {
  database.exec('BEGIN IMMEDIATE');
  try {
    for (const migration of files) database.exec(migration.sql);
    database.exec('COMMIT');
  } catch (error) { database.exec('ROLLBACK'); throw error; }
}
function priorFixtures(database) {
  migrate(database, migrations.slice(0, 3));
  database.exec(`
    INSERT INTO consumers(id,name,inbox,key_hash,can_read,can_publish)
      VALUES(1,'fixture','one',zeroblob(32),1,1);
    INSERT INTO integrations(consumer_id,api_base_url,created_at_millis)
      VALUES(1,'http://127.0.0.1:1/provider/',1);
    INSERT INTO notifications(id,publisher_id,external_id,title,message,created_at_millis)
      VALUES(1,1,'one','Old','Read',1),(2,1,'two','Old','Answered',2);
    INSERT INTO telegram_cleanup_requests(notification_id,reason) VALUES(1,'read'),(2,'answered');
  `);
}

try {
  version = db.prepare('SELECT sqlite_version() AS version').get().version;
  check('fresh migration SQL applies unchanged', () => {
    migrate(db, migrations);
    assert.equal(db.prepare("SELECT count(*) AS n FROM sqlite_schema WHERE name='integration_items'").get().n, 1);
  });
  priorFixtures(rollbackDb);
  check('migration rollback preserves the old schema and admissions', () => {
    rollbackDb.exec('BEGIN IMMEDIATE');
    try {
      rollbackDb.exec(migrations[3].sql);
      assert.throws(() => rollbackDb.exec('SELECT * FROM fixture_missing_table'), /no such table/);
    } finally { rollbackDb.exec('ROLLBACK'); }
    assert.equal(rollbackDb.prepare("SELECT count(*) AS n FROM sqlite_schema WHERE name='integration_items'").get().n, 0);
    assert.deepEqual(rollbackDb.prepare('SELECT reason FROM telegram_cleanup_requests ORDER BY notification_id').all().map(row => row.reason), ['read', 'answered']);
  });
  check('upgrade preserves existing cleanup rows', () => {
    migrate(rollbackDb, migrations.slice(3));
    assert.deepEqual(rollbackDb.prepare('SELECT reason FROM telegram_cleanup_requests ORDER BY notification_id').all().map(row => row.reason), ['read', 'answered']);
  });
  check('new obsolete cleanup reason is accepted', () => {
    rollbackDb.exec("UPDATE telegram_cleanup_requests SET reason='obsolete' WHERE notification_id=1");
    assert.equal(rollbackDb.prepare('SELECT reason FROM telegram_cleanup_requests WHERE notification_id=1').get().reason, 'obsolete');
  });
  check('unknown cleanup reason is rejected', () => {
    assert.throws(() => rollbackDb.exec("UPDATE telegram_cleanup_requests SET reason='unknown' WHERE notification_id=1"), /CHECK constraint failed/);
  });
  check('cleanup foreign key is still enforced', () => {
    assert.throws(() => rollbackDb.exec("INSERT INTO telegram_cleanup_requests(notification_id,reason) VALUES(99,'obsolete')"), /FOREIGN KEY constraint failed/);
  });
  check('tombstone can precede its notification', () => {
    rollbackDb.exec("INSERT INTO integration_items(publisher_id,external_id,created_at_millis,obsolete_at_millis,obsolete_reason) VALUES(1,'late',1,1,'sourceClosed')");
    assert.equal(rollbackDb.prepare("SELECT notification_id FROM integration_items WHERE external_id='late'").get().notification_id, null);
  });
  check('active item without a notification is rejected', () => {
    assert.throws(() => rollbackDb.exec("INSERT INTO integration_items(publisher_id,external_id,created_at_millis) VALUES(1,'invalid-active',1)"), /CHECK constraint failed/);
  });
  check('incomplete obsolescence is rejected', () => {
    assert.throws(() => rollbackDb.exec("INSERT INTO integration_items(publisher_id,external_id,created_at_millis,obsolete_at_millis) VALUES(1,'invalid-close',1,1)"), /CHECK constraint failed/);
  });
  check('unregistered publisher cannot own an item', () => {
    assert.throws(() => rollbackDb.exec("INSERT INTO integration_items(publisher_id,external_id,created_at_millis,obsolete_at_millis,obsolete_reason) VALUES(99,'invalid-owner',1,1,'sourceClosed')"), /FOREIGN KEY constraint failed/);
  });
  check('duplicate source ID and shared notification are rejected', () => {
    rollbackDb.exec("INSERT INTO integration_items(publisher_id,external_id,notification_id,created_at_millis) VALUES(1,'linked',1,1)");
    assert.throws(() => rollbackDb.exec("INSERT INTO integration_items(publisher_id,external_id,notification_id,created_at_millis) VALUES(1,'linked',2,1)"), /UNIQUE constraint failed/);
    assert.throws(() => rollbackDb.exec("INSERT INTO integration_items(publisher_id,external_id,notification_id,created_at_millis) VALUES(1,'other',1,1)"), /UNIQUE constraint failed/);
  });
  check('upgraded schema passes foreign key and integrity checks', () => {
    assert.equal(rollbackDb.prepare('PRAGMA foreign_key_check').all().length, 0);
    assert.equal(Object.values(rollbackDb.prepare('PRAGMA integrity_check').get())[0], 'ok');
  });
  check('consumer identity requires a hash and preserves separate publisher identity', () => {
    rollbackDb.prepare('INSERT INTO inbox_clients(id,name,key_hash,created_at_millis) VALUES(?,?,?,?)').run(1, 'Viewer', Buffer.alloc(32, 0x55), 1);
    rollbackDb.prepare('INSERT INTO inbox_clients(id,name,key_hash,created_at_millis) VALUES(?,?,?,?)').run(2, 'Read only', Buffer.alloc(32, 0x66), 1);
    assert.throws(() => rollbackDb.exec("INSERT INTO inbox_clients(name,key_hash,created_at_millis) VALUES('Bad',X'00',1)"), /CHECK constraint failed/);
    assert.equal(rollbackDb.prepare('SELECT count(*) AS n FROM inbox_clients WHERE key_hash=zeroblob(32)').get().n, 0);
  });
  check('consumer grants enforce identity, uniqueness and boolean permissions', () => {
    rollbackDb.exec("INSERT INTO inbox_client_grants(client_id,inbox,can_mark_read) VALUES(1,'one',1),(2,'one',0)");
    assert.throws(() => rollbackDb.exec("INSERT INTO inbox_client_grants(client_id,inbox,can_mark_read) VALUES(99,'one',1)"), /FOREIGN KEY constraint failed/);
    assert.throws(() => rollbackDb.exec("INSERT INTO inbox_client_grants(client_id,inbox,can_mark_read) VALUES(1,'one',0)"), /UNIQUE constraint failed/);
    assert.throws(() => rollbackDb.exec('UPDATE inbox_client_grants SET can_mark_read=2 WHERE client_id=1'), /CHECK constraint failed/);
  });
  rollbackDb.exec(`
    INSERT INTO consumers(id,name,inbox,key_hash,can_read,can_publish) VALUES(2,'Other','two',randomblob(32),1,1);
    INSERT INTO notifications(id,publisher_id,external_id,title,message,created_at_millis)
      VALUES(3,2,'hidden','Other','Do not expose',3);
  `);
  const projection = rollbackDb.prepare(consumerQuery);
  const project = ({client = 1, after = 0, id = null, inactive = false, limit = 101} = {}) =>
    projection.all(client, after, id, id, inactive ? 1 : 0, limit);
  check('actual fixed SQL reads only exact granted inboxes and projects per-inbox rights', () => {
    assert.deepEqual(project().map(row => row.id), [1, 2]);
    assert.ok(project().every(row => row.can_mark_read === 1));
    assert.ok(project({client: 2}).every(row => row.can_mark_read === 0));
    assert.ok(project().every(row => row.source_id === 1));
  });
  check('exact ID lookup and history cannot bypass grants', () => {
    assert.equal(project({id: 3, inactive: true}).length, 0);
    assert.deepEqual(project({id: 2, inactive: true}).map(row => row.id), [2]);
  });
  check('actual fixed SQL paginates without exposing another source', () => {
    assert.deepEqual(project({limit: 1}).map(row => row.id), [1]);
    assert.deepEqual(project({after: 1, limit: 1}).map(row => row.id), [2]);
    assert.equal(project({after: 2}).length, 0);
  });
  check('actual fixed SQL distinguishes inactive records without changing read state', () => {
    rollbackDb.exec('UPDATE notifications SET superseded_at_millis=10 WHERE id=2');
    assert.deepEqual(project().map(row => row.id), [1]);
    assert.deepEqual(project({inactive: true}).map(row => row.active), [1, 0]);
    assert.equal(rollbackDb.prepare('SELECT read_at_millis FROM notifications WHERE id=1').get().read_at_millis, null);
  });
  check('grant removal and literal wildcard grant return no data', () => {
    rollbackDb.exec("DELETE FROM inbox_client_grants WHERE client_id=2; INSERT INTO inbox_client_grants(client_id,inbox,can_mark_read) VALUES(2,'*',1)");
    assert.equal(project({client: 2, inactive: true}).length, 0);
  });
  check('revocation blocks the actual fixed query while publisher data remains intact', () => {
    rollbackDb.exec('UPDATE inbox_clients SET revoked_at_millis=20 WHERE id=1');
    assert.equal(project({inactive: true}).length, 0);
    assert.equal(rollbackDb.prepare('SELECT count(*) AS n FROM notifications').get().n, 3);
    assert.equal(rollbackDb.prepare('PRAGMA foreign_key_check').all().length, 0);
  });
} finally {
  db.close(); rollbackDb.close();
}

const directory = join(root, 'artifacts/integration-schema', randomUUID());
mkdirSync(directory, { recursive: true });
const receipt = join(directory, 'receipt.json');
writeFileSync(receipt, JSON.stringify({ scope: 'schema-and-fixed-consumer-query-only, in-memory, not Rust/SQLx/HTTP',
  checkedAt: new Date().toISOString(),
  node: process.version, sqlite: version, session: process.env.BOY_SCOUT_VERIFY_SESSION,
  checks, consumerQuery: { path: consumerQueryPath, sha256: createHash('sha256').update(consumerQuery).digest('hex') },
  migrations: migrations.map(({name, sql}) => ({name, sha256: createHash('sha256').update(sql).digest('hex')})) }, null, 2));
console.log(`PASS: ${checks.length} SQLite schema checks (SQLite ${version}); NOT a Rust runtime check.`);
console.log(`Receipt: ${receipt}`);
