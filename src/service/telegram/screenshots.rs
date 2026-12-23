use super::*;
use crate::{
    opencode::{AnchorRejection, AnchoredCompletion, OpenCodeClient, ReadError},
    screenshots::{
        MAX_PNG_BYTES, ScreenshotBinding, ScreenshotState, ScreenshotTarget, ScreenshotView,
    },
};
use axum::{
    body::to_bytes,
    extract::{Path, Query, Request},
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Upload {
    request_id: String,
    revision: String,
    session_id: Option<String>,
    anchor_message_id: Option<String>,
}

pub(super) fn routes<S: SecretStore + 'static>() -> Router<Arc<TelegramSettings<S>>> {
    Router::new()
        .route("/admin/telegram/screenshots", post(upload::<S>))
        .route("/admin/telegram/screenshots/{id}", get(status::<S>))
        .route("/admin/telegram/screenshots-protocol", get(protocol::<S>))
}

async fn protocol<S:SecretStore+'static>(State(app):State<Arc<TelegramSettings<S>>>,headers:HeaderMap)->Result<Json<serde_json::Value>,SettingsError> {
    app.admin.authorize(&headers,false)?;
    Ok(Json(serde_json::json!({"mode":"anchored-v1"})))
}

async fn upload<S: SecretStore + 'static>(
    State(app): State<Arc<TelegramSettings<S>>>,
    Query(query): Query<Upload>,
    request: Request,
) -> Result<(StatusCode, Json<ScreenshotView>), SettingsError> {
    let headers = request.headers().clone();
    app.admin.authorize(&headers, true)?;
    if request
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        != Some("image/png")
    {
        return Err(invalid("Content-Type must be image/png"));
    }
    crate::screenshots::validate_id(&query.request_id)?;
    let png = to_bytes(request.into_body(), MAX_PNG_BYTES)
        .await
        .map_err(|_| {
            SettingsError(
                StatusCode::PAYLOAD_TOO_LARGE,
                "PNG exceeds 8 MiB or could not be read",
            )
        })?;
    crate::screenshots::validate_png(&png)?;
    if query.anchor_message_id.is_some() && query.session_id.is_none() {
        return Err(invalid("anchorMessageId requires an explicit sessionId"));
    }
    for (value, prefix) in [
        (&query.session_id, "ses_"),
        (&query.anchor_message_id, "msg_"),
    ] {
        if let Some(id) = value
            && (!id.starts_with(prefix)
                || id.len() > 128
                || id.len() <= prefix.len()
                || !id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')))
        {
            return Err(invalid(
                "Provide explicit valid sessionId and anchorMessageId",
            ));
        }
    }
    // Admission only snapshots the target; it does not send or change settings.
    // The sender checks this immutable target again under the settings gate.
    // Do not wait behind unrelated Telegram rendering just to persist bytes.
    let (_, s) = app.repository.telegram_settings().await?;
    revision(&s, &query.revision)?;
    let target = ScreenshotTarget::from_settings(&s)
        .ok_or_else(|| invalid("Сначала подтвердите получателя Telegram."))?;
    if !s.enabled {
        return Err(invalid("Доставка Telegram выключена."));
    }
    let source = if let Some(session) = query.session_id {
        let (origin, _) = app
            .native
            .as_ref()
            .ok_or_else(|| invalid("OpenCode connection is required"))?;
        let client = crate::opencode::OpenCodeClient::new(origin, None)
            .map_err(|_| invalid("Invalid OpenCode origin"))?;
        let watch = s
            .watch
            .as_ref()
            .filter(|w| w.origin.trim_end_matches('/') == origin.trim_end_matches('/'))
            .ok_or_else(|| invalid("Select this OpenCode connection for delivery"))?;
        if !watch.all && !watch.sessions.contains(&session) {
            return Err(invalid("Select this session for delivery first"));
        }
        Some(crate::screenshots::ScreenshotSource {
            origin: client.origin().into(),
            session,
        })
    } else {
        None
    };
    if let Some(anchor_message_id) = query.anchor_message_id {
        // The source is required above; origin always comes from our configured
        // connection, never from an upload query parameter or last active session.
        let source = source.ok_or_else(|| invalid("anchorMessageId requires sessionId"))?;
        let binding = ScreenshotBinding {
            origin: source.origin,
            session_id: source.session,
            anchor_message_id,
        };
        let saved = app
            .admit_anchored(&query.request_id, &target, &png, &binding, &s, &headers)
            .await?;
        return Ok((StatusCode::ACCEPTED, Json(saved)));
    }
    let saved = app
        .repository
        .admit_screenshot_from(&query.request_id, &target, &png, source.as_ref())
        .await?;
    Ok((StatusCode::ACCEPTED, Json(saved)))
}

async fn status<S: SecretStore + 'static>(
    State(app): State<Arc<TelegramSettings<S>>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<ScreenshotView>, SettingsError> {
    app.admin.authorize(&headers, false)?;
    crate::screenshots::validate_id(&id)?;
    match app.repository.screenshot(&id).await {
        Ok(saved) => Ok(Json(saved)),
        Err(ServiceError::NotFound) => Err(SettingsError(
            StatusCode::NOT_FOUND,
            "Скриншот с этим requestId не найден.",
        )),
        Err(error) => Err(error.into()),
    }
}

impl<S: SecretStore + 'static> TelegramSettings<S> {
    async fn admit_anchored(
        &self,
        id: &str,
        target: &ScreenshotTarget,
        png: &[u8],
        binding: &ScreenshotBinding,
        snapshot: &TelegramState,
        headers: &HeaderMap,
    ) -> Result<ScreenshotView, SettingsError> {
        if let Some(saved) = self
            .repository
            .replay_anchored_screenshot(id, target, png, binding)
            .await
            .map_err(admission_error)?
        {
            self.admin.authorize(headers, true)?;
            if !self.config_unchanged(snapshot).await? {
                return Err(ServiceError::Conflict.into());
            }
            return Ok(saved);
        }
        let (origin, password) = self
            .native
            .as_ref()
            .ok_or_else(|| invalid("OpenCode connection is required"))?;
        let client = OpenCodeClient::new(origin, Some(password))
            .map_err(|_| invalid("Invalid OpenCode origin"))?;
        let validation = validate_new_anchor(&client, binding).await;
        // No shared Telegram gate is held across native requests or rendering.
        // Recheck local authorization/config immediately before a possible write;
        // actual sending must still recheck the immutable stored target later.
        self.admin.authorize(headers, true)?;
        if !self.config_unchanged(snapshot).await? {
            return Err(ServiceError::Conflict.into());
        }
        // Another copy of this exact request may have committed while native was
        // being read, even if it is now finished/unavailable. Replay never inserts.
        if let Some(saved) = self
            .repository
            .replay_anchored_screenshot(id, target, png, binding)
            .await
            .map_err(admission_error)?
        {
            return Ok(saved);
        }
        validation?;
        self.repository
            .admit_anchored_screenshot(id, target, png, binding)
            .await
            .map_err(admission_error)
    }

    pub(super) async fn screenshot_tick(&self) -> Result<(), ServiceError> {
        // Only this phase owns screenshot sending states. Native reconciliation
        // must never recover a concurrent, still-running document upload.
        self.repository.recover_screenshots().await?;
        let (_, snapshot) = self.repository.telegram_settings().await?;
        self.deliver_screenshots(&snapshot).await
    }
    pub(super) async fn screenshot_loop(&self) {
        let mut failed = false;
        loop {
            let bad = self.screenshot_tick().await.is_err();
            if bad && !failed {
                crate::service_diagnostic!(
                    "AInbox: screenshot delivery unavailable; uncertain uploads are not replayed"
                );
            }
            failed = bad;
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        }
    }
    pub(super) async fn deliver_screenshots(
        &self,
        snapshot: &TelegramState,
    ) -> Result<(), ServiceError> {
        let _gate = self.gate.lock().await;
        if !snapshot.enabled || !self.config_unchanged(snapshot).await? {
            return Ok(());
        }
        let target = ScreenshotTarget::from_settings(snapshot);
        for (id, expected) in self.repository.pending_screenshots().await? {
            if !self.config_unchanged(snapshot).await? {
                return Ok(());
            }
            if target.as_ref() != Some(&expected) {
                self.repository
                    .finish_screenshot(&id, ScreenshotState::Cancelled, None)
                    .await?;
                continue;
            }
            let Some(token) = self.secrets.get(&expected.token_ref)? else {
                return Err(ServiceError::Unavailable);
            };
            let Some(png) = self.repository.claim_screenshot(&id).await? else {
                continue;
            };
            let (state, message) =
                delivery_result(self.api.send_screenshot(&token, expected.chat, png).await);
            self.repository
                .finish_screenshot(&id, state, message)
                .await?;
        }
        Ok(())
    }
}

