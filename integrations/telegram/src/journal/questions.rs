use super::{Journal, replies::operation_id, storage};
use crate::{
    Error,
    presentation::{ProjectContext, QuestionContext},
    questions::{Draft, Question},
};
use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::Value;

pub(super) const SCHEMA: &str = "
ALTER TABLE items ADD COLUMN question_content TEXT;
ALTER TABLE adapter ADD COLUMN last_question_entry INTEGER NOT NULL DEFAULT 0;
CREATE TABLE question_drafts(entry_id INTEGER PRIMARY KEY REFERENCES items(id),token TEXT NOT NULL UNIQUE,
 question TEXT NOT NULL,draft TEXT NOT NULL,control_ordinal INTEGER NOT NULL,operation_id TEXT NOT NULL UNIQUE,
 submitted INTEGER NOT NULL DEFAULT 0,outcome TEXT NOT NULL DEFAULT 'editing',allowed INTEGER NOT NULL DEFAULT 1,
 view_key TEXT NOT NULL DEFAULT '');
CREATE TABLE question_callbacks(update_id INTEGER PRIMARY KEY,callback_id TEXT NOT NULL,notice TEXT NOT NULL,notified INTEGER NOT NULL DEFAULT 0);
PRAGMA user_version=5;";

pub(crate) struct View {
    pub entry: i64,
    pub message: Option<i64>,
    pub text: String,
    pub markup: Value,
    pub key: String,
}
pub(crate) struct Work {
    pub entry: i64,
    pub operation: String,
    pub answer: Value,
    pub submitted: bool,
}
struct SavedView {
    token: String,
    question: String,
    state: String,
    outcome: String,
    allowed: bool,
    message: Option<i64>,
    session_title: Option<String>,
    project_context: Option<String>,
}
struct SavedUpdate {
    entry: i64,
    token: String,
    question: String,
    state: String,
    outcome: String,
    allowed: bool,
    rendered: String,
    session_title: Option<String>,
    project_context: Option<String>,
    current: bool,
    obsolete: bool,
}
fn decode(question: &str, state: &str) -> Result<(Question, Draft), Error> {
    let question: Question = serde_json::from_str(question).map_err(|_| Error::ForeignState)?;
    let draft: Draft = serde_json::from_str(state).map_err(|_| Error::ForeignState)?;
    if !draft.valid(&question) {
        return Err(Error::ForeignState);
    }
    Ok((question, draft))
}
fn key(draft: &Draft, outcome: &str, allowed: bool) -> String {
    format!("v2:{}:{outcome}:{allowed}", draft.revision)
}
pub(super) fn create(
    tx: &Transaction<'_>,
    entry: i64,
    question: Option<&str>,
    ordinal: usize,
    session_title: Option<&str>,
    project_context: Option<&str>,
    grant: bool,
) -> Result<(), Error> {
    let replies: bool = tx
        .query_row("SELECT replies_enabled FROM adapter", [], |row| row.get(0))
        .map_err(storage)?;
    let Some(question) = question.filter(|_| replies && grant) else {
        return Ok(());
    };
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| Error::Unavailable)?;
    let token: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    let draft = serde_json::to_string(&Draft::new()).map_err(|_| Error::Storage)?;
    tx.execute("INSERT INTO question_drafts(entry_id,token,question,draft,control_ordinal,operation_id,session_title,project_context) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
        params![entry,token,question,draft,ordinal as i64,operation_id()?,session_title,project_context]).map_err(storage)?;
    tx.execute(
        "INSERT INTO parts VALUES(?1,?2,?3,'pending',NULL)",
        params![entry, ordinal as i64, "Вопрос: ожидаю ответ."],
    )
    .map_err(storage)?;
    Ok(())
}
pub(super) fn invalidate(
    tx: &Transaction<'_>,
    entry: i64,
    active: bool,
    grant: bool,
) -> Result<(), Error> {
    let allowed: bool = tx
        .query_row(
            "SELECT replies_enabled=1 AND ?1=1 AND ?2=1 FROM adapter",
            params![active, grant],
            |r| r.get(0),
        )
        .map_err(storage)?;
    let waiting: bool = tx
        .query_row(
            "SELECT outcome='pending' AND submitted=0 FROM question_drafts WHERE entry_id=?1",
            [entry],
            |r| r.get(0),
        )
        .optional()
        .map_err(storage)?
        .unwrap_or(false);
    tx.execute("UPDATE question_drafts SET allowed=?2,outcome=CASE WHEN ?2=0 AND (outcome='editing' OR (outcome='pending' AND submitted=0)) THEN ?3 ELSE outcome END WHERE entry_id=?1",
        params![entry,allowed,if active {"rejected"}else{"stale"}]).map_err(storage)?;
    if !allowed && waiting {
        super::question_notices::stage(tx, entry, if active { "rejected" } else { "stale" })?;
    }
    Ok(())
}

