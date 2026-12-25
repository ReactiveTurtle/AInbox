//! Only known messages in the already-bound private chat. No history enumeration.
use super::{Journal, storage};
use crate::Error;
use rusqlite::{Transaction, params};

pub(super) const SCHEMA: &str = "
CREATE TABLE question_message_cleanup(message_id INTEGER PRIMARY KEY CHECK(message_id>0),
 entry_id INTEGER NOT NULL REFERENCES question_drafts(entry_id),due_at_millis INTEGER NOT NULL,
 retry_at_millis INTEGER NOT NULL DEFAULT 0,
 status TEXT NOT NULL DEFAULT 'pending' CHECK(status IN('pending','deleted','blocked')));
INSERT INTO question_message_cleanup(message_id,entry_id,due_at_millis)
 SELECT message_id,entry_id,0 FROM question_notices WHERE status='sent' AND message_id IS NOT NULL;
PRAGMA user_version=7;";

pub(super) fn stage(tx: &Transaction<'_>, entry: i64, message: i64, due: i64) -> Result<(), Error> {
    tx.execute("INSERT INTO question_message_cleanup(message_id,entry_id,due_at_millis) VALUES(?1,?2,?3) ON CONFLICT(message_id) DO NOTHING",
        params![message,entry,due]).map_err(storage)?;
    Ok(())
}

pub(super) fn stage_parts(tx: &Transaction<'_>, entry: i64) -> Result<(), Error> {
    tx.execute("INSERT INTO question_message_cleanup(message_id,entry_id,due_at_millis) SELECT message_id,entry_id,0 FROM parts WHERE entry_id=?1 AND status='sent' AND message_id IS NOT NULL ON CONFLICT(message_id) DO NOTHING", [entry]).map_err(storage)?;
    tx.execute(
        "UPDATE parts SET status='cancelled' WHERE entry_id=?1 AND status='pending'",
        [entry],
    )
    .map_err(storage)?;
    Ok(())
}

impl Journal {
    pub async fn next_question_message_deadline(&self) -> Result<Option<i64>, Error> {
        self.call(|db| {
            db.query_row("SELECT max(min(max(due_at_millis,retry_at_millis)),(SELECT bot_not_before_millis FROM adapter)) FROM question_message_cleanup WHERE status='pending'", [], |r| r.get(0)).map_err(storage)
        }).await
    }

    pub async fn due_question_messages(&self, now: i64) -> Result<Vec<i64>, Error> {
        self.call(move |db| {
            let mut query = db.prepare("SELECT message_id FROM question_message_cleanup WHERE status='pending' AND due_at_millis<=?1 AND retry_at_millis<=?1 ORDER BY due_at_millis,message_id LIMIT 100").map_err(storage)?;
            query.query_map([now], |r| r.get(0)).map_err(storage)?.collect::<Result<Vec<_>,_>>().map_err(storage)
        }).await
    }

    pub async fn question_message_deleted(&self, message: i64, deleted: bool) -> Result<(), Error> {
        self.call(move |db| {
            let tx = db.transaction().map_err(storage)?;
            tx.execute(
                "UPDATE question_message_cleanup SET status=?2 WHERE message_id=?1",
                params![message, if deleted { "deleted" } else { "blocked" }],
            )
            .map_err(storage)?;
            if deleted {
                tx.execute(
                    "UPDATE parts SET status='cleaned' WHERE message_id=?1 AND status='sent'",
                    [message],
                )
                .map_err(storage)?;
            }
            tx.commit().map_err(storage)
        })
        .await
    }

    pub async fn defer_question_message(&self, message: i64) -> Result<(), Error> {
        let retry = crate::now_millis()?
            .checked_add(2000)
            .ok_or(Error::Configuration)?;
        self.call(move |db| {
            db.execute(
                "UPDATE question_message_cleanup SET retry_at_millis=?2 WHERE message_id=?1",
                params![message, retry],
            )
            .map_err(storage)?;
            Ok(())
        })
        .await
    }

    pub async fn retire_question_parts(&self, entry: i64) -> Result<(), Error> {
        self.call(move |db| {
            let tx = db.transaction().map_err(storage)?;
            stage_parts(&tx, entry)?;
            tx.commit().map_err(storage)
        })
        .await
    }
}
