#[cfg(test)]
use crate::Entry;
use crate::{Error, Page};
use reqwest::{Client, Response, StatusCode, Url};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::time::Duration;
mod projection;
mod retirement;
use projection::valid_entry;

#[cfg(test)]
mod identity_tests;

pub(crate) fn client() -> Result<Client, Error> {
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
pub(crate) async fn decode<T: DeserializeOwned>(
    mut response: Response,
    max: usize,
) -> Result<T, Error> {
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
        self.action_payload(
            entry,
            operation,
            text.map(|text| json!({"type":"newTask","text":text})),
        )
        .await
    }
    pub(crate) async fn answer_question(
        &self,
        entry: i64,
        operation: &str,
        answer: Option<&Value>,
    ) -> Result<Value, Error> {
        self.action_payload(
            entry,
            operation,
            answer.map(|answer| json!({"type":"answerQuestion","answer":answer})),
        )
        .await
    }
    async fn action_payload(
        &self,
        entry: i64,
        operation: &str,
        action: Option<Value>,
    ) -> Result<Value, Error> {
        let path = format!("v1/consumers/inbox/{entry}/actions");
        let is_post = action.is_some();
        let response = if let Some(mut action) = action {
            action["operationId"] = json!(operation);
            self.client
                .post(self.base.join(&path).map_err(|_| Error::Configuration)?)
                .header(reqwest::header::AUTHORIZATION, self.authorization.clone())
                .json(&action)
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
            401 | 403 if is_post => Ok(json!({"operationId":operation,"state":"rejected"})),
            401 => Err(Error::Unauthorized),
            403 => Err(Error::Forbidden),
            409 if is_post => Ok(json!({"operationId":operation,"state":"stale"})),
            404 if is_post => Ok(json!({"operationId":operation,"state":"rejected"})),
            _ => Err(Error::Unavailable),
        }
    }
}

#[cfg(test)]
mod question_projection_tests {
    use super::*;

    fn entry() -> Value {
        json!({"id":1,"source":{"id":2,"name":"OpenCode"},"title":"Question","message":"Waiting",
            "createdAtMillis":3,"state":"active","sourceRef":{"sessionId":"ses_one","requestId":"frm_one"},
            "question":{"fields":[{"type":"text","key":"internal_key","title":"Ваш ответ","required":true}]},
            "availableActions":["answerQuestion"]})
    }
    #[test]
    fn question_entry_is_typed_addressed_and_not_an_informational_completion() {
        let entry: Entry = serde_json::from_value(entry()).unwrap();
        assert!(valid_entry(&entry, 0));
        assert!(!entry.informational());
        assert!(entry.parts().concat().contains("Ваш ответ"));
        assert!(!entry.parts().concat().contains("internal_key"));
    }
    #[test]
    fn question_requires_its_original_request_and_cannot_be_a_completion() {
        for key in ["sessionId", "requestId"] {
            let mut raw = entry();
            raw["sourceRef"].as_object_mut().unwrap().remove(key);
            assert!(!valid_entry(&serde_json::from_value(raw).unwrap(), 0));
        }
        let mut raw = entry();
        raw["completion"] = json!({});
        assert!(!valid_entry(&serde_json::from_value(raw).unwrap(), 0));
    }
    #[tokio::test]
    async fn forbidden_status_get_is_not_proof_that_a_started_action_was_rejected() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let router = axum::Router::new().route(
            "/v1/consumers/inbox/{entry}/actions/{operation}",
            axum::routing::get(|| async { StatusCode::FORBIDDEN }),
        );
        let task = tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });
        let consumer = Consumer::new(&origin, 1, &format!("ainbox_{}", "a".repeat(64))).unwrap();
        let result = consumer
            .answer_question(1, "00000000-0000-4000-8000-000000000001", None)
            .await;
        task.abort();
        assert!(matches!(result, Err(Error::Forbidden)));
    }
}