fn addressed_message(update: &Value, user: i64, bot: i64, since: i64) -> Option<(&Value, i64)> {
    let callback = &update["callback_query"];
    let is_callback = callback.is_object();
    let message = if is_callback {
        &callback["message"]
    } else {
        &update["message"]["reply_to_message"]
    };
    let sender = if is_callback {
        &callback["from"]
    } else {
        &update["message"]["from"]
    };
    let chat = if is_callback {
        &callback["message"]["chat"]
    } else {
        &update["message"]["chat"]
    };
    if sender["id"].as_i64() != Some(user)
        || sender["is_bot"] != false
        || chat["id"].as_i64() != Some(user)
        || chat["type"] != "private"
        || message["from"]["id"].as_i64() != Some(bot)
    {
        return None;
    }
    if !is_callback
        && !update["message"]["date"]
            .as_i64()
            .is_some_and(|date| date >= since / 1000)
    {
        return None;
    }
    let target = message["message_id"].as_i64().filter(|id| *id > 0)?;
    Some((message, target))
}
pub(super) fn stage_update(
    tx: &Transaction<'_>,
    update: &Value,
    user: i64,
    bot: i64,
    since: i64,
) -> Result<(), Error> {
    let Some((message, target)) = addressed_message(update, user, bot, since) else {
        return Ok(());
    };
    let callback = &update["callback_query"];
    let is_callback = callback.is_object();
    let saved:Option<SavedUpdate>=tx.query_row(
        "SELECT q.entry_id,q.token,q.question,q.draft,q.outcome,q.allowed,q.view_key,q.session_title,q.project_context,(p.status='sent' AND i.obsolete=0 AND q.outcome='editing' AND q.allowed=1),i.obsolete FROM question_drafts q JOIN parts p ON p.entry_id=q.entry_id AND p.ordinal=q.control_ordinal JOIN items i ON i.id=q.entry_id WHERE p.message_id=?1 AND (SELECT enabled=1 AND replies_enabled=1 FROM adapter)",
        [target],|r|Ok(SavedUpdate{entry:r.get(0)?,token:r.get(1)?,question:r.get(2)?,state:r.get(3)?,outcome:r.get(4)?,allowed:r.get(5)?,rendered:r.get(6)?,session_title:r.get(7)?,project_context:r.get(8)?,current:r.get(9)?,obsolete:r.get(10)?})).optional().map_err(storage)?;
    let mut applied = false;
    if let Some(SavedUpdate {
        entry,
        token,
        question,
        state,
        outcome,
        allowed,
        rendered,
        session_title,
        project_context,
        current,
        obsolete,
    }) = saved
    {
        if !is_callback
            && let Some(message) = update["message"]["message_id"]
                .as_i64()
                .filter(|id| *id > 0)
        {
            super::question_cleanup::stage(tx, entry, message, 0)?;
        }
        if obsolete || matches!(outcome.as_str(), "accepted" | "stale") {
            super::question_notices::stage(tx, entry, "stale")?;
            super::question_cleanup::stage_parts(tx, entry)?;
        }
        let (question, mut draft) = decode(&question, &state)?;
        let project = ProjectContext::decode(project_context.as_deref())?;
        let mut submit = false;
        if current && rendered == key(&draft, &outcome, allowed) {
            if is_callback {
                let data = callback["data"].as_str().unwrap_or("");
                let pieces: Vec<_> = data.split(':').collect();
                if data.len() <= 64
                    && pieces.len() == 4
                    && pieces[0] == "q"
                    && pieces[1] == token
                    && pieces[2].parse::<u32>().ok() == Some(draft.revision)
                    && let Some(result) = draft.callback(&question, pieces[3])
                {
                    applied = true;
                    submit = result;
                }
            } else if message["text"].as_str()
                == Some(
                    draft
                        .view(
                            &question,
                            &token,
                            entry,
                            &outcome,
                            allowed,
                            QuestionContext {
                                session_title: session_title.as_deref(),
                                project: project.as_ref(),
                            },
                        )
                        .0
                        .as_str(),
                )
                && let Some(text) = update["message"]["text"].as_str()
            {
                applied = draft.text(&question, text);
            }
        }
        if applied {
            let state = serde_json::to_string(&draft).map_err(|_| Error::Storage)?;
            tx.execute(
                "UPDATE question_drafts SET draft=?2,outcome=?3 WHERE entry_id=?1",
                params![entry, state, if submit { "pending" } else { "editing" }],
            )
            .map_err(storage)?;
        }
    }
    if is_callback
        && let Some(id) = callback["id"]
            .as_str()
            .filter(|id| !id.is_empty() && id.len() <= 256)
    {
        tx.execute("INSERT INTO question_callbacks(update_id,callback_id,notice) VALUES(?1,?2,?3) ON CONFLICT(update_id) DO NOTHING",
            params![update["update_id"].as_i64().ok_or(Error::InvalidResponse)?,id,if applied {"Сохранено"}else{"Кнопка устарела или ответ недопустим. Используйте текущую карточку."}]).map_err(storage)?;
    }
    Ok(())
}

