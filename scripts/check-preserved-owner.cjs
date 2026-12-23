// Read-only deployment proof. Never prints login, password PHC, tokens or table rows.
const { DatabaseSync } = require('node:sqlite');
const { createHash } = require('node:crypto');
const fs = require('node:fs');
const assert = require('node:assert/strict');
if (!process.env.BOY_SCOUT_VERIFY_SESSION) throw new Error('Use invoke-verify.ps1');
const [database, manifestFile] = process.argv.slice(2);
const before = JSON.parse(fs.readFileSync(manifestFile, 'utf8'));
const db = new DatabaseSync(database, { readOnly: true, timeout: 5000 });
try {
  for (const table of ['owner_account', '_sqlx_migrations']) {
    const query = db.prepare(`SELECT * FROM "${table}"`);
    query.setReadBigInts(true);
    const rows = query.all().map(row => JSON.stringify(row, (_, value) => typeof value === 'bigint' ? { int64: value.toString() } : value instanceof Uint8Array ? { blob: Buffer.from(value).toString('hex') } : value)).sort();
    const current = { count: rows.length, sha256: createHash('sha256').update(JSON.stringify(rows)).digest('hex') };
    assert.deepEqual(current, before.tables[table], `${table} changed during update`);
  }
  console.log(JSON.stringify({ status: 'passed', ownerAccountAndPasswordUnchanged: true, migrationHistoryUnchanged: true }));
} finally { db.close(); }
