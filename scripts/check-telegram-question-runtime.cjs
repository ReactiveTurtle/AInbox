// Read-only local diagnostics. No credentials, message text, draft answers or Bot API calls.
const { DatabaseSync } = require('node:sqlite');
const path = require('node:path');
const assert = require('node:assert/strict');
if (!process.env.BOY_SCOUT_VERIFY_SESSION) throw new Error('Use invoke-verify.ps1');
const app = path.resolve(process.argv[2]);
const open = file => new DatabaseSync(file, { readOnly: true, timeout: 5000 });
const journal = open(path.join(app, 'telegram/state/telegram-consumer.sqlite3'));
const core = open(path.join(app, 'ainbox.sqlite3'));
try {
  assert.equal(journal.prepare('PRAGMA application_id').get().application_id, 0x54474331);
  assert.equal(core.prepare('PRAGMA application_id').get().application_id, 0x41494e42);
  const adapter = journal.prepare(`SELECT enabled,replies_enabled,reply_offset,last_reply_update,
    last_question_entry,send_not_before_millis,bot_not_before_millis FROM adapter`).get();
  const questions = journal.prepare(`SELECT q.entry_id AS entryId,q.submitted,q.outcome,q.allowed,
    q.session_title IS NOT NULL AS sessionTitlePresent,i.obsolete
    FROM question_drafts q JOIN items i ON i.id=q.entry_id ORDER BY q.entry_id DESC LIMIT 20`).all();
  const parts = journal.prepare(`SELECT p.entry_id AS entryId,p.ordinal,p.status,p.message_id AS messageId
    FROM parts p WHERE p.entry_id IN (SELECT entry_id FROM question_drafts ORDER BY entry_id DESC LIMIT 20)
    ORDER BY p.entry_id DESC,p.ordinal`).all();
  const callbacks = journal.prepare('SELECT notified,count(*) AS count,max(update_id) AS latestUpdate FROM question_callbacks GROUP BY notified').all();
  const replies = journal.prepare('SELECT state,submitted,count(*) AS count FROM reply_actions GROUP BY state,submitted').all();
  const notices = journal.prepare('SELECT outcome,status,count(*) AS count FROM question_notices GROUP BY outcome,status').all();
  const version = journal.prepare('PRAGMA user_version').get().user_version;
  const cleanup = version >= 7 ? journal.prepare('SELECT status,count(*) AS count,min(due_at_millis) AS earliestDueAtMillis FROM question_message_cleanup GROUP BY status').all() : null;
  const noticeCleanup = version >= 7 ? journal.prepare(`SELECT n.entry_id AS entryId,n.outcome,n.message_id AS messageId,c.status
    FROM question_notices n JOIN question_message_cleanup c ON c.message_id=n.message_id
    WHERE n.status='sent' ORDER BY n.entry_id DESC LIMIT 30`).all() : null;
  const recent = core.prepare(`SELECT notification_id AS entryId,publisher_id AS producerId,
    created_at_millis AS createdAtMillis,obsolete_at_millis AS obsoleteAtMillis,obsolete_reason AS obsoleteReason,
    json_extract(source_ref,'$.sessionId') AS sessionId,json_extract(source_ref,'$.requestId') AS requestId
    FROM integration_items WHERE question IS NOT NULL ORDER BY notification_id DESC LIMIT 20`).all();
  const tracked = core.prepare(`SELECT obsolete_at_millis IS NOT NULL AS obsolete,obsolete_reason AS obsoleteReason
    FROM integration_items WHERE notification_id=?`);
  for (const question of questions) question.core = tracked.get(question.entryId) ?? null;
  let addressedQuestion;
  if (process.argv[3]) {
    assert.match(process.argv[3], /^ses_[A-Za-z0-9_-]+$/);
    const marker = process.argv[4] ?? 'R050'; assert.ok(marker.length > 0 && marker.length <= 128);
    addressedQuestion = core.prepare(`SELECT notification_id AS entryId,
      json_extract(source_ref,'$.requestId') AS requestId FROM integration_items
      WHERE json_extract(source_ref,'$.sessionId')=? AND question IS NOT NULL AND instr(question,?)>0
      ORDER BY notification_id DESC LIMIT 1`).get(process.argv[3], marker) ?? null;
  }
  console.log(JSON.stringify({ status: 'read-only-diagnostic', observedAtMillis: Date.now(),
    journalVersion: version,
    adapter, questions, parts, callbacks, replies, notices, cleanup, noticeCleanup, recentCoreQuestions: recent, addressedQuestion,
    workingWrites: 0, botCalls: 0, nativeWrites: 0 }));
} finally {
  journal.close(); core.close();
}
