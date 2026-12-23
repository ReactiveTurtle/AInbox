use crate::{Entry, Error, Page};
use reqwest::{Client, Response, StatusCode, Url};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::time::Duration;

fn client() -> Result<Client, Error> {
    Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(|_| Error::Configuration)
}
pub(crate) fn loopback(origin: &str) -> Result<Url, Error> {
    let url = Url::parse(origin).map_err(|_| Error::Configuration)?;
    if url.scheme() != "http"
        || url.host_str() != Some("127.0.0.1")
        || url.port().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(Error::Configuration);
    }
    Ok(url)
}
async fn decode<T: DeserializeOwned>(mut response: Response, max: usize) -> Result<T, Error> {
    if response
        .content_length()
        .is_some_and(|size| size > max as u64)
    {
        return Err(Error::InvalidResponse);
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| Error::Unavailable)? {
        if bytes.len() + chunk.len() > max {
            return Err(Error::InvalidResponse);
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| Error::InvalidResponse)
}

/// Consumer identity and read-only snapshots, never an owner/Producer credential.
pub struct Consumer {
    client: Client,
    base: Url,
    authorization: reqwest::header::HeaderValue,
    id: i64,
}
impl Consumer {
    pub(crate) async fn register(origin: &str) -> Result<(i64, String), Error> {
        #[derive(Deserialize)]
        struct Registered {
            id: i64,
            token: String,
        }
        let response = client()?
            .post(
                loopback(origin)?
                    .join("v1/consumers")
                    .map_err(|_| Error::Configuration)?,
            )
            .json(&json!({"name":"Telegram"}))
            .send()
            .await
            .map_err(|_| Error::Unavailable)?;
        if response.status() != StatusCode::CREATED {
            return Err(Error::Unavailable);
        }
        let registered: Registered = decode(response, 16 * 1024).await?;
        Self::new(origin, registered.id, &registered.token)?;
        Ok((registered.id, registered.token))
    }
    pub(crate) async fn recover(origin: &str, token: &str) -> Result<Self, Error> {
        let candidate = Self::new(origin, 1, token)?;
        let info: Value = candidate.get("v1/consumers/current").await?;
        let id = info
            .get("id")
            .and_then(Value::as_i64)
            .filter(|id| *id > 0)
            .ok_or(Error::InvalidResponse)?;
        if !info.get("revokedAtMillis").is_some_and(Value::is_null) {
            return Err(Error::Unauthorized);
        }
        Self::new(origin, id, token)
    }
    pub fn new(origin: &str, id: i64, token: &str) -> Result<Self, Error> {
        if id <= 0
            || token.len() != 71
            || !token.starts_with("ainbox_")
            || !token[7..].bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(Error::Configuration);
        }
        let mut authorization = reqwest::header::HeaderValue::from_str(&format!("Bearer {token}"))
            .map_err(|_| Error::Configuration)?;
        authorization.set_sensitive(true);
        Ok(Self {
            client: client()?,
            base: loopback(origin)?,
            authorization,
            id,
        })
    }
    pub(crate) fn origin(&self) -> &str {
        self.base.as_str()
    }
    pub(crate) fn id(&self) -> i64 {
        self.id
    }
    async fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T, Error> {
        let response = self
            .client
            .get(self.base.join(path).map_err(|_| Error::Configuration)?)
            .header(reqwest::header::AUTHORIZATION, self.authorization.clone())
            .send()
            .await
            .map_err(|_| Error::Unavailable)?;
        match response.status() {
            StatusCode::OK => decode(response, 16 * 1024 * 1024).await,
            StatusCode::UNAUTHORIZED => Err(Error::Unauthorized),
            StatusCode::FORBIDDEN => Err(Error::Forbidden),
            _ => Err(Error::Unavailable),
        }
    }
    pub async fn verify_identity(&self) -> Result<(), Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Identity {
            id: i64,
            revoked_at_millis: Option<i64>,
        }
        let decoded: Identity = self.get("v1/consumers/current").await?;
        if decoded.id != self.id || decoded.revoked_at_millis.is_some() {
            return Err(Error::Unauthorized);
        }
        Ok(())
    }
    pub(crate) async fn page(&self, after: i64) -> Result<Page, Error> {
        // One entry bounds maximum response size even for 1 MiB escaped payloads.
        let page: Page = self
            .get(&format!(
                "v1/consumers/inbox?after={after}&limit=1&includeInactive=true"
            ))
            .await?;
        if page.items.len() > 1
            || page.items.iter().any(|e| !valid_entry(e, after))
            || page
                .next_after
                .is_some_and(|next| next <= after || page.items.last().is_none_or(|e| e.id != next))
        {
            return Err(Error::InvalidResponse);
        }
        Ok(page)
    }
    pub(crate) async fn action(
        &self,
        entry: i64,
        operation: &str,
        text: Option<&str>,
    ) -> Result<Value, Error> {
        let path = format!("v1/consumers/inbox/{entry}/actions");
        let response = if let Some(text) = text {
            self.client
                .post(self.base.join(&path).map_err(|_| Error::Configuration)?)
                .header(reqwest::header::AUTHORIZATION, self.authorization.clone())
                .json(&json!({"operationId":operation,"type":"newTask","text":text}))
                .send()
                .await
        } else {
            self.client
                .get(
                    self.base
                        .join(&format!("{path}/{operation}"))
                        .map_err(|_| Error::Configuration)?,
                )
                .header(reqwest::header::AUTHORIZATION, self.authorization.clone())
                .send()
                .await
        }
        .map_err(|_| Error::Unavailable)?;
        match response.status().as_u16() {
            200 | 202 => {
                let receipt: Value = decode(response, 64 * 1024).await?;
                if receipt["operationId"] != operation
                    || !receipt["state"].as_str().is_some_and(|state| {
                        [
                            "pending",
                            "dispatching",
                            "accepted",
                            "stale",
                            "rejected",
                            "unknown",
                        ]
                        .contains(&state)
                    })
                {
                    return Err(Error::InvalidResponse);
                }
                Ok(receipt)
            }
            401 | 403 => Ok(json!({"operationId":operation,"state":"rejected"})),
            409 if text.is_some() => Ok(json!({"operationId":operation,"state":"stale"})),
            404 if text.is_some() => Ok(json!({"operationId":operation,"state":"rejected"})),
            _ => Err(Error::Unavailable),
        }
    }
}
fn valid_entry(entry: &Entry, after: i64) -> bool {
    entry.id > after
        && entry.source.id > 0
        && entry.created_at_millis > 0
        && !entry.title.trim().is_empty()
        && entry.title.chars().count() <= 240
        && !entry.title.chars().any(char::is_control)
        && !entry.message.trim().is_empty()
        && !entry.message.contains('\0')
        && entry.message.len() <= 1024 * 1024
        && entry.source.name.len() <= 1024
        && entry.source_ref.as_ref().is_none_or(Value::is_object)
        && entry.session_title.as_ref().is_none_or(|title| {
            !title.trim().is_empty()
                && title.chars().count() <= 240
                && !title.chars().any(char::is_control)
        })
        && (entry.completion.is_none()
            || (entry.question.is_none()
                && entry.source_ref.as_ref().is_some_and(|reference| {
                    reference
                        .get("sessionId")
                        .and_then(Value::as_str)
                        .is_some_and(|id| !id.is_empty())
                        && reference
                            .get("messageId")
                            .and_then(Value::as_str)
                            .is_some_and(|id| !id.is_empty())
                        && reference.get("requestId").is_none_or(Value::is_null)
                })))
}

