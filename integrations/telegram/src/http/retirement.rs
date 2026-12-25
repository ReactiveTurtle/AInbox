//! Bot-owned delivery retirement and delete-only cleanup of human question replies.
use super::Bot;
use crate::Error;
use reqwest::StatusCode;
use serde_json::{Value, json};

impl Bot {
    pub(crate) async fn retire(
        &self,
        chat: i64,
        id: i64,
        read: bool,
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
                let text = if read {
                    "🗃️ Прочитано. Уведомление убрано из активных; это не ответ агенту."
                } else {
                    "🗃️ Неактуально."
                };
                let (status, edited) = self.call::<Value>("editMessageText", json!({"chat_id":chat,"message_id":id,"text":text,"reply_markup":{"inline_keyboard":[]}})).await?;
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

    /// Delete only; a human's answer must never be edited into a bot-owned fallback.
    pub(crate) async fn delete_question_message(&self, chat: i64, id: i64) -> Result<bool, Error> {
        let (status, reply) = self
            .call::<bool>("deleteMessage", json!({"chat_id":chat,"message_id":id}))
            .await?;
        if status.is_success() && reply.ok && reply.result == Some(true) {
            return Ok(true);
        }
        if status == StatusCode::UNAUTHORIZED {
            return Err(Error::Unauthorized);
        }
        if status == StatusCode::BAD_REQUEST && !reply.ok && reply.error_code == Some(400) {
            let description = reply.description.as_deref().unwrap_or("");
            if description.contains("message to delete not found") {
                return Ok(true);
            }
            if description.starts_with("Bad Request: message can't be deleted") {
                return Ok(false);
            }
        }
        if status == StatusCode::FORBIDDEN && !reply.ok && reply.error_code == Some(403) {
            return Ok(false);
        }
        Err(Error::Unavailable)
    }
}