fn admission_error(error: ServiceError) -> SettingsError {
    match error {
        ServiceError::Conflict => SettingsError(
            StatusCode::CONFLICT,
            "requestId уже связан с другим PNG, получателем или сообщением. Проверьте статус исходного requestId.",
        ),
        _ => error.into(),
    }
}

fn native_admission_error(error: ReadError) -> SettingsError {
    match error {
        ReadError::ChangedObservation => SettingsError(
            StatusCode::CONFLICT,
            "Сессия OpenCode изменилась во время проверки. PNG не сохранён; проверьте статус исходного requestId перед повтором.",
        ),
        ReadError::Http(StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) => SettingsError(
            StatusCode::BAD_GATEWAY,
            "OpenCode не разрешил проверку привязки. Проверьте авторизацию подключения; PNG не сохранён.",
        ),
        _ => SettingsError(
            StatusCode::BAD_GATEWAY,
            "Не удалось проверить точную привязку в OpenCode. Проверьте подключение и статус исходного requestId; новый PNG не сохранён.",
        ),
    }
}

async fn validate_new_anchor(
    client: &OpenCodeClient,
    binding: &ScreenshotBinding,
) -> Result<(), SettingsError> {
    let observed = client
        .observe_session(&binding.session_id)
        .await
        .map_err(native_admission_error)?;
    if observed.created_by_todograph {
        return Err(SettingsError(
            StatusCode::CONFLICT,
            "Итоги этой сессии управляются TodoGraph. Новый PNG не сохранён; выберите поддержанный сценарий исходной сессии.",
        ));
    }
    match client
        .completion_for_anchor(&binding.session_id, &binding.anchor_message_id)
        .await
        .map_err(native_admission_error)?
    {
        AnchoredCompletion::Pending => Ok(()),
        AnchoredCompletion::Ready(_) => Err(SettingsError(
            StatusCode::CONFLICT,
            "Выполнение сообщения-привязки уже завершено. Новый PNG не сохранён; для повтора используйте исходный requestId и привязку.",
        )),
        AnchoredCompletion::Rejected {
            reason: AnchorRejection::MissingAnchor,
            ..
        } => Err(SettingsError(
            StatusCode::CONFLICT,
            "Сообщение-привязка не найдено в указанной сессии. Проверьте sessionId и anchorMessageId; PNG не сохранён.",
        )),
        AnchoredCompletion::Rejected { .. } => Err(SettingsError(
            StatusCode::CONFLICT,
            "Привязка неоднозначна или выполнение прервано. Новый PNG не сохранён; проверьте исходное выполнение и статус requestId.",
        )),
    }
}

