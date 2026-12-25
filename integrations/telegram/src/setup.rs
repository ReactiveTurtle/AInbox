//! Local operational setup. No public admin server, automatic reenrollment or plaintext secrets.
pub mod control_link;
mod hub_link;
use crate::{Adapter, Bot, Consumer, Error, secrets::SecretStore};
use rusqlite::TransactionBehavior;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    path::{Path, PathBuf},
};
use tokio_rusqlite::Connection;

const FILE: &str = "telegram-setup.sqlite3";
const APPLICATION_ID: i64 = 0x5447_5331;

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BotIdentity {
    pub id: i64,
    pub username: String,
    pub name: String,
}
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "state", rename_all = "camelCase", deny_unknown_fields)]
enum Registration {
    New,
    Attempted,
    Ready { id: i64 },
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Pairing {
    id: String,
    hash: Option<String>,
    started: i64,
    expires: i64,
    candidate: Option<Candidate>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Candidate {
    pub user_id: i64,
    pub chat_id: i64,
    pub name: String,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Config {
    origin: String,
    profile: String,
    registration: Registration,
    bot: Option<BotIdentity>,
    recipient: Option<Candidate>,
    pairing: Option<Pairing>,
    offset: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    control_origin: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    hub: Option<crate::relay::Binding>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SetupStatus {
    pub core_origin: String,
    pub consumer_id: Option<i64>,
    pub registration: &'static str,
    pub bot: Option<BotIdentity>,
    pub recipient: Option<Candidate>,
    pub pairing_id: Option<String>,
    pub pairing_expires_at: Option<i64>,
    pub candidate: Option<Candidate>,
    pub delivery: Option<crate::Status>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hub: Option<HubStatus>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HubStatus {
    pub origin: String,
    pub device_id: String,
    pub label: String,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PairingChallenge {
    pub id: String,
    pub command: String,
    pub bot_username: String,
    pub expires_at: i64,
}

fn random_hex() -> Result<String, Error> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|_| Error::Unavailable)?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}
fn hash(text: &str) -> String {
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
fn storage(_: rusqlite::Error) -> Error {
    Error::Storage
}
fn decode(body: String) -> Result<Config, Error> {
    let state: Config = serde_json::from_str(&body).map_err(|_| Error::ForeignState)?;
    if crate::http::loopback(&state.origin)?.as_str() != state.origin
        || state.profile.len() != 64
        || !state.profile.bytes().all(|b| b.is_ascii_hexdigit())
        || state.offset < 0
        || state.control_origin.as_ref().is_some_and(|origin| {
            crate::control::canonical_origin(origin).ok().as_ref() != Some(origin)
        })
        || matches!(state.registration,Registration::Ready{id} if id<=0)
        || state
            .recipient
            .as_ref()
            .is_some_and(|p| p.user_id <= 0 || p.user_id != p.chat_id)
        || state.recipient.is_some() && state.bot.is_none()
        || state.hub.as_ref().is_some_and(|hub| {
            crate::relay::origin(&hub.origin).is_err()
                || !crate::relay::valid_id(&hub.device_id)
                || !crate::hub::valid_label(&hub.label)
                || state.bot.is_none()
        })
    {
        return Err(Error::ForeignState);
    }
    Ok(state)
}
impl Config {
    fn reference(&self, role: &str) -> String {
        format!("v1/{}/{role}", self.profile)
    }
    fn status(&self, now: i64) -> SetupStatus {
        let pairing = self.pairing.as_ref().filter(|p| p.expires > now);
        SetupStatus {
            core_origin: self.origin.clone(),
            consumer_id: match self.registration {
                Registration::Ready { id } => Some(id),
                _ => None,
            },
            registration: match self.registration {
                Registration::New => "notRegistered",
                Registration::Attempted => "registrationUnconfirmed",
                Registration::Ready { .. } => "registered",
            },
            bot: self.bot.clone(),
            recipient: self.recipient.clone(),
            pairing_id: pairing.map(|p| p.id.clone()),
            pairing_expires_at: pairing.map(|p| p.expires),
            candidate: pairing.and_then(|p| p.candidate.clone()),
            delivery: None,
            hub: self.hub.as_ref().map(|hub| HubStatus {
                origin: hub.origin.clone(),
                device_id: hub.device_id.clone(),
                label: hub.label.clone(),
            }),
        }
    }
}

pub struct Setup<S: SecretStore> {
    directory: PathBuf,
    connection: Connection,
    _owner: File,
    secrets: S,
    fixture_bot_origin: Option<String>,
}
impl<S: SecretStore> Setup<S> {
    /// Directory must already exist and belong to this external adapter, not core.
    /// Passing an origin is explicit initial creation; omitted origin never creates a new profile.
    pub async fn open(directory: &Path, origin: Option<&str>, secrets: S) -> Result<Self, Error> {
        let path = directory.join(FILE);
        let origin = origin
            .map(|o| crate::http::loopback(o).map(|u| u.to_string()))
            .transpose()?;
        if !path.exists() && origin.is_none() {
            return Err(Error::SetupIncomplete);
        }
        let owner = crate::journal::owner(&path, FILE)?;
        let connection = Connection::open(&path).await.map_err(|_| Error::Storage)?;
        let setup = Self {
            directory: directory.to_owned(),
            connection,
            _owner: owner,
            secrets,
            fixture_bot_origin: None,
        };
        let fresh_profile = random_hex()?;
        let result=setup.call(move|db|{
            let tx=db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(storage)?;
            let id:i64=tx.query_row("PRAGMA application_id",[],|r|r.get(0)).map_err(storage)?;
            let version:i64=tx.query_row("PRAGMA user_version",[],|r|r.get(0)).map_err(storage)?;
            if id==0 && version==0 {
                let count:i64=tx.query_row("SELECT count(*) FROM sqlite_schema WHERE name NOT LIKE 'sqlite_%'",[],|r|r.get(0)).map_err(storage)?;
                if count!=0 { return Err(Error::ForeignState); }
                let core=origin.as_ref().ok_or(Error::SetupIncomplete)?;
                let config=Config { origin:core.clone(),profile:fresh_profile,registration:Registration::New,bot:None,recipient:None,pairing:None,offset:0,control_origin:None,hub:None };
                tx.execute_batch(&format!("CREATE TABLE setup(id INTEGER PRIMARY KEY CHECK(id=1),body TEXT NOT NULL);PRAGMA application_id={APPLICATION_ID};PRAGMA user_version=1;")).map_err(storage)?;
                tx.execute("INSERT INTO setup VALUES(1,?1)",[serde_json::to_string(&config).map_err(|_|Error::Storage)?]).map_err(storage)?;
            } else if id!=APPLICATION_ID || version!=1 { return Err(Error::ForeignState); }
            let config=decode(tx.query_row("SELECT body FROM setup WHERE id=1",[],|r|r.get(0)).map_err(storage)?)?;
            if origin.as_ref().is_some_and(|o|o!=&config.origin) { return Err(Error::ForeignState); }
            tx.commit().map_err(storage)?;
            db.execute_batch("PRAGMA synchronous=FULL;").map_err(storage)?;
            Ok(())
        }).await;
        if let Err(error) = result {
            setup.close().await?;
            return Err(error);
        }
        Ok(setup)
    }
    /// Explicit test injection; the shipped CLI never accepts Bot API origins or a plaintext store.
    pub fn with_loopback_bot_fixture(mut self, origin: &str) -> Result<Self, Error> {
        self.fixture_bot_origin = Some(crate::http::loopback(origin)?.to_string());
        Ok(self)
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
    async fn load(&self) -> Result<Config, Error> {
        self.call(|db| {
            decode(
                db.query_row("SELECT body FROM setup WHERE id=1", [], |r| r.get(0))
                    .map_err(storage)?,
            )
        })
        .await
    }
    async fn save(&self, state: &Config) -> Result<(), Error> {
        let body = serde_json::to_string(state).map_err(|_| Error::Storage)?;
        self.call(move |db| {
            let n = db
                .execute("UPDATE setup SET body=?1 WHERE id=1", [body])
                .map_err(storage)?;
            if n != 1 {
                return Err(Error::Storage);
            }
            Ok(())
        })
        .await
    }
    fn bot_for(&self, token: String) -> Result<Bot, Error> {
        let id = token
            .split_once(':')
            .and_then(|(id, _)| id.parse().ok())
            .ok_or(Error::Configuration)?;
        match &self.fixture_bot_origin {
            Some(origin) => Bot::loopback_fixture(id, token, origin),
            None => Bot::new(id, token),
        }
    }
    fn token(&self, state: &Config, role: &str) -> Result<String, Error> {
        self.secrets
            .get(&state.reference(role))?
            .ok_or(Error::CredentialMissing)
    }
    fn configured_bot(&self, state: &Config) -> Result<Bot, Error> {
        if let Some(hub) = &state.hub {
            Bot::via_hub(
                state.bot.as_ref().ok_or(Error::SetupIncomplete)?.id,
                &hub.origin,
                &hub.device_id,
                &self.token(state, "hub")?,
            )
        } else {
            self.bot_for(self.token(state, "bot")?)
        }
    }
    pub async fn status(&self, now: i64) -> Result<SetupStatus, Error> {
        delivery_status(&self.directory, self.load().await?, now)
    }
    pub(crate) async fn control_identity(&self) -> Result<(PathBuf, String), Error> {
        Ok((self.directory.clone(), self.load().await?.profile))
    }
    /// Read-only, safe while the single owning run/setup process is active. No keyring/network calls.
    pub fn read_status(directory: &Path, now: i64) -> Result<SetupStatus, Error> {
        Self::read_control_status(directory, now).map(|(_, status)| status)
    }
    // The control instance is the existing profile identity, not a caller-supplied label.
    pub(crate) fn read_control_status(
        directory: &Path,
        now: i64,
    ) -> Result<(String, SetupStatus), Error> {
        let path = directory.join(FILE);
        let db =
            rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
                .map_err(|_| Error::SetupIncomplete)?;
        let id: i64 = db
            .query_row("PRAGMA application_id", [], |r| r.get(0))
            .map_err(storage)?;
        let version: i64 = db
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .map_err(storage)?;
        if id != APPLICATION_ID || version != 1 {
            return Err(Error::ForeignState);
        }
        let config = decode(
            db.query_row("SELECT body FROM setup WHERE id=1", [], |r| r.get(0))
                .map_err(storage)?,
        )?;
        Ok((
            config.profile.clone(),
            delivery_status(directory, config, now)?,
        ))
    }
    pub async fn connect_bot(&mut self, token: String) -> Result<(), Error> {
        let mut state = self.load().await?;
        if state.hub.is_some() {
            return Err(Error::Conflict);
        }
        let bot = self.bot_for(token.clone())?;
        let identity = bot.identify().await?;
        bot.no_webhook().await?;
        if let Some(saved) = &state.bot {
            if saved.id != identity.id || self.token(&state, "bot")? != token {
                return Err(Error::Conflict);
            }
            return Ok(());
        }
        let reference = state.reference("bot");
        match self.secrets.get(&reference)? {
            Some(saved) if saved != token => return Err(Error::Conflict),
            Some(_) => {}
            None => self.secrets.set(&reference, &token)?,
        }
        state.bot = Some(identity);
        self.save(&state).await
    }
    pub async fn register_consumer(&mut self) -> Result<i64, Error> {
        let mut state = self.load().await?;
        if let Registration::Ready { id } = state.registration {
            Consumer::new(&state.origin, id, &self.token(&state, "consumer")?)?
                .verify_identity()
                .await?;
            return Ok(id);
        }
        if state.registration == Registration::Attempted {
            let Some(token) = self.secrets.get(&state.reference("consumer"))? else {
                return Err(Error::RegistrationUnknown);
            };
            let consumer = Consumer::recover(&state.origin, &token).await?;
            state.registration = Registration::Ready { id: consumer.id() };
            self.save(&state).await?;
            return Ok(consumer.id());
        }
        if self.secrets.get(&state.reference("consumer"))?.is_some() {
            return Err(Error::Conflict);
        }
        state.registration = Registration::Attempted;
        self.save(&state).await?; // Must commit BEFORE an irreversible registration POST.
        let (id, token) = Consumer::register(&state.origin).await?;
        self.secrets.set(&state.reference("consumer"), &token)?;
        state.registration = Registration::Ready { id };
        self.save(&state).await?;
        Ok(id)
    }
    pub async fn begin_pairing(
        &mut self,
        polling_ownership_confirmed: bool,
        now: i64,
    ) -> Result<PairingChallenge, Error> {
        if !polling_ownership_confirmed || now <= 0 {
            return Err(Error::Configuration);
        }
        let mut state = self.load().await?;
        if state.recipient.is_some() {
            return Err(Error::Conflict);
        }
        let identity = state.bot.as_ref().ok_or(Error::SetupIncomplete)?;
        let bot = self.configured_bot(&state)?;
        bot.verify_identity().await?;
        bot.no_webhook().await?;
        let code = random_hex()?;
        let pairing = Pairing {
            id: random_hex()?,
            hash: Some(hash(&code)),
            started: now,
            expires: now.checked_add(300000).ok_or(Error::Configuration)?,
            candidate: None,
        };
        let challenge = PairingChallenge {
            id: pairing.id.clone(),
            command: format!("/start {code}"),
            bot_username: identity.username.clone(),
            expires_at: pairing.expires,
        };
        state.pairing = Some(pairing);
        self.save(&state).await?;
        let pairing = state.pairing.as_ref().ok_or(Error::Storage)?;
        bot.register_pairing(
            pairing.hash.as_deref().ok_or(Error::Storage)?,
            pairing.expires,
        )
        .await?;
        Ok(challenge)
    }
    pub async fn poll_pairing(&mut self, now: i64) -> Result<SetupStatus, Error> {
        let started = std::time::Instant::now();
        let mut state = self.load().await?;
        let pairing = state
            .pairing
            .as_ref()
            .filter(|p| now >= p.started && now < p.expires)
            .ok_or(Error::PairingExpired)?;
        if pairing.hash.is_none() {
            return Ok(state.status(now));
        }
        let bot = self.configured_bot(&state)?;
        bot.verify_identity().await?;
        bot.no_webhook().await?;
        let updates = bot.updates(state.offset).await?;
        // Long polling can return a proof sent AFTER the method was entered.
        let received_now = now
            .checked_add(
                started
                    .elapsed()
                    .as_millis()
                    .try_into()
                    .map_err(|_| Error::Configuration)?,
            )
            .ok_or(Error::Configuration)?;
        if state
            .pairing
            .as_ref()
            .is_none_or(|p| received_now >= p.expires)
        {
            return Err(Error::PairingExpired);
        }
        let mut previous = state.offset - 1;
        for update in &updates {
            let id = update
                .get("update_id")
                .and_then(serde_json::Value::as_i64)
                .filter(|id| *id >= state.offset && *id > previous && *id < i64::MAX)
                .ok_or(Error::InvalidResponse)?;
            previous = id;
        }
        for update in updates {
            let id = update["update_id"].as_i64().ok_or(Error::InvalidResponse)?;
            if let Some(pairing) = &mut state.pairing
                && let Some(candidate) = proof(&update, pairing, received_now)
            {
                pairing.candidate = Some(candidate);
                pairing.hash = None;
            }
            state.offset = id + 1;
        }
        self.save(&state).await?;
        Ok(state.status(received_now))
    }
    pub async fn confirm_pairing(
        &mut self,
        pairing_id: &str,
        user_id: i64,
        chat_id: i64,
        now: i64,
    ) -> Result<(), Error> {
        let mut state = self.load().await?;
        if state.recipient.is_some() {
            return Err(Error::Conflict);
        }
        let pairing = state
            .pairing
            .as_ref()
            .filter(|p| p.id == pairing_id && now >= p.started && now < p.expires)
            .ok_or(Error::PairingExpired)?;
        let candidate = pairing
            .candidate
            .as_ref()
            .filter(|c| {
                c.user_id == user_id && c.chat_id == chat_id && user_id > 0 && user_id == chat_id
            })
            .ok_or(Error::Conflict)?;
        if pairing.hash.is_some() {
            return Err(Error::Conflict);
        }
        state.recipient = Some(candidate.clone());
        state.pairing = None;
        self.save(&state).await
    }
    /// Creates a delivery engine only from the saved, explicitly confirmed pairing.
    pub(crate) async fn pairing_offset(&self) -> Result<i64, Error> {
        Ok(self.load().await?.offset)
    }

    pub async fn adapter(&self) -> Result<Adapter, Error> {
        let state = self.load().await?;
        let Registration::Ready { id } = state.registration else {
            return Err(Error::SetupIncomplete);
        };
        let recipient = state.recipient.as_ref().ok_or(Error::SetupIncomplete)?;
        let saved_bot = state.bot.as_ref().ok_or(Error::SetupIncomplete)?;
        let bot = self.configured_bot(&state)?;
        if bot.id() != saved_bot.id {
            return Err(Error::Conflict);
        }
        let consumer = Consumer::new(&state.origin, id, &self.token(&state, "consumer")?)?;
        Adapter::open(
            &self.directory.join("telegram-consumer.sqlite3"),
            consumer,
            bot,
            recipient.user_id,
            recipient.chat_id,
        )
        .await
    }
    pub async fn close(self) -> Result<(), Error> {
        self.connection.close().await.map_err(|_| Error::Storage)?;
        drop(self._owner);
        Ok(())
    }
}

fn delivery_status(directory: &Path, state: Config, now: i64) -> Result<SetupStatus, Error> {
    let path = directory.join("telegram-consumer.sqlite3");
    let mut status = state.status(now);
    if path.exists() {
        let Registration::Ready { id } = state.registration else {
            return Err(Error::ForeignState);
        };
        let bot = state.bot.as_ref().ok_or(Error::ForeignState)?;
        let recipient = state.recipient.as_ref().ok_or(Error::ForeignState)?;
        let binding = crate::adapter_binding(
            &state.origin,
            id,
            bot.id,
            recipient.chat_id,
            state
                .hub
                .as_ref()
                .map(|hub| (hub.origin.as_str(), hub.device_id.as_str())),
        );
        status.delivery = crate::journal::Journal::read_status(&path, &binding)?;
    }
    Ok(status)
}

fn proof(update: &serde_json::Value, pairing: &Pairing, now: i64) -> Option<Candidate> {
    let m = update.get("message")?;
    let user = m.get("from")?;
    let user_id = user.get("id")?.as_i64()?;
    let chat_id = m.get("chat")?.get("id")?.as_i64()?;
    let date = m.get("date")?.as_i64()?;
    if m.get("chat")?.get("type")?.as_str()? != "private"
        || user.get("is_bot")?.as_bool()?
        || user_id <= 0
        || user_id != chat_id
        || m.get("forward_origin").is_some()
        || m.get("sender_chat").is_some()
        || date < pairing.started / 1000
        || date > now / 1000
        || now >= pairing.expires
    {
        return None;
    }
    let code = m.get("text")?.as_str()?.strip_prefix("/start ")?;
    if !pairing
        .hash
        .as_ref()
        .is_some_and(|expected| expected == &hash(code))
    {
        return None;
    }
    Some(Candidate {
        user_id,
        chat_id,
        name: user
            .get("first_name")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("Telegram user")
            .to_owned(),
    })
}
