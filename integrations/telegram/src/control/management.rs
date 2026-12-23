//! Typed management commands; authentication runs before JSON extraction.
use super::*;
use crate::manager::Operation;
use axum::{
    extract::{Request, rejection::JsonRejection},
    middleware::{self, Next},
    response::IntoResponse,
    routing::{post, put},
};
use serde::Deserialize;
use serde_json::{Value, json};

pub(super) fn routes(state: Arc<ControlState>) -> Router<Arc<ControlState>> {
    Router::new()
        .route("/control/v1/register", post(register))
        .route("/control/v1/bot", put(bot))
        .route("/control/v1/pairing", post(pairing))
        .route("/control/v1/pairing/check", post(check))
        .route("/control/v1/pairing/confirm", post(confirm))
        .route("/control/v1/delivery", put(delivery))
        .route("/control/v1/replies", put(replies))
        .route("/control/v1/test", post(test))
        .route_layer(middleware::from_fn_with_state(state, authorize))
}

async fn authorize(
    State(state): State<Arc<ControlState>>,
    request: Request,
    next: Next,
) -> Response {
    if let Err(code) = state.authorize(request.headers(), request.uri()) {
        return code.into_response();
    }
    if state.manager.is_none() {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    next.run(request).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Empty {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BotInput {
    token: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PairingInput {
    polling_ownership_confirmed: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CheckInput {
    pairing_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ConfirmInput {
    pairing_id: String,
    user_id: i64,
    chat_id: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeliveryInput {
    enabled: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct TestInput {
    request_id: String,
}

struct Failure(Error);
impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        error(self.0)
    }
}

fn input<T>(body: Result<Json<T>, JsonRejection>) -> Result<T, Failure> {
    // Axum's detailed JSON rejection must not echo bot credentials or private payloads.
    body.map(|Json(value)| value)
        .map_err(|_| Failure(Error::Configuration))
}

pub(super) fn error(error: Error) -> Response {
    let status = match error {
        Error::Configuration => StatusCode::BAD_REQUEST,
        Error::Unauthorized | Error::Forbidden => StatusCode::UNPROCESSABLE_ENTITY,
        Error::Conflict
        | Error::AlreadyRunning
        | Error::ForeignState
        | Error::SetupIncomplete
        | Error::ContentConflict
        | Error::RegistrationUnknown
        | Error::CredentialMissing
        | Error::PollingConflict
        | Error::PairingExpired => StatusCode::CONFLICT,
        Error::RateLimited(_) => StatusCode::TOO_MANY_REQUESTS,
        _ => StatusCode::SERVICE_UNAVAILABLE,
    };
    let mut response = (status, Json(json!({"error":error}))).into_response();
    if let Error::RateLimited(seconds) = error
        && let Ok(value) = seconds.to_string().parse()
    {
        response.headers_mut().insert("retry-after", value);
    }
    response
}

async fn execute(state: Arc<ControlState>, operation: Operation) -> Result<Json<Value>, Failure> {
    let manager = state.manager.as_ref().ok_or(Failure(Error::Unavailable))?;
    manager.execute(operation).await.map(Json).map_err(Failure)
}

async fn register(
    State(state): State<Arc<ControlState>>,
    body: Result<Json<Empty>, JsonRejection>,
) -> Result<Json<Value>, Failure> {
    input(body)?;
    execute(state, Operation::Register).await
}
async fn bot(
    State(state): State<Arc<ControlState>>,
    body: Result<Json<BotInput>, JsonRejection>,
) -> Result<Json<Value>, Failure> {
    execute(state, Operation::ConnectBot(input(body)?.token)).await
}
async fn pairing(
    State(state): State<Arc<ControlState>>,
    body: Result<Json<PairingInput>, JsonRejection>,
) -> Result<Json<Value>, Failure> {
    execute(
        state,
        Operation::BeginPairing {
            polling_ownership_confirmed: input(body)?.polling_ownership_confirmed,
        },
    )
    .await
}
async fn check(
    State(state): State<Arc<ControlState>>,
    body: Result<Json<CheckInput>, JsonRejection>,
) -> Result<Json<Value>, Failure> {
    execute(
        state,
        Operation::CheckPairing {
            pairing_id: input(body)?.pairing_id,
        },
    )
    .await
}
async fn confirm(
    State(state): State<Arc<ControlState>>,
    body: Result<Json<ConfirmInput>, JsonRejection>,
) -> Result<Json<Value>, Failure> {
    let input = input(body)?;
    execute(
        state,
        Operation::ConfirmPairing {
            pairing_id: input.pairing_id,
            user_id: input.user_id,
            chat_id: input.chat_id,
        },
    )
    .await
}
async fn delivery(
    State(state): State<Arc<ControlState>>,
    body: Result<Json<DeliveryInput>, JsonRejection>,
) -> Result<Json<Value>, Failure> {
    execute(state, Operation::Delivery(input(body)?.enabled)).await
}

async fn test(
    State(state): State<Arc<ControlState>>,
    body: Result<Json<TestInput>, JsonRejection>,
) -> Result<Json<Value>, Failure> {
    execute(
        state,
        Operation::Test {
            request_id: input(body)?.request_id,
        },
    )
    .await
}

async fn replies(
    State(state): State<Arc<ControlState>>,
    body: Result<Json<DeliveryInput>, JsonRejection>,
) -> Result<Json<Value>, Failure> {
    execute(state, Operation::Replies(input(body)?.enabled)).await
}
