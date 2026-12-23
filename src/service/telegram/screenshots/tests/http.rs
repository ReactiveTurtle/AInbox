//! Opt-in HTTP + ainbox_test. Fake native API only; no sender/model/OS secrets.
use super::*;
use axum::{
    body::{Body, Bytes},
    extract::Request,
    middleware::{self, Next},
    response::{IntoResponse, Response},
};
use futures_util::FutureExt;
use serde_json::{Value, json};
use sqlx::{ConnectOptions, PgPool, postgres::PgConnectOptions};
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};
use tokio::{sync::Notify, task::JoinHandle};

#[derive(Clone, Copy)]
enum Mode {
    Active,
    Finished,
    Failed,
    Interrupted,
    Missing,
    Managed,
    ManagedParent,
    Unstable,
    Malformed,
}

struct NativeData {
    modes: HashMap<String, Mode>,
    reads: Vec<String>,
    snapshot_reads: HashMap<String, usize>,
    failure: Option<StatusCode>,
}
struct NativeState {
    data: Mutex<NativeData>,
    hold_next: AtomicBool,
    entered: Notify,
    release: Notify,
}
struct NativeServer {
    origin: String,
    state: Arc<NativeState>,
    task: JoinHandle<()>,
}

impl Drop for NativeServer {
    fn drop(&mut self) {
        self.state.release.notify_waiters();
        self.task.abort();
    }
}

