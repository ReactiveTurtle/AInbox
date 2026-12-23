//! Authorized ainbox_test only. Native HTTP fixture, no model, Telegram or production sessions.
#![cfg(feature = "legacy-postgres")]
use ainbox::{
    opencode::OpenCodeClient,
    postgres::PostgresInbox,
    service::{generate_token, native_permissions::NativePermissions},
};
use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    routing::{get, post},
};
use serde_json::{Value, json};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

#[derive(Default)]
struct Native {
    pending: Mutex<Vec<Value>>,
    replies: AtomicUsize,
    fail: AtomicBool,
    managed: AtomicBool,
}
async fn serve(app: Router) -> (String, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}/", listener.local_addr().unwrap());
    (
        origin,
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        }),
    )
}
async fn session(State(s): State<Arc<Native>>, Path(id): Path<String>) -> Json<Value> {
    Json(
        json!({"data":{"id":id,"metadata":{"ainbox":{"createdBy":if s.managed.load(Ordering::SeqCst) {"todograph"} else {"other"}}},"time":{"updated":1,"busy":1,"idle":0}}}),
    )
}
async fn pending(State(s): State<Arc<Native>>) -> Json<Value> {
    Json(json!({"data":s.pending.lock().unwrap().clone()}))
}
async fn answer(
    State(s): State<Arc<Native>>,
    Path((_session, id)): Path<(String, String)>,
    Json(body): Json<Value>,
) -> StatusCode {
    assert!(matches!(
        body["decision"].as_str(),
        Some("once" | "reject" | "always")
    ));
    s.replies.fetch_add(1, Ordering::SeqCst);
    if s.fail.load(Ordering::SeqCst) {
        return StatusCode::SERVICE_UNAVAILABLE;
    }
    let mut pending = s.pending.lock().unwrap();
    if !pending.iter().any(|p| p["id"] == id) {
        return StatusCode::CONFLICT;
    }
    if body["decision"] == "reject" {
        pending.clear();
    } else {
        pending.retain(|p| p["id"] != id);
    }
    StatusCode::OK
}
fn request(session: &str, id: &str, action: &str) -> Value {
    json!({"id":id,"sessionID":session,"action":action,"resources":["C:/fixture/reference.txt"],"metadata":{"pattern":"owned_fixture_pattern","path":"C:/fixture/reference.txt"},"message":"Нужен только текст справочника для исходного поручения."})
}
async fn items(client: &reqwest::Client, origin: &str, key: &str, session: &str) -> Vec<Value> {
    let response = client
        .get(format!("{origin}v1/native/sessions/{session}/permissions"))
        .bearer_auth(key)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let records: Vec<Value> = response.json().await.unwrap();
    records
        .into_iter()
        .filter(|record| record["state"] != "sent")
        .collect()
}
async fn reply(
    client: &reqwest::Client,
    origin: &str,
    key: &str,
    session: &str,
    id: i64,
    decision: &str,
) -> reqwest::Response {
    client
        .post(format!(
            "{origin}v1/native/sessions/{session}/permissions/{id}/reply"
        ))
        .bearer_auth(key)
        .json(&json!({"decision":decision}))
        .send()
        .await
        .unwrap()
}

