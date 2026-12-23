use super::*;
use ainbox::{
    consumers::InboxGrant,
    service::{action_dispatch::ActionDispatcher, consumer_admin::ConsumerAdminRepository},
};
use axum::{
    Json, Router,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use std::collections::BTreeSet;

#[derive(Clone, Copy)]
enum Mode {
    Accepted,
    Pending,
    Lost,
    WrongId,
    Extra,
    Rejected,
    Stale,
    Redirect,
    Huge,
}
struct ProviderState {
    mode: Mode,
    posts: Vec<Value>,
    gets: usize,
    applied: BTreeSet<String>,
    gate: Option<Arc<tokio::sync::Notify>>,
    entered: Arc<tokio::sync::Notify>,
}
struct Provider {
    base: String,
    state: Arc<Mutex<ProviderState>>,
    task: tokio::task::JoinHandle<()>,
}
impl Drop for Provider {
    fn drop(&mut self) {
        self.task.abort();
    }
}
async fn post_action(
    State(state): State<Arc<Mutex<ProviderState>>>,
    Path(route): Path<String>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    assert_eq!(route, ROUTE);
    assert_eq!(headers["authorization"], format!("Bearer {KEY}"));
    assert!(!headers.contains_key("origin"));
    let (gate, entered) = {
        let mut state = state.lock().unwrap();
        state.posts.push(body.clone());
        (state.gate.clone(), state.entered.clone())
    };
    entered.notify_one();
    if let Some(gate) = gate {
        gate.notified().await;
    }
    response(&state, body["dispatchId"].as_str().unwrap(), false)
}
async fn get_action(
    State(state): State<Arc<Mutex<ProviderState>>>,
    Path((route, id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    assert_eq!(route, ROUTE);
    assert_eq!(headers["authorization"], format!("Bearer {KEY}"));
    {
        let mut state = state.lock().unwrap();
        state.gets += 1;
        if !state.posts.iter().any(|body| body["dispatchId"] == id) {
            return StatusCode::NOT_FOUND.into_response();
        }
    }
    response(&state, &id, true)
}
fn response(state: &Arc<Mutex<ProviderState>>, id: &str, _get: bool) -> Response {
    let mut state = state.lock().unwrap();
    if matches!(
        state.mode,
        Mode::Accepted | Mode::Lost | Mode::WrongId | Mode::Extra | Mode::Huge
    ) {
        state.applied.insert(id.to_owned());
    }
    match state.mode{
        Mode::Lost=>(StatusCode::OK,"{lost-response").into_response(),
        Mode::WrongId=>Json(json!({"dispatchId":"wrong-id","state":"accepted"})).into_response(),
        Mode::Extra=>Json(json!({"dispatchId":id,"state":"accepted","secret":KEY})).into_response(),
        Mode::Redirect=>(StatusCode::TEMPORARY_REDIRECT,[("location","http://127.0.0.1:1/forbidden-redirect")]).into_response(),
        Mode::Huge=>(StatusCode::OK,"X".repeat(128*1024)).into_response(),
        _=>Json(json!({"dispatchId":id,"state":match state.mode{Mode::Accepted=>"accepted",Mode::Pending=>"dispatching",Mode::Rejected=>"rejected",Mode::Stale=>"stale",_=>unreachable!()}})).into_response(),
    }
}
impl Provider {
    async fn new(mode: Mode) -> Self {
        let state = Arc::new(Mutex::new(ProviderState {
            mode,
            posts: Vec::new(),
            gets: 0,
            applied: BTreeSet::new(),
            gate: None,
            entered: Arc::new(tokio::sync::Notify::new()),
        }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/", listener.local_addr().unwrap());
        let router = Router::new()
            .route("/ainbox/v1/connections/{route}/actions", post(post_action))
            .route(
                "/ainbox/v1/connections/{route}/actions/{id}",
                get(get_action),
            )
            .with_state(state.clone());
        let task = tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });
        Self { base, state, task }
    }
}
async fn setup(mode: Mode) -> (Fixture, Provider) {
    let provider = Provider::new(mode).await;
    let f = Fixture::new(&provider.base).await;
    f.enroll(&body(), 204).await;
    let inbox = f.db.grantable_inboxes().await.unwrap()[0].inbox.clone();
    f.db.admin_replace_inbox_grants(
        f.consumer["id"].as_i64().unwrap(),
        &[InboxGrant {
            inbox,
            can_create_task: true,
            can_answer_questions: true,
            ..Default::default()
        }],
    )
    .await
    .unwrap();
    (f, provider)
}
async fn admit(f: &Fixture, external: &str, operation: &str, question: bool) -> i64 {
    let event = if question {
        json!({"externalId":external,"state":"active","title":"Question","message":"Text","sourceRef":{"sessionId":format!("ses_{external}"),"requestId":format!("frm_{external}")},"question":{"fields":[{"type":"text","key":"reply","title":"Reply","required":true}]}})
    } else {
        json!({"externalId":external,"state":"active","title":"Done","message":"Text","completion":{},"sourceRef":{"sessionId":format!("ses_{external}"),"messageId":format!("msg_{external}")}})
    };
    f.call(
        Method::POST,
        "/v1/producers/current/events",
        token(&f.producer),
        Some(&event),
    )
    .await
    .error_for_status()
    .unwrap();
    let feed: Value = f
        .call(
            Method::GET,
            "/v1/consumers/inbox?includeInactive=true",
            token(&f.consumer),
            None,
        )
        .await
        .json()
        .await
        .unwrap();
    let id = feed["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["sourceRef"]["sessionId"] == format!("ses_{external}"))
        .unwrap()["id"]
        .as_i64()
        .unwrap();
    let action = if question {
        json!({"operationId":operation,"type":"answerQuestion","answer":{"reply":"  Exact\n😀  "}})
    } else {
        json!({"operationId":operation,"type":"newTask","text":"  New task\n😀  "})
    };
    assert_eq!(
        f.call(
            Method::POST,
            &format!("/v1/consumers/inbox/{id}/actions"),
            token(&f.consumer),
            Some(&action)
        )
        .await
        .status(),
        202
    );
    id
}
async fn receipt(f: &Fixture, id: i64, operation: &str) -> Value {
    f.call(
        Method::GET,
        &format!("/v1/consumers/inbox/{id}/actions/{operation}"),
        token(&f.consumer),
        None,
    )
    .await
    .error_for_status()
    .unwrap()
    .json()
    .await
    .unwrap()
}
const OP: &str = "58e7d0ac-ab8f-4dc9-a6f8-849c2153b2a1";
const OP2: &str = "58e7d0ac-ab8f-4dc9-a6f8-849c2153b2a2";

#[tokio::test]
async fn accepted_completion_and_question_dispatch_exact_addresses_and_retire_shared_entries() {
    let (f, provider) = setup(Mode::Accepted).await;
    let one = admit(&f, "one", OP, false).await;
    let two = admit(&f, "two", OP2, true).await;
    let mut worker = ActionDispatcher::new(f.db.clone(), f.secrets.clone()).unwrap();
    assert_eq!(worker.tick().await.unwrap().posted, 1);
    assert_eq!(worker.tick().await.unwrap().posted, 1);
    assert_eq!(receipt(&f, one, OP).await["state"], "accepted");
    assert_eq!(receipt(&f, two, OP2).await["state"], "accepted");
    {
        let source = provider.state.lock().unwrap();
        assert_eq!(source.posts.len(), 2);
        assert_eq!(source.applied.len(), 2);
        assert_eq!(source.posts[0]["externalId"], "one");
        assert_eq!(
            source.posts[0]["sourceRef"],
            json!({"sessionId":"ses_one","messageId":"msg_one"})
        );
        assert_eq!(
            source.posts[1]["sourceRef"],
            json!({"sessionId":"ses_two","requestId":"frm_two"})
        );
        assert_eq!(
            source.posts[1]["action"],
            json!({"type":"answerQuestion","answer":{"reply":"  Exact\n😀  "}})
        );
        assert!(
            source
                .posts
                .iter()
                .all(|body| body.get("operationId").is_none()
                    && body["action"].get("operationId").is_none())
        );
    }
    assert_eq!(
        f.scalar("SELECT count(*) FROM consumer_action_outbox")
            .await,
        0
    );
    assert_eq!(
        f.scalar("SELECT count(*) FROM telegram_cleanup_requests")
            .await,
        2
    );
    assert_eq!(f.scalar("SELECT count(*) FROM notifications WHERE superseded_at_millis IS NOT NULL AND read_at_millis IS NULL").await,2);
    assert_eq!(worker.tick().await.unwrap().posted, 0);
}

#[tokio::test]
async fn lost_post_response_recovers_by_get_after_restart_without_second_application() {
    let (mut f, provider) = setup(Mode::Lost).await;
    let id = admit(&f, "lost", OP, false).await;
    let mut worker = ActionDispatcher::new(f.db.clone(), f.secrets.clone()).unwrap();
    assert_eq!(worker.tick().await.unwrap().unknown, 1);
    assert_eq!(receipt(&f, id, OP).await["state"], "unknown");
    drop(worker);
    f.restart().await;
    provider.state.lock().unwrap().mode = Mode::Accepted;
    let mut worker = ActionDispatcher::new(f.db.clone(), f.secrets.clone()).unwrap();
    worker.recover().await.unwrap();
    assert_eq!(worker.tick().await.unwrap().reconciled, 1);
    assert_eq!(receipt(&f, id, OP).await["state"], "accepted");
    let source = provider.state.lock().unwrap();
    assert_eq!(source.posts.len(), 1);
    assert_eq!(source.gets, 1);
    assert_eq!(source.applied.len(), 1);
}

#[tokio::test]
async fn pending_source_reply_retains_claim_and_only_polls_existing_result() {
    let (f, provider) = setup(Mode::Pending).await;
    let id = admit(&f, "pending", OP, false).await;
    let mut worker = ActionDispatcher::new(f.db.clone(), f.secrets.clone()).unwrap();
    worker.tick().await.unwrap();
    assert_eq!(receipt(&f, id, OP).await["state"], "dispatching");
    assert_eq!(
        f.scalar("SELECT count(*) FROM notifications WHERE superseded_at_millis IS NOT NULL")
            .await,
        0
    );
    worker.recover().await.unwrap();
    assert_eq!(receipt(&f, id, OP).await["state"], "unknown");
    worker.tick().await.unwrap();
    provider.state.lock().unwrap().mode = Mode::Accepted;
    for _ in 0..3 {
        worker.tick().await.unwrap();
    }
    assert_eq!(receipt(&f, id, OP).await["state"], "accepted");
    assert_eq!(provider.state.lock().unwrap().posts.len(), 1);
}

#[tokio::test]
async fn wrong_receipt_extra_fields_redirect_and_oversized_response_never_confirm_or_repost() {
    for mode in [Mode::WrongId, Mode::Extra, Mode::Redirect, Mode::Huge] {
        let (f, provider) = setup(mode).await;
        let id = admit(&f, "bad", OP, false).await;
        let mut worker = ActionDispatcher::new(f.db.clone(), f.secrets.clone()).unwrap();
        assert_eq!(worker.tick().await.unwrap().unknown, 1);
        worker.tick().await.unwrap();
        worker.tick().await.unwrap();
        let result = receipt(&f, id, OP).await;
        assert_eq!(result["state"], "unknown");
        assert!(!result.to_string().contains(KEY));
        assert_eq!(provider.state.lock().unwrap().posts.len(), 1);
        assert_eq!(
            f.scalar("SELECT count(*) FROM telegram_cleanup_requests")
                .await,
            0
        );
    }
}

#[tokio::test]
async fn stale_retires_but_rejected_does_not_close_or_mark_read() {
    for (mode, expected, retired) in [(Mode::Stale, "stale", 1), (Mode::Rejected, "rejected", 0)] {
        let (f, provider) = setup(mode).await;
        let id = admit(&f, "terminal", OP, false).await;
        let mut worker = ActionDispatcher::new(f.db.clone(), f.secrets.clone()).unwrap();
        worker.tick().await.unwrap();
        assert_eq!(receipt(&f, id, OP).await["state"], expected);
        assert_eq!(
            f.scalar("SELECT count(*) FROM telegram_cleanup_requests")
                .await,
            retired
        );
        assert_eq!(
            f.scalar("SELECT count(*) FROM notifications WHERE read_at_millis IS NOT NULL")
                .await,
            0
        );
        assert_eq!(
            f.scalar("SELECT count(*) FROM consumer_action_outbox")
                .await,
            0
        );
        assert_eq!(provider.state.lock().unwrap().applied.len(), 0);
    }
}

#[tokio::test]
async fn missing_secret_and_permission_or_obsolescence_race_prevent_any_post() {
    let (f, provider) = setup(Mode::Accepted).await;
    let id = admit(&f, "no-secret", OP, false).await;
    f.secrets.0.lock().unwrap().values.clear();
    let mut worker = ActionDispatcher::new(f.db.clone(), f.secrets.clone()).unwrap();
    assert_eq!(worker.tick().await.unwrap().rejected_before_send, 1);
    assert_eq!(receipt(&f, id, OP).await["reason"], "callbackUnavailable");
    assert!(provider.state.lock().unwrap().posts.is_empty());
    for sql in [
        "UPDATE inbox_client_grants SET can_create_task=0",
        "UPDATE inbox_clients SET revoked_at_millis=1",
        "UPDATE notifications SET superseded_at_millis=1",
        "UPDATE producer_action_connections SET disabled_at_millis=1",
    ] {
        let (f, provider) = setup(Mode::Accepted).await;
        admit(&f, "race", OP, false).await;
        f.secrets.0.lock().unwrap().before_get_sql = Some((f.path.clone(), sql.into()));
        let mut worker = ActionDispatcher::new(f.db.clone(), f.secrets.clone()).unwrap();
        assert_eq!(worker.tick().await.unwrap().posted, 0);
        assert!(provider.state.lock().unwrap().posts.is_empty());
        assert_eq!(
            f.scalar("SELECT count(*) FROM consumer_action_outbox")
                .await,
            0
        );
    }
}

#[tokio::test]
async fn two_workers_never_claim_the_same_mutation_twice() {
    let (f, provider) = setup(Mode::Accepted).await;
    let id = admit(&f, "two-workers", OP, false).await;
    let mut one = ActionDispatcher::new(f.db.clone(), f.secrets.clone()).unwrap();
    let mut two = ActionDispatcher::new(f.db.clone(), f.secrets.clone()).unwrap();
    let (a, b) = tokio::join!(one.tick(), two.tick());
    assert!(a.is_ok() && b.is_ok());
    assert_eq!(provider.state.lock().unwrap().posts.len(), 1);
    assert_eq!(receipt(&f, id, OP).await["state"], "accepted");
}

#[tokio::test]
async fn result_or_cleanup_commit_failure_reconciles_get_without_reapplying() {
    for sql in [
        "CREATE TRIGGER reject_result BEFORE UPDATE ON consumer_actions WHEN NEW.state='accepted' BEGIN SELECT RAISE(ABORT,'fixture'); END;",
        "CREATE TRIGGER reject_cleanup BEFORE INSERT ON telegram_cleanup_requests BEGIN SELECT RAISE(ABORT,'fixture'); END;",
    ] {
        let (f, provider) = setup(Mode::Accepted).await;
        let id = admit(&f, "commit", OP, false).await;
        f.sql(sql).await;
        let mut worker = ActionDispatcher::new(f.db.clone(), f.secrets.clone()).unwrap();
        assert!(worker.tick().await.is_err());
        assert_eq!(receipt(&f, id, OP).await["state"], "dispatching");
        assert_eq!(
            f.scalar("SELECT count(*) FROM notifications WHERE superseded_at_millis IS NOT NULL")
                .await,
            0
        );
        f.sql("DROP TRIGGER IF EXISTS reject_result;DROP TRIGGER IF EXISTS reject_cleanup;")
            .await;
        worker.recover().await.unwrap();
        worker.tick().await.unwrap();
        assert_eq!(receipt(&f, id, OP).await["state"], "accepted");
        assert_eq!(provider.state.lock().unwrap().posts.len(), 1);
        assert_eq!(provider.state.lock().unwrap().applied.len(), 1);
    }
}

#[tokio::test]
async fn stop_drains_started_dispatch_before_returning() {
    let (f, provider) = setup(Mode::Accepted).await;
    let id = admit(&f, "drain", OP, false).await;
    let gate = Arc::new(tokio::sync::Notify::new());
    let entered = {
        let mut source = provider.state.lock().unwrap();
        source.gate = Some(gate.clone());
        source.entered.clone()
    };
    let worker = ActionDispatcher::new(f.db.clone(), f.secrets.clone()).unwrap();
    let (stop, rx) = tokio::sync::watch::channel(false);
    let task = tokio::spawn(worker.run(rx));
    tokio::time::timeout(std::time::Duration::from_secs(5), entered.notified())
        .await
        .unwrap();
    stop.send(true).unwrap();
    gate.notify_one();
    tokio::time::timeout(std::time::Duration::from_secs(10), task)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(receipt(&f, id, OP).await["state"], "accepted");
    assert_eq!(provider.state.lock().unwrap().posts.len(), 1);
}