fn delivery_result(result: Result<i64, TelegramError>) -> (ScreenshotState, Option<i64>) {
    match result {
        Ok(id) => (ScreenshotState::Sent, Some(id)),
        Err(TelegramError::Rejected | TelegramError::InvalidToken) => {
            (ScreenshotState::Failed, None)
        }
        Err(_) => (ScreenshotState::Unknown, None),
    }
}

#[cfg(test)]
mod tests {
    mod http;

    use super::*;
    use std::collections::HashMap;
    use std::sync::Mutex;

    #[derive(Clone, Default)]
    struct MemorySecrets(Arc<Mutex<HashMap<String, String>>>);
    impl SecretStore for MemorySecrets {
        fn get(&self, name: &str) -> Result<Option<String>, ServiceError> {
            Ok(self.0.lock().unwrap().get(name).cloned())
        }
        fn set(&self, name: &str, value: &str) -> Result<(), ServiceError> {
            self.0.lock().unwrap().insert(name.into(), value.into());
            Ok(())
        }
        fn delete(&self, name: &str) -> Result<(), ServiceError> {
            self.0.lock().unwrap().remove(name);
            Ok(())
        }
    }
    #[test]
    fn uncertain_sends_are_not_retryable_and_have_no_fake_message_id() {
        assert_eq!(delivery_result(Ok(42)), (ScreenshotState::Sent, Some(42)));
        assert_eq!(
            delivery_result(Err(TelegramError::Rejected)),
            (ScreenshotState::Failed, None)
        );
        assert_eq!(
            delivery_result(Err(TelegramError::Unavailable)),
            (ScreenshotState::Unknown, None)
        );
        assert_eq!(
            delivery_result(Err(TelegramError::PollingConflict)),
            (ScreenshotState::Unknown, None)
        );
    }

