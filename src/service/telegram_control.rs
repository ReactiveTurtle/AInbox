//! Owner-only bridge to one pinned external Telegram Consumer. Never talks to Bot API.
pub mod link;
#[cfg(test)]
mod tests;
mod wire;

use super::{ServiceError, admin::LocalAdmin};
use crate::secrets::SecretStore;
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, State, rejection::JsonRejection},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post, put},
};
use reqwest::{Client, Method, Url};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{sync::Arc, time::Duration};
use wire::{AdapterStatus, ControlFailure, PairingChallenge, SetupStatus, TestReceipt};

// No Debug/Serialize on transport or credential. Browser DTOs live in wire.
struct Link {
    origin: Url,
    instance_id: String,
    key: String,
}
pub struct TelegramControl {
    core_origin: String,
    client: Client,
    configured: bool,
    link: Option<Link>,
}

fn validated_origin(
    control_origin: &str,
    instance_id: &str,
    key: &str,
) -> Result<Url, ServiceError> {
    super::admin::validate_origin(control_origin)?;
    let origin = Url::parse(control_origin).map_err(|_| ServiceError::Unavailable)?;
    if origin.as_str() != format!("{control_origin}/")
        || !wire::profile(instance_id)
        || !key
            .strip_prefix("ainbox_control_")
            .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return Err(ServiceError::Invalid("Invalid Telegram control binding"));
    }
    Ok(origin)
}

impl TelegramControl {
    pub fn unconfigured(core_origin: String) -> Result<Self, ServiceError> {
        super::admin::validate_origin(&core_origin)?;
        let client = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .connect_timeout(Duration::from_secs(3))
            .timeout(Duration::from_secs(8))
            .build()
            .map_err(|_| ServiceError::Unavailable)?;
        Ok(Self {
            core_origin,
            client,
            configured: false,
            link: None,
        })
    }

    pub fn pinned(
        core_origin: String,
        control_origin: &str,
        instance_id: String,
        key: String,
    ) -> Result<Self, ServiceError> {
        let origin = validated_origin(control_origin, &instance_id, &key)?;
        let mut bridge = Self::unconfigured(core_origin)?;
        bridge.configured = true;
        bridge.link = Some(Link {
            origin,
            instance_id,
            key,
        });
        Ok(bridge)
    }

