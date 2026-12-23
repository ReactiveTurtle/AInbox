//! Password owner HTTP boundary. First local registration claims the single account.
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, State, rejection::JsonRejection},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex as AsyncMutex;

use super::{
    ServiceError,
    admin::{LocalAdmin, now},
    owner_accounts::{OwnerAccount, OwnerAccountRepository},
};
use crate::secrets::SecretStore;

const LOGIN_WINDOW: Duration = Duration::from_secs(60);
const LOGIN_LIMIT: u8 = 5;

struct LoginRate {
    started: Instant,
    attempts: u8,
}
impl LoginRate {
    fn admit(&mut self) -> Option<u64> {
        let elapsed = self.started.elapsed();
        if elapsed >= LOGIN_WINDOW {
            self.started = Instant::now();
            self.attempts = 0;
        }
        if self.attempts >= LOGIN_LIMIT {
            return Some(
                (LOGIN_WINDOW
                    .saturating_sub(self.started.elapsed())
                    .as_millis() as u64)
                    .div_ceil(1000)
                    .max(1),
            );
        }
        // Reservations include in-flight attempts, preventing parallel bypass.
        self.attempts += 1;
        None
    }
}

struct OwnerAuth<R, S: SecretStore> {
    repository: R,
    admin: Arc<LocalAdmin<S>>,
    registration: AsyncMutex<()>,
    login_rate: Mutex<LoginRate>,
}

pub fn routes<R: OwnerAccountRepository + 'static, S: SecretStore + 'static>(
    repository: R,
    admin: Arc<LocalAdmin<S>>,
) -> Result<Router, ServiceError> {
    if !admin.is_password_mode() {
        return Err(ServiceError::Forbidden);
    }
    Ok(Router::new()
        .route("/admin/auth/status", get(status::<R, S>))
        .route("/admin/auth/register", post(register::<R, S>))
        .route("/admin/auth/login", post(login::<R, S>))
        .route("/admin/auth/logout", post(logout::<R, S>))
        .layer(DefaultBodyLimit::max(8192))
        .layer(axum::middleware::map_response(super::http::no_store))
        .with_state(Arc::new(OwnerAuth {
            repository,
            admin,
            registration: AsyncMutex::new(()),
            login_rate: Mutex::new(LoginRate {
                started: Instant::now(),
                attempts: 0,
            }),
        })))
}

#[derive(Serialize)]
struct Status {
    registered: bool,
}

async fn status<R: OwnerAccountRepository, S: SecretStore + 'static>(
    State(app): State<Arc<OwnerAuth<R, S>>>,
    headers: HeaderMap,
) -> Result<Json<Status>, ServiceError> {
    app.admin.check_request(&headers, false)?;
    Ok(Json(Status {
        registered: app.repository.owner_account().await?.is_some(),
    }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Credentials {
    login: String,
    password: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Session {
    session_token: String,
    expires_at_millis: i64,
}

fn session<S: SecretStore + 'static>(admin: &LocalAdmin<S>) -> Result<Response, ServiceError> {
    let (session_token, expires_at_millis) = admin.issue_password_session()?;
    Ok(Json(Session {
        session_token,
        expires_at_millis,
    })
    .into_response())
}

fn credentials(
    body: Result<Json<Credentials>, JsonRejection>,
    login: bool,
) -> Result<Credentials, ServiceError> {
    body.map(|Json(value)| value).map_err(|_| {
        if login {
            ServiceError::Unauthorized
        } else {
            ServiceError::Invalid("Invalid credentials request")
        }
    })
}

async fn register<R: OwnerAccountRepository, S: SecretStore + 'static>(
    State(app): State<Arc<OwnerAuth<R, S>>>,
    headers: HeaderMap,
    body: Result<Json<Credentials>, JsonRejection>,
) -> Result<Response, ServiceError> {
    app.admin.check_request(&headers, true)?;
    // Avoid queuing password work after the first winner. The atomic SQLite
    // singleton INSERT remains the final arbiter, including across handles.
    let _registration = app.registration.lock().await;
    if app.repository.owner_account().await?.is_some() {
        return Err(ServiceError::Conflict);
    }
    let credentials = credentials(body, false)?;
    let account = OwnerAccount::create(credentials.login, credentials.password, now()).await?;
    app.repository.insert_owner_account(account).await?;
    session(&app.admin)
}

async fn login<R: OwnerAccountRepository, S: SecretStore + 'static>(
    State(app): State<Arc<OwnerAuth<R, S>>>,
    headers: HeaderMap,
    body: Result<Json<Credentials>, JsonRejection>,
) -> Result<Response, ServiceError> {
    app.admin.check_request(&headers, true)?;
    let retry = app
        .login_rate
        .lock()
        .map_err(|_| ServiceError::Unavailable)?
        .admit();
    if let Some(seconds) = retry {
        return Ok((
            StatusCode::TOO_MANY_REQUESTS,
            [("retry-after", seconds.to_string())],
            Json(serde_json::json!({"error":"Too many login attempts"})),
        )
            .into_response());
    }
    let credentials = credentials(body, true)?;
    let account = app
        .repository
        .owner_account()
        .await?
        .ok_or(ServiceError::Unauthorized)?;
    // Do password work for any username when a valid-length password was supplied.
    let valid_password = account
        .verify_password(credentials.password)
        .await
        .map_err(|error| match error {
            ServiceError::Invalid(_) => ServiceError::Unauthorized,
            other => other,
        })?;
    if !valid_password || account.login() != credentials.login {
        return Err(ServiceError::Unauthorized);
    }
    let response = session(&app.admin)?;
    let mut rate = app
        .login_rate
        .lock()
        .map_err(|_| ServiceError::Unavailable)?;
    rate.attempts = rate.attempts.saturating_sub(1);
    Ok(response)
}

async fn logout<R: OwnerAccountRepository, S: SecretStore + 'static>(
    State(app): State<Arc<OwnerAuth<R, S>>>,
    headers: HeaderMap,
) -> Result<StatusCode, ServiceError> {
    app.admin.revoke_session(&headers)?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owner_http_rate_is_bounded_and_resets_monotonically_without_sleep() {
        let mut rate = LoginRate {
            started: Instant::now(),
            attempts: 0,
        };
        for _ in 0..5 {
            assert!(rate.admit().is_none());
        }
        assert!(rate.admit().is_some());
        rate.started = Instant::now() - LOGIN_WINDOW;
        assert!(rate.admit().is_none());
        assert_eq!(rate.attempts, 1);
    }
}
