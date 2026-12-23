// Deployment maintenance only, not a runtime dependency. Caller provides owner-only destination ACL.
// Node's SQLite online backup includes committed WAL data; source is opened read-only.
const { DatabaseSync, backup } = require('node:sqlite');
const fs = require('node:fs');
const path = require('node:path');
const { createHash } = require('node:crypto');
const assert = require('node:assert/strict');
if (!process.env.BOY_SCOUT_VERIFY_SESSION) throw new Error('Use invoke-verify.ps1');
const sha = value => createHash('sha256').update(value).digest('hex');
const quoted = name => `"${name.replaceAll('"', '""')}"`;
function manifest(db) {
  assert.equal(db.prepare('PRAGMA application_id').get().application_id, 0x41494e42, 'Not an AInbox database');
  assert.deepEqual(db.prepare('PRAGMA integrity_check').all().map(row => row.integrity_check), ['ok']);
  assert.equal(db.prepare('PRAGMA foreign_key_check').all().length, 0);
  const history = db.prepare('SELECT version, success, checksum FROM _sqlx_migrations ORDER BY version').all();
  const sqlFiles = fs.readdirSync(path.resolve(__dirname, '../migrations/sqlite')).filter(file => /^\d+_.*\.sql$/.test(file)).sort();
  assert.ok(history.length > 0 && history.length <= sqlFiles.length, 'Invalid migration prefix');
  history.forEach((row, i) => {
    assert.equal(String(row.version), sqlFiles[i].split('_')[0]);
    assert.equal(row.success, 1);
    const expected = createHash('sha384').update(fs.readFileSync(path.resolve(__dirname, '../migrations/sqlite', sqlFiles[i]))).digest('hex');
    assert.equal(Buffer.from(row.checksum).toString('hex'), expected, 'Migration checksum differs');
  });
  const tables = {};
  for (const { name } of db.prepare("SELECT name FROM sqlite_schema WHERE type='table' ORDER BY name").all()) {
    const query = db.prepare(`SELECT * FROM ${quoted(name)}`);
    query.setReadBigInts(true);
    const rows = query.all().map(row => JSON.stringify(row, (_, v) => typeof v === 'bigint' ? { int64: v.toString() } : v instanceof Uint8Array ? { blob: Buffer.from(v).toString('hex') } : v)).sort();
    tables[name] = { count: rows.length, sha256: sha(JSON.stringify(rows)) };
  }
  return { migrations: history.map(row => row.version), tables };
}
function inspect(file) {
  const db = new DatabaseSync(file, { readOnly: true, timeout: 5000 });
  try { return manifest(db); } finally { db.close(); }
}
async function snapshot(source, destination) {
  assert.ok(path.isAbsolute(source) && path.isAbsolute(destination));
  assert.notEqual(source.toLowerCase(), destination.toLowerCase());
  assert.ok(fs.existsSync(source));
  assert.ok(!fs.existsSync(destination), 'Backup destination already exists');
  // Reserve this unique path: never overwrite somebody else's file.
  fs.closeSync(fs.openSync(destination, 'wx'));
  const db = new DatabaseSync(source, { readOnly: true, timeout: 5000 });
  try {
    assert.equal(db.prepare('PRAGMA application_id').get().application_id, 0x41494e42);
    await backup(db, destination);
  } finally { db.close(); }
  const result = inspect(destination);
  fs.writeFileSync(`${destination}.manifest.json`, JSON.stringify(result, null, 2), { flag: 'wx' });
  console.log(JSON.stringify({ status: 'passed', destination, method: 'sqlite online backup/read-only source', migrations: result.migrations, tables: Object.keys(result.tables).length }));
}
(async () => {
  const [mode, source, destination] = process.argv.slice(2);
  if (mode === '--backup') return snapshot(path.resolve(source), path.resolve(destination));
  if (mode === '--compare') {
    assert.deepEqual(inspect(path.resolve(source)), inspect(path.resolve(destination)), 'SQLite contents differ');
    console.log(JSON.stringify({ status: 'passed', exactTableContentsAndMigrationHistory: true }));
    return;
  }
  if (mode === '--self-test') {
    const dir = path.resolve(source);
    fs.mkdirSync(dir, { recursive: false });
    const file = path.join(dir, 'source.sqlite3');
    const db = new DatabaseSync(file);
    try {
      db.exec('PRAGMA application_id=1095323202; PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0; CREATE TABLE _sqlx_migrations(version INTEGER, success INTEGER, checksum BLOB)');
      const name = fs.readdirSync(path.resolve(__dirname, '../migrations/sqlite')).filter(f => /^\d+_.*\.sql$/.test(f)).sort()[0];
      const checksum = createHash('sha384').update(fs.readFileSync(path.resolve(__dirname, '../migrations/sqlite', name))).digest();
      db.prepare('INSERT INTO _sqlx_migrations VALUES(?,1,?)').run(Number(name.split('_')[0]), checksum);
      db.exec('CREATE TABLE probe(id INTEGER PRIMARY KEY, message TEXT); INSERT INTO probe VALUES(1,\'committed in WAL\')');
      assert.ok(fs.statSync(`${file}-wal`).size > 0);
      const copy = path.join(dir, 'backup.sqlite3');
      await snapshot(file, copy);
      assert.deepEqual(inspect(file), inspect(copy));
      await assert.rejects(() => snapshot(file, copy), /already exists/);
      console.log(JSON.stringify({ status: 'passed', walSnapshotVerified: true, refusesOverwrite: true }));
    } finally { db.close(); }
    return;
  }
  throw new Error('Select --backup <source> <new-destination>, --compare <first> <second> or --self-test <new-directory>');
})().catch(error => { console.error(error.message); process.exitCode = 1; });