#[tokio::test]
#[ignore = "requires explicit consent and dedicated AINBOX_TEST_DATABASE_URL"]
async fn addressed_permissions_wait_reject_resume_and_never_replay_unknown_dispatch() {
    let url = std::env::var("AINBOX_TEST_DATABASE_URL")
        .expect("Use the approved dedicated test profile; do not print credentials");
    let repository = PostgresInbox::connect(&url)
        .await
        .unwrap_or_else(|_| panic!("Dedicated test migration failed; connection redacted"));
    let nonce = generate_token().unwrap();
    let name = format!("permission_fixture_{}", &nonce[7..23]);
    let (consumer, key) = repository
        .create_consumer(&name, "personal", true, true)
        .await
        .unwrap();
    let (other_id, other_key) = repository
        .create_consumer(&format!("{name}_other"), "personal", true, true)
        .await
        .unwrap();
    let (reader_id, reader_key) = repository
        .create_consumer(&format!("{name}_reader"), "personal", true, false)
        .await
        .unwrap();
    let id = format!("ses_fixture_{}", &nonce[7..23]);
    let source = Arc::new(Native::default());
    source.managed.store(true, Ordering::SeqCst);
    source
        .pending
        .lock()
        .unwrap()
        .push(request(&id, "perfixture_once", "read"));
    let app = Router::new()
        .route(
            "/api/info",
            get(|| async { Json(json!({"version":"2.0.0"})) }),
        )
        .route("/api/session/{session}", get(session))
        .route(
            "/api/session/{session}/form",
            get(|| async { Json(json!({"data":[]})) }),
        )
        .route("/api/session/{session}/permission", get(pending))
        .route("/api/session/{session}/permission/{id}/reply", post(answer))
        .with_state(source.clone());
    let (native_origin, native_server) = serve(app).await;
    let create = || {
        NativePermissions::new(
            repository.clone(),
            Some(OpenCodeClient::new(&native_origin, None).unwrap()),
        )
        .allow_consumer(name.clone())
        .routes()
    };
    let (origin, server) = serve(create()).await;
    let client = reqwest::Client::new();
    let first = items(&client, &origin, &key, &id).await;
    assert_eq!(first.len(), 1);
    assert_eq!(first[0]["state"], "pending");
    let permission = first[0]["id"].as_i64().unwrap();
    assert_eq!(
        items(&client, &origin, &key, &id).await[0]["id"],
        permission
    );
    assert_eq!(
        source.replies.load(Ordering::SeqCst),
        0,
        "Reads never grant access"
    );
    let path = format!("{origin}v1/native/sessions/{id}/permissions");
    for key in [&other_key, &reader_key] {
        assert_eq!(
            client
                .get(&path)
                .bearer_auth(key)
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::FORBIDDEN
        );
    }
    assert_eq!(
        client.get(&path).send().await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        client
            .get(&path)
            .bearer_auth(&key)
            .header("Origin", "http://foreign.invalid")
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    source.managed.store(false, Ordering::SeqCst);
    assert_eq!(
        client
            .get(&path)
            .bearer_auth(&key)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    // Leave the native fixture external for once/reject/idempotency/restart checks.
    assert_eq!(
        reply(&client, &origin, &key, &id, permission, "always")
            .await
            .status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        reply(&client, &origin, &key, &id, permission, "once")
            .await
            .status(),
        StatusCode::OK
    );
    assert_eq!(
        reply(&client, &origin, &key, &id, permission, "once")
            .await
            .status(),
        StatusCode::OK
    );
    assert_eq!(source.replies.load(Ordering::SeqCst), 1);
    assert_eq!(
        reply(&client, &origin, &key, &id, permission, "reject")
            .await
            .status(),
        StatusCode::CONFLICT
    );
    source
        .pending
        .lock()
        .unwrap()
        .push(request(&id, "perfixture_reject", "grep"));
    let search = items(&client, &origin, &key, &id).await;
    assert_eq!(search[0]["parameters"]["pattern"], "owned_fixture_pattern");
    assert_eq!(search[0]["parameters"]["path"], "C:/fixture/reference.txt");
    let next = search[0]["id"].as_i64().unwrap();
    assert_eq!(
        reply(&client, &origin, &key, &id, next, "reject")
            .await
            .status(),
        StatusCode::OK
    );
    assert!(items(&client, &origin, &key, &id).await.is_empty());
    let receipt: Vec<Value> = client
        .get(&path)
        .bearer_auth(&key)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        receipt.iter().any(|record| record["id"] == next
            && record["decision"] == "reject"
            && record["state"] == "sent"),
        "Host can recover the exact rejection after native pending disappears"
    );
    source
        .pending
        .lock()
        .unwrap()
        .push(request(&id, "perfixture_stale", "read"));
    let stale = items(&client, &origin, &key, &id).await[0]["id"]
        .as_i64()
        .unwrap();
    source.pending.lock().unwrap().clear();
    assert_eq!(
        reply(&client, &origin, &key, &id, stale, "once")
            .await
            .status(),
        StatusCode::CONFLICT
    );
    source
        .pending
        .lock()
        .unwrap()
        .push(request(&id, "perfixture_race", "read"));
    let race = items(&client, &origin, &key, &id).await[0]["id"]
        .as_i64()
        .unwrap();
    assert!(
        repository
            .claim_native_permission(race, "reject", "telegram")
            .await
            .unwrap()
    );
    assert_eq!(
        reply(&client, &origin, &key, &id, race, "once")
            .await
            .status(),
        StatusCode::CONFLICT
    );
    repository
        .finish_native_permission(race, true)
        .await
        .unwrap();
    source.pending.lock().unwrap().clear();
    source
        .pending
        .lock()
        .unwrap()
        .push(request(&id, "perfixture_shell", "shell"));
    assert!(items(&client, &origin, &key, &id).await.is_empty());
    let shell = repository
        .native_permissions(&native_origin, &id)
        .await
        .unwrap()
        .into_iter()
        .find(|p| p.action == "shell")
        .unwrap()
        .id;
    assert_eq!(
        reply(&client, &origin, &key, &id, shell, "once")
            .await
            .status(),
        StatusCode::FORBIDDEN
    );
    source.pending.lock().unwrap().clear();
    source
        .pending
        .lock()
        .unwrap()
        .push(request(&id, "perfixture_unknown", "read"));
    let unknown = items(&client, &origin, &key, &id).await[0]["id"]
        .as_i64()
        .unwrap();
    source.fail.store(true, Ordering::SeqCst);
    assert_eq!(
        reply(&client, &origin, &key, &id, unknown, "once")
            .await
            .status(),
        StatusCode::SERVICE_UNAVAILABLE
    );
    let calls = source.replies.load(Ordering::SeqCst);
    server.abort();
    let (restarted, server) = serve(create()).await;
    assert_eq!(
        items(&client, &restarted, &key, &id).await[0]["state"],
        "unknown"
    );
    assert_eq!(
        reply(&client, &restarted, &key, &id, unknown, "once")
            .await
            .status(),
        StatusCode::CONFLICT
    );
    assert_eq!(
        source.replies.load(Ordering::SeqCst),
        calls,
        "Restart and unknown response never repeat dispatch"
    );
    assert_eq!(
        reply(&client, &restarted, &key, &id, unknown, "reject")
            .await
            .status(),
        StatusCode::CONFLICT
    );
    source.fail.store(false, Ordering::SeqCst);
    let reconciled = reply(&client, &restarted, &key, &id, unknown, "reconcile").await;
    assert_eq!(reconciled.status(), StatusCode::OK);
    let receipt: Value = reconciled.json().await.unwrap();
    assert_eq!(
        receipt["decision"], "once",
        "Reconciliation preserves the original decision"
    );
    assert_eq!(receipt["state"], "sent");
    assert_eq!(source.replies.load(Ordering::SeqCst), calls + 1);
    assert_eq!(
        reply(&client, &restarted, &key, &id, unknown, "reconcile")
            .await
            .status(),
        StatusCode::OK
    );
    assert_eq!(
        source.replies.load(Ordering::SeqCst),
        calls + 1,
        "Confirmed reconciliation is idempotent"
    );
    assert_eq!(
        reply(
            &client,
            &restarted,
            &key,
            "ses_other_fixture",
            unknown,
            "once"
        )
        .await
        .status(),
        StatusCode::NOT_FOUND
    );
    repository.revoke_consumer(consumer).await.unwrap();
    repository.revoke_consumer(other_id).await.unwrap();
    repository.revoke_consumer(reader_id).await.unwrap();
    server.abort();
    native_server.abort();
}
