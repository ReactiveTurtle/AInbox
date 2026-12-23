//! Actual external control HTTP + own file SQLite; no bot/core traffic or OS credentials.
use ainbox_telegram::{Error, control::Control, secrets::SecretStore, setup::Setup};
use reqwest::{Client, RequestBuilder};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

#[derive(Clone, Default)]
struct NoSecrets(Arc<AtomicUsize>);
impl SecretStore for NoSecrets {
    fn get(&self, _: &str) -> Result<Option<String>, Error> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Err(Error::Unavailable)
    }
    fn set(&self, _: &str, _: &str) -> Result<(), Error> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Err(Error::Unavailable)
    }
}
struct Fixture {
    directory: PathBuf,
    setup: Option<Setup<NoSecrets>>,
    secrets: NoSecrets,
    origin: String,
    instance: String,
    key: String,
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
        let directory = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("artifacts/telegram-control-fixtures")
            .join(ainbox::service::generate_token().unwrap());
        std::fs::create_dir_all(&directory).unwrap();
        let secrets = NoSecrets::default();
        let setup = Setup::open(&directory, Some("http://127.0.0.1:1/"), secrets.clone())
            .await
            .unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let key = format!("ainbox_control_{}", "a".repeat(64));
        let control = Control::new(directory.clone(), &origin, &key).unwrap();
        let instance = control.instance_id().to_owned();
        let server =
            tokio::spawn(async move { axum::serve(listener, control.routes()).await.unwrap() });
        Self {
            directory,
            setup: Some(setup),
            secrets,
            origin,
            instance,
            key,
            client: Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .unwrap(),
            server,
        }
    }
    fn get(&self) -> RequestBuilder {
        self.client
            .get(format!("{}/control/v1/status", self.origin))
            .bearer_auth(&self.key)
            .header("x-ainbox-control-instance", &self.instance)
    }
    fn hash(&self) -> Vec<u8> {
        Sha256::digest(std::fs::read(self.directory.join("telegram-setup.sqlite3")).unwrap())
            .to_vec()
    }
    async fn close(mut self) {
        self.server.abort();
        self.setup.take().unwrap().close().await.unwrap();
    }
}

#[tokio::test]
async fn status_is_read_only_without_secrets_or_worker_while_setup_owner_is_active() {
    let f = Fixture::new().await;
    let before = f.hash();
    for _ in 0..3 {
        let response = f.get().send().await.unwrap();
        assert_eq!(response.status(), 200);
        assert_eq!(response.headers()["cache-control"], "no-store");
        assert!(response.headers().get("set-cookie").is_none());
        assert!(
            response
                .headers()
                .get("access-control-allow-origin")
                .is_none()
        );
        let body = response.text().await.unwrap();
        assert!(!body.contains(&f.key) && !body.contains("token") && !body.contains("sqlite3"));
        let value: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(value["protocolVersion"], 1);
        assert_eq!(value["instanceId"], f.instance);
        assert_eq!(value["setup"]["registration"], "notRegistered");
        for field in ["consumerId", "bot", "recipient", "candidate", "delivery"] {
            assert!(value["setup"][field].is_null());
        }
        assert_eq!(value.as_object().unwrap().len(), 3);
    }
    assert_eq!(f.hash(), before);
    assert_eq!(f.secrets.0.load(Ordering::SeqCst), 0);
    assert!(!f.directory.join("telegram-consumer.sqlite3").exists());
    assert!(matches!(
        Setup::open(&f.directory, None, f.secrets.clone()).await,
        Err(Error::AlreadyRunning)
    ));
    f.close().await;
}

#[tokio::test]
async fn control_requires_separate_key_and_exact_instance_host_and_server_origin() {
    let f = Fixture::new().await;
    let url = format!("{}/control/v1/status", f.origin);
    let anonymous = f.client.get(&url).send().await.unwrap();
    assert_eq!(anonymous.status(), 401);
    assert_eq!(anonymous.headers()["cache-control"], "no-store");
    for key in [
        ainbox::service::generate_token().unwrap(),
        format!("ainbox_control_{}", "b".repeat(64)),
    ] {
        assert_eq!(
            f.client
                .get(&url)
                .bearer_auth(key)
                .header("x-ainbox-control-instance", &f.instance)
                .send()
                .await
                .unwrap()
                .status(),
            401
        );
    }
    assert_eq!(
        f.client
            .get(&url)
            .bearer_auth(&f.key)
            .header("x-ainbox-control-instance", "wrong-instance")
            .send()
            .await
            .unwrap()
            .status(),
        409
    );
    assert_eq!(
        f.get()
            .header("x-ainbox-control-instance", &f.instance)
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    for (name, value) in [
        ("host", "evil.example"),
        ("origin", "null"),
        ("origin", "http://127.0.0.1:1"),
        ("cookie", "ainbox_admin=fixture"),
        ("sec-fetch-site", "same-origin"),
        ("sec-fetch-mode", "cors"),
        ("sec-fetch-dest", "empty"),
        ("sec-fetch-user", "?1"),
    ] {
        assert_eq!(
            f.get().header(name, value).send().await.unwrap().status(),
            403
        );
    }
    assert_eq!(
        f.get()
            .header("authorization", format!("Bearer {}", f.key))
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    let query = f
        .client
        .get(format!("{url}?callback=http://127.0.0.1:1"))
        .bearer_auth(&f.key)
        .header("x-ainbox-control-instance", &f.instance)
        .send()
        .await
        .unwrap();
    assert_eq!(query.status(), 403);
    assert_eq!(f.client.post(&url).send().await.unwrap().status(), 405);
    let options = f
        .client
        .request(reqwest::Method::OPTIONS, &url)
        .header("origin", "https://example.invalid")
        .send()
        .await
        .unwrap();
    assert_eq!(options.status(), 405);
    assert!(
        options
            .headers()
            .get("access-control-allow-origin")
            .is_none()
    );
    f.close().await;
}

#[tokio::test]
async fn changed_profile_is_unavailable_without_resetting_foreign_data() {
    let mut f = Fixture::new().await;
    f.setup.take().unwrap().close().await.unwrap();
    let path = f.directory.join("telegram-setup.sqlite3");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute(
        "UPDATE setup SET body=json_set(body,'$.profile',?1) WHERE id=1",
        ["b".repeat(64)],
    )
    .unwrap();
    drop(db);
    let before = f.hash();
    let response = f.get().send().await.unwrap();
    assert_eq!(response.status(), 503);
    assert_eq!(response.headers()["cache-control"], "no-store");
    assert_eq!(f.hash(), before);
    assert_eq!(f.secrets.0.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn constructor_rejects_nonliteral_endpoints_role_keys_and_uninitialized_directory() {
    let f = Fixture::new().await;
    for origin in [
        "http://localhost:5223/",
        "http://127.1:5223/",
        "https://127.0.0.1:5223/",
        "http://127.0.0.1:5223/other",
    ] {
        assert!(matches!(
            Control::new(f.directory.clone(), origin, &f.key),
            Err(Error::Configuration)
        ));
    }
    assert!(matches!(
        Control::new(
            f.directory.clone(),
            &f.origin,
            &ainbox::service::generate_token().unwrap()
        ),
        Err(Error::Configuration)
    ));
    let empty = f.directory.join("uninitialized");
    std::fs::create_dir(&empty).unwrap();
    assert!(matches!(
        Control::new(empty.clone(), &f.origin, &f.key),
        Err(Error::SetupIncomplete)
    ));
    assert!(std::fs::read_dir(empty).unwrap().next().is_none());
    f.close().await;
}