    async fn call(
        &self,
        method: Method,
        path: &'static str,
        payload: Option<&Value>,
    ) -> Result<(StatusCode, Vec<u8>), ServiceError> {
        let link = self.link.as_ref().ok_or(ServiceError::Unavailable)?;
        let url = link
            .origin
            .join(path)
            .map_err(|_| ServiceError::Unavailable)?;
        let mut request = self
            .client
            .request(method, url)
            .bearer_auth(&link.key)
            .header("x-ainbox-control-instance", &link.instance_id);
        if let Some(payload) = payload {
            request = request.timeout(Duration::from_secs(90)).json(payload);
        }
        let mut response = request
            .send()
            .await
            .map_err(|_| ServiceError::Unavailable)?;
        let status = response.status();
        let mut bytes = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| ServiceError::Unavailable)?
        {
            if bytes.len().saturating_add(chunk.len()) > 64 * 1024 {
                return Err(ServiceError::Unavailable);
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok((status, bytes))
    }

    fn public_value(
        &self,
        data: impl Serialize,
        token: Option<&str>,
    ) -> Result<Value, ServiceError> {
        let value = serde_json::to_value(data).map_err(|_| ServiceError::Unavailable)?;
        let serialized = value.to_string();
        if self
            .link
            .as_ref()
            .is_some_and(|link| serialized.contains(&link.key))
            || token.is_some_and(|token| !token.is_empty() && serialized.contains(token))
        {
            return Err(ServiceError::Unavailable);
        }
        Ok(value)
    }

    async fn status(&self) -> ChannelStatus {
        let status = async {
            let (code, body) = self
                .call(Method::GET, "control/v1/status", None)
                .await
                .ok()?;
            if code != StatusCode::OK {
                return None;
            }
            let data: AdapterStatus = serde_json::from_slice(&body).ok()?;
            let link = self.link.as_ref()?;
            if data.protocol_version != 1
                || data.instance_id != link.instance_id
                || !data.setup.valid_for(&self.core_origin)
            {
                return None;
            }
            self.public_value(data, None).ok()
        }
        .await;
        ChannelStatus {
            connection: if status.is_some() {
                "available"
            } else if self.configured {
                "unavailable"
            } else {
                "notConfigured"
            },
            status,
        }
    }

    fn failure(&self, code: StatusCode, body: &[u8]) -> Result<Response, ServiceError> {
        if ![
            StatusCode::BAD_REQUEST,
            StatusCode::CONFLICT,
            StatusCode::UNPROCESSABLE_ENTITY,
            StatusCode::TOO_MANY_REQUESTS,
            StatusCode::SERVICE_UNAVAILABLE,
        ]
        .contains(&code)
        {
            // Upstream 401/403 is a broken control link, not an expired browser session.
            return Err(ServiceError::Unavailable);
        }
        let data: ControlFailure =
            serde_json::from_slice(body).map_err(|_| ServiceError::Unavailable)?;
        let retry = match &data.error {
            wire::ControlError::RateLimited(seconds) if *seconds > 0 => Some(*seconds),
            _ => None,
        };
        let value = self.public_value(data, None)?;
        let mut response = (code, Json(value)).into_response();
        if let Some(seconds) = retry {
            response.headers_mut().insert(
                "retry-after",
                seconds
                    .to_string()
                    .parse()
                    .map_err(|_| ServiceError::Unavailable)?,
            );
        }
        Ok(response)
    }

    async fn setup_action(
        &self,
        method: Method,
        path: &'static str,
        payload: Value,
        token: Option<&str>,
    ) -> Result<Response, ServiceError> {
        let (code, body) = self.call(method, path, Some(&payload)).await?;
        if code != StatusCode::OK {
            return self.failure(code, &body);
        }
        let data: SetupStatus =
            serde_json::from_slice(&body).map_err(|_| ServiceError::Unavailable)?;
        if !data.valid_for(&self.core_origin) {
            return Err(ServiceError::Unavailable);
        }
        Ok(Json(self.public_value(data, token)?).into_response())
    }

    async fn pairing(&self, input: PairingInput) -> Result<Response, ServiceError> {
        let (code, body) = self
            .call(
                Method::POST,
                "control/v1/pairing",
                Some(&json_value(input)?),
            )
            .await?;
        if code != StatusCode::OK {
            return self.failure(code, &body);
        }
        let data: PairingChallenge =
            serde_json::from_slice(&body).map_err(|_| ServiceError::Unavailable)?;
        if !wire::profile(&data.id)
            || !data
                .command
                .strip_prefix("/start ")
                .is_some_and(wire::profile)
            || data.expires_at <= 0
            || !(5..=64).contains(&data.bot_username.len())
            || !data
                .bot_username
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            return Err(ServiceError::Unavailable);
        }
        Ok(Json(self.public_value(data, None)?).into_response())
    }

    async fn test(&self, input: TestInput) -> Result<Response, ServiceError> {
        let expected = input.request_id.clone();
        let (code, body) = self
            .call(Method::POST, "control/v1/test", Some(&json_value(input)?))
            .await?;
        if code != StatusCode::OK {
            return self.failure(code, &body);
        }
        let data: TestReceipt =
            serde_json::from_slice(&body).map_err(|_| ServiceError::Unavailable)?;
        if data.request_id != expected || !data.valid() {
            return Err(ServiceError::Unavailable);
        }
        Ok(Json(self.public_value(data, None)?).into_response())
    }
}

#[derive(Serialize)]
struct ChannelStatus {
    connection: &'static str,
    status: Option<Value>,
}
struct Owner<S: SecretStore> {
    bridge: TelegramControl,
    admin: Arc<LocalAdmin<S>>,
}

