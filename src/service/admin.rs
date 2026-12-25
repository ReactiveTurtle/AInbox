//! Password-mode owner sessions and separate legacy local OS-user grants.
use crate::{
    secrets::SecretStore,
    service::{ServiceError, generate_token, token_hash},
};
use axum::{
    Router,
    extract::{Form, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Redirect, Response},
    routing::post,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    path::Path,
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};

pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

pub fn validate_origin(origin: &str) -> Result<(), ServiceError> {
    let url = reqwest::Url::parse(origin)
        .map_err(|_| ServiceError::Invalid("Select an http://127.0.0.1:port origin"))?;
    if url.scheme() != "http"
        || url.host_str() != Some("127.0.0.1")
        || url.port().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
        || origin.ends_with('/')
    {
        return Err(ServiceError::Invalid(
            "Select an http://127.0.0.1:port origin without trailing slash",
        ));
    }
    Ok(())
}

#[derive(Serialize, Deserialize)]
struct Grant {
    hash: Vec<u8>,
    expires: i64,
}

/// The caller must create the parent with an owner-only ACL before calling.
pub fn prepare_grant(
    secrets: &impl SecretStore,
    origin: &str,
    file: &Path,
) -> Result<(), ServiceError> {
    validate_origin(origin)?;
    let token = generate_token()?;
    let grant = Grant {
        hash: token_hash(&token),
        expires: now() + 60_000,
    };
    let html = format!(
        "<!doctype html><meta charset=utf-8><title>AInbox</title><p>Открываем настройки и личные обращения AInbox на 30 минут…</p><form method=post action=\"{origin}/admin/unlock\"><input type=hidden name=grant value=\"{token}\"><button>Открыть личный интерфейс</button></form><script>document.forms[0].submit()</script>"
    );
    // create_new prevents overwriting another user's file or following an existing link.
    use std::io::Write;
    let mut output = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(file)
        .map_err(|_| ServiceError::Unavailable)?;
    output
        .write_all(html.as_bytes())
        .map_err(|_| ServiceError::Unavailable)?;
    Ok(secrets.set(
        &format!("admin-grant:{origin}"),
        &serde_json::to_string(&grant).map_err(|_| ServiceError::Unavailable)?,
    )?)
}

