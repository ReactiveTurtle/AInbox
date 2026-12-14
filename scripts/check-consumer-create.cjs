// Independent SQL/HTTP diagnostic, not execution of Rust/SQLx/LocalAdmin handlers.
const assert = require('node:assert/strict');
const { DatabaseSync } = require('node:sqlite');
const { createServer, request } = require('node:http');
const { readFileSync, mkdirSync, writeFileSync } = require('node:fs');
const { join, resolve } = require('node:path');
const { createHash, randomBytes, randomUUID } = require('node:crypto');
const { Worker, isMainThread, parentPort, workerData } = require('node:worker_threads');
if (!process.env.BOY_SCOUT_VERIFY_SESSION) throw new Error('Run through invoke-verify.ps1.');
const root = resolve(__dirname, '..');
const names = ['202611240001_inbox.sql', '202612080001_inbox_requests.sql',
  '202612110001_integrations.sql', '202612110002_integration_events.sql',
  '202612130001_inbox_clients.sql', '202612140001_inbox_client_creations.sql'];
const assets = Object.fromEntries([...names.map(n => `migrations/sqlite/${n}`),
  'src/sqlite/insert_inbox_client.sql', 'src/sqlite/admit_inbox_client_creation.sql']
  .map(path => [path, readFileSync(join(root, path), 'utf8')]));
const insertClient = assets['src/sqlite/insert_inbox_client.sql'];
const admitCreation = assets['src/sqlite/admit_inbox_client_creation.sql'];
const canonical = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/;
function open(file = ':memory:') {
  const db = new DatabaseSync(file, { enableForeignKeyConstraints: true, allowExtension: false });
  db.exec('PRAGMA busy_timeout=5000');
  return db;
}
function migrate(db, list = names) { for (const name of list) db.exec(assets[`migrations/sqlite/${name}`]); }
function seed(db) { db.exec("INSERT INTO consumers(id,name,inbox,key_hash,can_read,can_publish) VALUES(1,'Source','one',randomblob(32),1,1)"); }
const draft = { name: 'Channel', grants: [{ inbox: 'one', canMarkRead: false }] };
const count = (db, table) => db.prepare(`SELECT count(*) AS n FROM ${table}`).get().n;
function admit(db, id, body = draft) {
  if (!canonical.test(id ?? '')) return { status: 400, body: { error: 'invalid_idempotency_key' } };
  let tx = false;
  try {
    db.exec('BEGIN IMMEDIATE'); tx = true;
    if (db.prepare('SELECT 1 FROM inbox_client_creations WHERE request_id=?').get(id)) {
      db.exec('ROLLBACK'); tx = false;
      return { status: 409, body: { error: 'creation_already_admitted' } };
    }
    const token = `ainbox_${randomBytes(32).toString('hex')}`;
    const clientId = db.prepare(insertClient).get(body.name, createHash('sha256').update(token).digest(), Date.now()).id;
    if (!db.prepare(admitCreation).get(id, clientId)) throw new Error('Admission conflict');
    for (const grant of body.grants) {
      db.prepare('INSERT INTO inbox_client_grants(client_id,inbox,can_mark_read) VALUES(?,?,?)').run(clientId, grant.inbox, Number(grant.canMarkRead));
    }
    db.exec('COMMIT'); tx = false;
    return { status: 201, body: { id: clientId, token } };
  } catch {
    if (tx) db.exec('ROLLBACK');
    return { status: 503, body: { error: 'unconfirmed' } };
  }
}

