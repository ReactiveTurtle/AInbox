use super::{Journal, storage};
use crate::Error;
use rusqlite::{OptionalExtension, TransactionBehavior, params};

pub(super) const SCHEMA: &str = "
ALTER TABLE adapter ADD COLUMN replies_enabled INTEGER NOT NULL DEFAULT 0 CHECK(replies_enabled IN(0,1));
ALTER TABLE adapter ADD COLUMN reply_offset INTEGER NOT NULL DEFAULT 0;
ALTER TABLE adapter ADD COLUMN replies_since INTEGER NOT NULL DEFAULT 0;
ALTER TABLE adapter ADD COLUMN last_reply_update INTEGER NOT NULL DEFAULT 0;
ALTER TABLE items ADD COLUMN reply_allowed INTEGER NOT NULL DEFAULT 0;
CREATE TABLE reply_actions(update_id INTEGER PRIMARY KEY,entry_id INTEGER NOT NULL REFERENCES items(id),
 operation_id TEXT NOT NULL UNIQUE,text TEXT NOT NULL,submitted INTEGER NOT NULL DEFAULT 0,
 state TEXT NOT NULL DEFAULT 'pending',notified INTEGER NOT NULL DEFAULT 0);
PRAGMA user_version=4;";

pub(crate) struct ReplyWork {
    pub update: i64,
    pub entry: i64,
    pub operation: String,
    pub text: String,
    pub submitted: bool,
}
pub(super) fn operation_id() -> Result<String, Error> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| Error::Unavailable)?;
    bytes[6] = (bytes[6] & 15) | 64;
    bytes[8] = (bytes[8] & 63) | 128;
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    Ok(format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    ))
}
impl Journal {
    pub async fn set_replies_enabled(&self, enabled: bool, offset: i64) -> Result<(), Error> {
        if offset < 0 {
            return Err(Error::Configuration);
        }
        let now = crate::now_millis()?;
        self.call(move|db|{
            db.execute("UPDATE adapter SET replies_since=CASE WHEN replies_enabled=0 AND ?1=1 THEN ?3 ELSE replies_since END,replies_enabled=?1,reply_offset=max(reply_offset,?2)",params![enabled,offset,now]).map_err(storage)?;
            Ok(())
        }).await
    }
    pub async fn reply_offset(&self) -> Result<Option<i64>, Error> {
        self.call(|db| {
            db.query_row(
                "SELECT reply_offset FROM adapter WHERE replies_enabled=1 AND enabled=1",
                [],
                |row| row.get(0),
            )
            .optional()
            .map_err(storage)
        })
        .await
    }
    pub async fn stage_replies(
        &self,
        updates: Vec<serde_json::Value>,
        user: i64,
        bot: i64,
    ) -> Result<(), Error> {
        self.call(move|db|{
            let tx=db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(storage)?;
            let (mut offset,since):(i64,i64)=tx.query_row("SELECT reply_offset,replies_since FROM adapter",[],|row|Ok((row.get(0)?,row.get(1)?))).map_err(storage)?;
            for update in updates{
                 let id=update["update_id"].as_i64().filter(|id|*id>=offset&&*id<i64::MAX).ok_or(Error::InvalidResponse)?;
                 super::questions::stage_update(&tx, &update, user, bot, since)?;
                let message=&update["message"];
                let target=message["reply_to_message"]["message_id"].as_i64().unwrap_or(0);
                let own=message["from"]["id"].as_i64()==Some(user)&&message["from"]["is_bot"]==false
                    &&message["chat"]["id"].as_i64()==Some(user)&&message["chat"]["type"]=="private"
                    &&message["reply_to_message"]["from"]["id"].as_i64()==Some(bot)
                    &&message["date"].as_i64().is_some_and(|date|date>=since/1000);
                if own && let Some(text)=message["text"].as_str().filter(|text|!text.trim().is_empty()&&!text.contains('\0')&&text.len()<=1024*1024){
                    let entry:Option<i64>=tx.query_row("SELECT DISTINCT p.entry_id FROM parts p JOIN items i ON i.id=p.entry_id WHERE p.message_id=?1 AND p.status='sent' AND i.obsolete=0 AND i.reply_allowed=1",[target],|row|row.get(0)).optional().map_err(storage)?;
                    if let Some(entry)=entry{
                        tx.execute("INSERT INTO reply_actions(update_id,entry_id,operation_id,text) VALUES(?1,?2,?3,?4) ON CONFLICT(update_id) DO NOTHING",params![id,entry,operation_id()?,text]).map_err(storage)?;
                    }
                }
                offset=id+1;
            }
            tx.execute("UPDATE adapter SET reply_offset=?1",[offset]).map_err(storage)?;
            tx.commit().map_err(storage)
        }).await
    }
    pub async fn next_reply(&self) -> Result<Option<ReplyWork>, Error> {
        self.call(|db|db.query_row("SELECT update_id,entry_id,operation_id,text,submitted FROM reply_actions WHERE state IN('pending','dispatching','unknown') ORDER BY CASE WHEN update_id>(SELECT last_reply_update FROM adapter) THEN 0 ELSE 1 END,update_id LIMIT 1",[],|row|Ok(ReplyWork{update:row.get(0)?,entry:row.get(1)?,operation:row.get(2)?,text:row.get(3)?,submitted:row.get(4)?})).optional().map_err(storage)).await
    }
    pub async fn begin_reply(&self, id: i64) -> Result<(), Error> {
        self.call(move |db| {
            let tx = db.transaction().map_err(storage)?;
            tx.execute(
                "UPDATE reply_actions SET submitted=1,state='unknown' WHERE update_id=?1",
                [id],
            )
            .map_err(storage)?;
            tx.execute("UPDATE adapter SET last_reply_update=?1", [id])
                .map_err(storage)?;
            tx.commit().map_err(storage)
        })
        .await
    }
    pub async fn reply_result(&self, id: i64, state: String) -> Result<(), Error> {
        self.call(move|db|{db.execute("UPDATE reply_actions SET notified=CASE WHEN state<>?2 THEN 0 ELSE notified END,state=?2 WHERE update_id=?1",params![id,state]).map_err(storage)?;Ok(())}).await
    }
    pub async fn reply_notice(&self) -> Result<Option<String>, Error> {
        self.call(|db|{
            let tx=db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(storage)?;
            let notice=tx.query_row("SELECT update_id,state FROM reply_actions WHERE notified=0 AND state IN('accepted','stale','rejected','unknown') ORDER BY update_id LIMIT 1",[],|row|Ok((row.get::<_,i64>(0)?,row.get::<_,String>(1)?))).optional().map_err(storage)?;
            let text=if let Some((id,state))=notice{
                tx.execute("UPDATE reply_actions SET notified=1 WHERE update_id=?1",[id]).map_err(storage)?;
                Some(match state.as_str(){"accepted"=>"✅ Поручение передано в исходную сессию.","stale"=>"Обращение уже неактуально. Поручение не отправлено.","rejected"=>"Не удалось передать поручение: проверьте право на ответы в AInbox.",_=>"Результат передачи неизвестен. Повторно не отправляю."}.to_owned())
            }else{None};
            tx.commit().map_err(storage)?;Ok(text)
        }).await
    }
}
