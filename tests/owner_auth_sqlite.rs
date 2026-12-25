//! Disposable actual SQLite + HTTP core owner surface; memory OS-store fixture only.
use ainbox::{
    bootstrap,
    secrets::{SecretStore, SecretStoreError},
    service::{InboxService, admin::prepare_grant, http, owner_accounts::OwnerAccountRepository},
    sqlite::SqliteInbox,
};
use reqwest::{Client, RequestBuilder, Response};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

const LOGIN: &str = "Owner";
const PASSWORD: &str = "fixture owner password";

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

struct Fixture {
    origin: String,
    directory: PathBuf,
    db: SqliteInbox,
    secrets: Memory,
    client: Client,
    server: tokio::task::JoinHandle<()>,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.server.abort();
    }
}
impl Fixture {
    async fn new() -> Self {
        let directory = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("artifacts/owner-auth-http-fixtures")
            .join(ainbox::service::generate_token().unwrap());
        std::fs::create_dir_all(&directory).unwrap();
        Self::open(directory, Memory::default()).await
    }
    async fn open(directory: PathBuf, secrets: Memory) -> Self {
        let db = SqliteInbox::open(&directory.join("fixture.sqlite3"))
            .await
            .unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        // Exactly the owner composition used by actual serve-core, not a legacy mock.
        let router = http::core_router(InboxService::new(db.clone()))
            .merge(bootstrap::owner_routes(db.clone(), secrets.clone(), origin.clone()).unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let client = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap();
        Self {
            origin,
            directory,
            db,
            secrets,
            client,
            server,
        }
    }
    fn get(&self, path: &str) -> RequestBuilder {
        self.client.get(format!("{}{path}", self.origin))
    }
    fn post(&self, path: &str) -> RequestBuilder {
        self.client.post(format!("{}{path}", self.origin))
    }
    fn write(&self, path: &str) -> RequestBuilder {
        self.post(path)
            .header("origin", &self.origin)
            .header("x-ainbox-admin", "1")
            .header("sec-fetch-site", "same-origin")
    }
    async fn legacy_grant(&self) -> String {
        let file = self.directory.join(format!(
            "{}.html",
            ainbox::service::generate_token().unwrap()
        ));
        prepare_grant(&self.secrets, &self.origin, &file).unwrap();
        let html = std::fs::read_to_string(&file).unwrap();
        std::fs::remove_file(file).unwrap();
        html.split("name=grant value=\"")
            .nth(1)
            .unwrap()
            .split('"')
            .next()
            .unwrap()
            .to_owned()
    }
    async fn register(&self, login: &str, password: &str) -> Response {
        self.write("/admin/auth/register")
            .json(&json!({"login":login,"password":password}))
            .send()
            .await
            .unwrap()
    }
    async fn login(&self, login: &str, password: &str) -> Response {
        self.write("/admin/auth/login")
            .json(&json!({"login":login,"password":password}))
            .send()
            .await
            .unwrap()
    }
    async fn registered(&self) -> String {
        session(self.register(LOGIN, PASSWORD).await).await
    }
}

fn no_store(response: &Response) {
    assert_eq!(response.headers()["cache-control"], "no-store");
}
async fn session(response: Response) -> String {
    assert_eq!(response.status(), 200);
    no_store(&response);
    assert!(response.headers().get("set-cookie").is_none());
    let value: Value = response.json().await.unwrap();
    assert!(
        value.as_object().unwrap().len() == 2,
        "Session response must not include account credentials"
    );
    let remaining = value["expiresAtMillis"].as_i64().unwrap() - ainbox::service::admin::now();
    assert!(remaining <= 12 * 60 * 60_000 && remaining > 12 * 60 * 60_000 - 10_000);
    value["sessionToken"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn direct_first_registration_retains_request_guards_singleton_and_no_legacy_fallback() {
    let f = Fixture::new().await;
    let response = f.get("/admin/auth/status").send().await.unwrap();
    no_store(&response);
    let status: Value = response.json().await.unwrap();
    assert!(status.as_object().unwrap().len() == 1 && status["registered"] == false);
    for path in ["/admin/session", "/admin/inbox"] {
        let response = f.get(path).send().await.unwrap();
        assert_eq!(response.status(), 401);
        no_store(&response);
    }
    assert_eq!(
        f.post("/admin/auth/bootstrap")
            .header("origin", "null")
            .form(&[("grant", "obsolete-fixture-proof")])
            .send()
            .await
            .unwrap()
            .status(),
        404,
        "Obsolete bootstrap is not exposed"
    );
    let old = f.legacy_grant().await;
    assert_eq!(
        f.post("/admin/unlock")
            .header("origin", "null")
            .form(&[("grant", &old)])
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    assert!(f.db.owner_account().await.unwrap().is_none());
    assert_eq!(
        f.get("/admin/session")
            .bearer_auth(&old)
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    assert_eq!(
        f.get("/admin/session")
            .header("cookie", format!("ainbox_admin={old}"))
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    let body = json!({"login":LOGIN,"password":PASSWORD});
    for (header, value) in [
        ("host", "evil.example"),
        ("origin", "null"),
        ("origin", "https://evil.example"),
        ("sec-fetch-site", "cross-site"),
        ("x-ainbox-admin", "0"),
    ] {
        let mut request = f.write("/admin/auth/register").json(&body).build().unwrap();
        request.headers_mut().insert(
            header.parse::<reqwest::header::HeaderName>().unwrap(),
            value.parse().unwrap(),
        );
        let response = f.client.execute(request).await.unwrap();
        assert_eq!(response.status(), 403);
        no_store(&response);
        assert!(f.db.owner_account().await.unwrap().is_none());
    }
    assert_eq!(
        f.post("/admin/auth/register")
            .json(&body)
            .send()
            .await
            .unwrap()
            .status(),
        403,
        "Direct registration still requires Origin and custom write header"
    );
    assert_eq!(
        f.post("/admin/auth/register")
            .header("origin", &f.origin)
            .json(&body)
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    assert_eq!(
        f.post("/admin/auth/register")
            .header("x-ainbox-admin", "1")
            .json(&body)
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    assert_eq!(f.register("ab", PASSWORD).await.status(), 400);
    assert_eq!(f.register(LOGIN, "short").await.status(), 400);
    let oversized = f
        .write("/admin/auth/register")
        .json(&json!({"login":LOGIN,"password":"x".repeat(9000)}))
        .send()
        .await
        .unwrap();
    assert_eq!(oversized.status(), 400);
    no_store(&oversized);
    assert!(oversized.text().await.unwrap().len() < 256);
    assert!(f.db.owner_account().await.unwrap().is_none());
    // No OS store, file or setup header is used by this request.
    let token = session(f.register(LOGIN, PASSWORD).await).await;
    assert_eq!(
        f.get("/admin/session")
            .bearer_auth(&token)
            .send()
            .await
            .unwrap()
            .status(),
        204
    );
    assert_eq!(
        f.get("/admin/inbox")
            .bearer_auth(&token)
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
    let status: Value = f
        .get("/admin/auth/status")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(status.as_object().unwrap().len() == 1 && status["registered"] == true);
    assert_eq!(
        f.register("Other", "other fixture password").await.status(),
        409
    );
    assert_eq!(
        f.post("/admin/auth/bootstrap")
            .header("origin", "null")
            .form(&[("grant", "obsolete-fixture-proof")])
            .send()
            .await
            .unwrap()
            .status(),
        404
    );
    let saved = f.db.owner_account().await.unwrap().unwrap();
    assert_eq!(saved.login(), LOGIN);
    assert!(saved.verify_password(PASSWORD.into()).await.unwrap());
    assert_eq!(
        f.post("/admin/unlock")
            .header("origin", "null")
            .form(&[("grant", &old)])
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    assert_eq!(
        f.get("/admin/session")
            .header("cookie", format!("ainbox_admin={token}"))
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    f.db.close().await;
}

#[tokio::test]
async fn concurrent_direct_registration_persists_one_account_without_overwrite() {
    let f = Fixture::new().await;
    let (a, b) = tokio::join!(
        f.register(LOGIN, PASSWORD),
        f.register("Other", "other fixture password")
    );
    assert!(matches!(
        (a.status().as_u16(), b.status().as_u16()),
        (200, 409) | (409, 200)
    ));
    let account = f.db.owner_account().await.unwrap().unwrap();
    assert!(matches!(account.login(), LOGIN | "Other"));
    assert_eq!(
        f.register("Third", "third fixture password").await.status(),
        409
    );
    let after = f.db.owner_account().await.unwrap().unwrap();
    assert_eq!(after.login(), account.login());
    let password = if account.login() == LOGIN {
        PASSWORD
    } else {
        "other fixture password"
    };
    assert!(after.verify_password(password.into()).await.unwrap());
    f.db.close().await;
}

#[tokio::test]
async fn password_login_is_uniform_logout_is_current_only_and_restart_keeps_password_not_sessions()
{
    let f = Fixture::new().await;
    let first = f.registered().await;
    let known = f.login(LOGIN, "wrong fixture password").await;
    let unknown = f.login("Unknown", "wrong fixture password").await;
    assert_eq!(known.status(), 401);
    assert_eq!(unknown.status(), 401);
    no_store(&known);
    no_store(&unknown);
    assert_eq!(known.text().await.unwrap(), unknown.text().await.unwrap());
    assert_eq!(f.login("owner", PASSWORD).await.status(), 401);
    assert_eq!(f.login(LOGIN, "short").await.status(), 401);
    let second = session(f.login(LOGIN, PASSWORD).await).await;
    let response = f
        .write("/admin/auth/logout")
        .bearer_auth(&first)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 204);
    no_store(&response);
    assert_eq!(
        f.get("/admin/session")
            .bearer_auth(&first)
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    assert_eq!(
        f.get("/admin/session")
            .bearer_auth(&second)
            .send()
            .await
            .unwrap()
            .status(),
        204
    );
    let third = session(f.login(LOGIN, PASSWORD).await).await;
    assert_eq!(
        f.write("/admin/lock")
            .bearer_auth(&third)
            .send()
            .await
            .unwrap()
            .status(),
        204
    );
    assert_eq!(
        f.get("/admin/session")
            .bearer_auth(&third)
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    assert_eq!(
        f.get("/admin/session")
            .bearer_auth(&second)
            .send()
            .await
            .unwrap()
            .status(),
        204
    );
    let directory = f.directory.clone();
    let secrets = f.secrets.clone();
    f.server.abort();
    f.db.close().await;
    drop(f);
    let restarted = Fixture::open(directory, secrets).await;
    assert_eq!(
        restarted
            .get("/admin/session")
            .bearer_auth(&second)
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    let token = session(restarted.login(LOGIN, PASSWORD).await).await;
    assert_eq!(
        restarted
            .get("/admin/inbox")
            .bearer_auth(&token)
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
    restarted.db.close().await;
}

#[tokio::test]
async fn exact_request_boundaries_and_external_role_keys_never_authorize_owner_routes() {
    let f = Fixture::new().await;
    let token = f.registered().await;
    let body = json!({"login":LOGIN,"password":PASSWORD});
    for (header, value) in [
        ("host", "evil.example"),
        ("origin", "http://127.0.0.1:1"),
        ("sec-fetch-site", "same-site"),
        ("x-ainbox-admin", "0"),
    ] {
        let response = f
            .write("/admin/auth/login")
            .header(header, value)
            .json(&body)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 403);
        no_store(&response);
        assert_eq!(
            f.write("/admin/auth/logout")
                .header(header, value)
                .bearer_auth(&token)
                .send()
                .await
                .unwrap()
                .status(),
            403
        );
    }
    assert_eq!(
        f.post("/admin/auth/login")
            .header("origin", &f.origin)
            .json(&body)
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    assert_eq!(
        f.post("/admin/auth/login")
            .header("x-ainbox-admin", "1")
            .json(&body)
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    for (header, value) in [
        ("host", "evil.example"),
        ("origin", "null"),
        ("sec-fetch-site", "cross-site"),
    ] {
        assert_eq!(
            f.get("/admin/auth/status")
                .header(header, value)
                .send()
                .await
                .unwrap()
                .status(),
            403
        );
        assert_eq!(
            f.get("/admin/session")
                .bearer_auth(&token)
                .header(header, value)
                .send()
                .await
                .unwrap()
                .status(),
            403
        );
    }
    for (path, body) in [
        (
            "/v1/consumers",
            json!({"name":"Owner auth Consumer fixture"}),
        ),
        (
            "/v1/producers",
            json!({"name":"Owner auth Producer fixture","apiBaseUrl":"http://127.0.0.1:1/provider/"}),
        ),
    ] {
        let response = f.post(path).json(&body).send().await.unwrap();
        assert!(response.status().is_success());
        let value: Value = response.json().await.unwrap();
        let external = value["token"].as_str().unwrap();
        assert_eq!(
            f.get("/admin/session")
                .bearer_auth(external)
                .send()
                .await
                .unwrap()
                .status(),
            401
        );
        assert_eq!(
            f.get("/admin/inbox")
                .bearer_auth(external)
                .send()
                .await
                .unwrap()
                .status(),
            401
        );
    }
    // The sensitive router applies <=8KiB body limits and never reflects input.
    let response = f
        .write("/admin/auth/login")
        .json(&json!({"login":LOGIN,"password":"x".repeat(9000)}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 401);
    no_store(&response);
    assert!(response.text().await.unwrap().len() < 256);
    f.db.close().await;
}

#[tokio::test]
async fn login_rate_limit_counts_parallel_admissions_and_emits_uncached_retry_after() {
    let f = Fixture::new().await;
    let _token = f.registered().await;
    let responses = tokio::join!(
        f.login(LOGIN, "wrong fixture password"),
        f.login(LOGIN, "wrong fixture password"),
        f.login(LOGIN, "wrong fixture password"),
        f.login(LOGIN, "wrong fixture password"),
        f.login(LOGIN, "wrong fixture password"),
    );
    for response in [
        responses.0,
        responses.1,
        responses.2,
        responses.3,
        responses.4,
    ] {
        assert_eq!(response.status(), 401);
    }
    let response = f.login(LOGIN, PASSWORD).await;
    assert_eq!(response.status(), 429);
    no_store(&response);
    let seconds: u64 = response.headers()["retry-after"]
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    assert!((1..=60).contains(&seconds));
    f.db.close().await;
}
