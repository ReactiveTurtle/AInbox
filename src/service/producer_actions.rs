//! Producer-only reverse credential enrollment. No outbound HTTP or native calls.
use super::{InboxService, ServiceError, integrations::IntegrationRepository, token_hash};
use crate::{integrations::actions::ProducerActionConnection, secrets::SecretStore};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, State, rejection::JsonRejection},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::put,
};
use serde::Deserialize;
use std::{fmt::Write, sync::Arc};

// Request-only: deliberately no Debug or Serialize for the reverse secret.
#[derive(Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ActionConnectionDraft {
    route_key: String,
    token: String,
}

struct ConnectionApi<R: IntegrationRepository, S: SecretStore> {
    service: InboxService<R>,
    secrets: S,
    core_scope: String,
    writes: tokio::sync::Mutex<()>,
}

pub fn routes<R: IntegrationRepository + 'static, S: SecretStore + 'static>(
    service: InboxService<R>,
    secrets: S,
    core_origin: String,
) -> Result<Router, ServiceError> {
    super::admin::validate_origin(&core_origin)?;
    let core_scope = hex(&token_hash(&core_origin));
    Ok(Router::new()
        .route(
            "/v1/producers/current/action-connection",
            put(enroll::<R, S>).delete(disable::<R, S>),
        )
        .layer(DefaultBodyLimit::max(16 * 1024))
        .layer(axum::middleware::map_response(super::http::no_store))
        .with_state(Arc::new(ConnectionApi {
            service,
            secrets,
            core_scope,
            writes: tokio::sync::Mutex::new(()),
        })))
}

pub(super) fn hex_key(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn hex(bytes: &[u8]) -> String {
    let mut result = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        write!(&mut result, "{byte:02x}").expect("formatting into a String cannot fail");
    }
    result
}

pub(crate) fn callback_base(value: &str) -> Result<(), ServiceError> {
    let url = reqwest::Url::parse(value).map_err(|_| {
        ServiceError::Invalid("Callback requires an explicit IPv4 loopback HTTP root")
    })?;
    if url.scheme() != "http"
        || url.host_str() != Some("127.0.0.1")
        || url.port().is_none()
        || url.port() == Some(0)
        || !url.username().is_empty()
        || url.password().is_some()
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
        || url.as_str() != value
    {
        return Err(ServiceError::Invalid(
            "Callback requires an explicit IPv4 loopback HTTP root",
        ));
    }
    Ok(())
}

async fn principal<R: IntegrationRepository>(
    service: &InboxService<R>,
    headers: &HeaderMap,
) -> Result<crate::inbox::Consumer, ServiceError> {
    if headers.contains_key("origin") || headers.contains_key("sec-fetch-site") {
        return Err(ServiceError::Forbidden);
    }
    let values = headers.get_all("authorization");
    let mut values = values.iter();
    let token = values
        .next()
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .ok_or(ServiceError::Unauthorized)?;
    if values.next().is_some() {
        return Err(ServiceError::Unauthorized);
    }
    let consumer = service.authenticate(token).await?;
    if !consumer.can_read || !consumer.can_publish {
        return Err(ServiceError::Forbidden);
    }
    service.integration(&consumer).await?;
    Ok(consumer)
}

#[utoipa::path(put,path="/v1/producers/current/action-connection",tag="Producers",request_body=ActionConnectionDraft,
    security(("producerBearer"=[])),responses((status=204,description="Credential stored and source binding committed; exact retry safe"),
    (status=400,description="Invalid key/scope/registered callback endpoint"),(status=401,description="Invalid/revoked key"),
    (status=403,description="Not a permitted Producer/browser request"),(status=404,description="Not a Producer"),
    (status=409,description="Rotation or disabled binding requires explicit recovery"),(status=413,description="Body exceeds 16 KiB"),
    (status=422,description="Invalid DTO"),(status=503,description="Credential or binding persistence unavailable")))]
async fn enroll<R: IntegrationRepository, S: SecretStore>(
    State(api): State<Arc<ConnectionApi<R, S>>>,
    headers: HeaderMap,
    body: Result<Json<ActionConnectionDraft>, JsonRejection>,
) -> Result<Response, ServiceError> {
    let consumer = principal(&api.service, &headers).await?;
    let draft = match body {
        Ok(Json(value)) => value,
        Err(error) => {
            return Ok((
                error.status(),
                Json(serde_json::json!({"error":"invalid_callback_connection"})),
            )
                .into_response());
        }
    };
    if !hex_key(&draft.route_key) || !hex_key(&draft.token) {
        return Err(ServiceError::Invalid(
            "Callback scope/key must be 256-bit lowercase hex",
        ));
    }
    // URL comes only from the registered identity, never from this request or an event.
    let _write = api.writes.lock().await;
    callback_base(&api.service.integration(&consumer).await?.api_base_url)?;
    let key_hash = token_hash(&draft.token);
    let credential_ref = if let Some(saved) = api
        .service
        .repository
        .producer_action_connection(&consumer)
        .await?
    {
        if saved.disabled || saved.route_key != draft.route_key || saved.key_hash != key_hash {
            return Err(ServiceError::Conflict);
        }
        // The persisted opaque reference remains stable across a core restart;
        // never derive a different secret reference for an existing identity.
        saved.credential_ref
    } else {
        format!(
            "producer-callback/{}/{}/{}/{}",
            api.core_scope,
            consumer.id,
            draft.route_key,
            hex(&key_hash)
        )
    };
    match api.secrets.get(&credential_ref)? {
        Some(stored) if token_hash(&stored) != key_hash => return Err(ServiceError::Unavailable),
        Some(_) => {}
        None => api.secrets.set(&credential_ref, &draft.token)?,
    }
    // OS write precedes activation. Failure/crash leaves at most an orphaned protected
    // entry; the same PUT can reconcile it, never silently change scope or identity.
    api.service
        .repository
        .enroll_producer_action_connection(
            &consumer,
            ProducerActionConnection {
                route_key: draft.route_key,
                credential_ref,
                key_hash,
                disabled: false,
            },
        )
        .await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

#[utoipa::path(delete,path="/v1/producers/current/action-connection",tag="Producers",security(("producerBearer"=[])),
    responses((status=204,description="Own callback disabled; pending actions cancelled, identities/history retained"),
    (status=401,description="Invalid/revoked key"),(status=403,description="Not a permitted Producer/browser request"),
    (status=404,description="Not a Producer"),(status=503,description="Unavailable")))]
async fn disable<R: IntegrationRepository, S: SecretStore>(
    State(api): State<Arc<ConnectionApi<R, S>>>,
    headers: HeaderMap,
) -> Result<StatusCode, ServiceError> {
    let consumer = principal(&api.service, &headers).await?;
    let _write = api.writes.lock().await;
    api.service
        .repository
        .disable_producer_action_connection(&consumer)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Schema-only contribution. Enrollment is mounted only with an explicitly injected store.
#[derive(utoipa::OpenApi)]
#[openapi(paths(enroll, disable))]
pub(super) struct ProducerActionApiDoc;
