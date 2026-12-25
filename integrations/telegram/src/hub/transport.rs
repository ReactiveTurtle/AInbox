//! Allowlisted Bot API projection with device ownership checked before every operation.
use super::*;

impl Hub {
    pub(super) async fn forward(
        &self,
        device: Device,
        method: &str,
        body: Value,
    ) -> Result<(StatusCode, Value), Error> {
        let _guard = self.state.outgoing.lock().await;
        self.state.store.active(&device.id).await?;
        if let Some(error) = *self.state.fatal.lock().await {
            return Err(error);
        }
        let ok = |result: Value| Ok((StatusCode::OK, json!({"ok":true,"result":result})));
        match method {
            "getMe" => {
                return ok(
                    json!({"id":self.state.identity.id,"is_bot":true,"username":self.state.identity.username,"first_name":self.state.identity.name}),
                );
            }
            "getWebhookInfo" => return ok(json!({"url":""})),
            "getUpdates" => {
                let offset = body["offset"]
                    .as_i64()
                    .filter(|v| *v >= 0)
                    .ok_or(Error::Configuration)?;
                return ok(json!(self.state.store.updates(&device.id, offset).await?));
            }
            _ => {}
        }
        let (_, deadline) = self.state.store.position().await?;
        let now = crate::now_millis()?;
        if deadline > now {
            return Err(Error::RateLimited(((deadline - now + 999) / 1000).max(1)));
        }
        let mut request = match method {
            "sendMessage" | "editMessageText" => {
                let text = body["text"]
                    .as_str()
                    .filter(|v| !v.trim().is_empty() && !v.contains('\0'))
                    .ok_or(Error::Configuration)?;
                let text = format!("🖥 {} · {}\n{}", device.label, &device.id[..8], text);
                if text.encode_utf16().count() > 4096 {
                    return Err(Error::Configuration);
                }
                let mut request = json!({"chat_id":self.state.user,"text":text,"link_preview_options":{"is_disabled":true}});
                if let Some(markup) = body.get("reply_markup") {
                    validate_markup(markup)?;
                    request["reply_markup"] = markup.clone();
                }
                if method == "editMessageText" {
                    let message = body["message_id"].as_i64().ok_or(Error::Configuration)?;
                    self.state.store.owns(&device.id, message, true).await?;
                    request["message_id"] = json!(message);
                }
                request
            }
            "deleteMessage" => {
                let message = body["message_id"].as_i64().ok_or(Error::Configuration)?;
                self.state.store.owns(&device.id, message, false).await?;
                json!({"chat_id":self.state.user,"message_id":message})
            }
            "answerCallbackQuery" => {
                let id = body["callback_query_id"]
                    .as_str()
                    .ok_or(Error::Configuration)?
                    .to_owned();
                self.state.store.callback(&device.id, id.clone()).await?;
                let text = body["text"]
                    .as_str()
                    .filter(|s| s.encode_utf16().count() <= 200)
                    .ok_or(Error::Configuration)?;
                json!({"callback_query_id":id,"text":text})
            }
            _ => return Err(Error::Forbidden),
        };
        // Never allow a device to select another recipient or smuggle extra Bot API fields.
        if method != "answerCallbackQuery" && body["chat_id"] != self.state.user {
            return Err(Error::Forbidden);
        }
        if method == "sendMessage" {
            request["disable_notification"] = json!(false);
        }
        let result = self.state.bot.raw(method, request).await;
        let (status, envelope) = match result {
            Err(Error::RateLimited(seconds)) => {
                self.state.store.defer(seconds).await?;
                return Err(Error::RateLimited(seconds));
            }
            result => result?,
        };
        if status == StatusCode::UNAUTHORIZED {
            *self.state.fatal.lock().await = Some(Error::Unauthorized);
        }
        if method == "sendMessage" && status.is_success() && envelope["ok"] == true {
            let message = envelope["result"]["message_id"]
                .as_i64()
                .filter(|v| *v > 0)
                .ok_or(Error::InvalidResponse)?;
            self.state.store.remember(&device.id, message).await?;
        }
        Ok((status, envelope))
    }
}
fn validate_markup(markup: &Value) -> Result<(), Error> {
    let object = markup
        .as_object()
        .filter(|o| o.len() == 1)
        .ok_or(Error::Configuration)?;
    let rows = object
        .get("inline_keyboard")
        .and_then(Value::as_array)
        .filter(|r| r.len() <= 100)
        .ok_or(Error::Configuration)?;
    for row in rows {
        let buttons = row
            .as_array()
            .filter(|r| r.len() <= 8)
            .ok_or(Error::Configuration)?;
        for button in buttons {
            let object = button
                .as_object()
                .filter(|o| o.len() == 2)
                .ok_or(Error::Configuration)?;
            if !object
                .get("text")
                .and_then(Value::as_str)
                .is_some_and(|s| !s.is_empty() && s.len() <= 1024)
                || !object
                    .get("callback_data")
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.is_empty() && s.len() <= 64)
            {
                return Err(Error::Configuration);
            }
        }
    }
    Ok(())
}
