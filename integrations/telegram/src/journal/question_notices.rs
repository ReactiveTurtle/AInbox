use super::{Journal, storage};
use crate::{
    Error,
    http::SendResult,
    presentation::{ProjectContext, QuestionContext},
    questions::{Draft, Question},
};
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};

pub(super) const SCHEMA: &str = "
ALTER TABLE question_drafts ADD COLUMN session_title TEXT;
CREATE TABLE question_notices(entry_id INTEGER NOT NULL REFERENCES question_drafts(entry_id),
 outcome TEXT NOT NULL CHECK(outcome IN('accepted','stale','rejected','unknown')),
 status TEXT NOT NULL CHECK(status IN('pending','sending','sent','unknown','rejected')),
 message_id INTEGER CHECK(message_id>0),PRIMARY KEY(entry_id,outcome));
PRAGMA user_version=6;";

pub(crate) struct Notice {
    pub entry: i64,
    pub outcome: String,
    pub text: String,
}
struct SavedNotice {
    entry: i64,
    outcome: String,
    question: String,
    draft: String,
    session_title: Option<String>,
    project_context: Option<String>,
}

pub(super) fn stage(tx: &Transaction<'_>, entry: i64, outcome: &str) -> Result<(), Error> {
    if matches!(outcome, "stale" | "rejected" | "unknown") {
        tx.execute("INSERT INTO question_notices(entry_id,outcome,status) VALUES(?1,?2,'pending') ON CONFLICT(entry_id,outcome) DO NOTHING",
            params![entry,outcome]).map_err(storage)?;
    }
    Ok(())
}

impl Journal {
    pub async fn next_question_notice(&self) -> Result<Option<Notice>, Error> {
        self.call(|db| {
            let tx=db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(storage)?;
            let saved: Option<SavedNotice>=tx.query_row(
                 "SELECT n.entry_id,n.outcome,q.question,q.draft,q.session_title,q.project_context FROM question_notices n JOIN question_drafts q ON q.entry_id=n.entry_id JOIN items i ON i.id=n.entry_id WHERE n.status='pending' AND n.outcome!='accepted' AND i.read_at_millis IS NULL ORDER BY n.entry_id,n.rowid LIMIT 1",
                [],|r|Ok(SavedNotice{entry:r.get(0)?,outcome:r.get(1)?,question:r.get(2)?,draft:r.get(3)?,session_title:r.get(4)?,project_context:r.get(5)?})).optional().map_err(storage)?;
            let Some(SavedNotice{entry,outcome,question,draft,session_title,project_context})=saved else{return Ok(None)};
            let question:Question=serde_json::from_str(&question).map_err(|_|Error::ForeignState)?;
            let draft:Draft=serde_json::from_str(&draft).map_err(|_|Error::ForeignState)?;
            if !draft.valid(&question){return Err(Error::ForeignState)}
            let status=match outcome.as_str(){
                "accepted"=>"✅ Ответ передан источнику.",
                "stale"=>"Вопрос уже неактуален. Ответ не передан.",
                "rejected"=>"Ответ не принят. Проверьте доступ в AInbox.",
                _=>"Результат передачи неизвестен. Повторно не отправляю.",
            };
            let project=ProjectContext::decode(project_context.as_deref())?;
            let mut text=status.to_owned();QuestionContext{session_title:session_title.as_deref(),project:project.as_ref()}.append(&mut text);
            text.push_str(&format!("\nВопрос AInbox #{entry}{}",draft.selection_summary(&question)));
            // Record the attempt before Bot API. A lost response/crash never replays it.
            tx.execute("UPDATE question_notices SET status='sending' WHERE entry_id=?1 AND outcome=?2",params![entry,outcome]).map_err(storage)?;
            tx.commit().map_err(storage)?;
            Ok(Some(Notice{entry,outcome,text}))
        }).await
    }

    pub async fn question_notice_result(
        &self,
        notice: Notice,
        result: SendResult,
    ) -> Result<(), Error> {
        let (status, message) = match result {
            SendResult::Sent(id) => ("sent", Some(id)),
            SendResult::RateLimited(_) => ("pending", None), // Explicit 429: no message was admitted.
            SendResult::Rejected => ("rejected", None),
            SendResult::Unknown => ("unknown", None),
        };
        let expires = crate::now_millis()?
            .checked_add(5000)
            .ok_or(Error::Configuration)?;
        self.call(move|db|{
            let tx = db.transaction().map_err(storage)?;
            tx.execute("UPDATE question_notices SET status=?3,message_id=?4 WHERE entry_id=?1 AND outcome=?2 AND status='sending'",
                 params![notice.entry,notice.outcome,status,message]).map_err(storage)?;
            if let Some(message) = message {
                super::question_cleanup::stage(&tx, notice.entry, message, expires)?;
            }
            tx.commit().map_err(storage)
        }).await
    }
}