/// Let the local helper remove its private form as soon as the browser consumes it.
pub async fn wait_for_grant(secrets: &impl SecretStore, origin: &str) -> Result<(), ServiceError> {
    validate_origin(origin)?;
    let name = format!("admin-grant:{origin}");
    for _ in 0..120 {
        let Some(raw) = secrets.get(&name)? else {
            return Ok(());
        };
        let grant: Grant = serde_json::from_str(&raw).map_err(|_| ServiceError::Unavailable)?;
        if grant.expires <= now() {
            return Err(ServiceError::Unauthorized);
        }
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
    Err(ServiceError::Unauthorized)
}

pub struct LocalAdmin<S: SecretStore> {
    secrets: S,
    origin: String,
    sessions: Mutex<HashMap<Vec<u8>, i64>>,
    landing: &'static str,
    password_mode: bool,
}

impl<S: SecretStore + 'static> LocalAdmin<S> {
    pub fn new(secrets: S, origin: String) -> Result<Self, ServiceError> {
        validate_origin(&origin)?;
        Ok(Self {
            secrets,
            origin,
            sessions: Mutex::new(HashMap::new()),
            landing: "/#telegram",
            password_mode: false,
        })
    }
    /// Explicit core mode: opaque bearer sessions only, never legacy grants/cookies.
    pub fn new_password(secrets: S, origin: String) -> Result<Self, ServiceError> {
        let mut admin = Self::new(secrets, origin)?;
        admin.password_mode = true;
        admin.landing = "/#inbox";
        Ok(admin)
    }
    pub(crate) fn is_password_mode(&self) -> bool {
        self.password_mode
    }
    /// Only known local UI entrypoints; never a callback/redirect supplied by an HTTP client.
    pub fn with_landing(mut self, landing: &'static str) -> Result<Self, ServiceError> {
        if !matches!(landing, "/#telegram" | "/#inbox" | "/?view=consumers") {
            return Err(ServiceError::Invalid("Unknown local admin landing page"));
        }
        self.landing = landing;
        Ok(self)
    }
    pub fn routes(self: Arc<Self>) -> Router {
        Router::new()
            .route("/admin/unlock", post(unlock::<S>))
            .route("/admin/lock", post(lock::<S>))
            .layer(axum::extract::DefaultBodyLimit::max(4096))
            .layer(axum::middleware::map_response(super::http::no_store))
            .with_state(self)
    }
    fn valid_host(&self, headers: &HeaderMap) -> bool {
        headers.get("host").and_then(|v| v.to_str().ok()) == Some(&self.origin[7..])
    }
    pub fn authorize(&self, headers: &HeaderMap, write: bool) -> Result<(), ServiceError> {
        self.check_request(headers, write)?;
        let token = self
            .session_token(headers)
            .ok_or(ServiceError::Unauthorized)?;
        let mut sessions = self
            .sessions
            .lock()
            .map_err(|_| ServiceError::Unavailable)?;
        sessions.retain(|_, expiry| *expiry > now());
        if !sessions.contains_key(&token_hash(token)) {
            return Err(ServiceError::Unauthorized);
        }
        Ok(())
    }

    pub(crate) fn check_request(
        &self,
        headers: &HeaderMap,
        write: bool,
    ) -> Result<(), ServiceError> {
        if ["host", "origin", "sec-fetch-site", "x-ainbox-admin"]
            .iter()
            .any(|name| headers.get_all(*name).iter().count() > 1)
        {
            return Err(ServiceError::Forbidden);
        }
        if !self.valid_host(headers) {
            return Err(ServiceError::Forbidden);
        }
        if headers
            .get("sec-fetch-site")
            .is_some_and(|v| v != "same-origin" && v != "none")
            || headers
                .get("origin")
                .is_some_and(|v| v.as_bytes() != self.origin.as_bytes())
        {
            return Err(ServiceError::Forbidden);
        }
        if write
            && (headers.get("origin").and_then(|v| v.to_str().ok()) != Some(self.origin.as_str())
                || headers.get("x-ainbox-admin").and_then(|v| v.to_str().ok()) != Some("1"))
        {
            return Err(ServiceError::Forbidden);
        }
        Ok(())
    }

    fn session_token<'a>(&self, headers: &'a HeaderMap) -> Option<&'a str> {
        if self.password_mode {
            return headers
                .get("authorization")?
                .to_str()
                .ok()?
                .strip_prefix("Bearer ")
                .filter(|token| token.len() == 71);
        }
        headers
            .get("cookie")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| {
                v.split(';')
                    .find_map(|c| c.trim().strip_prefix("ainbox_admin="))
            })
    }

    pub(crate) fn issue_password_session(&self) -> Result<(String, i64), ServiceError> {
        if !self.password_mode {
            return Err(ServiceError::Forbidden);
        }
        let token = generate_token()?;
        let expires = now() + 12 * 60 * 60_000;
        let mut sessions = self
            .sessions
            .lock()
            .map_err(|_| ServiceError::Unavailable)?;
        sessions.retain(|_, expiry| *expiry > now());
        if sessions.len() >= 32 {
            return Err(ServiceError::Unavailable);
        }
        sessions.insert(token_hash(&token), expires);
        Ok((token, expires))
    }

    pub(crate) fn revoke_session(&self, headers: &HeaderMap) -> Result<(), ServiceError> {
        self.authorize(headers, true)?;
        let token = self
            .session_token(headers)
            .ok_or(ServiceError::Unauthorized)?;
        self.sessions
            .lock()
            .map_err(|_| ServiceError::Unavailable)?
            .remove(&token_hash(token));
        Ok(())
    }
}

