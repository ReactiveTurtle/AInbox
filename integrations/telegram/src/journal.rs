use crate::{Entry, Error, ItemState, Status};
mod question_cleanup;
mod question_notices;
mod questions;
mod read_dismissal;
pub(super) mod replies;
pub mod test_delivery;
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use std::{
    fs::{File, OpenOptions},
    path::Path,
};
use tokio_rusqlite::Connection;

const APPLICATION_ID: i64 = 0x5447_4331;
const SUPPORTED_VERSIONS: &[i64] = &[1, 2, 3, 4, 5, 6, 7, 8, 9];
const SCHEMA: &str = "
CREATE TABLE adapter(binding TEXT NOT NULL,enabled INTEGER NOT NULL CHECK(enabled IN(0,1)),cutoff INTEGER NOT NULL);
CREATE TABLE items(id INTEGER PRIMARY KEY,content TEXT,obsolete INTEGER NOT NULL CHECK(obsolete IN(0,1)));
CREATE TABLE parts(entry_id INTEGER NOT NULL REFERENCES items(id),ordinal INTEGER NOT NULL,text TEXT NOT NULL,
 status TEXT NOT NULL CHECK(status IN('pending','sending','sent','unknown','rejected','cancelled','cleaned')),
 message_id INTEGER CHECK(message_id>0),PRIMARY KEY(entry_id,ordinal));
PRAGMA application_id=1413956401;
PRAGMA user_version=1;";

pub(crate) struct Part {
    pub entry_id: i64,
    pub ordinal: i64,
    pub text: String,
    pub message_id: Option<i64>,
    pub markup: Option<serde_json::Value>,
    pub view_key: Option<String>,
    pub read: bool,
}
pub(crate) struct Journal {
    connection: Connection,
    _owner: File,
}
fn storage(_: rusqlite::Error) -> Error {
    Error::Storage
}

pub(crate) fn owner(path: &Path, expected_name: &str) -> Result<File, Error> {
    if !path.is_absolute() || path.file_name().and_then(|n| n.to_str()) != Some(expected_name) {
        return Err(Error::Configuration);
    }
    for ancestor in path.ancestors() {
        if let Ok(metadata) = std::fs::symlink_metadata(ancestor) {
            if metadata.file_type().is_symlink() {
                return Err(Error::Configuration);
            }
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                if metadata.file_attributes() & 0x400 != 0 {
                    return Err(Error::Configuration);
                }
            }
        }
    }
    let lock_path = path.with_extension("lock");
    if std::fs::symlink_metadata(&lock_path).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(Error::Configuration);
    }
    let owner = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(lock_path)
        .map_err(|_| Error::Storage)?;
    owner.try_lock().map_err(|_| Error::AlreadyRunning)?;
    Ok(owner)
}

