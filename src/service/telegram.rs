//! Application workflow; durable settings and one-use recipient confirmation.
mod screenshots;
mod anchored_screenshots;
use crate::{
    postgres::PostgresInbox,
    secrets::SecretStore,
    service::{
        ServiceError,
        admin::{LocalAdmin, now},
        generate_token, token_hash,
    },
    telegram::{BotIdentity, Connection, Pairing, Recipient, TelegramState},
    telegram_api::{TelegramApi, TelegramError},
};
use axum::{
    Router,
    extract::{Json, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

pub struct TelegramSettings<S: SecretStore> {
    repository: PostgresInbox,
    secrets: S,
    api: TelegramApi,
    admin: Arc<LocalAdmin<S>>,
    gate: tokio::sync::Mutex<()>,
    native: Option<(String, String)>,
    text_publisher: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsView {
    revision: Option<String>,
    bot: Option<BotIdentity>,
    recipient: Option<Recipient>,
    pairing: Option<PairingView>,
    delivery_enabled: bool,
    watch: Option<crate::telegram::Watch>,
    unknown: i64,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PairingView {
    id: String,
    expires_at: i64,
    candidate: Option<Recipient>,
}

impl From<TelegramState> for SettingsView {
    fn from(state: TelegramState) -> Self {
        Self {
            revision: state.connection.as_ref().map(|c| c.revision.clone()),
            bot: state.connection.as_ref().map(|c| c.bot.clone()),
            recipient: state.connection.as_ref().and_then(|c| c.recipient.clone()),
            pairing: state
                .pairing
                .filter(|p| p.expires > now())
                .map(|p| PairingView {
                    id: p.id,
                    expires_at: p.expires,
                    candidate: p.candidate,
                }),
            delivery_enabled: state.enabled,
            watch: state.watch,
            unknown: 0,
        }
    }
}

pub struct SettingsError(StatusCode, &'static str);
impl From<ServiceError> for SettingsError {
    fn from(e: ServiceError) -> Self {
        match e {
            ServiceError::Unauthorized => Self(
                StatusCode::UNAUTHORIZED,
                "Разрешите настройки локальным скриптом open-settings.ps1.",
            ),
            ServiceError::Forbidden => {
                Self(StatusCode::FORBIDDEN, "Этот браузерный запрос не разрешён.")
            }
            ServiceError::Conflict => Self(
                StatusCode::CONFLICT,
                "Настройки изменились. Обновите страницу.",
            ),
            ServiceError::Invalid(message) => Self(StatusCode::BAD_REQUEST, message),
            _ => Self(
                StatusCode::SERVICE_UNAVAILABLE,
                "Хранилище настроек или Windows Credential Manager недоступны.",
            ),
        }
    }
}
impl From<TelegramError> for SettingsError {
    fn from(e: TelegramError) -> Self {
        match e {
            TelegramError::InvalidToken => {
                Self(StatusCode::BAD_REQUEST, "Telegram отклонил токен бота.")
            }
            TelegramError::PollingConflict => Self(
                StatusCode::CONFLICT,
                "Конфликт polling: остановите другого потребителя бота. Автоматического переключения нет.",
            ),
            TelegramError::Unavailable => Self(
                StatusCode::BAD_GATEWAY,
                "Telegram недоступен или вернул неожиданный ответ. Повторите проверку.",
            ),
            TelegramError::Rejected | TelegramError::NotModified => {
                Self(StatusCode::BAD_REQUEST, "Telegram отклонил запрос.")
            }
        }
    }
}
impl IntoResponse for SettingsError {
    fn into_response(self) -> Response {
        (
            self.0,
            [("cache-control", "no-store")],
            Json(serde_json::json!({"error":self.1})),
        )
            .into_response()
    }
}
fn invalid(message: &'static str) -> SettingsError {
    SettingsError(StatusCode::BAD_REQUEST, message)
}
fn revision(state: &TelegramState, expected: &str) -> Result<(), SettingsError> {
    if state
        .connection
        .as_ref()
        .is_some_and(|c| c.revision == expected)
    {
        Ok(())
    } else {
        Err(ServiceError::Conflict.into())
    }
}

fn same_delivery_config(a: &TelegramState, b: &TelegramState) -> bool {
    a.enabled == b.enabled
        && a.cutoff == b.cutoff
        && a.connection == b.connection
        && a.watch == b.watch
}
fn selected_session(state: &TelegramState, origin: &str, session: &str) -> bool {
    state.watch.as_ref().is_some_and(|w| {
        w.origin.trim_end_matches('/') == origin.trim_end_matches('/')
            && (w.all || w.sessions.iter().any(|id| id == session))
    })
}

#[cfg(test)]
mod worker_tests {
    use super::*;
    #[test]
    fn config_fingerprint_ignores_cursor_but_not_scope_or_recipient() {
        let mut before = TelegramState {
            enabled: true,
            watch: Some(crate::telegram::Watch {
                all: true,
                origin: "http://127.0.0.1:99/".into(),
                sessions: Vec::new(),
            }),
            ..Default::default()
        };
        let mut after = before.clone();
        after.offset = 123;
        assert!(same_delivery_config(&before, &after));
        after.enabled = false;
        assert!(!same_delivery_config(&before, &after));
        after = before.clone();
        after.watch.as_mut().unwrap().all = false;
        assert!(!same_delivery_config(&before, &after));
        before.connection = Some(Connection {
            revision: "r".into(),
            bot: BotIdentity {
                id: 1,
                username: "fixture".into(),
                name: "fixture".into(),
            },
            token_ref: "fixture".into(),
            recipient: Some(Recipient {
                user_id: 42,
                chat_id: 42,
                name: "Owner".into(),
            }),
        });
        after = before.clone();
        after
            .connection
            .as_mut()
            .unwrap()
            .recipient
            .as_mut()
            .unwrap()
            .user_id = 43;
        assert!(!same_delivery_config(&before, &after));
    }
}

impl<S: SecretStore + 'static> TelegramSettings<S> {
    pub fn new(
        repository: PostgresInbox,
        secrets: S,
        api: TelegramApi,
        admin: Arc<LocalAdmin<S>>,
    ) -> Self {
        Self {
            repository,
            secrets,
            api,
            admin,
            gate: tokio::sync::Mutex::new(()),
            native: None,
            text_publisher: None,
        }
    }
    pub fn native(mut self, origin: String, password: String) -> Self {
        self.native = Some((origin, password));
        self
    }
    pub fn text_publisher(mut self, name: String) -> Self {
        self.text_publisher = Some(name);
        self
    }
    pub fn routes(self: Arc<Self>) -> Router {
        Router::new()
            .route("/admin/telegram", get(status::<S>).put(save::<S>))
            .route("/admin/telegram/check", post(check_bot::<S>))
            .route("/admin/telegram/disconnect", post(disconnect::<S>))
            .route("/admin/telegram/pairing", post(begin::<S>))
            .route("/admin/telegram/pairing/check", post(poll::<S>))
            .route("/admin/telegram/pairing/confirm", post(confirm::<S>))
            .route("/admin/telegram/test", post(test::<S>))
            .route("/admin/telegram/watch", post(watch::<S>))
            .route("/admin/telegram/sessions", get(sessions::<S>))
            .layer(axum::extract::DefaultBodyLimit::max(4096))
            .merge(screenshots::routes())
            .layer(axum::middleware::map_response(
                |mut response: Response| async {
                    response.headers_mut().insert(
                        "cache-control",
                        axum::http::HeaderValue::from_static("no-store"),
                    );
                    response
                },
            ))
            .with_state(self)
    }
    fn token(&self, state: &TelegramState) -> Result<String, SettingsError> {
        let c = state
            .connection
            .as_ref()
            .ok_or_else(|| invalid("Сначала сохраните токен бота."))?;
        self.secrets
            .get(&c.token_ref)?
            .ok_or_else(|| ServiceError::Unavailable.into())
    }
    async fn no_webhook(&self, token: &str) -> Result<(), SettingsError> {
        if self.api.has_webhook(token).await? {
            return Err(SettingsError(
                StatusCode::CONFLICT,
                "У бота настроен webhook. AInbox не будет удалять его или запускать polling.",
            ));
        }
        Ok(())
    }
}

async fn status<S: SecretStore + 'static>(
    State(app): State<Arc<TelegramSettings<S>>>,
    headers: HeaderMap,
) -> Result<Json<SettingsView>, SettingsError> {
    app.admin.authorize(&headers, false)?;
    let (_, state) = app.repository.telegram_settings().await?;
    let mut view = SettingsView::from(state);
    view.unknown = app.repository.stats().await?.0;
    Ok(Json(view))
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Save {
    token: String,
    expected_revision: Option<String>,
}
async fn save<S: SecretStore + 'static>(
    State(app): State<Arc<TelegramSettings<S>>>,
    headers: HeaderMap,
    Json(body): Json<Save>,
) -> Result<Json<SettingsView>, SettingsError> {
    app.admin.authorize(&headers, true)?;
    let _gate = app.gate.lock().await;
    let (generation, state) = app.repository.telegram_settings().await?;
    if state.connection.as_ref().map(|c| &c.revision) != body.expected_revision.as_ref() {
        return Err(ServiceError::Conflict.into());
    }
    let (id, secret) = body
        .token
        .split_once(':')
        .ok_or_else(|| invalid("Укажите полный токен BotFather."))?;
    if !(20..=256).contains(&body.token.len())
        || id.is_empty()
        || !id.bytes().all(|b| b.is_ascii_digit())
        || secret.is_empty()
        || !secret
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err(invalid("Некорректный формат токена BotFather."));
    }
    let bot = app.api.identify(&body.token).await?;
    app.no_webhook(&body.token).await?;
    let token_ref = format!("telegram:{}", generate_token()?);
    let new_revision = generate_token()?;
    app.secrets.set(&token_ref, &body.token)?;
    let fresh = TelegramState {
        connection: Some(Connection {
            revision: new_revision,
            bot,
            token_ref: token_ref.clone(),
            recipient: None,
        }),
        ..Default::default()
    };
    if let Err(error) = app
        .repository
        .save_telegram_settings(generation, &fresh)
        .await
    {
        let _ = app.secrets.delete(&token_ref);
        return Err(error.into());
    }
    // A failed old-secret cleanup does not undo committed new settings or expose the secret.
    if let Some(old) = state.connection
        && app.repository.unused(&old.token_ref).await?
    {
        let _ = app.secrets.delete(&old.token_ref);
    }
    Ok(Json(fresh.into()))
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Revision {
    revision: String,
}
async fn check_bot<S: SecretStore + 'static>(
    State(app): State<Arc<TelegramSettings<S>>>,
    headers: HeaderMap,
    Json(body): Json<Revision>,
) -> Result<Json<SettingsView>, SettingsError> {
    app.admin.authorize(&headers, true)?;
    let _gate = app.gate.lock().await;
    let (_, state) = app.repository.telegram_settings().await?;
    revision(&state, &body.revision)?;
    let token = app.token(&state)?;
    let bot = app.api.identify(&token).await?;
    if state.connection.as_ref().is_none_or(|c| c.bot.id != bot.id) {
        return Err(ServiceError::Conflict.into());
    }
    app.no_webhook(&token).await?;
    Ok(Json(state.into()))
}
async fn disconnect<S: SecretStore + 'static>(
    State(app): State<Arc<TelegramSettings<S>>>,
    headers: HeaderMap,
    Json(body): Json<Revision>,
) -> Result<Json<SettingsView>, SettingsError> {
    app.admin.authorize(&headers, true)?;
    let _gate = app.gate.lock().await;
    let (generation, state) = app.repository.telegram_settings().await?;
    revision(&state, &body.revision)?;
    app.repository
        .save_telegram_settings(generation, &TelegramState::default())
        .await?;
    if let Some(connection) = state.connection
        && app.repository.unused(&connection.token_ref).await?
    {
        app.secrets.delete(&connection.token_ref)?;
    }
    Ok(Json(TelegramState::default().into()))
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Begin {
    revision: String,
    polling_ownership_confirmed: bool,
}
async fn begin<S: SecretStore + 'static>(
    State(app): State<Arc<TelegramSettings<S>>>,
    headers: HeaderMap,
    Json(body): Json<Begin>,
) -> Result<Json<serde_json::Value>, SettingsError> {
    app.admin.authorize(&headers, true)?;
    if !body.polling_ownership_confirmed {
        return Err(invalid(
            "Подтвердите остановку других polling-потребителей этого бота.",
        ));
    }
    let _gate = app.gate.lock().await;
    let (generation, mut state) = app.repository.telegram_settings().await?;
    revision(&state, &body.revision)?;
    app.no_webhook(&app.token(&state)?).await?;
    let code = generate_token()?[7..39].to_owned();
    let pairing = Pairing {
        id: generate_token()?,
        hash: Some(token_hash(&code)),
        started: now(),
        expires: now() + 5 * 60_000,
        candidate: None,
    };
    state.pairing = Some(pairing);
    state.enabled = false;
    state.confirmed_pairing = None;
    if let Some(c) = &mut state.connection {
        c.recipient = None;
    }
    app.repository
        .save_telegram_settings(generation, &state)
        .await?;
    Ok(Json(
        serde_json::json!({"settings":SettingsView::from(state),"command":format!("/start {code}")}),
    ))
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WatchRequest {
    #[serde(default)]
    all: bool,
    sessions: Vec<String>,
    enabled: bool,
}
async fn sessions<S: SecretStore + 'static>(
    State(app): State<Arc<TelegramSettings<S>>>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, SettingsError> {
    app.admin.authorize(&headers, false)?;
    let (o, p) = app
        .native
        .as_ref()
        .ok_or_else(|| invalid("OpenCode не найден."))?;
    let c =
        crate::opencode::OpenCodeClient::new(o, Some(p)).map_err(|_| invalid("Неверный адрес."))?;
    let all = c
        .sessions()
        .await
        .map_err(|_| invalid("OpenCode недоступен."))?;
    let data = all["data"]
        .as_array()
        .ok_or_else(|| invalid("Неверный ответ."))?;
    Ok(Json(
        serde_json::json!({"items":data.iter().map(|v|serde_json::json!({"id":v["id"],"title":v["title"],"managed":v["metadata"]["ainbox"]["createdBy"]=="todograph"})).collect::<Vec<_>>() }),
    ))
}
async fn watch<S: SecretStore + 'static>(
    State(app): State<Arc<TelegramSettings<S>>>,
    headers: HeaderMap,
    Json(body): Json<WatchRequest>,
) -> Result<Json<SettingsView>, SettingsError> {
    app.admin.authorize(&headers, true)?;
    let _g = app.gate.lock().await;
    let (generation, mut s) = app.repository.telegram_settings().await?;
    if body.enabled {
        if s.connection
            .as_ref()
            .and_then(|c| c.recipient.as_ref())
            .is_none()
        {
            return Err(invalid("Сначала подтвердите получателя."));
        }
        let (origin, password) = app
            .native
            .as_ref()
            .ok_or_else(|| invalid("Запустите через run-service.ps1."))?;
        let client = crate::opencode::OpenCodeClient::new(origin, Some(password))
            .map_err(|_| invalid("Неверное подключение."))?;
        let mut unique = std::collections::HashSet::new();
        if !body.all
            && (body.sessions.is_empty()
                || body.sessions.len() > 100
                || body.sessions.iter().any(|id| {
                    id.len() > 128
                        || !id.starts_with("ses_")
                        || !id
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
                        || !unique.insert(id)
                }))
        {
            return Err(invalid("Проверьте ID сессий."));
        }
        let publisher = app.repository.publisher().await?;
        for id in &body.sessions {
            let o = client
                .observe_session(id)
                .await
                .map_err(|_| invalid("OpenCode недоступен."))?;
            app.repository
                .reconcile_completion(&publisher, client.origin(), &o)
                .await?;
        }
        s.watch = Some(crate::telegram::Watch {
            all: body.all,
            origin: client.origin().into(),
            sessions: body.sessions,
        });
        s.cutoff = app.repository.cutoff().await?;
    }
    s.enabled = body.enabled;
    app.repository
        .save_telegram_settings(generation, &s)
        .await?;
    Ok(Json(s.into()))
}
impl<S: SecretStore + 'static> TelegramSettings<S> {
    async fn question_update(
        &self,
        u: &crate::telegram_api::Update,
        c: &Connection,
        r: &Recipient,
        token: &str,
        native: &crate::opencode::OpenCodeClient,
        observed: &[String],
    ) -> Result<bool, ServiceError> {
        use crate::telegram_forms::{self, Action};
        let callback = u.callback(r.user_id, r.chat_id);
        let reply = u.answer(r.user_id, r.chat_id);
        let Some(message) = callback
            .map(|(_, m, _)| m)
            .or_else(|| reply.as_ref().map(|(m, _)| *m))
        else {
            return Ok(false);
        };
        let Some(q) = self
            .repository
            .question_input(message, c.bot.id, r.chat_id)
            .await?
        else {
            if let Some((id, _, data)) = callback
                && (data.starts_with("form:") || data.starts_with("permission:"))
            {
                let _ = self
                    .api
                    .answer_callback(token, id, "Вопрос уже закрыт или недоступен.")
                    .await;
                return Ok(true);
            }
            return Ok(false);
        };
        let session = q.payload["sessionID"]
            .as_str()
            .ok_or(ServiceError::Unavailable)?;
        if q.origin.trim_end_matches('/') != native.origin().trim_end_matches('/')
            || !observed.iter().any(|s| s == session)
        {
            if let Some((id, _, _)) = callback {
                let _ = self
                    .api
                    .answer_callback(
                        token,
                        id,
                        "Состояние источника не проверено. Попробуйте позже.",
                    )
                    .await;
            }
            return Ok(true);
        }
        let mut draft = q.draft;
        if draft.last_update.is_some_and(|id| id >= u.update_id) {
            if let Some((id, _, _)) = callback {
                let _ = self
                    .api
                    .answer_callback(token, id, "Это действие уже учтено.")
                    .await;
            }
            return Ok(true);
        }
        draft.last_update = Some(u.update_id);
        draft.notice = None;
        let kind = q.payload["kind"]
            .as_str()
            .ok_or(ServiceError::Unavailable)?;
        let action = if kind == "permission" {
            match callback.map(|(_, _, data)| data) {
                Some(data) if !draft.submitted => match data.strip_prefix("permission:") {
                    Some(decision @ ("once" | "reject")) => {
                        draft.submitted = true;
                        Ok(Action::Submit(serde_json::json!({"decision":decision})))
                    }
                    Some("always")
                        if q.payload["save"].as_array().is_some_and(|a| !a.is_empty()) =>
                    {
                        draft.submitted = true;
                        Ok(Action::Submit(serde_json::json!({"decision":"always"})))
                    }
                    _ => Err("Выберите решение кнопкой под запросом."),
                },
                _ => Err("Разрешение требует явного решения кнопкой; обычный текст его не выдаёт."),
            }
        } else if let Some((_, _, data)) = callback {
            telegram_forms::callback(&q.payload, &mut draft, data)
        } else {
            telegram_forms::text(
                &q.payload,
                &mut draft,
                &reply.ok_or(ServiceError::Unavailable)?.1,
            )
        };
        let mut notice = "Выбор сохранён";
        match action {
            Err(error) => {
                notice = error;
                draft.notice = Some(error.into());
                self.repository.save_question_draft(q.id, &draft).await?;
            }
            Ok(Action::Changed) => self.repository.save_question_draft(q.id, &draft).await?,
            Ok(Action::Submit(body)) => {
                // Persist dispatch before external effects. A replayed callback never
                // blindly posts an uncertain native reply for a second time.
                self.repository.save_question_draft(q.id, &draft).await?;
                let request = q.payload["id"].as_str().ok_or(ServiceError::Unavailable)?;
                if kind == "permission"
                    && !self
                        .repository
                        .claim_native_permission(
                            q.id,
                            body["decision"].as_str().ok_or(ServiceError::Unavailable)?,
                            "telegram",
                        )
                        .await?
                {
                    if let Some((id, _, _)) = callback {
                        let _ = self
                            .api
                            .answer_callback(
                                token,
                                id,
                                "По этому запросу уже принято решение; проверьте его состояние.",
                            )
                            .await;
                    }
                    return Ok(true);
                }
                let result = native.answer(session, kind, request, body).await;
                if kind == "permission" {
                    self.repository
                        .finish_native_permission(q.id, result.is_ok())
                        .await?;
                }
                match result {
                    Ok(()) => {
                        self.repository
                            .question_answered(message, c.bot.id, r.chat_id)
                            .await?;
                        notice = "Ответ отправлен в исходный запрос";
                    }
                    Err(crate::opencode::ReadError::Http(status))
                        if status == reqwest::StatusCode::BAD_REQUEST =>
                    {
                        draft.submitted = false;
                        notice = "Ответ не соответствует ограничениям вопроса. Измените ответы.";
                        draft.notice = Some(notice.into());
                        self.repository.save_question_draft(q.id, &draft).await?;
                    }
                    Err(crate::opencode::ReadError::Http(status))
                        if status == reqwest::StatusCode::CONFLICT
                            || status == reqwest::StatusCode::NOT_FOUND =>
                    {
                        notice = "Запрос уже закрыт или обработан в другом интерфейсе.";
                        draft.notice = Some(notice.into());
                        self.repository.save_question_draft(q.id, &draft).await?;
                    }
                    Err(_) => {
                        notice =
                            "Доставка пока не подтверждена. Проверьте исходную сессию OpenCode.";
                        draft.notice = Some(notice.into());
                        self.repository.save_question_draft(q.id, &draft).await?;
                    }
                }
            }
        }
        if let Some((id, _, _)) = callback {
            let _ = self.api.answer_callback(token, id, notice).await;
        }
        Ok(true)
    }
    async fn render_native(
        &self,
        c: &Connection,
        r: &Recipient,
        token: &str,
        origin: &str,
        sessions: &[String],
    ) -> Result<(), ServiceError> {
        let mut edited = 0;
        for q in self
            .repository
            .questions(origin, c.bot.id, r.chat_id, sessions)
            .await?
        {
            let mut text = crate::format::question(&q.payload, &q.context, q.active, q.answered);
            let markup = if q.active && !q.answered {
                if q.payload["kind"] == "permission" {
                    if let Some(notice) = &q.draft.notice {
                        text.push_str(&format!("\n\n{notice}"));
                    }
                    if q.draft.submitted {
                        serde_json::json!({"inline_keyboard":[]})
                    } else {
                        crate::telegram_forms::permission_markup(&q.payload)
                    }
                } else {
                    let (hint, markup) = crate::telegram_forms::presentation(&q.payload, &q.draft);
                    text.push_str(&hint);
                    markup
                }
            } else {
                serde_json::json!({"inline_keyboard":[]})
            };
            let markup_text = markup.to_string();
            if let Some(message) = q.message {
                if !q.active || q.answered {
                    if edited < 10 {
                        edited += 1;
                        if self
                            .api
                            .remove_with_notice(
                                token,
                                r.chat_id,
                                message,
                                "🗃️ Запрос закрыт в OpenCode.",
                            )
                            .await
                            .is_ok()
                        {
                            self.repository.question_removed(q.id).await?;
                        }
                    }
                    continue;
                }
                if (q.rendered.as_deref() != Some(&text)
                    || q.rendered_markup.as_deref() != Some(&markup_text))
                    && edited < 10
                {
                    edited += 1;
                    if self
                        .api
                        .edit_markup(token, r.chat_id, message, &text, Some(markup))
                        .await
                        .is_ok()
                    {
                        self.repository
                            .question_rendered(q.id, &text, &markup_text)
                            .await?;
                    }
                }
            } else {
                let message = self
                    .api
                    .send_markup(token, r.chat_id, &text, Some(markup))
                    .await
                    .map_err(|_| ServiceError::Unavailable)?;
                self.repository
                    .mark_question(q.id, message, c.bot.id, r.chat_id, &text, &markup_text)
                    .await?;
            }
        }
        for m in self
            .repository
            .completion_messages(c.bot.id, r.chat_id, &c.token_ref)
            .await?
        {
            let text = crate::format::completion_status(&m.body, m.answered);
            if text != m.body && edited < 10 {
                edited += 1;
                let markup = crate::telegram_api::read_markup(m.read);
                let result = if m.screenshot {
                    self.api
                        .edit_caption_markup(token, r.chat_id, m.message, &text, markup)
                        .await
                } else {
                    self.api
                        .edit_markup(token, r.chat_id, m.message, &text, Some(markup))
                        .await
                };
                if result.is_ok() {
                    self.repository.completion_rendered(m.id, &text).await?;
                    self.repository
                        .completion_read_rendered(m.id, m.read)
                        .await?;
                }
            }
        }
        Ok(())
    }

    async fn config_unchanged(&self, snapshot: &TelegramState) -> Result<bool, ServiceError> {
        let (_, current) = self.repository.telegram_settings().await?;
        Ok(same_delivery_config(snapshot, &current))
    }

    // Caller owns the settings gate. Cleanup needs neither discovery nor a native model call.
    async fn cleanup_processed(
        &self,
        connection: &Connection,
        recipient: &Recipient,
        token: &str,
    ) -> Result<(), ServiceError> {
        for _ in 0..10 {
            let Some(job) = self
                .repository
                .next_completion_cleanup(
                    connection.bot.id,
                    recipient.chat_id,
                    &connection.token_ref,
                )
                .await?
            else {
                break;
            };
            let result = if let Some(message) = job.message {
                self.api
                    .remove_completion(
                        token,
                        recipient.chat_id,
                        message,
                        Some(job.answered),
                        job.screenshot,
                    )
                    .await
            } else {
                Ok(()) // Suppress a part that has not been sent yet.
            };
            if result.is_ok() {
                self.repository.finish(job.id, "removed", None).await?;
            } else {
                self.repository.delay(job.id).await?;
            }
        }
        if let Some(publisher) = &self.text_publisher {
            for _ in 0..10 {
                let Some(job) = self
                    .repository
                    .next_text_cleanup(
                        publisher,
                        connection.bot.id,
                        recipient.chat_id,
                        &connection.token_ref,
                    )
                    .await?
                else {
                    break;
                };
                let result = if let Some(message) = job.message {
                    self.api
                        .remove_processed(token, recipient.chat_id, message, job.answered)
                        .await
                } else {
                    Ok(())
                };
                if result.is_ok() {
                    self.repository
                        .finish_text_delivery(job.request, job.part, "removed", None, None)
                        .await?;
                } else {
                    self.repository
                        .delay_text_cleanup(job.request, job.part)
                        .await?;
                }
            }
        }
        Ok(())
    }

    async fn polling_tick(&self) -> Result<bool, ServiceError> {
        let (_, snapshot) = self.repository.telegram_settings().await?;
        let Some(connection) = snapshot
            .connection
            .as_ref()
            .filter(|c| snapshot.enabled && c.recipient.is_some())
        else {
            return Ok(false);
        };
        let Some(token) = self.secrets.get(&connection.token_ref)? else {
            return Ok(false);
        };
        // Long polling never owns the settings gate. Revalidate the entire
        // delivery configuration before applying anything from this request.
        let updates = self
            .api
            .updates(&token, snapshot.offset)
            .await
            .map_err(|_| ServiceError::Unavailable)?;
        let received = std::time::Instant::now();
        let update_count = updates.len();
        let _gate = self.gate.lock().await;
        let (generation, mut s) = self.repository.telegram_settings().await?;
        if !same_delivery_config(&snapshot, &s) {
            return Ok(false);
        }
        if let Some(c) = &s.connection
            && let Some(r) = &c.recipient
        {
            for u in updates {
                s.offset = s.offset.max(u.update_id + 1);
                if let Some((callback, message, "ainbox:read")) = u.callback(r.user_id, r.chat_id) {
                    let found = self
                        .repository
                        .telegram_mark_read(c.bot.id, r.chat_id, message)
                        .await?;
                    let _ = self
                        .api
                        .answer_callback(
                            &token,
                            callback,
                            if found {
                                "Отмечено прочитанным"
                            } else {
                                "Уведомление не найдено"
                            },
                        )
                        .await;
                    // Refresh the pressed message immediately, not after discovery.
                    for m in self
                        .repository
                        .completion_messages(c.bot.id, r.chat_id, &c.token_ref)
                        .await?
                        .into_iter()
                        .filter(|m| m.message == message && m.rendered_read != Some(m.read))
                    {
                        if self
                            .api
                            .read_button(&token, r.chat_id, m.message, m.read)
                            .await
                            .is_ok()
                        {
                            self.repository
                                .completion_read_rendered(m.id, m.read)
                                .await?;
                        }
                    }
                    continue;
                }
                if let Some(publisher) = &self.text_publisher
                    && let Some((message, text)) = u.answer(r.user_id, r.chat_id)
                    && self
                        .repository
                        .telegram_text_reply(publisher, c.bot.id, r.chat_id, message, text)
                        .await?
                {
                    continue;
                }
                let Some((origin, password)) = &self.native else {
                    continue;
                };
                let native = crate::opencode::OpenCodeClient::new(origin, Some(password))
                    .map_err(|_| ServiceError::Unavailable)?;
                let message = u
                    .callback(r.user_id, r.chat_id)
                    .map(|(_, m, _)| m)
                    .or_else(|| u.answer(r.user_id, r.chat_id).map(|(m, _)| m));
                if let Some(message) = message
                    && let Some(q) = self
                        .repository
                        .question_input(message, c.bot.id, r.chat_id)
                        .await?
                {
                    let session = q.payload["sessionID"]
                        .as_str()
                        .ok_or(ServiceError::Unavailable)?
                        .to_owned();
                    if q.origin.trim_end_matches('/') != native.origin().trim_end_matches('/')
                        || !selected_session(&s, native.origin(), &session)
                    {
                        if let Some((id, _, _)) = u.callback(r.user_id, r.chat_id) {
                            let _ = self
                                .api
                                .answer_callback(
                                    &token,
                                    id,
                                    "Источник или сессия больше не выбраны.",
                                )
                                .await;
                        }
                        continue;
                    }
                    // Only this request's session is checked; a slow unrelated
                    // project cannot postpone an explicit answer or permission.
                    let sessions = [session];
                    let pending = tokio::time::timeout(
                        std::time::Duration::from_secs(5),
                        native.interactions(&sessions),
                    )
                    .await;
                    let observed = if let Ok(Ok((observed, items))) = pending {
                        self.repository
                            .sync_questions(native.origin(), &observed, &items)
                            .await?;
                        observed
                    } else {
                        Vec::new()
                    };
                    self.question_update(&u, c, r, &token, &native, &observed)
                        .await?;
                    self.render_native(c, r, &token, native.origin(), &observed)
                        .await?;
                    continue;
                }
                if self.question_update(&u, c, r, &token, &native, &[]).await? {
                    continue;
                }
                if let Some((message, text)) = u.answer(r.user_id, r.chat_id)
                    && let Some((o, session, notification)) =
                        self.repository.target(c.bot.id, r.chat_id, message).await?
                    && o.trim_end_matches('/') == native.origin().trim_end_matches('/')
                    && selected_session(&s, native.origin(), &session)
                    && let Some(prompt) = self
                        .repository
                        .accept(c.bot.id, u.update_id, notification, &o, &session, &text)
                        .await?
                {
                    native
                        .reply(&session, &prompt, &text)
                        .await
                        .map_err(|_| ServiceError::Unavailable)?;
                    self.repository
                        .reply_done(c.bot.id, u.update_id, r.chat_id, message)
                        .await?;
                    self.render_native(c, r, &token, native.origin(), &[])
                        .await?;
                }
            }
        }
        if let Some(c) = &s.connection
            && let Some(r) = &c.recipient
        {
            self.cleanup_processed(c, r, &token).await?;
        }
        self.repository
            .save_telegram_settings(generation, &s)
            .await?;
        if update_count > 0 {
            crate::service_diagnostic!(
                "AInbox: Telegram batch persisted: updates={update_count}, processing_ms={}",
                received.elapsed().as_millis()
            );
        }
        Ok(true)
    }

    async fn reconciliation_tick(&self) -> Result<(), ServiceError> {
        // This phase alone owns delivery sending states. Recover interrupted
        // sends after a phase error as well as after a process restart.
        self.repository.recover().await?;
        let (_, s) = self.repository.telegram_settings().await?;
        if let Some(c) = &s.connection
            && let Some(r) = &c.recipient
            && let Some(token) = self.secrets.get(&c.token_ref)?
        {
            let _gate = self.gate.lock().await;
            if !self.config_unchanged(&s).await? {
                return Ok(());
            }
            self.cleanup_processed(c, r, &token).await?;
        }
        if s.enabled
            && let Some(c) = &s.connection
            && let Some(r) = &c.recipient
            && let Some(token) = self.secrets.get(&c.token_ref)?
        {
            let _gate = self.gate.lock().await;
            if !self.config_unchanged(&s).await? {
                return Ok(());
            }
            // Read acknowledgements and their buttons do not depend on OpenCode.
            for m in self
                .repository
                .completion_messages(c.bot.id, r.chat_id, &c.token_ref)
                .await?
                .into_iter()
                .filter(|m| m.rendered_read != Some(m.read))
                .take(10)
            {
                if self
                    .api
                    .read_button(&token, r.chat_id, m.message, m.read)
                    .await
                    .is_ok()
                {
                    self.repository
                        .completion_read_rendered(m.id, m.read)
                        .await?;
                }
            }
            if let Some(publisher) = &self.text_publisher {
                self.repository
                    .queue_text(publisher, c.bot.id, r.chat_id, &c.token_ref)
                    .await?;
                let mut actions = 0;
                for d in self
                    .repository
                    .text_deliveries(publisher, c.bot.id, r.chat_id)
                    .await?
                {
                    if actions >= 10 {
                        break;
                    }
                    let text = crate::format::text_request(&d.body, &d.status);
                    if d.state == "sent"
                        && matches!(d.status.as_str(), "applied" | "rejected" | "cancelled")
                    {
                        actions += 1;
                        if let Some(message) = d.message
                            && self
                                .api
                                .remove_with_notice(
                                    &token,
                                    r.chat_id,
                                    message,
                                    "🗃️ Запрос закрыт в TodoGraph.",
                                )
                                .await
                                .is_ok()
                        {
                            self.repository
                                .finish_text_delivery(
                                    d.request,
                                    d.part,
                                    "removed",
                                    None,
                                    Some(&d.status),
                                )
                                .await?;
                        }
                        continue;
                    }
                    if d.state == "pending" {
                        if d.status != "pending" {
                            self.repository
                                .finish_text_delivery(d.request, d.part, "skipped", None, None)
                                .await?;
                            continue;
                        }
                        actions += 1;
                        self.repository
                            .finish_text_delivery(d.request, d.part, "sending", None, None)
                            .await?;
                        match self.api.send(&token, r.chat_id, &text).await {
                            Ok(message) => {
                                self.repository
                                    .finish_text_delivery(
                                        d.request,
                                        d.part,
                                        "sent",
                                        Some(message),
                                        Some(&d.status),
                                    )
                                    .await?
                            }
                            Err(_) => {
                                self.repository
                                    .finish_text_delivery(d.request, d.part, "unknown", None, None)
                                    .await?
                            }
                        }
                    } else if d.rendered.as_deref() != Some(&d.status)
                        && let Some(message) = d.message
                    {
                        actions += 1;
                        if self
                            .api
                            .edit(&token, r.chat_id, message, &text)
                            .await
                            .is_ok()
                        {
                            self.repository
                                .finish_text_delivery(
                                    d.request,
                                    d.part,
                                    "sent",
                                    None,
                                    Some(&d.status),
                                )
                                .await?;
                        }
                    }
                }
            }
        }
        let listed = if let Some(w) = &s.watch
            && let Some((origin, password)) = &self.native
            && origin.trim_end_matches('/') == w.origin.trim_end_matches('/')
        {
            let c = crate::opencode::OpenCodeClient::new(origin, Some(password))
                .map_err(|_| ServiceError::Unavailable)?;
            let mut sessions = if w.all {
                c.all_sessions()
                    .await
                    .map_err(|_| ServiceError::Unavailable)?
            } else {
                w.sessions.clone()
            };
            sessions.sort();
            sessions.dedup();
            sessions
        } else {
            Vec::new()
        };
        let mut pending_sessions = Vec::new();
        if s.enabled
            && let Some((o, p)) = &self.native
        {
            let c = crate::opencode::OpenCodeClient::new(o, Some(p))
                .map_err(|_| ServiceError::Unavailable)?;
            let (observed, items) = c
                .passive_interactions(&listed)
                .await
                .map_err(|_| ServiceError::Unavailable)?;
            let sessions: std::collections::HashSet<_> = items
                .iter()
                .filter_map(|i| i["sessionID"].as_str())
                .collect();
            let mut contexts = Vec::new();
            for session in sessions {
                if let Ok(context) = c.context(session).await {
                    contexts.push((session.to_owned(), context));
                }
            }
            let _gate = self.gate.lock().await;
            if !self.config_unchanged(&s).await? {
                return Ok(());
            }
            self.repository
                .sync_questions(c.origin(), &observed, &items)
                .await?;
            pending_sessions = observed;
            for (session, context) in contexts {
                self.repository
                    .context(c.origin(), &session, context)
                    .await?;
            }
        }
        if s.enabled
            && let Some(c) = &s.connection
            && let Some(r) = &c.recipient
            && let Some((origin, password)) = &self.native
            && let Some(t) = self.secrets.get(&c.token_ref)?
        {
            let origin = crate::opencode::OpenCodeClient::new(origin, Some(password))
                .map_err(|_| ServiceError::Unavailable)?;
            let _gate = self.gate.lock().await;
            if !self.config_unchanged(&s).await? {
                return Ok(());
            }
            self.render_native(c, r, &t, origin.origin(), &pending_sessions)
                .await?;
        }
        let mut fresh = false;
        let mut ids = Vec::new();
        if let Some(w) = &s.watch
            && let Some((origin, password)) = &self.native
            && origin.trim_end_matches('/') == w.origin.trim_end_matches('/')
        {
            let c = crate::opencode::OpenCodeClient::new(origin, Some(password))
                .map_err(|_| ServiceError::Unavailable)?;
            let p = self.repository.publisher().await?;
            fresh = true;
            for id in &listed {
                if let Ok(o) = c.observe_session(id).await {
                    let context = c.context(id).await;
                    if s.enabled {
                        self.reconcile_anchored_screenshots(&c, &p, id, o.created_by_todograph, &s).await?;
                    }
                    let _gate = self.gate.lock().await;
                    if !self.config_unchanged(&s).await? {
                        return Ok(());
                    }
                    if let Ok(context) = context {
                        self.repository.context(c.origin(), id, context).await?;
                    }
                    self.repository
                        .reconcile_completion(&p, c.origin(), &o)
                        .await?;
                    ids.push(id.clone());
                }
            }
        }
        if s.enabled
            && fresh
            && let Some(c) = &s.connection
            && let Some(r) = &c.recipient
            && let Some(w) = &s.watch
        {
            let _gate = self.gate.lock().await;
            if !self.config_unchanged(&s).await? {
                return Ok(());
            }
            self.repository
                .queue(
                    c.bot.id,
                    &c.token_ref,
                    r.chat_id,
                    s.cutoff,
                    &ids,
                    reqwest::Url::parse(&w.origin)
                        .map_err(|_| ServiceError::Unavailable)?
                        .as_str(),
                )
                .await?;
        }
        for _ in 0..10 {
            let _gate = self.gate.lock().await;
            if !self.config_unchanged(&s).await? {
                return Ok(());
            }
            if let Some(job) = self
                .repository
                .next(
                    s.enabled && fresh,
                    s.connection
                        .as_ref()
                        .map(|c| c.token_ref.as_str())
                        .unwrap_or(""),
                    &ids,
                )
                .await?
            {
                if job.stale {
                    if let Some(id) = job.message {
                        if let Some(t) = self.secrets.get(&job.token)? {
                            match self
                                .api
                                .remove_completion(&t, job.chat, id, None, job.screenshot)
                                .await
                            {
                                Ok(()) => {
                                    self.repository.finish(job.id, "removed", None).await?;
                                }
                                Err(_) => {
                                    self.repository.delay(job.id).await?;
                                }
                            }
                        } else {
                            self.repository.finish(job.id, "blocked", None).await?;
                        }
                    } else {
                        self.repository.finish(job.id, "removed", None).await?;
                    }
                } else if s.enabled
                    && let Some(c) = &s.connection
                    && c.token_ref == job.token
                    && c.recipient.as_ref().is_some_and(|r| r.chat_id == job.chat)
                    && let Some(t) = self.secrets.get(&job.token)?
                {
                    if job.screenshot {
                        let target = crate::screenshots::ScreenshotTarget::from_settings(&s)
                            .ok_or(ServiceError::Conflict)?;
                        let documents = self
                            .repository
                            .claim_completion_documents(job.id, &target)
                            .await?;
                        if documents.is_empty() {
                            continue;
                        }
                        let ids: Vec<_> = documents.iter().map(|d| d.delivery).collect();
                        let payload = documents
                            .into_iter()
                            .map(|d| crate::telegram_api::ScreenshotDocument {
                                caption: d.caption,
                                png: d.png,
                            })
                            .collect();
                        let result = self
                            .api
                            .send_completion_documents(&t, job.chat, payload, job.read)
                            .await;
                        self.repository
                            .finish_completion_documents(
                                &ids,
                                result.as_ref().ok().map(Vec::as_slice),
                            )
                            .await?;
                        // Album messages acquire their buttons in the existing read-markup pass.
                        continue;
                    }
                    self.repository.finish(job.id, "sending", None).await?;
                    match self
                        .api
                        .send_markup(
                            &t,
                            job.chat,
                            &job.body,
                            Some(crate::telegram_api::read_markup(job.read)),
                        )
                        .await
                    {
                        Ok(id) => {
                            self.repository.finish(job.id, "sent", Some(id)).await?;
                            self.repository
                                .completion_read_rendered(job.id, job.read)
                                .await?;
                        }
                        Err(_) => {
                            self.repository.finish(job.id, "unknown", None).await?;
                        }
                    }
                }
            }
        }
        Ok(())
    }
    /// Deterministic combined cycle for fixtures; production runs the phases
    /// independently under one process-wide delivery ownership lease.
    pub async fn tick(&self) -> Result<(), ServiceError> {
        let Some(_owner) = self.repository.lock().await? else {
            return Ok(());
        };
        self.repository.recover().await?;
        self.screenshot_tick().await?;
        self.polling_tick().await?;
        self.reconciliation_tick().await
    }

    async fn polling_loop(&self) {
        let mut failed = false;
        loop {
            let result = self.polling_tick().await;
            let bad = result.is_err();
            if bad && !failed {
                crate::service_diagnostic!(
                    "AInbox: Telegram polling unavailable; retrying without replaying uncertain actions"
                );
            }
            failed = bad;
            let delay = if matches!(result, Ok(true)) {
                std::time::Duration::from_millis(100)
            } else {
                std::time::Duration::from_secs(1)
            };
            tokio::time::sleep(delay).await;
        }
    }
    async fn reconciliation_loop(&self) {
        let mut failed = false;
        loop {
            let bad = self.reconciliation_tick().await.is_err();
            if bad && !failed {
                crate::service_diagnostic!(
                    "AInbox: background reconciliation unavailable; Telegram polling remains independent"
                );
            }
            failed = bad;
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        }
    }
    pub async fn run(self: Arc<Self>) {
        loop {
            if let Ok(Some(mut owner)) = self.repository.lock().await
                && self.repository.recover().await.is_ok()
            {
                // Dropping this select cancels ALL phases before ownership
                // can be reacquired. No detached polling/scanning task survives.
                tokio::select! {
                    _=self.polling_loop()=>{},
                    _=self.reconciliation_loop()=>{},
                    _=self.screenshot_loop()=>{},
                    _=async {
                        loop{
                            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                            if !matches!(tokio::time::timeout(std::time::Duration::from_secs(5),self.repository.check_delivery_lock(&mut owner)).await,Ok(Ok(()))){break}
                        }
                    }=>{crate::service_diagnostic!("AInbox: delivery ownership connection lost; all worker phases cancelled");}
                }
            }
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        }
    }
}
async fn poll<S: SecretStore + 'static>(
    State(app): State<Arc<TelegramSettings<S>>>,
    headers: HeaderMap,
    Json(body): Json<Revision>,
) -> Result<Json<SettingsView>, SettingsError> {
    app.admin.authorize(&headers, true)?;
    let _gate = app.gate.lock().await;
    let (generation, mut state) = app.repository.telegram_settings().await?;
    revision(&state, &body.revision)?;
    let p = state
        .pairing
        .as_ref()
        .filter(|p| p.expires > now())
        .ok_or_else(|| invalid("Код истёк. Получите новый код привязки."))?;
    if p.candidate.is_some() {
        return Ok(Json(state.into()));
    }
    let token = app.token(&state)?;
    app.no_webhook(&token).await?;
    let updates = app.api.updates(&token, state.offset).await?;
    for update in updates {
        if update.update_id < state.offset || update.update_id < 0 {
            continue;
        }
        state.offset = update
            .update_id
            .checked_add(1)
            .ok_or_else(|| invalid("Некорректный update ID."))?;
        if let Some((code, recipient, sent_at)) = update.pairing_proof() {
            state.observe_pairing(&token_hash(code), recipient, sent_at, now());
        }
    }
    // Persist cursor/proof together before a later request acknowledges updates remotely.
    app.repository
        .save_telegram_settings(generation, &state)
        .await?;
    Ok(Json(state.into()))
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Confirm {
    revision: String,
    pairing_id: String,
    user_id: i64,
    chat_id: i64,
}
async fn confirm<S: SecretStore + 'static>(
    State(app): State<Arc<TelegramSettings<S>>>,
    headers: HeaderMap,
    Json(body): Json<Confirm>,
) -> Result<Json<SettingsView>, SettingsError> {
    app.admin.authorize(&headers, true)?;
    let _gate = app.gate.lock().await;
    let (generation, mut state) = app.repository.telegram_settings().await?;
    revision(&state, &body.revision)?;
    if state.confirmed_pairing.as_ref() == Some(&body.pairing_id)
        && state
            .connection
            .as_ref()
            .and_then(|c| c.recipient.as_ref())
            .is_some_and(|r| r.user_id == body.user_id && r.chat_id == body.chat_id)
    {
        return Ok(Json(state.into()));
    }
    let candidate = state
        .pairing
        .as_ref()
        .filter(|p| p.id == body.pairing_id && p.expires > now())
        .and_then(|p| p.candidate.clone())
        .filter(|r| r.user_id == body.user_id && r.chat_id == body.chat_id)
        .ok_or_else(|| invalid("Кандидат изменился или код истёк. Повторите привязку."))?;
    if let Some(c) = &mut state.connection {
        c.recipient = Some(candidate);
    }
    state.pairing = None;
    state.confirmed_pairing = Some(body.pairing_id);
    app.repository
        .save_telegram_settings(generation, &state)
        .await?;
    Ok(Json(state.into()))
}
async fn test<S: SecretStore + 'static>(
    State(app): State<Arc<TelegramSettings<S>>>,
    headers: HeaderMap,
    Json(body): Json<Revision>,
) -> Result<Json<serde_json::Value>, SettingsError> {
    app.admin.authorize(&headers, true)?;
    let _gate = app.gate.lock().await;
    let (_, state) = app.repository.telegram_settings().await?;
    revision(&state, &body.revision)?;
    let recipient = state
        .connection
        .as_ref()
        .and_then(|c| c.recipient.as_ref())
        .ok_or_else(|| invalid("Сначала подтвердите пользователя и чат."))?;
    app.api.test_message(&app.token(&state)?, recipient).await?;
    Ok(Json(serde_json::json!({"sent":true})))
}