#[derive(Deserialize)]
struct UnlockForm {
    grant: String,
}
async fn unlock<S: SecretStore + 'static>(
    State(admin): State<Arc<LocalAdmin<S>>>,
    headers: HeaderMap,
    Form(form): Form<UnlockForm>,
) -> Result<Response, ServiceError> {
    if admin.password_mode {
        return Err(ServiceError::Forbidden);
    }
    // A file:// form has Origin:null. Only this one-time endpoint accepts it.
    if !admin.valid_host(&headers)
        || headers.get("origin").and_then(|v| v.to_str().ok()) != Some("null")
    {
        return Err(ServiceError::Forbidden);
    }
    let mut sessions = admin
        .sessions
        .lock()
        .map_err(|_| ServiceError::Unavailable)?;
    let name = format!("admin-grant:{}", admin.origin);
    let raw = admin
        .secrets
        .get(&name)?
        .ok_or(ServiceError::Unauthorized)?;
    let grant: Grant = serde_json::from_str(&raw).map_err(|_| ServiceError::Unauthorized)?;
    if grant.expires <= now() || form.grant.len() != 71 || grant.hash != token_hash(&form.grant) {
        return Err(ServiceError::Unauthorized);
    }
    admin.secrets.delete(&name)?;
    let cookie = generate_token()?;
    sessions.retain(|_, expiry| *expiry > now());
    if sessions.len() >= 16 {
        sessions.clear();
    }
    sessions.insert(token_hash(&cookie), now() + 30 * 60_000);
    Ok((
        [
            (
                "set-cookie",
                format!(
                    "ainbox_admin={cookie}; HttpOnly; SameSite=Strict; Path=/admin; Max-Age=1800"
                ),
            ),
            ("cache-control", "no-store".to_owned()),
            ("referrer-policy", "no-referrer".to_owned()),
        ],
        Redirect::to(admin.landing),
    )
        .into_response())
}
async fn lock<S: SecretStore + 'static>(
    State(admin): State<Arc<LocalAdmin<S>>>,
    headers: HeaderMap,
) -> Result<Response, ServiceError> {
    if admin.password_mode {
        admin.revoke_session(&headers)?;
        return Ok(StatusCode::NO_CONTENT.into_response());
    }
    admin.authorize(&headers, true)?;
    if let Some(token) = headers
        .get("cookie")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| {
            v.split(';')
                .find_map(|c| c.trim().strip_prefix("ainbox_admin="))
        })
    {
        admin
            .sessions
            .lock()
            .map_err(|_| ServiceError::Unavailable)?
            .remove(&token_hash(token));
    }
    Ok((
        StatusCode::NO_CONTENT,
        [
            (
                "set-cookie",
                "ainbox_admin=; HttpOnly; SameSite=Strict; Path=/admin; Max-Age=0",
            ),
            ("cache-control", "no-store"),
        ],
    )
        .into_response())
}