impl Journal {
    pub async fn question_view(&self, entry: i64, ordinal: i64) -> Result<Option<View>, Error> {
        self.call(move|db|{
            let row:Option<SavedView>=db.query_row("SELECT q.token,q.question,q.draft,q.outcome,q.allowed,p.message_id,q.session_title,q.project_context FROM question_drafts q JOIN parts p ON p.entry_id=q.entry_id AND p.ordinal=q.control_ordinal WHERE q.entry_id=?1 AND q.control_ordinal=?2",params![entry,ordinal],|r|Ok(SavedView{token:r.get(0)?,question:r.get(1)?,state:r.get(2)?,outcome:r.get(3)?,allowed:r.get(4)?,message:r.get(5)?,session_title:r.get(6)?,project_context:r.get(7)?})).optional().map_err(storage)?;
            let Some(SavedView{token,question,state,outcome,allowed,message,session_title,project_context})=row else{return Ok(None);};
            if token.len()!=32||!token.bytes().all(|b|b.is_ascii_hexdigit()&&!b.is_ascii_uppercase()){return Err(Error::ForeignState);}
            let (question,draft)=decode(&question,&state)?;
            let project=ProjectContext::decode(project_context.as_deref())?;
            let (text,markup)=draft.view(&question,&token,entry,&outcome,allowed,QuestionContext{session_title:session_title.as_deref(),project:project.as_ref()});
            Ok(Some(View{entry,message,text,markup,key:key(&draft,&outcome,allowed)}))
        }).await
    }
    pub async fn question_views(&self) -> Result<Vec<View>, Error> {
        let ids=self.call(|db|{
            let mut query=db.prepare("SELECT q.entry_id,q.control_ordinal FROM question_drafts q JOIN parts p ON p.entry_id=q.entry_id AND p.ordinal=q.control_ordinal JOIN items i ON i.id=q.entry_id WHERE p.status='sent' AND i.read_at_millis IS NULL ORDER BY q.entry_id").map_err(storage)?;
            query.query_map([],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?))).map_err(storage)?.collect::<Result<Vec<_>,_>>().map_err(storage)
        }).await?;
        let mut views = Vec::new();
        for (entry, ordinal) in ids {
            if let Some(view) = self.question_view(entry, ordinal).await? {
                let saved = self
                    .call(move |db| {
                        db.query_row(
                            "SELECT view_key FROM question_drafts WHERE entry_id=?1",
                            [entry],
                            |r| r.get::<_, String>(0),
                        )
                        .map_err(storage)
                    })
                    .await?;
                if saved != view.key {
                    views.push(view);
                }
            }
        }
        Ok(views)
    }
    pub async fn question_rendered(&self, entry: i64, key: String) -> Result<(), Error> {
        self.call(move |db| {
            db.execute(
                "UPDATE question_drafts SET view_key=?2 WHERE entry_id=?1",
                params![entry, key],
            )
            .map_err(storage)?;
            Ok(())
        })
        .await
    }
    pub async fn next_question_action(&self) -> Result<Option<Work>, Error> {
        self.call(|db|{
            let row:Option<(i64,String,String,String,bool)>=db.query_row("SELECT entry_id,operation_id,question,draft,submitted FROM question_drafts WHERE outcome IN('pending','dispatching','unknown') AND (allowed=1 OR submitted=1) ORDER BY CASE WHEN entry_id>(SELECT last_question_entry FROM adapter) THEN 0 ELSE 1 END,entry_id LIMIT 1",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).optional().map_err(storage)?;
            let Some((entry,operation,question,state,submitted))=row else{return Ok(None);};
            let (_,draft)=decode(&question,&state)?;
            Ok(Some(Work{entry,operation,answer:Value::Object(draft.answers),submitted}))
        }).await
    }
    pub async fn begin_question_action(
        &self,
        entry: i64,
        operation: &str,
        submitted: bool,
    ) -> Result<bool, Error> {
        let operation = operation.to_owned();
        self.call(move |db| {
            let tx = db.transaction().map_err(storage)?;
            // Compare the selected operation AND submitted marker; stale Work must never POST.
            // A submitted operation may reconcile after read/retirement, but cannot become new work.
            let claimed = tx.execute(
                "UPDATE question_drafts SET submitted=1,outcome='unknown'
                 WHERE entry_id=?1 AND operation_id=?2 AND submitted=?3
                   AND ((?3=1 AND outcome IN('pending','dispatching','unknown'))
                     OR (?3=0 AND outcome='pending' AND allowed=1
                       AND EXISTS(SELECT 1 FROM items i WHERE i.id=?1 AND i.obsolete=0 AND i.read_at_millis IS NULL)))",
                params![entry, operation, submitted],
            ).map_err(storage)?;
            if claimed != 1 {
                return Ok(false);
            }
            tx.execute("UPDATE adapter SET last_question_entry=?1", [entry])
                .map_err(storage)?;
            tx.commit().map_err(storage)?;
            Ok(true)
        })
        .await
    }
    pub async fn question_result(&self, entry: i64, state: String) -> Result<(), Error> {
        self.call(move |db| {
            let tx = db.transaction().map_err(storage)?;
            tx.execute(
                "UPDATE question_drafts SET outcome=?2 WHERE entry_id=?1",
                params![entry, state],
            )
            .map_err(storage)?;
            super::question_notices::stage(&tx, entry, &state)?;
            if matches!(state.as_str(), "accepted" | "stale") {
                super::question_cleanup::stage_parts(&tx, entry)?;
            }
            tx.commit().map_err(storage)
        })
        .await
    }
    pub async fn callback_notice(&self) -> Result<Option<(String, String)>, Error> {
        self.call(|db|{
            let tx=db.transaction().map_err(storage)?;
            let row:Option<(i64,String,String)>=tx.query_row("SELECT update_id,callback_id,notice FROM question_callbacks WHERE notified=0 ORDER BY update_id LIMIT 1",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional().map_err(storage)?;
            let value=if let Some((id,callback,text))=row{tx.execute("UPDATE question_callbacks SET notified=1 WHERE update_id=?1",[id]).map_err(storage)?;Some((callback,text))}else{None};
            tx.commit().map_err(storage)?;Ok(value)
        }).await
    }
}
#[cfg(test)]
mod read_claim_tests;