    #[test]
    fn agent_contract_is_available_before_upload_and_does_not_promise_reply_or_read_receipts() {
        let instructions = include_str!("../../../AGENTS.md");
        let docs = include_str!("../../../docs/screenshots.md");
        let agent = include_str!("../../../docs/agent-screenshots.md");
        let helper = include_str!("../../../scripts/send-screenshot.ps1");
        let json_transport = include_str!("../../../scripts/screenshot-json.ps1");
        assert!(
            instructions.contains("send-screenshot.ps1")
                && instructions.contains("StatusOnly")
                && instructions.contains("unknown")
        );
        assert!(
            docs.contains("не прочтение")
                && docs.contains("requestId")
                && docs.contains("не повторять")
        );
        assert!(
            helper.contains("GetOwnerSid")
                && helper.contains("/admin/unlock")
                && helper.contains("InFile = $path")
                && helper.contains("Invoke-ScreenshotJson")
        );
        assert!(
            json_transport.contains("System.Text.UTF8Encoding")
                && json_transport.contains("RawContentStream.ToArray()")
                && json_transport.contains("ConvertTo-Json")
                && agent.contains(r"\uXXXX")
                && agent.contains("декодируй JSON")
        );
        assert!(
            !helper.contains("api.telegram.org")
                && !helper.contains("Get-AInboxDatabaseConnection")
        );
        assert!(instructions.contains("docs/agent-screenshots.md"));
        assert!(docs.contains("глобальные OpenCode `instructions`"));
        for required in [
            "только при явном согласии",
            "пользователя на доставку в уже подтверждённый Telegram-чат",
            "НЕ отправляют вложение",
            "send-screenshot.ps1",
            "-StatusOnly",
            "state=sent",
            "положительный `messageId`",
            "не выполняй повторный upload автоматически",
            "не выдача прав",
        ] {
            assert!(
                agent.contains(required),
                "Missing agent contract: {required}"
            );
        }
    }