impl NativeServer {
    async fn start() -> Self {
        let state = Arc::new(NativeState {
            data: Mutex::new(NativeData {
                modes: HashMap::from([
                    ("ses_a".into(), Mode::Active),
                    ("ses_b".into(), Mode::Active),
                ]),
                reads: Vec::new(),
                snapshot_reads: HashMap::new(),
                failure: None,
            }),
            hold_next: AtomicBool::new(false),
            entered: Notify::new(),
            release: Notify::new(),
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let router = Router::new()
            .fallback(native_response)
            .with_state(state.clone());
        let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        Self {
            origin,
            state,
            task,
        }
    }
    fn mode(&self, session: &str, mode: Mode) {
        self.state
            .data
            .lock()
            .unwrap()
            .modes
            .insert(session.into(), mode);
    }
    fn count(&self) -> usize {
        self.state.data.lock().unwrap().reads.len()
    }
}

async fn native_response(State(state): State<Arc<NativeState>>, request: Request) -> Response {
    let path = request.uri().path().to_owned();
    let expected_auth = reqwest::Client::new()
        .get("http://127.0.0.1/")
        .basic_auth("opencode", Some("fixture-native"))
        .build()
        .unwrap();
    let (mode, number, failure) = {
        let mut data = state.data.lock().unwrap();
        data.reads.push(path.clone());
        if request.method() != axum::http::Method::GET
            || request.headers().get("authorization")
                != expected_auth.headers().get("authorization")
        {
            return (
                StatusCode::UNAUTHORIZED,
                Json(json!({"error":"PRIVATE native authorization"})),
            )
                .into_response();
        }
        let session = path.split('/').nth(3).unwrap_or("");
        let mode = data.modes.get(session).copied().unwrap_or(Mode::Active);
        let number = if path.starts_with("/api/session/") && !path.ends_with("/message") {
            let reads = data.snapshot_reads.entry(session.into()).or_default();
            *reads += 1;
            *reads
        } else {
            0
        };
        (mode, number, data.failure)
    };
    if let Some(status) = failure {
        return (status, Json(json!({"error":"PRIVATE native failure"}))).into_response();
    }
    if path == "/api/info" {
        return Json(json!({"version":"2.2.7"})).into_response();
    }
    let Some(rest) = path.strip_prefix("/api/session/") else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let session = rest.split('/').next().unwrap();
    if session != "ses_a" && session != "ses_b" && session != "ses_parent" {
        return StatusCode::NOT_FOUND.into_response();
    }
    if matches!(mode, Mode::Malformed) {
        return Json(json!({"PRIVATE":"unsupported response"})).into_response();
    }
    if !rest.contains('/') {
        if state.hold_next.swap(false, Ordering::SeqCst) {
            state.entered.notify_one();
            state.release.notified().await;
        }
        let busy = !matches!(mode, Mode::Finished | Mode::Failed | Mode::Interrupted);
        let mut data = json!({"id":session,"metadata":{},"time":{"updated":if matches!(mode,Mode::Unstable){number as i64}else{30},"busy":if busy{25}else{1},"idle":20}});
        if matches!(mode, Mode::Managed) || session == "ses_parent" {
            data["metadata"] = json!({"ainbox":{"createdBy":"todograph"}});
        }
        if matches!(mode, Mode::ManagedParent) && session != "ses_parent" {
            data["parentID"] = "ses_parent".into();
        }
        return Json(json!({"data":data})).into_response();
    }
    if rest.ends_with("/message") {
        let suffix = if session == "ses_a" { "a" } else { "b" };
        let anchor = json!({"type":"assistant","id":format!("msg_{suffix}"),"time":{"created":2,"completed":3},"finish":"tool-calls","content":[{"type":"tool","id":"call_upload","name":"shell","state":{"status":"completed"}}]});
        let mut messages = if matches!(mode, Mode::Missing) {
            vec![]
        } else {
            vec![anchor]
        };
        if matches!(mode, Mode::Finished | Mode::Failed | Mode::Interrupted) {
            let outcome = match mode {
                Mode::Failed => "failed",
                Mode::Interrupted => "interrupted",
                _ => "succeeded",
            };
            messages.insert(0,json!({"type":"assistant","id":format!("msg_final_{suffix}"),"time":{"created":10,"completed":11},"finish":"stop","content":[{"type":"text","text":"Fixture final"}]}));
            messages.insert(0,json!({"type":"idle","id":format!("msg_idle_{suffix}"),"outcome":outcome,"time":{"created":20}}));
        }
        return Json(json!({"data":messages,"cursor":{"next":null}})).into_response();
    }
    StatusCode::NOT_FOUND.into_response()
}

// Test-only middleware loses the acknowledgement body AFTER real admission has
// returned. Production has no such header, hook or response mutation.
async fn lose_ack(request: Request, next: Next) -> Response {
    let lose = request.headers().get("x-fixture-lose-ack").is_some();
    let mut response = next.run(request).await;
    if lose && response.status() == StatusCode::ACCEPTED {
        *response.body_mut() = Body::from_stream(futures_util::stream::once(async {
            Err::<Bytes, _>(std::io::Error::other("fixture acknowledgement body lost"))
        }));
    }
    response
}

struct Application {
    origin: String,
    revision: String,
    cookie: String,
    client: reqwest::Client,
    task: JoinHandle<()>,
}
impl Drop for Application {
    fn drop(&mut self) {
        self.task.abort();
    }
}
impl Application {
    async fn start(repo: PostgresInbox, native: &NativeServer, revision: &str) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let secrets = MemorySecrets::default();
        let admin = Arc::new(LocalAdmin::new(secrets.clone(), origin.clone()).unwrap());
        let app = Arc::new(
            TelegramSettings::new(
                repo,
                secrets.clone(),
                TelegramApi::loopback_fixture("http://127.0.0.1:1".into()).unwrap(),
                admin.clone(),
            )
            .native(native.origin.clone(), "fixture-native".into()),
        );
        let router = admin
            .routes()
            .merge(app.routes())
            .layer(middleware::from_fn(lose_ack));
        let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap();
        let grant = generate_token().unwrap();
        secrets
            .set(
                &format!("admin-grant:{origin}"),
                &json!({"hash":token_hash(&grant),"expires":now()+60000}).to_string(),
            )
            .unwrap();
        let unlocked = client
            .post(format!("{origin}/admin/unlock"))
            .header("origin", "null")
            .form(&[("grant", grant)])
            .send()
            .await
            .unwrap();
        assert_eq!(unlocked.status(), 303);
        let cookie = unlocked.headers()["set-cookie"]
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_owned();
        Self {
            origin,
            revision: revision.into(),
            cookie,
            client,
            task,
        }
    }
    fn upload(
        &self,
        id: &str,
        session: Option<&str>,
        anchor: Option<&str>,
        png: &[u8],
    ) -> reqwest::RequestBuilder {
        let mut query = vec![("requestId", id), ("revision", self.revision.as_str())];
        if let Some(session) = session {
            query.push(("sessionId", session));
        }
        if let Some(anchor) = anchor {
            query.push(("anchorMessageId", anchor));
        }
        self.client
            .post(format!("{}/admin/telegram/screenshots", self.origin))
            .query(&query)
            .header("cookie", &self.cookie)
            .header("origin", &self.origin)
            .header("x-ainbox-admin", "1")
            .header("content-type", "image/png")
            .body(png.to_vec())
    }
    async fn status(&self, id: &str) -> reqwest::Response {
        self.client
            .get(format!("{}/admin/telegram/screenshots/{id}", self.origin))
            .header("cookie", &self.cookie)
            .send()
            .await
            .unwrap()
    }
}

struct Database {
    repo: PostgresInbox,
    pool: PgPool,
    original: TelegramState,
    expected: Mutex<(i64, TelegramState)>,
    suffix: String,
    ids: Mutex<Vec<String>>,
}
impl Database {
    async fn open() -> (Self, sqlx::pool::PoolConnection<sqlx::Postgres>) {
        let url = std::env::var("AINBOX_TEST_DATABASE_URL")
            .unwrap_or_else(|_| panic!("Use the explicitly approved ainbox_test profile"));
        let options = url
            .parse::<PgConnectOptions>()
            .unwrap_or_else(|_| panic!("Invalid protected test database connection"));
        assert!(
            options.get_database() == Some("ainbox_test")
                && options.get_host() == "127.0.0.1"
                && options.get_port() == 5433,
            "Only the approved existing local ainbox_test is supported"
        );
        let pool = sqlx::postgres::PgPoolOptions::new()
            .max_connections(5)
            .connect_with(options.disable_statement_logging())
            .await
            .map_err(|_| ServiceError::Unavailable)
            .unwrap();
        assert!(
            sqlx::query_scalar::<_, bool>("SELECT current_database()='ainbox_test'")
                .fetch_one(&pool)
                .await
                .unwrap()
        );
        let repo = PostgresInbox::connect(&url).await.unwrap();
        let owner = repo
            .lock()
            .await
            .unwrap()
            .expect("Test database is already in use");
        let (generation, original) = repo.telegram_settings().await.unwrap();
        assert!(
            original.connection.is_none() && original.pairing.is_none(),
            "Do not replace an occupied test connection/pairing"
        );
        let suffix = generate_token().unwrap()[7..23].to_owned();
        (
            Self {
                repo,
                pool,
                expected: Mutex::new((generation, original.clone())),
                original,
                suffix,
                ids: Mutex::default(),
            },
            owner,
        )
    }
    fn id(&self, label: &str) -> String {
        let id = format!("http_binding_{}_{label}", self.suffix);
        self.ids.lock().unwrap().push(id.clone());
        id
    }
    async fn set(&self, state: &TelegramState) {
        let (expected_generation, expected_state) = self.expected.lock().unwrap().clone();
        let (generation, current) = self.repo.telegram_settings().await.unwrap();
        assert!(
            generation == expected_generation
                && serde_json::to_value(&current).unwrap()
                    == serde_json::to_value(&expected_state).unwrap(),
            "Unknown settings owner changed the fixture; refusing overwrite"
        );
        self.repo
            .save_telegram_settings(generation, state)
            .await
            .unwrap();
        *self.expected.lock().unwrap() = (generation + 1, state.clone());
    }
    async fn absent(&self, id: &str) {
        assert!(matches!(
            self.repo.screenshot(id).await,
            Err(ServiceError::NotFound)
        ));
    }
    async fn cleanup(&self) {
        self.set(&self.original).await;
        let ids = self.ids.lock().unwrap().clone();
        sqlx::query("DELETE FROM ainbox.telegram_screenshots WHERE request_id=ANY($1)")
            .bind(&ids)
            .execute(&self.pool)
            .await
            .unwrap();
    }
}

fn png() -> Vec<u8> {
    let mut png = vec![0; 45];
    png[..16].copy_from_slice(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR");
    png[16..20].copy_from_slice(&1_u32.to_be_bytes());
    png[20..24].copy_from_slice(&1_u32.to_be_bytes());
    png
}
fn assert_binding(value: &Value, origin: &str, session: &str, anchor: &str) {
    assert_eq!(value["state"], "staged");
    assert!(value.get("attachment").is_none());
    assert_eq!(
        value["binding"],
        json!({"origin":format!("{origin}/"),"sessionId":session,"anchorMessageId":anchor})
    );
}

#[tokio::test]
#[ignore = "requires explicit consent for temporary fake settings in free ainbox_test; loopback native only"]
async fn admission_checks_native_before_insert_and_replays_original_http_request() {
    let (db, owner) = Database::open().await;
    let native = NativeServer::start().await;
    let revision = format!("http-binding-{}", db.suffix);
    let settings = TelegramState {
        enabled: true,
        connection: Some(Connection {
            revision: revision.clone(),
            bot: BotIdentity {
                id: now(),
                username: "fixture".into(),
                name: "Fixture".into(),
            },
            token_ref: format!("fixture:http-binding:{}", db.suffix),
            recipient: Some(Recipient {
                user_id: 42,
                chat_id: 42,
                name: "Fixture".into(),
            }),
        }),
        watch: Some(crate::telegram::Watch {
            origin: format!("{}/", native.origin),
            all: false,
            sessions: vec!["ses_a".into(), "ses_b".into()],
        }),
        ..Default::default()
    };
    let result = std::panic::AssertUnwindSafe(async {
        db.set(&settings).await;
        let app = Application::start(db.repo.clone(), &native, &revision).await;
        let png = png();
        let unknown = db.id("not_found");
        assert_eq!(app.status(&unknown).await.status(), 404);
        let id = db.id("positive");
        let response = app
            .upload(&id, Some("ses_a"), Some("msg_a"), &png)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 202);
        assert_eq!(response.headers()["cache-control"], "no-store");
        let saved: Value = response.json().await.unwrap();
        assert_binding(&saved, &native.origin, "ses_a", "msg_a");
        assert_eq!(app.status(&id).await.json::<Value>().await.unwrap(), saved);
        for (session, anchor) in [("ses_a", "msg_other"), ("ses_b", "msg_b")] {
            let reads = native.count();
            let response = app
                .upload(&id, Some(session), Some(anchor), &png)
                .send()
                .await
                .unwrap();
            assert_eq!(response.status(), 409);
            assert_eq!(
                native.count(),
                reads,
                "A known conflicting ID must not probe native"
            );
            assert_eq!(app.status(&id).await.json::<Value>().await.unwrap(), saved);
        }
        let mut different = png.clone();
        different[44] = 1;
        assert_eq!(
            app.upload(&id, Some("ses_a"), Some("msg_a"), &different)
                .send()
                .await
                .unwrap()
                .status(),
            409
        );
        assert_eq!(
            app.upload(&id, Some("ses_a"), None, &png)
                .send()
                .await
                .unwrap()
                .status(),
            409
        );
        assert_eq!(
            app.upload(&id, None, None, &png)
                .send()
                .await
                .unwrap()
                .status(),
            409
        );
        let reads = native.count();
        native.mode("ses_a", Mode::Finished);
        let replay = app
            .upload(&id, Some("ses_a"), Some("msg_a"), &png)
            .send()
            .await
            .unwrap()
            .json::<Value>()
            .await
            .unwrap();
        assert_eq!(replay, saved);
        assert_eq!(
            native.count(),
            reads,
            "Saved replay must not require active native execution"
        );

        // A real acknowledgement body is lost after the handler has committed.
        native.mode("ses_a", Mode::Active);
        let lost = db.id("lost_ack");
        let response = app
            .upload(&lost, Some("ses_a"), Some("msg_a"), &png)
            .header("x-fixture-lose-ack", "1")
            .send()
            .await;
        if let Ok(response) = response {
            assert!(response.json::<Value>().await.is_err());
        }
        let admitted = app.status(&lost).await.json::<Value>().await.unwrap();
        assert_binding(&admitted, &native.origin, "ses_a", "msg_a");
        native.state.data.lock().unwrap().failure = Some(StatusCode::SERVICE_UNAVAILABLE);
        let reads = native.count();
        let replay = app
            .upload(&lost, Some("ses_a"), Some("msg_a"), &png)
            .send()
            .await
            .unwrap();
        assert_eq!(replay.status(), 202);
        assert_eq!(replay.json::<Value>().await.unwrap(), admitted);
        assert_eq!(native.count(), reads);
        native.state.data.lock().unwrap().failure = None;

        for (label, mode) in [
            ("finished", Mode::Finished),
            ("failed", Mode::Failed),
            ("interrupted", Mode::Interrupted),
            ("missing", Mode::Missing),
            ("managed", Mode::Managed),
            ("managed_parent", Mode::ManagedParent),
            ("unstable", Mode::Unstable),
            ("malformed", Mode::Malformed),
        ] {
            native.mode("ses_a", mode);
            let id = db.id(label);
            let response = app
                .upload(&id, Some("ses_a"), Some("msg_a"), &png)
                .send()
                .await
                .unwrap();
            let expected = if matches!(mode, Mode::Malformed) {
                502
            } else {
                409
            };
            assert_eq!(response.status(), expected, "{label}");
            assert!(!response.text().await.unwrap().contains("PRIVATE"));
            db.absent(&id).await;
        }
        native.mode("ses_a", Mode::Active);
        for status in [
            StatusCode::UNAUTHORIZED,
            StatusCode::FORBIDDEN,
            StatusCode::NOT_FOUND,
            StatusCode::SERVICE_UNAVAILABLE,
        ] {
            native.state.data.lock().unwrap().failure = Some(status);
            let id = db.id(&format!("native_{}", status.as_u16()));
            let response = app
                .upload(&id, Some("ses_a"), Some("msg_a"), &png)
                .send()
                .await
                .unwrap();
            assert_eq!(response.status(), 502);
            assert!(!response.text().await.unwrap().contains("PRIVATE"));
            db.absent(&id).await;
        }
        native.state.data.lock().unwrap().failure = None;
        for (label, session, anchor) in [
            ("foreign_anchor", "ses_a", "msg_b"),
            ("unselected", "ses_unselected", "msg_a"),
        ] {
            let id = db.id(label);
            assert_eq!(
                app.upload(&id, Some(session), Some(anchor), &png)
                    .send()
                    .await
                    .unwrap()
                    .status(),
                if label == "unselected" { 400 } else { 409 }
            );
            db.absent(&id).await;
        }

        let mut disabled = settings.clone();
        disabled.enabled = false;
        db.set(&disabled).await;
        let disabled_id = db.id("disabled");
        let reads = native.count();
        assert_eq!(
            app.upload(&disabled_id, Some("ses_a"), Some("msg_a"), &png)
                .send()
                .await
                .unwrap()
                .status(),
            400
        );
        db.absent(&disabled_id).await;
        assert_eq!(native.count(), reads);
        db.set(&settings).await;

        // A duplicate commits while the first copy is validating native. Even if
        // execution ends in that interval, the delayed copy must replay the same
        // committed identity rather than reject or insert a new attachment.
        let raced = db.id("same_request_race");
        native.state.hold_next.store(true, Ordering::SeqCst);
        let (delayed, committed) = tokio::time::timeout(Duration::from_secs(15), async {
            tokio::join!(
                app.upload(&raced, Some("ses_a"), Some("msg_a"), &png)
                    .send(),
                async {
                    native.state.entered.notified().await;
                    let response = app
                        .upload(&raced, Some("ses_a"), Some("msg_a"), &png)
                        .send()
                        .await
                        .unwrap();
                    assert_eq!(response.status(), 202);
                    let saved = response.json::<Value>().await.unwrap();
                    native.mode("ses_a", Mode::Finished);
                    native.state.release.notify_one();
                    saved
                }
            )
        })
        .await
        .expect("Concurrent replay must not hold the native/configuration gate");
        let delayed = delayed.unwrap();
        assert_eq!(delayed.status(), 202);
        assert_eq!(delayed.json::<Value>().await.unwrap(), committed);
        native.mode("ses_a", Mode::Active);
        let competing = db.id("different_request_race");
        let (a, b) = tokio::join!(
            app.upload(&competing, Some("ses_a"), Some("msg_a"), &png)
                .send(),
            app.upload(&competing, Some("ses_b"), Some("msg_b"), &png)
                .send()
        );
        let (a, b) = (a.unwrap(), b.unwrap());
        assert!(matches!(
            (a.status().as_u16(), b.status().as_u16()),
            (202, 409) | (409, 202)
        ));
        let winner = if a.status() == 202 {
            a.json::<Value>().await.unwrap()
        } else {
            b.json::<Value>().await.unwrap()
        };
        assert_eq!(
            app.status(&competing).await.json::<Value>().await.unwrap(),
            winner
        );

        // Two selected sessions share a source but never an inferred active target.
        let a = db.id("parallel_a");
        let b = db.id("parallel_b");
        let (a, b) = tokio::join!(
            app.upload(&a, Some("ses_a"), Some("msg_a"), &png).send(),
            app.upload(&b, Some("ses_b"), Some("msg_b"), &png).send()
        );
        assert_binding(
            &a.unwrap().json::<Value>().await.unwrap(),
            &native.origin,
            "ses_a",
            "msg_a",
        );
        assert_binding(
            &b.unwrap().json::<Value>().await.unwrap(),
            &native.origin,
            "ses_b",
            "msg_b",
        );

        // Settings change while a real native HTTP request is held; no gate is
        // held by admission, so the control-plane write remains available.
        let changed = db.id("config_changed");
        native.state.hold_next.store(true, Ordering::SeqCst);
        let (response, ()) = tokio::time::timeout(Duration::from_secs(15), async {
            tokio::join!(
                app.upload(&changed, Some("ses_a"), Some("msg_a"), &png)
                    .send(),
                async {
                    native.state.entered.notified().await;
                    db.set(&disabled).await;
                    native.state.release.notify_one();
                }
            )
        })
        .await
        .expect("Held native request must not block settings recovery");
        assert_eq!(response.unwrap().status(), 409);
        db.absent(&changed).await;
        db.set(&settings).await;

        // Revoking the actual LocalAdmin grant during native validation is checked
        // again before saving; do not rely solely on request-start authorization.
        let revoked = db.id("revoked");
        native.state.hold_next.store(true, Ordering::SeqCst);
        let (response, ()) = tokio::time::timeout(Duration::from_secs(15), async {
            tokio::join!(
                app.upload(&revoked, Some("ses_a"), Some("msg_a"), &png)
                    .send(),
                async {
                    native.state.entered.notified().await;
                    let locked = app
                        .client
                        .post(format!("{}/admin/lock", app.origin))
                        .header("cookie", &app.cookie)
                        .header("origin", &app.origin)
                        .header("x-ainbox-admin", "1")
                        .send()
                        .await
                        .unwrap();
                    assert!(locked.status().is_success());
                    native.state.release.notify_one();
                }
            )
        })
        .await
        .expect("Revocation must not wait behind native validation");
        assert_eq!(response.unwrap().status(), 401);
        db.absent(&revoked).await;
        drop(app);

        // A fresh HTTP/application instance and local grant recover durable state;
        // native is deliberately unavailable, and unknown must not be reset.
        sqlx::query("UPDATE ainbox.telegram_screenshots SET state='unknown' WHERE request_id=$1")
            .bind(&lost)
            .execute(&db.pool)
            .await
            .unwrap();
        native.state.data.lock().unwrap().failure = Some(StatusCode::SERVICE_UNAVAILABLE);
        let restarted = Application::start(db.repo.clone(), &native, &revision).await;
        let reads = native.count();
        let response = restarted
            .upload(&lost, Some("ses_a"), Some("msg_a"), &png)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 202);
        let unknown = response.json::<Value>().await.unwrap();
        assert_eq!(unknown["state"], "unknown");
        assert_eq!(unknown["binding"], admitted["binding"]);
        assert_eq!(unknown["createdAtMillis"], admitted["createdAtMillis"]);
        assert_eq!(native.count(), reads);
        let ids = db.ids.lock().unwrap().clone();
        let jobs: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM ainbox.telegram_delivery WHERE screenshot_request_id=ANY($1)",
        )
        .bind(&ids)
        .fetch_one(&db.pool)
        .await
        .unwrap();
        assert_eq!(jobs, 0);
        let count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM ainbox.telegram_screenshots WHERE request_id=$1",
        )
        .bind(&lost)
        .fetch_one(&db.pool)
        .await
        .unwrap();
        assert_eq!(count, 1);
    })
    .catch_unwind()
    .await;
    native.state.release.notify_waiters();
    db.cleanup().await;
    drop(owner);
    db.pool.close().await;
    if let Err(panic) = result {
        std::panic::resume_unwind(panic);
    }
}