impl Journal {
    pub async fn open(path: &Path, binding: String) -> Result<Self, Error> {
        let owner = owner(path, "telegram-consumer.sqlite3")?;
        let connection = Connection::open(path).await.map_err(|_| Error::Storage)?;
        let journal = Self {
            connection,
            _owner: owner,
        };
        let result = journal
            .call(move |db| {
                let sqlite_version: String = db
                    .query_row("SELECT sqlite_version()", [], |r| r.get(0))
                    .map_err(storage)?;
                let version_parts: Vec<u32> = sqlite_version
                    .split('.')
                    .map(str::parse)
                    .collect::<Result<_, _>>()
                    .map_err(|_| Error::Storage)?;
                if version_parts.as_slice() < [3, 51, 3].as_slice() {
                    return Err(Error::Storage);
                }
                let tx = db
                    .transaction_with_behavior(TransactionBehavior::Immediate)
                    .map_err(storage)?;
                let id: i64 = tx
                    .query_row("PRAGMA application_id", [], |r| r.get(0))
                    .map_err(storage)?;
                let version: i64 = tx
                    .query_row("PRAGMA user_version", [], |r| r.get(0))
                    .map_err(storage)?;
                if id == 0 && version == 0 {
                    let count: i64 = tx
                        .query_row(
                            "SELECT count(*) FROM sqlite_schema WHERE name NOT LIKE 'sqlite_%'",
                            [],
                            |r| r.get(0),
                        )
                        .map_err(storage)?;
                    if count != 0 {
                        return Err(Error::ForeignState);
                    }
                    tx.execute_batch(SCHEMA).map_err(storage)?;
                    tx.execute("INSERT INTO adapter VALUES(?1,0,0)", [&binding])
                        .map_err(storage)?;
                } else if id != APPLICATION_ID || !SUPPORTED_VERSIONS.contains(&version) {
                    return Err(Error::ForeignState);
                }
                let saved: String = tx
                    .query_row("SELECT binding FROM adapter", [], |r| r.get(0))
                    .map_err(storage)?;
                let count: i64 = tx
                    .query_row("SELECT count(*) FROM adapter", [], |r| r.get(0))
                    .map_err(storage)?;
                if saved != binding || count != 1 {
                    return Err(Error::ForeignState);
                }
                if version<2 {
                    // This is the external adapter's own history, never core _sqlx_migrations.
                    tx.execute_batch("ALTER TABLE adapter ADD COLUMN send_not_before_millis INTEGER NOT NULL DEFAULT 0;
                        ALTER TABLE adapter ADD COLUMN bot_not_before_millis INTEGER NOT NULL DEFAULT 0;
                        ALTER TABLE adapter ADD COLUMN last_attempt_entry INTEGER NOT NULL DEFAULT 0;
                        PRAGMA user_version=2;").map_err(storage)?;
                }
                if version < 3 {
                    tx.execute_batch(test_delivery::SCHEMA).map_err(storage)?;
                }
                if version < 4 { tx.execute_batch(replies::SCHEMA).map_err(storage)?; }
                if version < 5 { tx.execute_batch(questions::SCHEMA).map_err(storage)?; }
                if version < 6 { tx.execute_batch(question_notices::SCHEMA).map_err(storage)?; }
                if version < 7 { tx.execute_batch(question_cleanup::SCHEMA).map_err(storage)?; }
                if version < 8 { tx.execute_batch("ALTER TABLE question_drafts ADD COLUMN project_context TEXT; PRAGMA user_version=8;").map_err(storage)?; }
                if version < 9 { tx.execute_batch(read_dismissal::SCHEMA).map_err(storage)?; }
                // Ambiguous started requests are NEVER reset to pending after a crash/restart.
                let recovered=tx.execute(
                    "UPDATE parts SET status='unknown' WHERE status='sending'",
                    [],
                )
                .map_err(storage)?;
                let recovered_tests = tx.execute("UPDATE test_sends SET outcome='unknown' WHERE outcome='sending'", []).map_err(storage)?;
                let recovered_notices = tx.execute("UPDATE question_notices SET status='unknown' WHERE status='sending'", []).map_err(storage)?;
                if recovered + recovered_tests + recovered_notices > 0 {
                    tx.execute("UPDATE adapter SET send_not_before_millis=max(send_not_before_millis,?1)",[crate::now_millis()?.checked_add(1100).ok_or(Error::Configuration)?]).map_err(storage)?;
                }
                tx.commit().map_err(storage)?;
                db.execute_batch(
                    "PRAGMA foreign_keys=ON;PRAGMA journal_mode=WAL;PRAGMA synchronous=FULL;",
                )
                .map_err(storage)?;
                Ok(())
            })
            .await;
        if let Err(error) = result {
            journal.close().await?;
            return Err(error);
        }
        Ok(journal)
    }
    async fn call<T: Send + 'static>(
        &self,
        action: impl FnOnce(&mut rusqlite::Connection) -> Result<T, Error> + Send + 'static,
    ) -> Result<T, Error> {
        self.connection.call(action).await.map_err(|e| match e {
            tokio_rusqlite::Error::Error(e) => e,
            _ => Error::Storage,
        })
    }
    pub async fn set_enabled(&self, enabled: bool, now: i64) -> Result<(), Error> {
        self.call(move |db| {
            let tx = db
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(storage)?;
            if enabled {
                tx.execute(
                    "UPDATE adapter SET enabled=1,cutoff=?1 WHERE enabled=0",
                    [now],
                )
                .map_err(storage)?;
            } else {
                tx.execute("UPDATE adapter SET enabled=0", [])
                    .map_err(storage)?;
                tx.execute(
                    "UPDATE parts SET status='cancelled' WHERE status='pending'",
                    [],
                )
                .map_err(storage)?;
            }
            tx.commit().map_err(storage)
        })
        .await
    }
    pub async fn observe(&self, entry: &Entry) -> Result<(), Error> {
        let id = entry.id;
        let active = entry.state == ItemState::Active && entry.read_at_millis.is_none();
        let read = entry.read_at_millis;
        let content = entry.content();
        let parts = if active && (entry.informational() || entry.question.is_some()) {
            entry.parts()
        } else {
            Vec::new()
        };
        let created = entry.created_at_millis;
        let reply_allowed = active
            && entry.completion.is_some()
            && entry.available_actions.iter().any(|kind| kind == "newTask");
        let question_content = entry
            .question
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .map_err(|_| Error::InvalidResponse)?;
        let question_grant = active
            && entry.question.is_some()
            && entry
                .available_actions
                .iter()
                .any(|kind| kind == "answerQuestion");
        let session_title = entry.session_title.clone();
        let project_context = entry
            .project_context
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .map_err(|_| Error::InvalidResponse)?;
        self.call(move |db| {
            let tx = db
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(storage)?;
            let previous: Option<(Option<String>, bool,Option<String>)> = tx
                .query_row(
                    "SELECT content,obsolete,question_content FROM items WHERE id=?1",
                    [id],
                    |r| Ok((r.get(0)?, r.get(1)?,r.get(2)?)),
                )
                .optional()
                .map_err(storage)?;
            if !active {
                tx.execute(
                    "INSERT INTO items(id,content,obsolete) VALUES(?1,NULL,1) ON CONFLICT(id) DO UPDATE SET obsolete=1,reply_allowed=0",
                    [id],
                )
                .map_err(storage)?;
                tx.execute(
                    "UPDATE parts SET status='cancelled' WHERE entry_id=?1 AND status='pending'",
                    [id],
                )
                .map_err(storage)?;
            } else if let Some((saved, _,saved_question)) = previous {
                if saved.as_ref().is_some_and(|s| s != &content) {
                    return Err(Error::ContentConflict);
                }
                if saved_question.is_some()&&saved_question!=question_content{return Err(Error::ContentConflict);}
                if saved_question.is_none(){tx.execute("UPDATE items SET question_content=?2 WHERE id=?1",params![id,question_content]).map_err(storage)?;}
                if saved.is_none() {
                    tx.execute(
                        "UPDATE items SET content=?2 WHERE id=?1",
                        params![id, content],
                    )
                    .map_err(storage)?;
                }
                // Existing/tombstoned entries never acquire another delivery on a later pass.
            } else {
                tx.execute("INSERT INTO items(id,content,obsolete,question_content) VALUES(?1,?2,0,?3)", params![id, content,question_content])
                    .map_err(storage)?;
                let eligible: bool = tx
                    .query_row(
                        "SELECT enabled=1 AND ?1>cutoff FROM adapter",
                        [created],
                        |r| r.get(0),
                    )
                    .map_err(storage)?;
                if eligible {
                    for (ordinal, text) in parts.iter().enumerate() {
                        tx.execute(
                            "INSERT INTO parts VALUES(?1,?2,?3,'pending',NULL)",
                            params![id, ordinal as i64, text],
                        )
                        .map_err(storage)?;
                    }
                    questions::create(&tx,id,question_content.as_deref(),parts.len(),session_title.as_deref(),project_context.as_deref(),question_grant)?;
                }
            }
            tx.execute("UPDATE items SET reply_allowed=?2 WHERE id=?1", params![id,reply_allowed]).map_err(storage)?;
            if let Some(timestamp)=read { read_dismissal::observe(&tx,id,timestamp)?; }
            else { questions::invalidate(&tx,id,active,question_grant)?; }
            tx.commit().map_err(storage)
        })
        .await
    }
    async fn parts(&self, cleanup: bool) -> Result<Vec<Part>, Error> {
        self.call(move |db| {
            let mut query = db.prepare(if cleanup {
                "SELECT p.entry_id,p.ordinal,p.text,p.message_id,i.read_at_millis IS NOT NULL FROM parts p JOIN items i ON i.id=p.entry_id WHERE i.obsolete=1 AND p.status='sent' ORDER BY p.entry_id,p.ordinal"
            } else {
                "SELECT p.entry_id,p.ordinal,p.text,p.message_id,i.read_at_millis IS NOT NULL FROM parts p JOIN items i ON i.id=p.entry_id WHERE i.obsolete=0 AND p.status='pending' AND (SELECT enabled FROM adapter)=1 AND NOT EXISTS(SELECT 1 FROM parts b WHERE b.entry_id=p.entry_id AND b.ordinal<p.ordinal AND b.status!='sent') ORDER BY CASE WHEN p.entry_id>(SELECT last_attempt_entry FROM adapter) THEN 0 ELSE 1 END,p.entry_id,p.ordinal"
            }).map_err(storage)?;
            query.query_map([], |r| Ok(Part { entry_id:r.get(0)?, ordinal:r.get(1)?, text:r.get(2)?, message_id:r.get(3)?,markup:None,view_key:None,read:r.get(4)? })).map_err(storage)?.collect::<Result<Vec<_>, _>>().map_err(storage)
        }).await
    }
    pub async fn cleanup(&self) -> Result<Vec<Part>, Error> {
        self.parts(true).await
    }
    pub async fn pending(&self) -> Result<Vec<Part>, Error> {
        let mut parts = self.parts(false).await?;
        for part in &mut parts {
            if let Some(view) = self.question_view(part.entry_id, part.ordinal).await? {
                part.text = view.text;
                part.markup = Some(view.markup);
                part.view_key = Some(view.key);
            }
        }
        Ok(parts)
    }
    pub async fn begin(&self, id: i64, ordinal: i64, now: i64) -> Result<bool, Error> {
        self.call(move |db| {
            let until=now.checked_add(1100).ok_or(Error::Configuration)?;
            let tx=db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(storage)?;
            let changed = tx.execute("UPDATE parts SET status='sending' WHERE entry_id=?1 AND ordinal=?2 AND status='pending' AND (SELECT enabled=1 AND send_not_before_millis<=?3 AND bot_not_before_millis<=?3 FROM adapter) AND (SELECT obsolete FROM items WHERE id=?1)=0 AND NOT EXISTS(SELECT 1 FROM parts WHERE entry_id=?1 AND ordinal<?2 AND status!='sent')", params![id, ordinal,now]).map_err(storage)?;
            if changed==1 { tx.execute("UPDATE adapter SET send_not_before_millis=?1,last_attempt_entry=?2",params![until,id]).map_err(storage)?; }
            tx.commit().map_err(storage)?;
            Ok(changed == 1)
        }).await
    }
    pub async fn deadlines(&self) -> Result<(i64, i64), Error> {
        self.call(|db| {
            db.query_row(
                "SELECT send_not_before_millis,bot_not_before_millis FROM adapter",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(storage)
        })
        .await
    }
    pub async fn defer_bot(&self, seconds: i64, part: Option<(i64, i64)>) -> Result<i64, Error> {
        let until = crate::now_millis()?
            .checked_add(
                seconds
                    .checked_mul(1000)
                    .filter(|n| *n > 0)
                    .ok_or(Error::InvalidResponse)?,
            )
            .ok_or(Error::InvalidResponse)?;
        self.call(move|db|{
            let tx=db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(storage)?;
            tx.execute("UPDATE adapter SET bot_not_before_millis=max(bot_not_before_millis,?1),send_not_before_millis=max(send_not_before_millis,?2)",params![until,crate::now_millis()?.checked_add(1100).ok_or(Error::Configuration)?]).map_err(storage)?;
            if let Some((id,ordinal))=part
                && tx.execute("UPDATE parts SET status='pending' WHERE entry_id=?1 AND ordinal=?2 AND status='sending'",params![id,ordinal]).map_err(storage)?!=1 {return Err(Error::Storage);}
            let saved=tx.query_row("SELECT bot_not_before_millis FROM adapter",[],|r|r.get(0)).map_err(storage)?;
            tx.commit().map_err(storage)?;Ok(saved)
        }).await
    }
    pub async fn sent(&self, id: i64, ordinal: i64, message_id: i64) -> Result<(), Error> {
        self.call(move |db| {
            let tx=db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(storage)?;
            let changed = tx.execute("UPDATE parts SET status='sent',message_id=?3 WHERE entry_id=?1 AND ordinal=?2 AND status='sending'", params![id, ordinal, message_id]).map_err(storage)?;
            if changed != 1 { return Err(Error::Storage); }
            tx.execute("UPDATE adapter SET send_not_before_millis=max(send_not_before_millis,?1)",[crate::now_millis()?.checked_add(1100).ok_or(Error::Configuration)?]).map_err(storage)?;
            tx.commit().map_err(storage)
        }).await
    }
    pub async fn failed(&self, id: i64, ordinal: i64, status: &'static str) -> Result<(), Error> {
        self.call(move |db| {
            let tx=db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(storage)?;
            let changed = tx.execute("UPDATE parts SET status=?3 WHERE entry_id=?1 AND ordinal=?2 AND status='sending'", params![id, ordinal, status]).map_err(storage)?;
            if changed != 1 { return Err(Error::Storage); }
            tx.execute("UPDATE adapter SET send_not_before_millis=max(send_not_before_millis,?1)",[crate::now_millis()?.checked_add(1100).ok_or(Error::Configuration)?]).map_err(storage)?;
            tx.commit().map_err(storage)
        }).await
    }
    pub async fn cleaned(&self, id: i64, ordinal: i64) -> Result<(), Error> {
        self.call(move |db| {
            db.execute("UPDATE parts SET status='cleaned' WHERE entry_id=?1 AND ordinal=?2 AND status='sent'", params![id, ordinal]).map_err(storage)?;
            Ok(())
        }).await
    }
    pub async fn status(&self) -> Result<Status, Error> {
        self.call(|db| status_snapshot(db, None)).await
    }
    pub(crate) fn read_status(path: &Path, binding: &str) -> Result<Option<Status>, Error> {
        if !path.exists() {
            return Ok(None);
        }
        let mut db =
            rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
                .map_err(storage)?;
        Ok(Some(status_snapshot(&mut db, Some(binding))?))
    }
    pub async fn close(self) -> Result<(), Error> {
        self.connection.close().await.map_err(|_| Error::Storage)?;
        drop(self._owner);
        Ok(())
    }
}

fn status_snapshot(db: &mut rusqlite::Connection, binding: Option<&str>) -> Result<Status, Error> {
    let tx = db.transaction().map_err(storage)?;
    let id: i64 = tx
        .query_row("PRAGMA application_id", [], |r| r.get(0))
        .map_err(storage)?;
    let version: i64 = tx
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .map_err(storage)?;
    if id != APPLICATION_ID || !SUPPORTED_VERSIONS.contains(&version) {
        return Err(Error::ForeignState);
    }
    if let Some(binding) = binding {
        let saved: String = tx
            .query_row("SELECT binding FROM adapter", [], |r| r.get(0))
            .map_err(storage)?;
        if saved != binding {
            return Err(Error::ForeignState);
        }
    }
    let (enabled, cutoff_millis) = tx
        .query_row("SELECT enabled,cutoff FROM adapter", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .map_err(storage)?;
    let (send_not_before_millis, bot_not_before_millis) = if version >= 2 {
        tx.query_row(
            "SELECT send_not_before_millis,bot_not_before_millis FROM adapter",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(storage)?
    } else {
        (0, 0)
    };
    let count = |state| {
        tx.query_row("SELECT count(*) FROM parts WHERE status=?1", [state], |r| {
            r.get(0)
        })
        .map_err(storage)
    };
    let last_test = if version >= 3 {
        test_delivery::latest(&tx)?
    } else {
        None
    };
    let replies_enabled = version >= 4
        && tx
            .query_row("SELECT replies_enabled FROM adapter", [], |row| {
                row.get::<_, bool>(0)
            })
            .map_err(storage)?;
    let result=Status {enabled,cutoff_millis,pending:count("pending")?,sent:count("sent")?,unknown:count("unknown")?,rejected:count("rejected")?,sending:count("sending")?,send_not_before_millis,bot_not_before_millis,last_test,replies_enabled,
        cleanup:tx.query_row("SELECT count(*) FROM parts p JOIN items i ON i.id=p.entry_id WHERE i.obsolete=1 AND p.status='sent'",[],|r|r.get(0)).map_err(storage)?};
    tx.commit().map_err(storage)?;
    Ok(result)
}