#[cfg(test)]
mod tests {
    use {super::*, crate::secrets::SecretStoreError};
    #[derive(Clone, Default)]
    struct Memory(Arc<Mutex<HashMap<String, String>>>);
    impl SecretStore for Memory {
        fn get(&self, name: &str) -> Result<Option<String>, SecretStoreError> {
            Ok(self.0.lock().unwrap().get(name).cloned())
        }
        fn set(&self, name: &str, value: &str) -> Result<(), SecretStoreError> {
            self.0.lock().unwrap().insert(name.into(), value.into());
            Ok(())
        }
        fn delete(&self, name: &str) -> Result<(), SecretStoreError> {
            self.0.lock().unwrap().remove(name);
            Ok(())
        }
    }
    #[test]
    fn password_mode_sessions_expire_are_bounded_and_never_clear_other_sessions() {
        let admin =
            LocalAdmin::new_password(Memory::default(), "http://127.0.0.1:12345".into()).unwrap();
        let mut headers = HeaderMap::new();
        headers.insert("host", "127.0.0.1:12345".parse().unwrap());
        let (token, expires) = admin.issue_password_session().unwrap();
        assert!((expires - now() - 12 * 60 * 60_000).abs() < 1000);
        headers.insert("cookie", format!("ainbox_admin={token}").parse().unwrap());
        assert_eq!(
            admin.authorize(&headers, false),
            Err(ServiceError::Unauthorized)
        );
        headers.insert("authorization", format!("Bearer {token}").parse().unwrap());
        assert!(admin.authorize(&headers, false).is_ok());
        for _ in 1..32 {
            assert!(admin.issue_password_session().is_ok());
        }
        assert!(admin.issue_password_session().is_err());
        assert!(
            admin.authorize(&headers, false).is_ok(),
            "Capacity must not revoke existing sessions"
        );
        admin
            .sessions
            .lock()
            .unwrap()
            .values_mut()
            .for_each(|expiry| *expiry = now() - 1);
        assert_eq!(
            admin.authorize(&headers, false),
            Err(ServiceError::Unauthorized)
        );
        assert!(admin.sessions.lock().unwrap().is_empty());
        assert!(admin.issue_password_session().is_ok());
    }
    #[tokio::test]
    async fn only_one_time_local_file_grant_unlocks_and_cookie_does_not_bypass_csrf() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let secrets = Memory::default();
        let admin = Arc::new(LocalAdmin::new(secrets.clone(), origin.clone()).unwrap());
        let task = tokio::spawn({
            let app = admin.clone().routes();
            async move { axum::serve(listener, app).await.unwrap() }
        });
        let token = generate_token().unwrap();
        let name = format!("admin-grant:{origin}");
        secrets
            .set(
                &name,
                &serde_json::to_string(&Grant {
                    hash: token_hash(&token),
                    expires: now() + 60_000,
                })
                .unwrap(),
            )
            .unwrap();
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap();
        let endpoint = format!("{origin}/admin/unlock");
        let body = format!("grant={token}");
        for (header, value) in [
            ("origin", "https://evil.example"),
            ("origin", origin.as_str()),
        ] {
            let response = client
                .post(&endpoint)
                .header(header, value)
                .header("content-type", "application/x-www-form-urlencoded")
                .body(body.clone())
                .send()
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::FORBIDDEN);
        }
        let response = client
            .post(&endpoint)
            .header("origin", "null")
            .header("content-type", "application/x-www-form-urlencoded")
            .body(body.clone())
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::SEE_OTHER);
        assert_eq!(response.headers()["location"], "/#telegram");
        let cookie = response.headers()["set-cookie"].to_str().unwrap();
        assert!(cookie.contains("HttpOnly; SameSite=Strict; Path=/admin"));
        let cookie = cookie.split(';').next().unwrap();
        let replay = client
            .post(&endpoint)
            .header("origin", "null")
            .header("content-type", "application/x-www-form-urlencoded")
            .body(body)
            .send()
            .await
            .unwrap();
        assert_eq!(replay.status(), StatusCode::UNAUTHORIZED);
        let mut headers = HeaderMap::new();
        headers.insert("host", origin[7..].parse().unwrap());
        headers.insert("cookie", cookie.parse().unwrap());
        assert!(admin.authorize(&headers, false).is_ok());
        assert_eq!(
            admin.authorize(&headers, true),
            Err(ServiceError::Forbidden)
        );
        headers.insert("origin", origin.parse().unwrap());
        headers.insert("x-ainbox-admin", "1".parse().unwrap());
        assert!(admin.authorize(&headers, true).is_ok());
        headers.insert("sec-fetch-site", "same-site".parse().unwrap());
        assert_eq!(
            admin.authorize(&headers, true),
            Err(ServiceError::Forbidden)
        );
        headers.remove("sec-fetch-site");
        headers.insert("host", "evil.example".parse().unwrap());
        assert_eq!(
            admin.authorize(&headers, false),
            Err(ServiceError::Forbidden)
        );
        headers.insert("host", origin[7..].parse().unwrap());
        admin
            .sessions
            .lock()
            .unwrap()
            .values_mut()
            .for_each(|v| *v = now() - 1);
        assert_eq!(
            admin.authorize(&headers, false),
            Err(ServiceError::Unauthorized)
        );
        let expired = generate_token().unwrap();
        secrets
            .set(
                &name,
                &serde_json::to_string(&Grant {
                    hash: token_hash(&expired),
                    expires: now() - 1,
                })
                .unwrap(),
            )
            .unwrap();
        assert_eq!(
            client
                .post(&endpoint)
                .header("origin", "null")
                .header("content-type", "application/x-www-form-urlencoded")
                .body(format!("grant={expired}"))
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::UNAUTHORIZED
        );
        task.abort();
    }
}