    #[tokio::test]
    async fn upload_requires_local_grant_origin_csrf_and_bounded_png_before_storage() {
        let secrets = MemorySecrets::default();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let admin = Arc::new(LocalAdmin::new(secrets.clone(), origin.clone()).unwrap());
        let settings = Arc::new(TelegramSettings::new(
            PostgresInbox::disconnected_fixture(),
            secrets.clone(),
            TelegramApi::loopback_fixture("http://127.0.0.1:1".into()).unwrap(),
            admin.clone(),
        ));
        let app = admin.routes().merge(settings.routes());
        let task = tokio::spawn(axum::serve(listener, app).into_future());
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap();
        let path = format!("{origin}/admin/telegram/screenshots?requestId=fixture&revision=r");
        assert_eq!(
            client
                .post(&path)
                .header("origin", &origin)
                .header("x-ainbox-admin", "1")
                .body(vec![0; 45])
                .send()
                .await
                .unwrap()
                .status(),
            401
        );
        assert_eq!(
            client
                .get(format!("{origin}/admin/telegram/screenshots/fixture"))
                .send()
                .await
                .unwrap()
                .status(),
            401
        );
        let grant = crate::service::generate_token().unwrap();
        secrets
            .set(
                &format!("admin-grant:{origin}"),
                &serde_json::json!({"hash":token_hash(&grant),"expires":now()+60000}).to_string(),
            )
            .unwrap();
        let response = client
            .post(format!("{origin}/admin/unlock"))
            .header("origin", "null")
            .header("content-type", "application/x-www-form-urlencoded")
            .body(format!("grant={grant}"))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 303);
        let cookie = response.headers()["set-cookie"]
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_string();
        assert_eq!(
            client
                .post(&path)
                .header("cookie", &cookie)
                .header("content-type", "image/png")
                .body(vec![0; 45])
                .send()
                .await
                .unwrap()
                .status(),
            403
        );
        assert_eq!(
            client
                .post(&path)
                .header("cookie", &cookie)
                .header("origin", "http://evil.invalid")
                .header("x-ainbox-admin", "1")
                .body(vec![0; 45])
                .send()
                .await
                .unwrap()
                .status(),
            403
        );
        for (mime, body, expected) in [
            ("image/jpeg", vec![0; 45], 400),
            ("image/png", vec![0; 45], 400),
            ("image/png", vec![0; MAX_PNG_BYTES + 1], 413),
        ] {
            let response = client
                .post(&path)
                .header("cookie", &cookie)
                .header("origin", &origin)
                .header("x-ainbox-admin", "1")
                .header("content-type", mime)
                .body(body)
                .send()
                .await
                .unwrap();
            assert_eq!(response.status(), expected);
            assert_eq!(response.headers()["cache-control"], "no-store");
        }
        let mut png = vec![0; 45];
        png[..16].copy_from_slice(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR");
        png[16..20].copy_from_slice(&1_u32.to_be_bytes());
        png[20..24].copy_from_slice(&1_u32.to_be_bytes());
        for session in [
            "invalid".to_owned(),
            "ses_".to_owned(),
            "ses_../bad".to_owned(),
            "ses_".to_owned() + &"x".repeat(129),
        ] {
            let response = client
                .post(&path)
                .query(&[("sessionId", &session)])
                .header("cookie", &cookie)
                .header("origin", &origin)
                .header("x-ainbox-admin", "1")
                .header("content-type", "image/png")
                .body(png.clone())
                .send()
                .await
                .unwrap();
            assert_eq!(
                response.status(),
                400,
                "reject malformed session IDs before storage"
            );
        }
        for parameters in [
            vec![("anchorMessageId", "msg_upload")],
            vec![("sessionId", "ses_selected"), ("anchorMessageId", "msg_")],
            vec![
                ("sessionId", "ses_selected"),
                ("anchorMessageId", "msg_../other"),
            ],
        ] {
            let response = client
                .post(&path)
                .query(&parameters)
                .header("cookie", &cookie)
                .header("origin", &origin)
                .header("x-ainbox-admin", "1")
                .header("content-type", "image/png")
                .body(png.clone())
                .send()
                .await
                .unwrap();
            assert_eq!(
                response.status(),
                400,
                "reject an invalid anchor before any storage/native access"
            );
        }
        task.abort();
    }
}