if (!isMainThread) {
  const db = open(workerData.file);
  parentPort.once('message', () => {
    try { parentPort.postMessage({ status: admit(db, workerData.requestId).status }); }
    finally { db.close(); parentPort.close(); }
  });
  parentPort.postMessage({ ready: true });
} else {
  (async () => {
    const output = join(root, 'artifacts/consumer-create', randomUUID());
    mkdirSync(output, { recursive: true });
    const file = join(output, 'fixture.sqlite3');
    let db = open(file), server;
    const checks = [];
    const check = async (name, action) => { await action(); checks.push(name); };
    let stage = 'schema';
    let failed = false;
    try {
      migrate(db); seed(db); db.exec('PRAGMA journal_mode=WAL');
      await check('additive migration preserves prior client hashes/grants and stores no response secret', () => {
        const old = open();
        try {
          migrate(old, names.slice(0, -1)); seed(old);
          old.exec("INSERT INTO inbox_clients(id,name,key_hash,created_at_millis) VALUES(10,'Old',zeroblob(32),123); INSERT INTO inbox_client_grants VALUES(10,'one',1)");
          old.exec(assets[`migrations/sqlite/${names.at(-1)}`]);
          assert.equal(count(old, 'inbox_client_creations'), 0);
          assert.equal(old.prepare('SELECT created_at_millis FROM inbox_clients').get().created_at_millis, 123);
          assert.equal(count(old, 'inbox_client_grants'), 1);
          assert.deepEqual(old.prepare('PRAGMA table_info(inbox_client_creations)').all().map(row => row.name), ['request_id', 'client_id']);
        } finally { old.close(); }
      });
      await check('SQLite constraint rejects noncanonical/duplicate IDs and unknown client references', () => {
        const legacy = db.prepare(insertClient).get('Internal', Buffer.alloc(32, 0x11), 1).id;
        for (const bad of ['', 'not-a-uuid', '00000000-0000-1000-8000-000000000000', '00000000-0000-4000-c000-000000000000', 'AAAAAAAA-0000-4000-8000-000000000000']) {
          assert.throws(() => db.prepare(admitCreation).get(bad, legacy), /CHECK constraint failed/);
        }
        assert.throws(() => db.prepare(admitCreation).get(randomUUID(), 999999), /FOREIGN KEY constraint failed/);
      });
      stage = 'rollback';
      let committedId;
      await check('failed grants roll back the client, hash and creation record; same ID may then commit', () => {
        const baseline = count(db, 'inbox_clients');
        committedId = randomUUID();
        db.exec("CREATE TRIGGER reject_fixture_grant BEFORE INSERT ON inbox_client_grants BEGIN SELECT RAISE(ABORT,'fixture'); END");
        assert.equal(admit(db, committedId).status, 503);
        assert.equal(count(db, 'inbox_clients'), baseline);
        assert.equal(count(db, 'inbox_client_creations'), 0);
        db.exec('DROP TRIGGER reject_fixture_grant');
        const first = admit(db, committedId);
        assert.equal(first.status, 201);
        const stored = db.prepare('SELECT key_hash FROM inbox_clients WHERE id=?').get(first.body.id).key_hash;
        assert.ok(Buffer.from(stored).equals(createHash('sha256').update(first.body.token).digest()));
        assert.equal(admit(db, committedId).status, 409);
      });
      await check('same ID cannot create/change/reveal a key after revocation; UNIQUE remains a final fence', () => {
        const baseline = count(db, 'inbox_clients');
        assert.deepEqual(admit(db, committedId, { name: 'Other', grants: [] }), { status: 409, body: { error: 'creation_already_admitted' } });
        db.prepare('UPDATE inbox_clients SET revoked_at_millis=1 WHERE id=(SELECT client_id FROM inbox_client_creations WHERE request_id=?)').run(committedId);
        assert.equal(admit(db, committedId).status, 409);
        db.exec('BEGIN IMMEDIATE');
        try {
          const extra = db.prepare(insertClient).get('Tentative', Buffer.alloc(32, 0x22), 2).id;
          assert.equal(db.prepare(admitCreation).get(committedId, extra), undefined);
        } finally { db.exec('ROLLBACK'); }
        assert.equal(count(db, 'inbox_clients'), baseline);
        assert.throws(() => db.prepare('DELETE FROM inbox_clients WHERE id=(SELECT client_id FROM inbox_client_creations WHERE request_id=?)').run(committedId), /FOREIGN KEY constraint failed/);
      });
      stage = 'concurrent-connections';
      let raceId;
      await check('two independent SQLite worker connections have one creation winner', async () => {
        raceId = randomUUID();
        const before = count(db, 'inbox_clients');
        const workers = [0, 1].map(() => new Worker(__filename, { workerData: { file, requestId: raceId } }));
        let timer;
        let ready = 0;
        try {
          const statuses = await Promise.race([
            Promise.all(workers.map(worker => new Promise((resolve, reject) => {
              worker.on('error', reject);
              worker.on('message', value => {
                if (value.ready) { if (++ready === workers.length) workers.forEach(worker => worker.postMessage('go')); }
                else resolve(value.status);
              });
              worker.on('exit', code => { if (code !== 0) reject(new Error('Fixture worker failed')); });
            }))),
            new Promise((_, reject) => { timer = setTimeout(() => reject(new Error('Fixture worker timeout')), 15000); }),
          ]);
          assert.deepEqual(statuses.sort(), [201, 409]);
          assert.equal(count(db, 'inbox_clients'), before + 1);
        } finally { clearTimeout(timer); await Promise.all(workers.map(worker => worker.terminate())); }
      });
      stage = 'reopen';
      await check('reopening the actual fixture file preserves duplicate admission without plaintext tokens', () => {
        const before = count(db, 'inbox_clients'); db.close(); db = open(file);
        assert.equal(admit(db, raceId).status, 409);
        assert.equal(count(db, 'inbox_clients'), before);
        assert.equal(db.prepare('PRAGMA foreign_key_check').all().length, 0);
      });
      stage = 'http-lost-receipt';
      await check('HTTP lost response and repeated same header/payload create one client; repeat is 409 with no secret', async () => {
        let drop = true;
        server = createServer(async (req, res) => {
          try {
            let body = ''; for await (const chunk of req) body += chunk;
            const headerCount = req.rawHeaders.filter((_, index) => index % 2 === 0 && req.rawHeaders[index].toLowerCase() === 'idempotency-key').length;
            const result = headerCount === 1 ? admit(db, req.headers['idempotency-key'], JSON.parse(body)) : { status: 400, body: {} };
            if (drop && result.status === 201) { drop = false; res.destroy(); return; }
            res.writeHead(result.status, { 'content-type': 'application/json', 'cache-control': 'no-store' }); res.end(JSON.stringify(result.body));
          } catch { res.writeHead(500); res.end(); }
        });
        await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
        const port = server.address().port;
        const requestId = randomUUID();
        const call = (id, body) => new Promise((resolve, reject) => {
          const req = request({ hostname: '127.0.0.1', port, path: '/admin/consumers', method: 'POST', agent: false,
            headers: { 'content-type': 'application/json', 'idempotency-key': id }, signal: AbortSignal.timeout(5000) }, response => {
            let data = ''; response.on('data', chunk => { data += chunk; });
            response.on('error', reject); response.on('end', () => resolve({ status: response.statusCode, body: JSON.parse(data) }));
          }); req.on('error', reject); req.end(JSON.stringify(body));
        });
        const before = count(db, 'inbox_clients');
        await assert.rejects(call(requestId, draft));
        assert.equal(count(db, 'inbox_clients'), before + 1);
        assert.deepEqual(await call(requestId, draft), { status: 409, body: { error: 'creation_already_admitted' } });
        assert.equal((await call(requestId, { name: 'Changed', grants: [] })).status, 409);
        assert.equal(count(db, 'inbox_clients'), before + 1);
      });
    } catch (error) {
      failed = true;
      console.error(`FAIL: consumer create diagnostic at ${stage} (${error.code ?? error.name}); values redacted`);
    } finally {
      if (server) await new Promise(resolve => { server.close(resolve); server.closeAllConnections(); });
      db.close();
      writeFileSync(join(output, 'receipt.json'), JSON.stringify({ status: failed ? 'failed' : 'passed',
        scope: 'independent Node SQLite/fixed SQL/HTTP fixture, NOT Rust/SQLx/LocalAdmin/UI runtime', stage, checks,
        node: process.version, checkedAt: new Date().toISOString(), session: process.env.BOY_SCOUT_VERIFY_SESSION,
        assets: Object.entries(assets).map(([path, text]) => ({ path, sha256: createHash('sha256').update(text).digest('hex') })) }, null, 2));
      console.log(`${failed ? 'FAIL' : 'PASS'}: ${checks.length} SQL/HTTP creation diagnostic checks. Receipt: ${join(output, 'receipt.json')}`);
      if (failed) process.exitCode = 1;
    }
  })().catch(() => { console.error('Creation diagnostic could not initialize/clean up; values redacted.'); process.exitCode = 1; });
}
