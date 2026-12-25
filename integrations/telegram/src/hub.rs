//! One bot ingress, independent device queues. No AInbox credentials or core database access.
mod store;
mod transport;
use crate::{Bot, Error, setup::BotIdentity};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path as RoutePath, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::sync::{Mutex, Semaphore, watch};

#[derive(Clone)]
pub struct Hub {
    state: Arc<HubState>,
}
struct HubState {
    store: store::Store,
    bot: Bot,
    identity: BotIdentity,
    user: i64,
    outgoing: Mutex<()>,
    admission: Arc<Semaphore>,
    closing: AtomicBool,
    fatal: Mutex<Option<Error>>,
}
struct Device {
    id: String,
    label: String,
}
/// Contains a one-time credential: never Debug/log this result.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Enrollment {
    pub device_id: String,
    pub label: String,
    pub key: String,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RegisteredDevice {
    pub device_id: String,
    pub label: String,
    pub revoked: bool,
    pub pending_updates: i64,
}
pub(crate) fn valid_label(label: &str) -> bool {
    !label.trim().is_empty()
        && label.encode_utf16().count() <= 40
        && !label.chars().any(char::is_control)
}
impl Hub {
    /// Only an already confirmed private pairing may supply user. No network registration.
    pub async fn open(directory: &Path, bot: Bot, confirmed_user: i64) -> Result<Self, Error> {
        if confirmed_user <= 0 || bot.hub_binding().is_some() {
            return Err(Error::Configuration);
        }
        let identity = bot.identify().await?;
        bot.no_webhook().await?;
        let store = store::Store::open(directory, bot.id(), confirmed_user).await?;
        Ok(Self {
            state: Arc::new(HubState {
                store,
                bot,
                identity,
                user: confirmed_user,
                outgoing: Mutex::new(()),
                admission: Arc::new(Semaphore::new(16)),
                closing: AtomicBool::new(false),
                fatal: Mutex::new(None),
            }),
        })
    }
    /// Local owner commands only; never exposed as unauthenticated registration routes.
    pub async fn enroll(&self, label: &str) -> Result<Enrollment, Error> {
        self.state.store.enroll(label).await
    }
    pub async fn devices(&self) -> Result<Vec<RegisteredDevice>, Error> {
        self.state.store.devices().await
    }
    pub async fn revoke(&self, id: &str) -> Result<(), Error> {
        let _guard = self.state.outgoing.lock().await;
        self.state.store.revoke(id).await
    }
    pub fn routes(&self) -> Router {
        Router::new()
            .route("/v1/device", get(identity))
            .route("/v1/device/pairing", post(pairing))
            .route("/v1/device/bot/{method}", post(bot_call))
            .layer(DefaultBodyLimit::max(2 * 1024 * 1024))
            .with_state(self.clone())
    }
    async fn authenticate(&self, headers: &HeaderMap) -> Result<Device, Error> {
        if self.state.closing.load(Ordering::Acquire) {
            return Err(Error::Unavailable);
        }
        if headers.contains_key("origin") || headers.contains_key("cookie") {
            return Err(Error::Forbidden);
        }
        if headers.get_all("authorization").iter().count() != 1 {
            return Err(Error::Unauthorized);
        }
        let key = headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .ok_or(Error::Unauthorized)?;
        self.state.store.authenticate(key).await
    }
    /// Telegram cursor advances only after every addressed update is durably staged.
    pub async fn poll_once(&self) -> Result<(), Error> {
        let _guard = self.state.outgoing.lock().await;
        if let Some(error) = *self.state.fatal.lock().await {
            return Err(error);
        }
        let (offset, deadline) = self.state.store.position().await?;
        if deadline > crate::now_millis()? {
            return Ok(());
        }
        let updates = match async {
            self.state.bot.verify_identity().await?;
            self.state.bot.reply_updates(offset).await
        }
        .await
        {
            Err(Error::RateLimited(seconds)) => {
                self.state.store.defer(seconds).await?;
                return Ok(());
            }
            Err(error @ (Error::Unauthorized | Error::PollingConflict)) => {
                *self.state.fatal.lock().await = Some(error);
                return Err(error);
            }
            result => result?,
        };
        self.state
            .store
            .stage(
                updates,
                self.state.user,
                self.state.bot.id(),
                crate::now_millis()?,
            )
            .await
    }
    pub async fn run_until(&self, mut stop: watch::Receiver<bool>) -> Result<(), Error> {
        let mut backoff = Duration::from_secs(2);
        while !crate::stopping(Some(&stop)) {
            let wait = match self.poll_once().await {
                Ok(()) => {
                    backoff = Duration::from_secs(2);
                    Duration::from_millis(100)
                }
                Err(Error::Unavailable | Error::InvalidResponse) => {
                    let wait = backoff;
                    backoff = (backoff * 2).min(Duration::from_secs(60));
                    wait
                }
                Err(error) => return Err(error),
            };
            tokio::select! {_=tokio::time::sleep(wait)=>{},_=stop.changed()=>{}}
        }
        Ok(())
    }
    /// Stop the HTTP host and poll task first. Accepted requests drain even if clients disconnect.
    pub async fn close(self) -> Result<(), Error> {
        self.state.closing.store(true, Ordering::Release);
        let permit = self
            .state
            .admission
            .clone()
            .acquire_many_owned(16)
            .await
            .map_err(|_| Error::Unavailable)?;
        drop(permit);
        let state = Arc::try_unwrap(self.state).map_err(|_| Error::AlreadyRunning)?;
        state.store.close().await
    }
}
fn error_response(error: Error) -> Response {
    let (status, retry) = match error {
        Error::Unauthorized => (StatusCode::UNAUTHORIZED, None),
        Error::Forbidden => (StatusCode::FORBIDDEN, None),
        Error::Configuration => (StatusCode::BAD_REQUEST, None),
        Error::Conflict | Error::PollingConflict => (StatusCode::CONFLICT, None),
        Error::RateLimited(seconds) => (StatusCode::TOO_MANY_REQUESTS, Some(seconds)),
        _ => (StatusCode::SERVICE_UNAVAILABLE, None),
    };
    (status,Json(json!({"ok":false,"error_code":status.as_u16(),"parameters":retry.map(|seconds|json!({"retry_after":seconds}))}))).into_response()
}
async fn identity(State(hub): State<Hub>, headers: HeaderMap) -> Response {
    match hub.authenticate(&headers).await {
        Ok(device)=>Json(json!({"protocolVersion":1,"deviceId":device.id,"label":device.label,"bot":hub.state.identity})).into_response(),
        Err(error)=>error_response(error),
    }
}
async fn pairing(State(hub): State<Hub>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    let result = async {
        let device = hub.authenticate(&headers).await?;
        let _guard = hub.state.outgoing.lock().await;
        hub.state.store.active(&device.id).await?;
        let hash = body["hash"]
            .as_str()
            .ok_or(Error::Configuration)?
            .to_owned();
        let expires = body["expiresAtMillis"]
            .as_i64()
            .ok_or(Error::Configuration)?;
        hub.state
            .store
            .pairing(&device.id, hash, expires, crate::now_millis()?)
            .await
    }
    .await;
    match result {
        Ok(()) => Json(json!({"ok":true})).into_response(),
        Err(error) => error_response(error),
    }
}
async fn bot_call(
    State(hub): State<Hub>,
    RoutePath(method): RoutePath<String>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let device = match hub.authenticate(&headers).await {
        Ok(device) => device,
        Err(error) => return error_response(error),
    };
    let permit = match hub.state.admission.clone().try_acquire_owned() {
        Ok(permit) => permit,
        Err(_) => return error_response(Error::RateLimited(1)),
    };
    // Axum may drop the caller future after disconnect. The accepted I/O must still persist its result.
    match tokio::spawn(async move {
        let result = hub.forward(device, &method, body).await;
        drop(hub);
        drop(permit);
        result
    })
    .await
    {
        Ok(Ok((status, body))) => (status, Json(body)).into_response(),
        Ok(Err(error)) => error_response(error),
        Err(_) => error_response(Error::Unavailable),
    }
}

/// Explicit loopback host; remote TLS exposure is separate deployment work, never automatic.
pub async fn serve(
    hub: Hub,
    origin: &str,
    shutdown: impl std::future::Future<Output = ()> + Send + 'static,
) -> Result<(), Error> {
    let url = crate::http::loopback(origin)?;
    let address = format!("127.0.0.1:{}", url.port().ok_or(Error::Configuration)?);
    let listener = tokio::net::TcpListener::bind(address)
        .await
        .map_err(|_| Error::Unavailable)?;
    let (stop, receiver) = watch::channel(false);
    let poller = hub.clone();
    let worker = tokio::spawn(async move { poller.run_until(receiver).await });
    let result = axum::serve(listener, hub.routes())
        .with_graceful_shutdown(async move {
            shutdown.await;
            stop.send_replace(true);
        })
        .await
        .map_err(|_| Error::Unavailable);
    let joined = worker.await.map_err(|_| Error::Unavailable)?;
    let closed = hub.close().await;
    result.and(joined).and(closed)
}