#[derive(Deserialize, serde::Serialize)]
struct Envelope<T> {
    ok: bool,
    result: Option<T>,
    error_code: Option<i64>,
    description: Option<String>,
    parameters: Option<ResponseParameters>,
}
#[derive(Deserialize, serde::Serialize)]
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
    hub: Option<(String, reqwest::header::HeaderValue)>,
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
        self.updates_timeout(offset, 10, false).await
    }
    pub(crate) async fn reply_updates(&self, offset: i64) -> Result<Vec<Value>, Error> {
        self.updates_timeout(offset, 1, true).await
    }
    async fn updates_timeout(
        &self,
        offset: i64,
        timeout: i64,
        callbacks: bool,
    ) -> Result<Vec<Value>, Error> {
        let (status, envelope) = self
            .call::<Vec<Value>>(
                "getUpdates",
                json!({"offset":offset,"timeout":timeout,"limit":100,"allowed_updates":if callbacks{vec!["message","callback_query"]}else{vec!["message"]}}),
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
            hub: None,
        })
    }
    /// A device credential is not a Bot token. The hub, not this transport, polls Telegram.
    pub fn via_hub(id: i64, origin: &str, device: &str, key: &str) -> Result<Self, Error> {
        if id <= 0 || !crate::relay::valid_id(device) || !crate::relay::valid_key(key) {
            return Err(Error::Configuration);
        }
        let mut authorization = reqwest::header::HeaderValue::from_str(&format!("Bearer {key}"))
            .map_err(|_| Error::Configuration)?;
        authorization.set_sensitive(true);
        Ok(Self {
            client: client()?,
            base: crate::relay::origin(origin)?,
            token: String::new(),
            id,
            hub: Some((device.to_owned(), authorization)),
        })
    }
    pub(crate) fn hub_binding(&self) -> Option<(&str, &str)> {
        self.hub
            .as_ref()
            .map(|(device, _)| (self.base.as_str(), device.as_str()))
    }
    pub(crate) async fn register_pairing(&self, hash: &str, expires: i64) -> Result<(), Error> {
        let Some((_, authorization)) = &self.hub else {
            return Ok(());
        };
        let response = self
            .client
            .post(
                self.base
                    .join("v1/device/pairing")
                    .map_err(|_| Error::Configuration)?,
            )
            .header(reqwest::header::AUTHORIZATION, authorization.clone())
            .json(&json!({"hash":hash,"expiresAtMillis":expires}))
            .send()
            .await
            .map_err(|_| Error::Unavailable)?;
        if response.status().is_success() {
            Ok(())
        } else {
            Err(Error::Unavailable)
        }
    }
    pub(crate) async fn raw(
        &self,
        method: &str,
        body: Value,
    ) -> Result<(StatusCode, Value), Error> {
        let (status, envelope) = self.call::<Value>(method, body).await?;
        Ok((
            status,
            serde_json::to_value(envelope).map_err(|_| Error::InvalidResponse)?,
        ))
    }
    pub(crate) fn id(&self) -> i64 {
        self.id
    }
    async fn call<T: DeserializeOwned>(
        &self,
        method: &str,
        body: Value,
    ) -> Result<(StatusCode, Envelope<T>), Error> {
        let path = if self.hub.is_some() {
            format!("v1/device/bot/{method}")
        } else {
            format!("./bot{}/{method}", self.token)
        };
        let url = self.base.join(&path).map_err(|_| Error::Configuration)?;
        let mut request = self.client.post(url);
        if let Some((_, authorization)) = &self.hub {
            request = request.header(reqwest::header::AUTHORIZATION, authorization.clone());
        }
        let response = request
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
        // A temporary Telegram outage is not evidence that the credential is invalid.
        if status.is_server_error() {
            return Err(Error::Unavailable);
        }
        if !status.is_success()
            || !envelope.ok
            || envelope.result.is_none_or(|b| b.id != self.id || !b.is_bot)
        {
            return Err(Error::Unauthorized);
        }
        Ok(())
    }
    pub(crate) async fn send(&self, chat: i64, text: &str) -> SendResult {
        self.send_markup(chat, text, None).await
    }
    pub(crate) async fn send_markup(
        &self,
        chat: i64,
        text: &str,
        markup: Option<&Value>,
    ) -> SendResult {
        #[derive(Deserialize)]
        struct Sent {
            message_id: i64,
        }
        let mut body =
            json!({"chat_id":chat,"text":text,"link_preview_options":{"is_disabled":true}});
        if let Some(markup) = markup {
            body["reply_markup"] = markup.clone();
        }
        match self.call::<Sent>("sendMessage", body).await {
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
    pub(crate) async fn edit_question(
        &self,
        chat: i64,
        message: i64,
        text: &str,
        markup: &Value,
    ) -> Result<(), Error> {
        let(status,reply)=self.call::<Value>("editMessageText",json!({"chat_id":chat,"message_id":message,"text":text,"reply_markup":markup,"link_preview_options":{"is_disabled":true}})).await?;
        if status.is_success() && reply.ok
            || status == StatusCode::BAD_REQUEST
                && !reply.ok
                && reply.error_code == Some(400)
                && reply
                    .description
                    .as_deref()
                    .is_some_and(|text| text.starts_with("Bad Request: message is not modified"))
        {
            Ok(())
        } else {
            Err(Error::Unavailable)
        }
    }
    pub(crate) async fn answer_callback(&self, id: &str, text: &str) -> Result<(), Error> {
        let (status, reply) = self
            .call::<bool>(
                "answerCallbackQuery",
                json!({"callback_query_id":id,"text":text}),
            )
            .await?;
        if status.is_success() && reply.ok && reply.result == Some(true) {
            Ok(())
        } else {
            Err(Error::Unavailable)
        }
    }
}
