//! Own transport journal: device queues/cursors and Telegram addresses, never AInbox tables.
use super::{Device, Enrollment, valid_label};
use crate::{Error, relay};
use rusqlite::{OptionalExtension, params};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{fs::File, path::Path};
use tokio_rusqlite::Connection;

const FILE: &str = "telegram-hub.sqlite3";
const APPLICATION_ID: i64 = 0x5447_4831;
pub(super) struct Store {
    db: Connection,
    _owner: File,
}
fn storage(_: rusqlite::Error) -> Error {
    Error::Storage
}
pub(super) fn random() -> Result<String, Error> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).map_err(|_| Error::Unavailable)?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}
fn hash(key: &str) -> Vec<u8> {
    Sha256::digest(key.as_bytes()).to_vec()
}
impl Store {
    pub async fn open(directory: &Path, bot: i64, user: i64) -> Result<Self, Error> {
        let path = directory.join(FILE);
        let owner = crate::journal::owner(&path, FILE)?;
        let db = Connection::open(path).await.map_err(|_| Error::Storage)?;
        let store = Self { db, _owner: owner };
        let result = store.call(move |db| {
            let tx = db.transaction().map_err(storage)?;
            let id: i64 = tx.query_row("PRAGMA application_id", [], |r|r.get(0)).map_err(storage)?;
            let version: i64 = tx.query_row("PRAGMA user_version", [], |r|r.get(0)).map_err(storage)?;
            if id == 0 && version == 0 {
                let count: i64 = tx.query_row("SELECT count(*) FROM sqlite_schema WHERE name NOT LIKE 'sqlite_%'", [], |r|r.get(0)).map_err(storage)?;
                if count != 0 {return Err(Error::ForeignState);}
                tx.execute_batch("CREATE TABLE hub(bot INTEGER NOT NULL,user INTEGER NOT NULL,offset INTEGER NOT NULL DEFAULT 0,not_before INTEGER NOT NULL DEFAULT 0);
                    CREATE TABLE devices(id TEXT PRIMARY KEY,label TEXT NOT NULL,key_hash BLOB UNIQUE NOT NULL,revoked INTEGER NOT NULL DEFAULT 0,cursor INTEGER NOT NULL DEFAULT 0,delivered INTEGER NOT NULL DEFAULT -1);
                    CREATE TABLE messages(id INTEGER PRIMARY KEY,device TEXT NOT NULL,bot_owned INTEGER NOT NULL);
                    CREATE TABLE callbacks(id TEXT PRIMARY KEY,device TEXT NOT NULL);
                    CREATE TABLE updates(id INTEGER PRIMARY KEY,device TEXT NOT NULL,body TEXT NOT NULL,acked INTEGER NOT NULL DEFAULT 0);
                    CREATE INDEX device_updates ON updates(device,id);
                    CREATE TABLE pairing(hash TEXT PRIMARY KEY,device TEXT UNIQUE NOT NULL,started INTEGER NOT NULL,expires INTEGER NOT NULL);
                    PRAGMA user_version=1;").map_err(storage)?;
                tx.pragma_update(None,"application_id",APPLICATION_ID).map_err(storage)?;
                tx.execute("INSERT INTO hub(bot,user) VALUES(?1,?2)", params![bot,user]).map_err(storage)?;
            } else if id != APPLICATION_ID || version != 1 {return Err(Error::ForeignState);}
            let binding: (i64,i64) = tx.query_row("SELECT bot,user FROM hub", [], |r|Ok((r.get(0)?,r.get(1)?))).map_err(storage)?;
            if binding != (bot,user) {return Err(Error::ForeignState);}
            tx.commit().map_err(storage)?;
            db.execute_batch("PRAGMA synchronous=FULL;").map_err(storage)
        }).await;
        if let Err(error) = result {
            store.close().await?;
            return Err(error);
        }
        Ok(store)
    }
    pub async fn call<T: Send + 'static>(
        &self,
        action: impl FnOnce(&mut rusqlite::Connection) -> Result<T, Error> + Send + 'static,
    ) -> Result<T, Error> {
        self.db.call(action).await.map_err(|e| match e {
            tokio_rusqlite::Error::Error(e) => e,
            _ => Error::Storage,
        })
    }
    pub async fn close(self) -> Result<(), Error> {
        self.db.close().await.map_err(|_| Error::Storage)?;
        drop(self._owner);
        Ok(())
    }
    pub async fn enroll(&self, label: &str) -> Result<Enrollment, Error> {
        if !valid_label(label) {
            return Err(Error::Configuration);
        }
        let result = Enrollment {
            device_id: random()?,
            label: label.to_owned(),
            key: format!("ainbox_device_{}", random()?),
        };
        let id = result.device_id.clone();
        let label = result.label.clone();
        let digest = hash(&result.key);
        self.call(move |db| {
            db.execute(
                "INSERT INTO devices(id,label,key_hash) VALUES(?1,?2,?3)",
                params![id, label, digest],
            )
            .map_err(storage)?;
            Ok(())
        })
        .await?;
        Ok(result)
    }
    pub async fn revoke(&self, id: &str) -> Result<(), Error> {
        if !relay::valid_id(id) {
            return Err(Error::Configuration);
        }
        let id = id.to_owned();
        self.call(move |db| {
            let tx = db.transaction().map_err(storage)?;
            if tx
                .execute("UPDATE devices SET revoked=1 WHERE id=?1", [&id])
                .map_err(storage)?
                != 1
            {
                return Err(Error::Conflict);
            }
            tx.execute("DELETE FROM pairing WHERE device=?1", [&id])
                .map_err(storage)?;
            tx.commit().map_err(storage)
        })
        .await
    }
    pub async fn devices(&self) -> Result<Vec<super::RegisteredDevice>, Error> {
        self.call(|db|{
            db.prepare("SELECT id,label,revoked,(SELECT count(*) FROM updates u WHERE u.device=d.id AND u.acked=0) FROM devices d ORDER BY id").map_err(storage)?
                .query_map([],|r|Ok(super::RegisteredDevice{device_id:r.get(0)?,label:r.get(1)?,revoked:r.get(2)?,pending_updates:r.get(3)?})).map_err(storage)?.collect::<Result<Vec<_>,_>>().map_err(storage)
        }).await
    }
    pub async fn authenticate(&self, key: &str) -> Result<Device, Error> {
        if !relay::valid_key(key) {
            return Err(Error::Unauthorized);
        }
        let digest = hash(key);
        self.call(move |db| {
            db.query_row(
                "SELECT id,label FROM devices WHERE key_hash=?1 AND revoked=0",
                [digest],
                |r| {
                    Ok(Device {
                        id: r.get(0)?,
                        label: r.get(1)?,
                    })
                },
            )
            .optional()
            .map_err(storage)?
            .ok_or(Error::Unauthorized)
        })
        .await
    }
    pub async fn active(&self, device: &str) -> Result<(), Error> {
        let device = device.to_owned();
        self.call(move |db| {
            if db
                .query_row(
                    "SELECT count(*) FROM devices WHERE id=?1 AND revoked=0",
                    [device],
                    |r| r.get::<_, i64>(0),
                )
                .map_err(storage)?
                != 1
            {
                return Err(Error::Unauthorized);
            }
            Ok(())
        })
        .await
    }
    pub async fn pairing(
        &self,
        device: &str,
        hash: String,
        expires: i64,
        now: i64,
    ) -> Result<(), Error> {
        if !relay::valid_id(&hash) || expires <= now || expires > now.saturating_add(300_000) {
            return Err(Error::Configuration);
        }
        let device = device.to_owned();
        self.call(move |db| {
            let tx = db.transaction().map_err(storage)?;
            tx.execute("DELETE FROM pairing WHERE device=?1", [&device])
                .map_err(storage)?;
            tx.execute(
                "INSERT INTO pairing VALUES(?1,?2,?3,?4)",
                params![hash, device, now, expires],
            )
            .map_err(storage)?;
            tx.commit().map_err(storage)
        })
        .await
    }
    pub async fn position(&self) -> Result<(i64, i64), Error> {
        self.call(|db| {
            db.query_row("SELECT offset,not_before FROM hub", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .map_err(storage)
        })
        .await
    }
    pub async fn defer(&self, seconds: i64) -> Result<(), Error> {
        let deadline = crate::now_millis()?
            .checked_add(seconds.checked_mul(1000).ok_or(Error::InvalidResponse)?)
            .ok_or(Error::InvalidResponse)?;
        self.call(move |db| {
            db.execute("UPDATE hub SET not_before=max(not_before,?1)", [deadline])
                .map_err(storage)?;
            Ok(())
        })
        .await
    }
    pub async fn owns(&self, device: &str, message: i64, bot_only: bool) -> Result<(), Error> {
        let device = device.to_owned();
        self.call(move|db|{
            let owned:i64=db.query_row("SELECT count(*) FROM messages WHERE id=?1 AND device=?2 AND (bot_owned=1 OR ?3=0)",params![message,device,bot_only],|r|r.get(0)).map_err(storage)?;
            if owned==1 {Ok(())} else {Err(Error::Forbidden)}
        }).await
    }
    pub async fn callback(&self, device: &str, callback: String) -> Result<(), Error> {
        let device = device.to_owned();
        self.call(move |db| {
            let owned: i64 = db
                .query_row(
                    "SELECT count(*) FROM callbacks WHERE id=?1 AND device=?2",
                    params![callback, device],
                    |r| r.get(0),
                )
                .map_err(storage)?;
            if owned == 1 {
                Ok(())
            } else {
                Err(Error::Forbidden)
            }
        })
        .await
    }
    pub async fn remember(&self, device: &str, message: i64) -> Result<(), Error> {
        let device = device.to_owned();
        self.call(move |db| {
            db.execute(
                "INSERT INTO messages VALUES(?1,?2,1)",
                params![message, device],
            )
            .map_err(storage)?;
            Ok(())
        })
        .await
    }
    pub async fn updates(&self, device: &str, offset: i64) -> Result<Vec<Value>, Error> {
        let device = device.to_owned();
        self.call(move|db|{
            let tx=db.transaction().map_err(storage)?;
            let (cursor,delivered):(i64,i64)=tx.query_row("SELECT cursor,delivered FROM devices WHERE id=?1 AND revoked=0",[&device],|r|Ok((r.get(0)?,r.get(1)?))).map_err(storage)?;
            if offset<cursor || offset>delivered.saturating_add(1) {return Err(Error::Conflict);}
            let items:Vec<(i64,String)>=tx.prepare("SELECT id,body FROM updates WHERE device=?1 AND id>=?2 AND acked=0 ORDER BY id LIMIT 100").map_err(storage)?.query_map(params![device,offset],|r|Ok((r.get(0)?,r.get(1)?))).map_err(storage)?.collect::<Result<_,_>>().map_err(storage)?;
            let latest=items.last().map_or(delivered,|(id,_)|delivered.max(*id));
            let values=items.into_iter().map(|(_,body)|serde_json::from_str(&body).map_err(|_|Error::Storage)).collect::<Result<Vec<_>,_>>()?;
            tx.execute("UPDATE updates SET acked=1 WHERE device=?1 AND id<?2",params![device,offset]).map_err(storage)?;
            tx.execute("UPDATE devices SET cursor=?2,delivered=?3 WHERE id=?1",params![device,offset,latest]).map_err(storage)?;
            tx.commit().map_err(storage)?;Ok(values)
        }).await
    }
    pub async fn stage(
        &self,
        updates: Vec<Value>,
        user: i64,
        bot: i64,
        now: i64,
    ) -> Result<(), Error> {
        self.call(move|db|{
            let tx=db.transaction().map_err(storage)?;
            let mut offset:i64=tx.query_row("SELECT offset FROM hub",[],|r|r.get(0)).map_err(storage)?;
            let mut previous=-1;
            for mut update in updates {
                let id=update["update_id"].as_i64().filter(|id|*id>=0&&*id<i64::MAX&&*id>previous).ok_or(Error::InvalidResponse)?;
                previous=id;
                if id<offset {continue;}
                let callback=&update["callback_query"];
                let is_callback=callback.is_object();
                let message=if is_callback {&callback["message"]} else {&update["message"]};
                let sender=if is_callback {&callback["from"]} else {&message["from"]};
                let allowed=sender["id"]==user && sender["is_bot"]==false && message["chat"]["id"]==user && message["chat"]["type"]=="private"
                    && message.get("forward_origin").is_none() && message.get("sender_chat").is_none();
                let mut device:Option<String>=None;
                if allowed {
                    let quoted=if is_callback {message} else {&message["reply_to_message"]};
                    if quoted["from"]["id"]==bot && quoted["from"]["is_bot"]==true {
                        device=tx.query_row("SELECT m.device FROM messages m JOIN devices d ON d.id=m.device WHERE m.id=?1 AND m.bot_owned=1 AND d.revoked=0",[quoted["message_id"].as_i64().unwrap_or(0)],|r|r.get(0)).optional().map_err(storage)?;
                    } else if !is_callback && let Some(code)=message["text"].as_str().and_then(|v|v.strip_prefix("/start ")) {
                        let hash=Sha256::digest(code.as_bytes()).iter().map(|b|format!("{b:02x}")).collect::<String>();
                        let date=message["date"].as_i64().unwrap_or(0);
                        device=tx.query_row("SELECT p.device FROM pairing p JOIN devices d ON d.id=p.device WHERE p.hash=?1 AND d.revoked=0 AND p.expires>?2 AND p.started/1000<=?3 AND ?3<=?2/1000",params![hash,now,date],|r|r.get(0)).optional().map_err(storage)?;
                        if device.is_some(){tx.execute("DELETE FROM pairing WHERE hash=?1",[hash]).map_err(storage)?;}
                    }
                }
                if let Some(device)=device {
                    if is_callback {
                        let callback_id=callback["id"].as_str().filter(|v|!v.is_empty()&&v.len()<=256).ok_or(Error::InvalidResponse)?;
                        tx.execute("INSERT INTO callbacks VALUES(?1,?2) ON CONFLICT(id) DO NOTHING",params![callback_id,device]).map_err(storage)?;
                    } else {
                        let message_id=message["message_id"].as_i64().filter(|v|*v>0).ok_or(Error::InvalidResponse)?;
                        tx.execute("INSERT INTO messages VALUES(?1,?2,0) ON CONFLICT(id) DO NOTHING",params![message_id,device]).map_err(storage)?;
                    }
                    // The local draft compares its exact rendered text for freshness. Remove only
                    // our own transport-added header from the known bot card, never human text.
                    let label:String=tx.query_row("SELECT label FROM devices WHERE id=?1",[&device],|r|r.get(0)).map_err(storage)?;
                    let prefix=format!("🖥 {label} · {}\n",&device[..8]);
                    let quoted=if is_callback {&mut update["callback_query"]["message"]} else {&mut update["message"]["reply_to_message"]};
                    if let Some(text)=quoted["text"].as_str().and_then(|text|text.strip_prefix(&prefix)).map(str::to_owned) {
                        quoted["text"]=Value::String(text);
                    }
                    tx.execute("INSERT INTO updates(id,device,body) VALUES(?1,?2,?3)",params![id,device,update.to_string()]).map_err(storage)?;
                }
                offset=id+1;
            }
            tx.execute("UPDATE hub SET offset=?1",[offset]).map_err(storage)?;
            tx.commit().map_err(storage)
        }).await
    }
}