#[derive(Deserialize)]
struct Envelope<T> {
    ok: bool,
    result: Option<T>,
    error_code: Option<i64>,
    description: Option<String>,
    parameters: Option<ResponseParameters>,
}
#[derive(Deserialize)]
struct ResponseParameters {
    retry_after: Option<i64>,
}
pub(crate) enum SendResult {
    Sent(i64),
    Rejected,
    Unknown,
    RateLimited(i64),
}

/// Fixed Telegram API in production. Fixture injection is limited to explicit literal loopback.
pub struct Bot {
    client: Client,
    base: Url,
    token: String,
    id: i64,
}
impl Bot {
    pub(crate) async fn identify(&self) -> Result<crate::setup::BotIdentity, Error> {
        #[derive(Deserialize)]
        struct Identity {
            id: i64,
            is_bot: bool,
            username: String,
            first_name: String,
        }
        let (status, envelope) = self.call::<Identity>("getMe", json!({})).await?;
        let bot = envelope.result.ok_or(Error::InvalidResponse)?;
        if !status.is_success()
            || !envelope.ok
            || !bot.is_bot
            || bot.id != self.id
            || !(5..=64).contains(&bot.username.len())
            || !bot
                .username
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            return Err(Error::Unauthorized);
        }
        Ok(crate::setup::BotIdentity {
            id: bot.id,
            username: bot.username,
            name: bot.first_name,
        })
    }
    pub(crate) async fn no_webhook(&self) -> Result<(), Error> {
        #[derive(Deserialize)]
        struct Webhook {
            url: String,
        }
        let (status, envelope) = self.call::<Webhook>("getWebhookInfo", json!({})).await?;
        if !status.is_success() || !envelope.ok {
            return Err(Error::Unavailable);
        }
        if !envelope
            .result
            .ok_or(Error::InvalidResponse)?
            .url
            .is_empty()
        {
            return Err(Error::PollingConflict);
        }
        Ok(())
    }
    pub(crate) async fn updates(&self, offset: i64) -> Result<Vec<Value>, Error> {
        self.updates_timeout(offset, 10).await
    }
    pub(crate) async fn reply_updates(&self, offset: i64) -> Result<Vec<Value>, Error> {
        self.updates_timeout(offset, 1).await
    }
    async fn updates_timeout(&self, offset: i64, timeout: i64) -> Result<Vec<Value>, Error> {
        let (status, envelope) = self
            .call::<Vec<Value>>(
                "getUpdates",
                json!({"offset":offset,"timeout":timeout,"limit":100,"allowed_updates":["message"]}),
            )
            .await?;
        if status == StatusCode::CONFLICT {
            return Err(Error::PollingConflict);
        }
        if !status.is_success() || !envelope.ok {
            return Err(Error::Unavailable);
        }
        let result = envelope.result.ok_or(Error::InvalidResponse)?;
        if result.len() > 100 {
            return Err(Error::InvalidResponse);
        }
        Ok(result)
    }
    pub fn new(id: i64, token: String) -> Result<Self, Error> {
        Self::build(
            id,
            token,
            Url::parse("https://api.telegram.org/").map_err(|_| Error::Configuration)?,
        )
    }
    pub fn loopback_fixture(id: i64, token: String, origin: &str) -> Result<Self, Error> {
        Self::build(id, token, loopback(origin)?)
    }
    fn build(id: i64, token: String, base: Url) -> Result<Self, Error> {
        let Some((number, secret)) = token.split_once(':') else {
            return Err(Error::Configuration);
        };
        if id <= 0
            || number.parse::<i64>().ok() != Some(id)
            || secret.is_empty()
            || token.len() > 256
            || !secret
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        {
            return Err(Error::Configuration);
        }
        Ok(Self {
            client: client()?,
            base,
            token,
            id,
        })
    }
    pub(crate) fn id(&self) -> i64 {
        self.id
    }
    async fn call<T: DeserializeOwned>(
        &self,
        method: &str,
        body: Value,
    ) -> Result<(StatusCode, Envelope<T>), Error> {
        let url = self
            .base
            // A token's colon must not be interpreted as a relative URL scheme.
            .join(&format!("./bot{}/{method}", self.token))
            .map_err(|_| Error::Configuration)?;
        let response = self
            .client
            .post(url)
            .json(&body)
            .send()
            .await
            .map_err(|_| Error::Unavailable)?;
        let status = response.status();
        // Up to 100 ordinary 4096-character updates legitimately exceed a 64 KiB receipt.
        let cap = if method == "getUpdates" {
            4 * 1024 * 1024
        } else {
            64 * 1024
        };
        let envelope: Envelope<T> = decode(response, cap).await?;
        if status == StatusCode::TOO_MANY_REQUESTS
            && !envelope.ok
            && envelope.error_code == Some(429)
            && let Some(seconds) = envelope
                .parameters
                .as_ref()
                .and_then(|p| p.retry_after)
                .filter(|s| *s > 0 && s.checked_mul(1000).is_some())
        {
            return Err(Error::RateLimited(seconds));
        }
        Ok((status, envelope))
    }
    pub async fn verify_identity(&self) -> Result<(), Error> {
        #[derive(Deserialize)]
        struct Identity {
            id: i64,
            is_bot: bool,
        }
        let (status, envelope) = self.call::<Identity>("getMe", json!({})).await?;
        if !status.is_success()
            || !envelope.ok
            || envelope.result.is_none_or(|b| b.id != self.id || !b.is_bot)
        {
            return Err(Error::Unauthorized);
        }
        Ok(())
    }
    pub(crate) async fn send(&self, chat: i64, text: &str) -> SendResult {
        #[derive(Deserialize)]
        struct Sent {
            message_id: i64,
        }
        match self
            .call::<Sent>(
                "sendMessage",
                json!({"chat_id":chat,"text":text,"link_preview_options":{"is_disabled":true}}),
            )
            .await
        {
            Ok((status, envelope)) if status.is_success() && envelope.ok => match envelope.result {
                Some(sent) if sent.message_id > 0 => SendResult::Sent(sent.message_id),
                _ => SendResult::Unknown,
            },
            Err(Error::RateLimited(seconds)) => SendResult::RateLimited(seconds),
            // Never automatically replay even a definitive rejection in this first engine slice.
            Ok((status, envelope))
                if status.is_client_error() && !envelope.ok && envelope.error_code.is_some() =>
            {
                SendResult::Rejected
            }
            _ => SendResult::Unknown,
        }
    }
    pub(crate) async fn retire(
        &self,
        chat: i64,
        id: i64,
        stop: Option<&tokio::sync::watch::Receiver<bool>>,
    ) -> Result<bool, Error> {
        let (status, envelope) = self
            .call::<bool>("deleteMessage", json!({"chat_id":chat,"message_id":id}))
            .await?;
        if status.is_success() && envelope.ok && envelope.result == Some(true) {
            return Ok(true);
        }
        if status == StatusCode::BAD_REQUEST && !envelope.ok && envelope.error_code == Some(400) {
            let description = envelope.description.as_deref().unwrap_or("");
            if description.contains("message to delete not found") {
                return Ok(true);
            }
            if description.starts_with("Bad Request: message can't be deleted") {
                if crate::stopping(stop) {
                    return Ok(false);
                }
                let (status, edited) = self.call::<Value>("editMessageText", json!({"chat_id":chat,"message_id":id,"text":"🗃️ Неактуально.","reply_markup":{"inline_keyboard":[]}})).await?;
                if status.is_success() && edited.ok
                    || status == StatusCode::BAD_REQUEST
                        && !edited.ok
                        && edited.error_code == Some(400)
                        && edited
                            .description
                            .as_deref()
                            .is_some_and(|v| v.starts_with("Bad Request: message is not modified"))
                {
                    return Ok(true);
                }
            }
        }
        Err(Error::Unavailable)
    }
}
