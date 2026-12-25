//! VK settings/pairing only. There is deliberately no background consumer in this slice.
use crate::{
    secrets::SecretStore,
    service::{
        ServiceError,
        admin::{LocalAdmin, now},
        generate_token, token_hash,
    },
    vk::{Connection, Group, Pairing, Recipient, VkState},
    vk_api::{Poll, VkApi, VkError},
};
use axum::{
    Json, Router,
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::{Deserialize, Serialize};
use std::{future::Future, sync::Arc};

pub trait VkRepository: Send + Sync {
    fn vk_settings(&self) -> impl Future<Output = Result<(i64, VkState), ServiceError>> + Send;
    fn save_vk_settings(
        &self,
        generation: i64,
        state: &VkState,
    ) -> impl Future<Output = Result<(), ServiceError>> + Send;
}

pub struct VkSettings<R: VkRepository, S: SecretStore> {
    repository: R,
    secrets: S,
    api: VkApi,
    admin: Arc<LocalAdmin<S>>,
    gate: tokio::sync::Mutex<()>,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct View {
    revision: Option<String>,
    group: Option<Group>,
    recipient: Option<Recipient>,
    pairing: Option<PairingView>,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PairingView {
    id: String,
    expires_at: i64,
    candidate: Option<Recipient>,
}
impl From<VkState> for View {
    fn from(s: VkState) -> Self {
        Self {
            revision: s.connection.as_ref().map(|c| c.revision.clone()),
            group: s.connection.as_ref().map(|c| c.group.clone()),
            recipient: s.connection.and_then(|c| c.recipient),
            pairing: s
                .pairing
                .filter(|p| p.expires > now())
                .map(|p| PairingView {
                    id: p.id,
                    expires_at: p.expires,
                    candidate: p.candidate,
                }),
        }
    }
}
struct SettingsError(StatusCode, String);
impl From<ServiceError> for SettingsError {
    fn from(e: ServiceError) -> Self {
        match e {
            ServiceError::Unauthorized => Self(
                StatusCode::UNAUTHORIZED,
                "Разрешите настройки локальным скриптом open-settings.ps1.".into(),
            ),
            ServiceError::Forbidden => Self(
                StatusCode::FORBIDDEN,
                "Этот браузерный запрос не разрешён.".into(),
            ),
            ServiceError::Conflict => Self(
                StatusCode::CONFLICT,
                "Настройки изменились. Обновите статус VK.".into(),
            ),
            ServiceError::Invalid(message) => Self(StatusCode::BAD_REQUEST, message.into()),
            _ => Self(
                StatusCode::SERVICE_UNAVAILABLE,
                "Хранилище VK или Windows Credential Manager недоступны.".into(),
            ),
        }
    }
}
impl From<VkError> for SettingsError {
    fn from(e: VkError) -> Self {
        Self(StatusCode::BAD_GATEWAY, e.message())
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
    ServiceError::Invalid(message).into()
}
fn revision(state: &VkState, expected: &str) -> Result<(), SettingsError> {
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

impl<R: VkRepository + 'static, S: SecretStore + 'static> VkSettings<R, S> {
    pub fn new(repository: R, secrets: S, api: VkApi, admin: Arc<LocalAdmin<S>>) -> Self {
        Self {
            repository,
            secrets,
            api,
            admin,
            gate: tokio::sync::Mutex::new(()),
        }
    }
    pub fn routes(self: Arc<Self>) -> Router {
        Router::new()
            .route("/admin/vk", get(status::<R, S>).put(save::<R, S>))
            .route("/admin/vk/disconnect", post(disconnect::<R, S>))
            .route("/admin/vk/pairing", post(begin::<R, S>))
            .route("/admin/vk/pairing/check", post(poll::<R, S>))
            .route("/admin/vk/pairing/confirm", post(confirm::<R, S>))
            .route("/admin/vk/test", post(test::<R, S>))
            .layer(axum::extract::DefaultBodyLimit::max(4096))
            .layer(axum::middleware::map_response(
                crate::service::http::no_store,
            ))
            .with_state(self)
    }
    fn token(&self, state: &VkState) -> Result<String, SettingsError> {
        let connection = state
            .connection
            .as_ref()
            .ok_or_else(|| invalid("Сначала подключите сообщество VK."))?;
        self.secrets
            .get(&connection.token_ref)
            .map_err(ServiceError::from)?
            .ok_or_else(|| ServiceError::Unavailable.into())
    }
}
async fn status<R: VkRepository + 'static, S: SecretStore + 'static>(
    State(app): State<Arc<VkSettings<R, S>>>,
    headers: HeaderMap,
) -> Result<Json<View>, SettingsError> {
    app.admin.authorize(&headers, false)?;
    Ok(Json(app.repository.vk_settings().await?.1.into()))
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Save {
    group_id: i64,
    token: String,
    expected_revision: Option<String>,
}
async fn save<R: VkRepository + 'static, S: SecretStore + 'static>(
    State(app): State<Arc<VkSettings<R, S>>>,
    headers: HeaderMap,
    Json(body): Json<Save>,
) -> Result<Json<View>, SettingsError> {
    app.admin.authorize(&headers, true)?;
    if !(1..2_000_000_000).contains(&body.group_id) {
        return Err(invalid(
            "Введите положительный числовой ID сообщества VK без club и знака минус.",
        ));
    }
    let token = body.token.trim();
    if !(20..=512).contains(&token.len())
        || token.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(invalid(
            "Введите ключ доступа сообщества VK с правом messages.",
        ));
    }
    let _gate = app.gate.lock().await;
    let (generation, old) = app.repository.vk_settings().await?;
    if old.connection.as_ref().map(|c| &c.revision) != body.expected_revision.as_ref() {
        return Err(ServiceError::Conflict.into());
    }
    let group = app.api.identify(token, body.group_id).await?;
    let token_ref = format!("vk:{}", generate_token()?);
    let fresh = VkState {
        connection: Some(Connection {
            revision: generate_token()?,
            group,
            token_ref: token_ref.clone(),
            recipient: None,
        }),
        ..Default::default()
    };
    app.secrets
        .set(&token_ref, token)
        .map_err(ServiceError::from)?;
    if let Err(error) = app.repository.save_vk_settings(generation, &fresh).await {
        let _ = app.secrets.delete(&token_ref);
        return Err(error.into());
    }
    // Settings-only slice: no delivery job holds an old token. Future delivery must retain references until drained.
    if let Some(connection) = old.connection {
        let _ = app.secrets.delete(&connection.token_ref);
    }
    Ok(Json(fresh.into()))
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Revision {
    revision: String,
}
async fn disconnect<R: VkRepository + 'static, S: SecretStore + 'static>(
    State(app): State<Arc<VkSettings<R, S>>>,
    headers: HeaderMap,
    Json(body): Json<Revision>,
) -> Result<Json<View>, SettingsError> {
    app.admin.authorize(&headers, true)?;
    let _gate = app.gate.lock().await;
    let (generation, state) = app.repository.vk_settings().await?;
    revision(&state, &body.revision)?;
    app.repository
        .save_vk_settings(generation, &VkState::default())
        .await?;
    if let Some(connection) = state.connection {
        app.secrets
            .delete(&connection.token_ref)
            .map_err(ServiceError::from)?;
    }
    Ok(Json(VkState::default().into()))
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Begin {
    revision: String,
    polling_ownership_confirmed: bool,
}
async fn begin<R: VkRepository + 'static, S: SecretStore + 'static>(
    State(app): State<Arc<VkSettings<R, S>>>,
    headers: HeaderMap,
    Json(body): Json<Begin>,
) -> Result<Json<serde_json::Value>, SettingsError> {
    app.admin.authorize(&headers, true)?;
    if !body.polling_ownership_confirmed {
        return Err(invalid(
            "Подтвердите остановку других polling-потребителей сообщества. Для первого подключения используйте отдельное сообщество.",
        ));
    }
    let _gate = app.gate.lock().await;
    let (generation, mut state) = app.repository.vk_settings().await?;
    revision(&state, &body.revision)?;
    let group = state
        .connection
        .as_ref()
        .ok_or(ServiceError::Conflict)?
        .group
        .id;
    let server = app.api.server(&app.token(&state)?, group).await?;
    let code = generate_token()?[7..39].to_owned();
    state.pairing = Some(Pairing {
        id: generate_token()?,
        hash: Some(token_hash(&code)),
        started: now(),
        expires: now() + 300_000,
        candidate: None,
    });
    state.cursor = Some(server.ts);
    state.confirmed_pairing = None;
    if let Some(connection) = &mut state.connection {
        connection.recipient = None;
    }
    app.repository.save_vk_settings(generation, &state).await?;
    Ok(Json(
        serde_json::json!({"settings":View::from(state),"command":format!("/start {code}")}),
    ))
}
async fn poll<R: VkRepository + 'static, S: SecretStore + 'static>(
    State(app): State<Arc<VkSettings<R, S>>>,
    headers: HeaderMap,
    Json(body): Json<Revision>,
) -> Result<Json<View>, SettingsError> {
    app.admin.authorize(&headers, true)?;
    let _gate = app.gate.lock().await;
    let (generation, mut state) = app.repository.vk_settings().await?;
    revision(&state, &body.revision)?;
    let pairing = state
        .pairing
        .as_ref()
        .filter(|p| p.expires > now())
        .ok_or_else(|| invalid("Код истёк. Получите новый код привязки."))?;
    if pairing.candidate.is_some() {
        return Ok(Json(state.into()));
    }
    let group = state
        .connection
        .as_ref()
        .ok_or(ServiceError::Conflict)?
        .group
        .id;
    let server = app.api.server(&app.token(&state)?, group).await?;
    let cursor = state.cursor.as_deref().unwrap_or(&server.ts);
    match app.api.poll(&server, cursor, group).await? {
        Poll::Events { ts, proofs } => {
            state.cursor = Some(ts);
            for proof in proofs {
                state.observe_pairing(
                    &token_hash(&proof.code),
                    proof.recipient,
                    proof.sent_at,
                    now(),
                );
            }
        }
        Poll::Reset(ts) => state.cursor = Some(ts),
        Poll::Renew => (),
        Poll::Expired => {
            state.pairing = None;
            state.cursor = Some(server.ts);
            app.repository.save_vk_settings(generation, &state).await?;
            return Err(invalid(
                "История событий VK устарела. Получите новый код и отправьте новую команду.",
            ));
        }
    }
    app.repository.save_vk_settings(generation, &state).await?;
    Ok(Json(state.into()))
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Confirm {
    revision: String,
    pairing_id: String,
    user_id: i64,
    peer_id: i64,
}
async fn confirm<R: VkRepository + 'static, S: SecretStore + 'static>(
    State(app): State<Arc<VkSettings<R, S>>>,
    headers: HeaderMap,
    Json(body): Json<Confirm>,
) -> Result<Json<View>, SettingsError> {
    app.admin.authorize(&headers, true)?;
    let _gate = app.gate.lock().await;
    let (generation, mut state) = app.repository.vk_settings().await?;
    revision(&state, &body.revision)?;
    if state.confirmed_pairing.as_ref() == Some(&body.pairing_id)
        && state
            .connection
            .as_ref()
            .and_then(|c| c.recipient.as_ref())
            .is_some_and(|r| r.user_id == body.user_id && r.peer_id == body.peer_id)
    {
        return Ok(Json(state.into()));
    }
    let candidate = state
        .pairing
        .as_ref()
        .filter(|p| p.id == body.pairing_id && p.expires > now())
        .and_then(|p| p.candidate.clone())
        .filter(|r| r.user_id == body.user_id && r.peer_id == body.peer_id)
        .ok_or_else(|| invalid("Кандидат изменился или код истёк. Повторите привязку."))?;
    if let Some(connection) = &mut state.connection {
        connection.recipient = Some(candidate);
    }
    state.pairing = None;
    state.confirmed_pairing = Some(body.pairing_id);
    app.repository.save_vk_settings(generation, &state).await?;
    Ok(Json(state.into()))
}
async fn test<R: VkRepository + 'static, S: SecretStore + 'static>(
    State(app): State<Arc<VkSettings<R, S>>>,
    headers: HeaderMap,
    Json(body): Json<Revision>,
) -> Result<Json<serde_json::Value>, SettingsError> {
    app.admin.authorize(&headers, true)?;
    let _gate = app.gate.lock().await;
    let (_, state) = app.repository.vk_settings().await?;
    revision(&state, &body.revision)?;
    let recipient = state
        .connection
        .as_ref()
        .and_then(|c| c.recipient.as_ref())
        .ok_or_else(|| invalid("Сначала подтвердите личного получателя VK."))?;
    let random_id = i32::from_str_radix(&generate_token()?[7..14], 16)
        .map_err(|_| ServiceError::Unavailable)?
        .max(1);
    let message = app
        .api
        .test_message(&app.token(&state)?, recipient, random_id)
        .await?;
    Ok(Json(serde_json::json!({"sent":true,"messageId":message})))
}
