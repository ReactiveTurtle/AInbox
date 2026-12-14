//! Small Bot API adapter for connection settings only. Never expose reqwest errors/URLs.
use crate::telegram::{BotIdentity, Recipient};
use serde::{Deserialize, de::DeserializeOwned};

#[derive(Clone)]
pub struct TelegramApi {
    client: reqwest::Client,
    origin: String,
}
pub struct ScreenshotDocument {
    pub caption: String,
    pub png: Vec<u8>,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TelegramError {
    InvalidToken,
    PollingConflict,
    Unavailable,
    Rejected,
    NotModified,
}

#[derive(Deserialize)]
struct Envelope<T> {
    ok: bool,
    result: Option<T>,
    error_code: Option<i64>,
    description: Option<String>,
}

#[derive(Deserialize)]
struct Bot {
    id: i64,
    is_bot: bool,
    username: Option<String>,
    first_name: String,
}

#[derive(Deserialize)]
struct Webhook {
    url: String,
}

#[derive(Deserialize)]
pub struct Update {
    pub update_id: i64,
    message: Option<Message>,
    callback_query: Option<CallbackQuery>,
}
#[derive(Deserialize)]
struct CallbackQuery {
    id: String,
    from: User,
    message: Option<CallbackMessage>,
    data: Option<String>,
    inline_message_id: Option<String>,
}
#[derive(Deserialize)]
struct CallbackMessage {
    message_id: i64,
    chat: Chat,
    forward_origin: Option<serde_json::Value>,
}
#[derive(Deserialize)]
struct Message {
    reply_to_message: Option<serde_json::Value>,
    from: Option<User>,
    chat: Chat,
    text: Option<String>,
    date: i64,
    forward_origin: Option<serde_json::Value>,
    sender_chat: Option<serde_json::Value>,
}
#[derive(Deserialize)]
struct User {
    id: i64,
    is_bot: bool,
    first_name: String,
}
#[derive(Deserialize)]
struct Chat {
    id: i64,
    #[serde(rename = "type")]
    kind: String,
}

impl Update {
    pub fn callback(&self, user: i64, chat: i64) -> Option<(&str, i64, &str)> {
        let q = self.callback_query.as_ref()?;
        let m = q.message.as_ref()?;
        if q.from.id != user
            || q.from.is_bot
            || m.chat.id != chat
            || m.chat.kind != "private"
            || q.inline_message_id.is_some()
            || m.forward_origin.is_some()
            || q.id.is_empty()
            || m.message_id <= 0
        {
            return None;
        }
        Some((&q.id, m.message_id, q.data.as_deref()?))
    }
    pub fn answer(&self, user: i64, chat: i64) -> Option<(i64, String)> {
        let m = self.message.as_ref()?;
        if m.from.as_ref()?.id != user
            || m.from.as_ref()?.is_bot
            || m.chat.id != chat
            || m.chat.kind != "private"
            || m.forward_origin.is_some()
            || m.sender_chat.is_some()
        {
            return None;
        }
        Some((
            m.reply_to_message.as_ref()?["message_id"].as_i64()?,
            m.text.clone()?,
        ))
    }
    pub fn pairing_proof(&self) -> Option<(&str, Recipient, i64)> {
        let m = self.message.as_ref()?;
        let user = m.from.as_ref()?;
        if m.chat.kind != "private"
            || user.is_bot
            || m.forward_origin.is_some()
            || m.sender_chat.is_some()
            || m.chat.id != user.id
        {
            return None;
        }
        let code = m.text.as_deref()?.strip_prefix("/start ")?;
        Some((
            code,
            Recipient {
                user_id: user.id,
                chat_id: m.chat.id,
                name: user.first_name.clone(),
            },
            m.date,
        ))
    }
}

impl TelegramApi {
    pub fn new() -> Result<Self, TelegramError> {
        Self::build("https://api.telegram.org".into())
    }
    /// Injection for isolated tests only; deployed CLI always calls new().
    pub fn loopback_fixture(origin: String) -> Result<Self, TelegramError> {
        let uri = reqwest::Url::parse(&origin).map_err(|_| TelegramError::Unavailable)?;
        if uri.scheme() != "http"
            || uri.host_str() != Some("127.0.0.1")
            || uri.port().is_none()
            || uri.path() != "/"
            || uri.query().is_some()
            || uri.fragment().is_some()
            || !uri.username().is_empty()
            || uri.password().is_some()
        {
            return Err(TelegramError::Unavailable);
        }
        Self::build(origin.trim_end_matches('/').into())
    }
    fn build(origin: String) -> Result<Self, TelegramError> {
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(std::time::Duration::from_secs(5))
            .timeout(std::time::Duration::from_secs(20))
            .build()
            .map_err(|_| TelegramError::Unavailable)?;
        Ok(Self { client, origin })
    }
    async fn call<T: DeserializeOwned>(
        &self,
        token: &str,
        method: &str,
        body: serde_json::Value,
    ) -> Result<T, TelegramError> {
        let response = self
            .client
            .post(format!("{}/bot{token}/{method}", self.origin))
            .json(&body)
            .send()
            .await
            .map_err(|_| TelegramError::Unavailable)?;
        let status = response.status();
        if status == reqwest::StatusCode::UNAUTHORIZED {
            return Err(TelegramError::InvalidToken);
        }
        if status == reqwest::StatusCode::CONFLICT {
            return Err(TelegramError::PollingConflict);
        }
        let result: Envelope<T> = response
            .json()
            .await
            .map_err(|_| TelegramError::Unavailable)?;
        if !status.is_success() || !result.ok {
            if matches!(
                method,
                "editMessageText" | "editMessageCaption" | "editMessageReplyMarkup"
            ) && result.error_code == Some(400)
                && result
                    .description
                    .as_deref()
                    .is_some_and(|d| d.starts_with("Bad Request: message is not modified"))
            {
                return Err(TelegramError::NotModified);
            }
            return Err(match result.error_code {
                Some(401 | 404) => TelegramError::InvalidToken,
                Some(409) => TelegramError::PollingConflict,
                Some(400) => TelegramError::Rejected,
                _ => TelegramError::Unavailable,
            });
        }
        result.result.ok_or(TelegramError::Unavailable)
    }
    pub async fn identify(&self, token: &str) -> Result<BotIdentity, TelegramError> {
        let bot: Bot = self.call(token, "getMe", serde_json::json!({})).await?;
        let username = bot
            .username
            .filter(|name| {
                (5..=64).contains(&name.len())
                    && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            })
            .ok_or(TelegramError::Unavailable)?;
        if !bot.is_bot || bot.id <= 0 {
            return Err(TelegramError::Unavailable);
        }
        Ok(BotIdentity {
            id: bot.id,
            username,
            name: bot.first_name,
        })
    }
    pub async fn has_webhook(&self, token: &str) -> Result<bool, TelegramError> {
        let hook: Webhook = self
            .call(token, "getWebhookInfo", serde_json::json!({}))
            .await?;
        Ok(!hook.url.is_empty())
    }
    pub async fn updates(&self, token: &str, offset: i64) -> Result<Vec<Update>, TelegramError> {
        self.call(token, "getUpdates", serde_json::json!({"offset":offset,"timeout":10,"limit":100,"allowed_updates":["message","callback_query"]})).await
    }
    pub async fn test_message(
        &self,
        token: &str,
        recipient: &Recipient,
    ) -> Result<(), TelegramError> {
        let _: serde_json::Value = self.call(token, "sendMessage", serde_json::json!({"chat_id":recipient.chat_id,"text":"AInbox: получатель подтверждён. Это тестовое сообщение подключения.","disable_notification":true})).await?;
        Ok(())
    }
    pub async fn send(&self, token: &str, chat: i64, text: &str) -> Result<i64, TelegramError> {
        self.send_markup(token, chat, text, None).await
    }
    /// Preserve the original screenshot bytes and legibility; Telegram photos may be recompressed.
    pub async fn send_screenshot(
        &self,
        token: &str,
        chat: i64,
        png: Vec<u8>,
    ) -> Result<i64, TelegramError> {
        self.send_document(token, chat, png, "Скриншот из AInbox", None)
            .await
    }
    pub async fn send_document(
        &self,
        token: &str,
        chat: i64,
        png: Vec<u8>,
        caption: &str,
        markup: Option<serde_json::Value>,
    ) -> Result<i64, TelegramError> {
        if caption.encode_utf16().count() > 1024 {
            return Err(TelegramError::Rejected);
        }
        #[derive(Deserialize)]
        struct Sent {
            message_id: i64,
        }
        let part = reqwest::multipart::Part::bytes(png)
            .file_name("screenshot.png")
            .mime_str("image/png")
            .map_err(|_| TelegramError::Unavailable)?;
        let mut form = reqwest::multipart::Form::new()
            .text("chat_id", chat.to_string())
            .text("caption", caption.to_owned())
            .text("disable_content_type_detection", "true")
            .part("document", part);
        if let Some(markup) = markup {
            form = form.text("reply_markup", markup.to_string());
        }
        let sent: Sent = self.upload(token, "sendDocument", form).await?;
        if sent.message_id > 0 {
            Ok(sent.message_id)
        } else {
            Err(TelegramError::Unavailable)
        }
    }
    /// One PNG is one captioned message; multiple PNGs are an original-file album.
    /// No fallback sends if the outcome of the single HTTP call is uncertain.
    pub async fn send_completion_documents(
        &self,
        token: &str,
        chat: i64,
        mut documents: Vec<ScreenshotDocument>,
        read: bool,
    ) -> Result<Vec<i64>, TelegramError> {
        if documents.is_empty()
            || documents.len() > 10
            || documents
                .iter()
                .any(|d| d.caption.encode_utf16().count() > 1024)
        {
            return Err(TelegramError::Rejected);
        }
        if documents.len() == 1 {
            let d = documents.remove(0);
            return self
                .send_document(token, chat, d.png, &d.caption, Some(read_markup(read)))
                .await
                .map(|id| vec![id]);
        }
        let mut form = reqwest::multipart::Form::new().text("chat_id", chat.to_string());
        let mut media = Vec::new();
        for (index, document) in documents.into_iter().enumerate() {
            let name = format!("screenshot{index}");
            let part = reqwest::multipart::Part::bytes(document.png)
                .file_name(format!("screenshot-{}.png", index + 1))
                .mime_str("image/png")
                .map_err(|_| TelegramError::Unavailable)?;
            media.push(serde_json::json!({"type":"document","media":format!("attach://{name}"),"caption":document.caption,"disable_content_type_detection":true}));
            form = form.part(name, part);
        }
        let count = media.len();
        form = form.text("media", serde_json::Value::Array(media).to_string());
        #[derive(Deserialize)]
        struct Sent {
            message_id: i64,
        }
        let sent: Vec<Sent> = self.upload(token, "sendMediaGroup", form).await?;
        let ids: Vec<_> = sent.into_iter().map(|s| s.message_id).collect();
        let unique: std::collections::HashSet<_> = ids.iter().collect();
        if ids.len() != count || unique.len() != count || ids.iter().any(|id| *id <= 0) {
            return Err(TelegramError::Unavailable);
        }
        Ok(ids)
    }
    async fn upload<T: DeserializeOwned>(
        &self,
        token: &str,
        method: &str,
        form: reqwest::multipart::Form,
    ) -> Result<T, TelegramError> {
        let response = self
            .client
            .post(format!("{}/bot{token}/{method}", self.origin))
            .multipart(form)
            .send()
            .await
            .map_err(|_| TelegramError::Unavailable)?;
        let status = response.status();
        let envelope: Envelope<T> = response
            .json()
            .await
            .map_err(|_| TelegramError::Unavailable)?;
        if status.is_success() && envelope.ok {
            return envelope.result.ok_or(TelegramError::Unavailable);
        }
        Err(match envelope.error_code {
            Some(401 | 404) => TelegramError::InvalidToken,
            Some(400 | 403) => TelegramError::Rejected,
            _ => TelegramError::Unavailable,
        })
    }
    pub async fn send_markup(
        &self,
        token: &str,
        chat: i64,
        text: &str,
        markup: Option<serde_json::Value>,
    ) -> Result<i64, TelegramError> {
        #[derive(Deserialize)]
        struct Sent {
            message_id: i64,
        }
        let mut body = serde_json::json!({"chat_id":chat,"text":text});
        if let Some(markup) = markup {
            body["reply_markup"] = markup;
        }
        let sent: Sent = self.call(token, "sendMessage", body).await?;
        if sent.message_id <= 0 {
            return Err(TelegramError::Unavailable);
        }
        Ok(sent.message_id)
    }
    pub async fn edit(
        &self,
        token: &str,
        chat: i64,
        id: i64,
        text: &str,
    ) -> Result<(), TelegramError> {
        self.edit_markup(token, chat, id, text, None).await
    }
    pub async fn edit_markup(
        &self,
        token: &str,
        chat: i64,
        id: i64,
        text: &str,
        markup: Option<serde_json::Value>,
    ) -> Result<(), TelegramError> {
        let mut body = serde_json::json!({"chat_id":chat,"message_id":id,"text":text});
        if let Some(markup) = markup {
            body["reply_markup"] = markup;
        }
        let result = self
            .call::<serde_json::Value>(token, "editMessageText", body)
            .await;
        match result {
            Ok(_) | Err(TelegramError::NotModified) => Ok(()),
            Err(e) => Err(e),
        }
    }
    pub async fn edit_caption_markup(
        &self,
        token: &str,
        chat: i64,
        id: i64,
        caption: &str,
        markup: serde_json::Value,
    ) -> Result<(), TelegramError> {
        if caption.encode_utf16().count() > 1024 {
            return Err(TelegramError::Rejected);
        }
        match self.call::<serde_json::Value>(token, "editMessageCaption", serde_json::json!({"chat_id":chat,"message_id":id,"caption":caption,"reply_markup":markup})).await {
            Ok(_) | Err(TelegramError::NotModified) => Ok(()),
            Err(error) => Err(error),
        }
    }
    pub async fn read_button(
        &self,
        token: &str,
        chat: i64,
        id: i64,
        read: bool,
    ) -> Result<(), TelegramError> {
        match self.call::<serde_json::Value>(token,"editMessageReplyMarkup",serde_json::json!({"chat_id":chat,"message_id":id,"reply_markup":read_markup(read)})).await {
            Ok(_)|Err(TelegramError::NotModified)=>Ok(()),Err(e)=>Err(e),
        }
    }
    pub async fn answer_callback(
        &self,
        token: &str,
        id: &str,
        text: &str,
    ) -> Result<(), TelegramError> {
        let _: bool = self
            .call(
                token,
                "answerCallbackQuery",
                serde_json::json!({"callback_query_id":id,"text":text}),
            )
            .await?;
        Ok(())
    }
    pub async fn remove(&self, token: &str, chat: i64, id: i64) -> Result<(), TelegramError> {
        self.remove_with_notice(token, chat, id, "🗃️ Неактуально — сессия продолжилась.")
            .await
    }
    pub async fn remove_with_notice(
        &self,
        token: &str,
        chat: i64,
        id: i64,
        notice: &str,
    ) -> Result<(), TelegramError> {
        self.remove_message(token, chat, id, notice, false, false)
            .await
    }
    /// Retire a processed completion without keeping its actionable keyboard.
    pub async fn remove_processed(
        &self,
        token: &str,
        chat: i64,
        id: i64,
        answered: bool,
    ) -> Result<(), TelegramError> {
        self.remove_completion(token, chat, id, Some(answered), false)
            .await
    }
    pub async fn remove_completion(
        &self,
        token: &str,
        chat: i64,
        id: i64,
        answered: Option<bool>,
        screenshot: bool,
    ) -> Result<(), TelegramError> {
        self.remove_message(
            token,
            chat,
            id,
            match answered {
                Some(true) => "Ответ принят",
                Some(false) => "Прочитано",
                None => "🗃️ Неактуально — сессия продолжилась.",
            },
            answered.is_some(),
            screenshot,
        )
        .await
    }
    async fn remove_message(
        &self,
        token: &str,
        chat: i64,
        id: i64,
        notice: &str,
        processed: bool,
        screenshot: bool,
    ) -> Result<(), TelegramError> {
        let response = self
            .client
            .post(format!("{}/bot{token}/deleteMessage", self.origin))
            .json(&serde_json::json!({"chat_id":chat,"message_id":id}))
            .send()
            .await
            .map_err(|_| TelegramError::Unavailable)?;
        let status = response.status();
        let envelope: Envelope<bool> = response
            .json()
            .await
            .map_err(|_| TelegramError::Unavailable)?;
        if status.is_success() && envelope.ok && envelope.result == Some(true) {
            return Ok(());
        }
        if (status.is_success() || status == reqwest::StatusCode::BAD_REQUEST)
            && envelope.error_code == Some(400)
        {
            if envelope
                .description
                .as_deref()
                .is_some_and(|s| s.contains("message to delete not found"))
            {
                return Ok(());
            }
            if processed
                && !envelope
                    .description
                    .as_deref()
                    .is_some_and(|s| s.starts_with("Bad Request: message can't be deleted"))
            {
                return Err(TelegramError::Rejected);
            }
            let mut body = serde_json::json!({"chat_id":chat,"message_id":id});
            body[if screenshot { "caption" } else { "text" }] = notice.into();
            if processed {
                body["reply_markup"] = serde_json::json!({"inline_keyboard":[]});
            }
            let response = self
                .client
                .post(format!(
                    "{}/bot{token}/{}",
                    self.origin,
                    if screenshot {
                        "editMessageCaption"
                    } else {
                        "editMessageText"
                    }
                ))
                .json(&body)
                .send()
                .await
                .map_err(|_| TelegramError::Unavailable)?;
            let status = response.status();
            let edited: Envelope<serde_json::Value> = response
                .json()
                .await
                .map_err(|_| TelegramError::Unavailable)?;
            if status.is_success() && edited.ok
                || (status.is_success() || status == reqwest::StatusCode::BAD_REQUEST)
                    && edited.error_code == Some(400)
                    && edited
                        .description
                        .as_deref()
                        .is_some_and(|s| s.starts_with("Bad Request: message is not modified"))
            {
                return Ok(());
            }
        }
        Err(TelegramError::Unavailable)
    }
}

pub fn read_markup(read: bool) -> serde_json::Value {
    serde_json::json!({"inline_keyboard":[[{"text":if read{"✓ Прочитано"}else{"Отметить прочитанным"},"callback_data":"ainbox:read"}]]})
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn callbacks_require_paired_human_private_chat_and_mapped_message_context() {
        let valid = serde_json::json!({"update_id":1,"callback_query":{"id":"q","from":{"id":42,"is_bot":false,"first_name":"Owner"},"message":{"message_id":7,"chat":{"id":42,"type":"private"}},"data":"ainbox:read"}});
        assert_eq!(
            serde_json::from_value::<Update>(valid.clone())
                .unwrap()
                .callback(42, 42),
            Some(("q", 7, "ainbox:read"))
        );
        for kind in [
            "user", "chat", "group", "bot", "inline", "forward", "message",
        ] {
            let mut v = valid.clone();
            let q = &mut v["callback_query"];
            match kind {
                "user" => q["from"]["id"] = 43.into(),
                "chat" => q["message"]["chat"]["id"] = 43.into(),
                "group" => q["message"]["chat"]["type"] = "group".into(),
                "bot" => q["from"]["is_bot"] = true.into(),
                "inline" => q["inline_message_id"] = "other".into(),
                "forward" => q["message"]["forward_origin"] = serde_json::json!({"type":"user"}),
                _ => q["message"]["message_id"] = 0.into(),
            }
            assert!(
                serde_json::from_value::<Update>(v)
                    .unwrap()
                    .callback(42, 42)
                    .is_none()
            );
        }
    }
    #[test]
    fn forwarded_group_bot_and_edited_messages_are_not_pairing_proofs() {
        let valid = serde_json::json!({"update_id":1,"message":{"from":{"id":42,"is_bot":false,"first_name":"Owner"},"chat":{"id":42,"type":"private"},"date":10,"text":"/start code"}});
        assert!(
            serde_json::from_value::<Update>(valid.clone())
                .unwrap()
                .pairing_proof()
                .is_some()
        );
        for kind in ["group", "forward", "bot", "sender", "edited", "text"] {
            let mut value = valid.clone();
            match kind {
                "group" => value["message"]["chat"]["type"] = "supergroup".into(),
                "forward" => {
                    value["message"]["forward_origin"] = serde_json::json!({"type":"user"})
                }
                "bot" => value["message"]["from"]["is_bot"] = true.into(),
                "sender" => value["message"]["sender_chat"] = serde_json::json!({"id":42}),
                "edited" => {
                    value["edited_message"] = value["message"].take();
                }
                _ => value["message"]["text"] = "an ordinary question?".into(),
            }
            assert!(
                serde_json::from_value::<Update>(value)
                    .unwrap()
                    .pairing_proof()
                    .is_none()
            );
        }
    }
}
