//! External adapter management boundary; status never opens a writer or calls Telegram.
mod management;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, State},
    http::{HeaderMap, StatusCode, Uri},
    response::Response,
    routing::get,
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use tokio::sync::Semaphore;

use crate::{
    Error, now_millis,
    secrets::WindowsSecrets,
    setup::{Setup, SetupStatus},
};

const CONTROL_PREFIX: &str = "ainbox_control_";

/// No Debug/Serialize: the raw control credential is never retained or returned.
pub struct Control {
    state: Arc<ControlState>,
}
struct ControlState {
    directory: PathBuf,
    host: String,
    instance_id: String,
    credential_hash: Vec<u8>,
    reads: Arc<Semaphore>,
    manager: Option<crate::manager::Manager>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ControlStatus {
    protocol_version: u8,
    instance_id: String,
    setup: SetupStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    worker: Option<crate::manager::WorkerStatus>,
}

pub(crate) fn valid_key(key: &str) -> bool {
    key.strip_prefix(CONTROL_PREFIX)
        .is_some_and(|suffix| suffix.len() == 64 && suffix.bytes().all(|b| b.is_ascii_hexdigit()))
}
pub(crate) fn canonical_origin(origin: &str) -> Result<String, Error> {
    let parsed = crate::http::loopback(origin)?;
    let port = parsed.port().ok_or(Error::Configuration)?;
    let canonical = format!("http://127.0.0.1:{port}");
    if origin != canonical && origin != format!("{canonical}/") {
        return Err(Error::Configuration);
    }
    Ok(canonical)
}
fn check_directory(directory: &Path) -> Result<(), Error> {
    if !directory.is_absolute() || !directory.is_dir() {
        return Err(Error::Configuration);
    }
    for path in directory.join("telegram-setup.sqlite3").ancestors() {
        if let Ok(metadata) = std::fs::symlink_metadata(path) {
            if metadata.file_type().is_symlink() {
                return Err(Error::Configuration);
            }
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                if metadata.file_attributes() & 0x400 != 0 {
                    return Err(Error::Configuration);
                }
            }
        }
    }
    Ok(())
}

impl Control {
    /// Existing initialized profile only. Binding/listening and provisioning stay explicit.
    /// Caller supplies a separate random control key, never a Consumer or owner bearer.
    pub fn new(directory: PathBuf, origin: &str, control_key: &str) -> Result<Self, Error> {
        check_directory(&directory)?;
        if !valid_key(control_key) {
            return Err(Error::Configuration);
        }
        let canonical = canonical_origin(origin)?;
        let (instance_id, _) =
            Setup::<WindowsSecrets>::read_control_status(&directory, now_millis()?)?;
        Ok(Self {
            state: Arc::new(ControlState {
                directory,
                host: canonical[7..].to_owned(),
                instance_id,
                credential_hash: Sha256::digest(control_key.as_bytes()).to_vec(),
                reads: Arc::new(Semaphore::new(2)),
                manager: None,
            }),
        })
    }

    pub fn instance_id(&self) -> &str {
        &self.state.instance_id
    }

    /// Binding is explicit and must refer to the same already-owned setup profile.
    pub fn with_manager(mut self, manager: crate::manager::Manager) -> Result<Self, Error> {
        if manager.instance_id() != self.state.instance_id
            || manager.state_directory() != self.state.directory
        {
            return Err(Error::Configuration);
        }
        Arc::get_mut(&mut self.state)
            .ok_or(Error::Configuration)?
            .manager = Some(manager);
        Ok(self)
    }

    pub fn routes(self) -> Router {
        Router::new()
            .route("/control/v1/status", get(status))
            .merge(management::routes(self.state.clone()))
            .layer(DefaultBodyLimit::max(8192))
            .layer(axum::middleware::map_response(no_store))
            .with_state(self.state)
    }
}

impl ControlState {
    fn authorize(&self, headers: &HeaderMap, uri: &Uri) -> Result<(), StatusCode> {
        if uri.query().is_some()
            || ["host", "authorization", "x-ainbox-control-instance"]
                .iter()
                .any(|name| headers.get_all(*name).iter().count() > 1)
            || ["origin", "cookie"]
                .iter()
                .any(|name| headers.contains_key(*name))
            || headers
                .keys()
                .any(|name| name.as_str().starts_with("sec-fetch-"))
            || headers.get("host").and_then(|v| v.to_str().ok()) != Some(self.host.as_str())
        {
            return Err(StatusCode::FORBIDDEN);
        }
        let key = headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .filter(|key| valid_key(key))
            .ok_or(StatusCode::UNAUTHORIZED)?;
        if Sha256::digest(key.as_bytes()).as_slice() != self.credential_hash.as_slice() {
            return Err(StatusCode::UNAUTHORIZED);
        }
        if headers
            .get("x-ainbox-control-instance")
            .and_then(|v| v.to_str().ok())
            != Some(self.instance_id.as_str())
        {
            return Err(StatusCode::CONFLICT);
        }
        Ok(())
    }
}

async fn status(
    State(state): State<Arc<ControlState>>,
    headers: HeaderMap,
    uri: Uri,
) -> Result<Json<ControlStatus>, StatusCode> {
    state.authorize(&headers, &uri)?;
    let permit = state
        .reads
        .clone()
        .try_acquire_owned()
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let directory = state.directory.clone();
    let expected_instance = state.instance_id.clone();
    let setup = tokio::task::spawn_blocking(move || {
        // The bound survives caller cancellation; a GET never takes a writer lock.
        let _permit = permit;
        check_directory(&directory)?;
        let (instance, setup) =
            Setup::<WindowsSecrets>::read_control_status(&directory, now_millis()?)?;
        if instance != expected_instance {
            return Err(Error::ForeignState);
        }
        Ok(setup)
    })
    .await
    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    Ok(Json(ControlStatus {
        protocol_version: 1,
        instance_id: state.instance_id.clone(),
        setup,
        worker: state
            .manager
            .as_ref()
            .map(|manager| manager.worker_status()),
    }))
}

async fn no_store(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert("cache-control", "no-store".parse().unwrap());
    response
        .headers_mut()
        .insert("x-content-type-options", "nosniff".parse().unwrap());
    response
}