pub fn routes<S: SecretStore + 'static>(
    bridge: TelegramControl,
    admin: Arc<LocalAdmin<S>>,
) -> Router {
    Router::new()
        .route("/admin/channels/telegram", get(status::<S>))
        .route("/admin/channels/telegram/register", post(register::<S>))
        .route("/admin/channels/telegram/bot", put(bot::<S>))
        .route("/admin/channels/telegram/pairing", post(pairing::<S>))
        .route("/admin/channels/telegram/pairing/check", post(check::<S>))
        .route(
            "/admin/channels/telegram/pairing/confirm",
            post(confirm::<S>),
        )
        .route("/admin/channels/telegram/delivery", put(delivery::<S>))
        .route("/admin/channels/telegram/replies", put(replies::<S>))
        .route("/admin/channels/telegram/test", post(test::<S>))
        .layer(DefaultBodyLimit::max(8192))
        .layer(axum::middleware::map_response(super::http::no_store))
        .with_state(Arc::new(Owner { bridge, admin }))
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Empty {}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct BotInput {
    token: String,
}
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PairingInput {
    polling_ownership_confirmed: bool,
}
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CheckInput {
    pairing_id: String,
}
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ConfirmInput {
    pairing_id: String,
    user_id: i64,
    chat_id: i64,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct DeliveryInput {
    enabled: bool,
}
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct TestInput {
    request_id: String,
}

fn input<T>(body: Result<Json<T>, JsonRejection>) -> Result<T, ServiceError> {
    body.map(|Json(value)| value)
        .map_err(|_| ServiceError::Invalid("Invalid Telegram action"))
}
fn json_value(value: impl Serialize) -> Result<Value, ServiceError> {
    serde_json::to_value(value).map_err(|_| ServiceError::Unavailable)
}

async fn status<S: SecretStore + 'static>(
    State(owner): State<Arc<Owner<S>>>,
    headers: HeaderMap,
) -> Result<Json<ChannelStatus>, ServiceError> {
    owner.admin.authorize(&headers, false)?;
    Ok(Json(owner.bridge.status().await))
}
async fn register<S: SecretStore + 'static>(
    State(owner): State<Arc<Owner<S>>>,
    headers: HeaderMap,
    body: Result<Json<Empty>, JsonRejection>,
) -> Result<Response, ServiceError> {
    owner.admin.authorize(&headers, true)?;
    owner
        .bridge
        .setup_action(
            Method::POST,
            "control/v1/register",
            json_value(input(body)?)?,
            None,
        )
        .await
}
async fn bot<S: SecretStore + 'static>(
    State(owner): State<Arc<Owner<S>>>,
    headers: HeaderMap,
    body: Result<Json<BotInput>, JsonRejection>,
) -> Result<Response, ServiceError> {
    owner.admin.authorize(&headers, true)?;
    let input = input(body)?;
    owner
        .bridge
        .setup_action(
            Method::PUT,
            "control/v1/bot",
            json_value(&input)?,
            Some(&input.token),
        )
        .await
}
async fn pairing<S: SecretStore + 'static>(
    State(owner): State<Arc<Owner<S>>>,
    headers: HeaderMap,
    body: Result<Json<PairingInput>, JsonRejection>,
) -> Result<Response, ServiceError> {
    owner.admin.authorize(&headers, true)?;
    owner.bridge.pairing(input(body)?).await
}
async fn check<S: SecretStore + 'static>(
    State(owner): State<Arc<Owner<S>>>,
    headers: HeaderMap,
    body: Result<Json<CheckInput>, JsonRejection>,
) -> Result<Response, ServiceError> {
    owner.admin.authorize(&headers, true)?;
    owner
        .bridge
        .setup_action(
            Method::POST,
            "control/v1/pairing/check",
            json_value(input(body)?)?,
            None,
        )
        .await
}
async fn confirm<S: SecretStore + 'static>(
    State(owner): State<Arc<Owner<S>>>,
    headers: HeaderMap,
    body: Result<Json<ConfirmInput>, JsonRejection>,
) -> Result<Response, ServiceError> {
    owner.admin.authorize(&headers, true)?;
    owner
        .bridge
        .setup_action(
            Method::POST,
            "control/v1/pairing/confirm",
            json_value(input(body)?)?,
            None,
        )
        .await
}
async fn delivery<S: SecretStore + 'static>(
    State(owner): State<Arc<Owner<S>>>,
    headers: HeaderMap,
    body: Result<Json<DeliveryInput>, JsonRejection>,
) -> Result<Response, ServiceError> {
    owner.admin.authorize(&headers, true)?;
    owner
        .bridge
        .setup_action(
            Method::PUT,
            "control/v1/delivery",
            json_value(input(body)?)?,
            None,
        )
        .await
}
async fn test<S: SecretStore + 'static>(
    State(owner): State<Arc<Owner<S>>>,
    headers: HeaderMap,
    body: Result<Json<TestInput>, JsonRejection>,
) -> Result<Response, ServiceError> {
    owner.admin.authorize(&headers, true)?;
    owner.bridge.test(input(body)?).await
}

async fn replies<S: SecretStore + 'static>(
    State(owner): State<Arc<Owner<S>>>,
    headers: HeaderMap,
    body: Result<Json<DeliveryInput>, JsonRejection>,
) -> Result<Response, ServiceError> {
    owner.admin.authorize(&headers, true)?;
    owner
        .bridge
        .setup_action(
            Method::PUT,
            "control/v1/replies",
            json_value(input(body)?)?,
            None,
        )
        .await
}
