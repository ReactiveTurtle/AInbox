//! Loopback HTTP correlation proof: no database, native sessions, model or Telegram.
use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex},
};

use ainbox::opencode::{AnchorRejection, AnchoredCompletion, OpenCodeClient, ReadError};
use axum::{
    Json, Router,
    extract::{Request, State},
    http::{Method, StatusCode},
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};
use tokio::{net::TcpListener, task::JoinHandle};

const SESSION: &str = "ses_selected";
const ANCHOR: &str = "msg_upload";

struct Reply {
    path: String,
    status: StatusCode,
    body: Value,
}

impl Reply {
    fn json(path: impl Into<String>, body: Value) -> Self {
        Self {
            path: path.into(),
            status: StatusCode::OK,
            body,
        }
    }
}

#[derive(Default)]
struct Fixture {
    replies: HashMap<String, VecDeque<Reply>>,
    requests: Vec<String>,
    unexpected: Vec<String>,
    authorization: Option<String>,
}

async fn respond(State(state): State<Arc<Mutex<Fixture>>>, request: Request) -> Response {
    let mut fixture = state.lock().unwrap();
    let path = request.uri().to_string();
    fixture.requests.push(path.clone());
    let authorization = request
        .headers()
        .get("authorization")
        .map(|value| value.to_str().unwrap().to_owned());
    if request.method() != Method::GET || authorization != fixture.authorization {
        fixture.unexpected.push(path);
        return StatusCode::FORBIDDEN.into_response();
    }
    match fixture.replies.get_mut(&path).and_then(VecDeque::pop_front) {
        Some(reply) => (reply.status, Json(reply.body)).into_response(),
        None => {
            fixture.unexpected.push(path);
            StatusCode::NOT_FOUND.into_response()
        }
    }
}

struct Server {
    origin: String,
    fixture: Arc<Mutex<Fixture>>,
    task: JoinHandle<()>,
}

impl Server {
    async fn new(replies: Vec<Reply>, authorization: Option<&str>) -> Self {
        let fixture = Arc::new(Mutex::new(Fixture {
            authorization: authorization.map(str::to_owned),
            ..Fixture::default()
        }));
        for reply in replies {
            fixture
                .lock()
                .unwrap()
                .replies
                .entry(reply.path.clone())
                .or_default()
                .push_back(reply);
        }
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let app = Router::new().fallback(respond).with_state(fixture.clone());
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self {
            origin,
            fixture,
            task,
        }
    }

    fn client(&self) -> OpenCodeClient {
        OpenCodeClient::new(&self.origin, None).unwrap()
    }

    fn assert_done(&self) {
        let fixture = self.fixture.lock().unwrap();
        assert!(fixture.unexpected.is_empty(), "{:?}", fixture.unexpected);
        assert!(fixture.replies.values().all(VecDeque::is_empty));
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn snapshot(session: &str, updated: i64) -> Value {
    json!({"data": {"id": session, "time": {"updated": updated, "busy": 1, "idle": 20}}})
}

fn page(messages: Vec<Value>, next: Option<&str>) -> Value {
    json!({"data": messages, "cursor": {"next": next, "previous": null}})
}

fn idle(id: &str, outcome: &str) -> Value {
    json!({"type": "idle", "id": id, "outcome": outcome, "time": {"created": 20}})
}

fn final_reply(id: &str, text: &str) -> Value {
    json!({"type": "assistant", "id": id,
    "time": {"created": 10, "completed": 11}, "finish": "stop",
    "content": [
        {"type": "reasoning", "text": "PRIVATE REASONING"},
        {"type": "tool", "state": {"status": "completed", "content": "PRIVATE TOOL"}},
        {"type": "text", "text": text}
    ]})
}

fn anchor(id: &str, running: bool) -> Value {
    let mut raw = json!({"type": "assistant", "id": id,
        "time": {"created": 2, "completed": 3}, "finish": "tool-calls",
        "content": [{"type": "tool", "id": "call_upload", "name": "shell",
            "state": {"status": "completed", "content": "PRIVATE UPLOAD OUTPUT"}}]});
    if running {
        raw["finish"] = Value::Null;
        raw["time"]["completed"] = Value::Null;
        raw["content"][0]["state"]["status"] = "running".into();
    }
    raw
}

fn steps(session: &str, messages: Vec<Value>) -> Vec<Reply> {
    vec![
        Reply::json("/api/info", json!({"version": "2.2.7"})),
        Reply::json(format!("/api/session/{session}"), snapshot(session, 30)),
        Reply::json(
            format!("/api/session/{session}/message?limit=50&order=desc"),
            page(messages, None),
        ),
        Reply::json(format!("/api/session/{session}"), snapshot(session, 30)),
    ]
}

fn ready(result: AnchoredCompletion, idle_id: &str, message: &str, text: &str) {
    let AnchoredCompletion::Ready(completion) = result else {
        panic!("expected a completed binding, got {result:?}");
    };
    assert_eq!(completion.idle_message_id, idle_id);
    assert_eq!(completion.message_id, message);
    assert_eq!(completion.text, text);
    assert!(!completion.text.contains("PRIVATE"));
}

fn rejected(result: AnchoredCompletion, reason: AnchorRejection, idle: Option<&str>) {
    let AnchoredCompletion::Rejected {
        reason: actual,
        idle_message_id,
    } = result
    else {
        panic!("expected rejected binding, got {result:?}");
    };
    assert_eq!(actual, reason);
    assert_eq!(idle_message_id.as_deref(), idle);
}

#[tokio::test]
async fn selects_exact_completion_and_preserves_text_without_forwarding_tool_data() {
    let text = "  Готово.\n\nПроверено без служебной ссылки.  ";
    let server = Server::new(
        steps(
            SESSION,
            vec![
                idle("msg_idle", "succeeded"),
                final_reply("msg_final", text),
                anchor(ANCHOR, false),
            ],
        ),
        None,
    )
    .await;
    ready(
        server
            .client()
            .completion_for_anchor(SESSION, ANCHOR)
            .await
            .unwrap(),
        "msg_idle",
        "msg_final",
        text,
    );
    server.assert_done();
}

#[tokio::test]
async fn late_poll_and_new_client_still_select_original_execution_not_latest_or_busy() {
    for busy in [false, true] {
        let mut messages = vec![
            idle("msg_new_idle", "succeeded"),
            final_reply("msg_new_final", "Not the selected result"),
            json!({"type": "user", "id": "msg_new_input"}),
            idle("msg_original_idle", "succeeded"),
            final_reply("msg_original_final", "Original result"),
            anchor(ANCHOR, false),
        ];
        if busy {
            messages.insert(0, anchor("msg_new_running", true));
        }
        let mut replies = Vec::new();
        for _ in 0..2 {
            replies.extend(steps(SESSION, messages.clone()));
        }
        if busy {
            for reply in &mut replies {
                if reply.path == format!("/api/session/{SESSION}") {
                    reply.body["data"]["time"]["busy"] = 25.into();
                }
            }
        }
        // A newly constructed client models loss of all in-memory selection state.
        let server = Server::new(replies, None).await;
        for _ in 0..2 {
            ready(
                server
                    .client()
                    .completion_for_anchor(SESSION, ANCHOR)
                    .await
                    .unwrap(),
                "msg_original_idle",
                "msg_original_final",
                "Original result",
            );
        }
        server.assert_done();
    }
}

#[tokio::test]
async fn stops_at_first_terminal_even_when_a_later_execution_succeeded() {
    for (outcome, reason) in [
        ("failed", AnchorRejection::ExecutionFailed),
        ("interrupted", AnchorRejection::ExecutionInterrupted),
    ] {
        let server = Server::new(
            steps(
                SESSION,
                vec![
                    idle("msg_later_idle", "succeeded"),
                    final_reply("msg_later", "Must not receive the PNG"),
                    json!({"type": "user", "id": "msg_later_user"}),
                    idle("msg_original_idle", outcome),
                    final_reply("msg_failed_text", "Not deliverable"),
                    anchor(ANCHOR, false),
                ],
            ),
            None,
        )
        .await;
        rejected(
            server
                .client()
                .completion_for_anchor(SESSION, ANCHOR)
                .await
                .unwrap(),
            reason,
            Some("msg_original_idle"),
        );
        server.assert_done();
    }
}

#[tokio::test]
async fn pending_does_not_borrow_older_success_or_assume_an_unfinished_final_is_complete() {
    for running in [true, false] {
        let mut replies = steps(
            SESSION,
            vec![
                final_reply("msg_without_idle", "No terminal yet"),
                anchor(ANCHOR, running),
                idle("msg_old_idle", "succeeded"),
                final_reply("msg_old", "Older successful execution"),
            ],
        );
        for reply in &mut replies {
            if reply.path == format!("/api/session/{SESSION}") {
                reply.body["data"]["time"]["busy"] = 25.into();
            }
        }
        let server = Server::new(replies, None).await;
        assert!(matches!(
            server
                .client()
                .completion_for_anchor(SESSION, ANCHOR)
                .await
                .unwrap(),
            AnchoredCompletion::Pending
        ));
        server.assert_done();
    }
}

#[tokio::test]
async fn stable_idle_snapshot_without_a_terminal_is_not_indefinite_pending() {
    for busy in [json!(1), Value::Null] {
        let mut replies = steps(
            SESSION,
            vec![
                final_reply("msg_without_idle", "The terminal is missing from history"),
                anchor(ANCHOR, false),
            ],
        );
        for reply in &mut replies {
            if reply.path == format!("/api/session/{SESSION}") {
                reply.body["data"]["time"]["busy"] = busy.clone();
            }
        }
        let server = Server::new(replies, None).await;
        rejected(
            server
                .client()
                .completion_for_anchor(SESSION, ANCHOR)
                .await
                .unwrap(),
            AnchorRejection::AmbiguousHistory,
            None,
        );
        server.assert_done();
    }
}

#[tokio::test]
async fn missing_anchor_is_explicit_not_a_fallback_to_latest_completion() {
    let server = Server::new(
        steps(
            SESSION,
            vec![
                idle("msg_idle", "succeeded"),
                final_reply("msg_final", "Unrelated result"),
                anchor("msg_other_upload", false),
            ],
        ),
        None,
    )
    .await;
    rejected(
        server
            .client()
            .completion_for_anchor(SESSION, ANCHOR)
            .await
            .unwrap(),
        AnchorRejection::MissingAnchor,
        None,
    );
    server.assert_done();
}

#[tokio::test]
async fn refuses_non_tool_or_invalid_anchor_and_incomplete_tool_after_terminal() {
    let mut missing_tool_id = anchor(ANCHOR, false);
    missing_tool_id["content"][0]["id"] = Value::Null;
    let mut failed_assistant = anchor(ANCHOR, false);
    failed_assistant["error"] = json!({"message": "PRIVATE"});
    let mut streaming = anchor(ANCHOR, true);
    streaming["content"][0]["state"]["status"] = "streaming".into();
    for raw in [
        json!({"type": "user", "id": ANCHOR}),
        final_reply(ANCHOR, "Not an upload tool message"),
        anchor(ANCHOR, true),
        missing_tool_id,
        failed_assistant,
        streaming,
    ] {
        let server = Server::new(
            steps(
                SESSION,
                vec![
                    idle("msg_idle", "succeeded"),
                    final_reply("msg_final", "Not enough to validate the anchor"),
                    raw,
                ],
            ),
            None,
        )
        .await;
        rejected(
            server
                .client()
                .completion_for_anchor(SESSION, ANCHOR)
                .await
                .unwrap(),
            AnchorRejection::InvalidAnchor,
            Some("msg_idle"),
        );
        server.assert_done();
    }
}

#[tokio::test]
async fn does_not_replace_empty_incomplete_failed_or_nonfinal_last_assistant_with_older_text() {
    let mut incomplete = final_reply("msg_last", "Incomplete");
    incomplete["time"]["completed"] = Value::Null;
    let mut failed = final_reply("msg_last", "Failed");
    failed["error"] = json!({"message": "PRIVATE"});
    let mut negative_time = final_reply("msg_last", "Invalid timestamp");
    negative_time["time"]["completed"] = (-1).into();
    for raw in [
        final_reply("msg_last", "  \n "),
        incomplete,
        failed,
        negative_time,
        anchor("msg_last", false),
    ] {
        let server = Server::new(
            steps(
                SESSION,
                vec![
                    idle("msg_idle", "succeeded"),
                    raw,
                    final_reply(
                        "msg_older",
                        "Older text must not replace the last assistant",
                    ),
                    anchor(ANCHOR, false),
                ],
            ),
            None,
        )
        .await;
        rejected(
            server
                .client()
                .completion_for_anchor(SESSION, ANCHOR)
                .await
                .unwrap(),
            AnchorRejection::NoFinalReply,
            Some("msg_idle"),
        );
        server.assert_done();
    }
}

#[tokio::test]
async fn refuses_steering_removed_boundaries_compaction_and_unknown_history_kinds() {
    for kind in ["user", "synthetic", "compaction", "future-kind"] {
        for terminated in [true, false] {
            let mut messages = vec![
                final_reply("msg_final", "Cannot prove which execution this belongs to"),
                json!({"type": kind, "id": "msg_ambiguous"}),
                anchor(ANCHOR, false),
            ];
            if terminated {
                messages.insert(0, idle("msg_idle", "succeeded"));
            }
            let server = Server::new(steps(SESSION, messages), None).await;
            rejected(
                server
                    .client()
                    .completion_for_anchor(SESSION, ANCHOR)
                    .await
                    .unwrap(),
                AnchorRejection::AmbiguousHistory,
                terminated.then_some("msg_idle"),
            );
            server.assert_done();
        }
    }
}

#[tokio::test]
async fn follows_encoded_cursor_and_keeps_nearest_idle_and_final_across_pages() {
    let mut replies = steps(
        SESSION,
        vec![
            idle("msg_later_idle", "succeeded"),
            final_reply("msg_later", "Later result"),
            idle("msg_own_idle", "succeeded"),
        ],
    );
    replies[2].body["cursor"]["next"] = "older +/&".into();
    replies.insert(
        3,
        Reply::json(
            format!("/api/session/{SESSION}/message?limit=50&cursor=older+%2B%2F%26"),
            page(
                vec![
                    final_reply("msg_own", "Selected result"),
                    anchor(ANCHOR, false),
                ],
                None,
            ),
        ),
    );
    let server = Server::new(replies, None).await;
    ready(
        server
            .client()
            .completion_for_anchor(SESSION, ANCHOR)
            .await
            .unwrap(),
        "msg_own_idle",
        "msg_own",
        "Selected result",
    );
    server.assert_done();
}

#[tokio::test]
async fn concurrent_sessions_on_same_origin_keep_exact_addresses() {
    let mut replies = Vec::new();
    for (session, upload, answer, terminal) in [
        ("ses_a", "msg_upload_a", "msg_answer_a", "msg_idle_a"),
        ("ses_b", "msg_upload_b", "msg_answer_b", "msg_idle_b"),
    ] {
        replies.extend(steps(
            session,
            vec![
                idle(terminal, "succeeded"),
                final_reply(answer, session),
                anchor(upload, false),
            ],
        ));
    }
    let server = Server::new(replies, None).await;
    let client = server.client();
    let (a, b) = tokio::join!(
        client.completion_for_anchor("ses_a", "msg_upload_a"),
        client.completion_for_anchor("ses_b", "msg_upload_b"),
    );
    ready(a.unwrap(), "msg_idle_a", "msg_answer_a", "ses_a");
    ready(b.unwrap(), "msg_idle_b", "msg_answer_b", "ses_b");
    server.assert_done();
}

#[tokio::test]
async fn rejects_snapshot_changes_and_revert_without_returning_a_partial_result() {
    for after in [
        snapshot(SESSION, 31),
        json!({"data": {"id": SESSION, "time": {"updated": 30, "busy": 21, "idle": 20}}}),
        json!({"data": {"id": SESSION, "time": {"updated": 30, "busy": 1, "idle": 20},
            "revert": {"messageID": ANCHOR}}}),
    ] {
        let mut replies = steps(
            SESSION,
            vec![
                idle("msg_idle", "succeeded"),
                final_reply("msg_final", "Do not publish this partial snapshot"),
                anchor(ANCHOR, false),
            ],
        );
        replies[3].body = after;
        let server = Server::new(replies, None).await;
        assert!(matches!(
            server.client().completion_for_anchor(SESSION, ANCHOR).await,
            Err(ReadError::ChangedObservation)
        ));
        server.assert_done();
    }
    let mut state = snapshot(SESSION, 30);
    state["data"]["revert"] = json!({"messageID": ANCHOR});
    let server = Server::new(
        vec![
            Reply::json("/api/info", json!({"version": "2.2.7"})),
            Reply::json(format!("/api/session/{SESSION}"), state),
        ],
        None,
    )
    .await;
    rejected(
        server
            .client()
            .completion_for_anchor(SESSION, ANCHOR)
            .await
            .unwrap(),
        AnchorRejection::AmbiguousHistory,
        None,
    );
    server.assert_done();
}

#[tokio::test]
async fn validates_session_response_identity_and_input_ids_before_any_history_read() {
    let server = Server::new(Vec::new(), None).await;
    assert!(matches!(
        server
            .client()
            .completion_for_anchor("ses_a/../b", ANCHOR)
            .await,
        Err(ReadError::InvalidSession)
    ));
    assert!(matches!(
        server
            .client()
            .completion_for_anchor(SESSION, "msg_a?session=other")
            .await,
        Err(ReadError::InvalidMessage)
    ));
    server.assert_done();
    let server = Server::new(
        vec![
            Reply::json("/api/info", json!({"version": "2.2.7"})),
            Reply::json(format!("/api/session/{SESSION}"), snapshot("ses_other", 30)),
        ],
        None,
    )
    .await;
    assert!(matches!(
        server.client().completion_for_anchor(SESSION, ANCHOR).await,
        Err(ReadError::InconsistentReply)
    ));
    server.assert_done();
}

#[tokio::test]
async fn authentication_http_failures_and_bad_version_do_not_become_missing_anchor() {
    let server = Server::new(
        steps(
            SESSION,
            vec![
                idle("msg_idle", "succeeded"),
                final_reply("msg_final", "Authorized result"),
                anchor(ANCHOR, false),
            ],
        ),
        Some("Basic b3BlbmNvZGU6dGVzdA=="),
    )
    .await;
    let client = OpenCodeClient::new(&server.origin, Some("test")).unwrap();
    ready(
        client.completion_for_anchor(SESSION, ANCHOR).await.unwrap(),
        "msg_idle",
        "msg_final",
        "Authorized result",
    );
    server.assert_done();
    for status in [401, 403, 404, 503] {
        let server = Server::new(
            vec![
                Reply::json("/api/info", json!({"version": "2.2.7"})),
                Reply::json(format!("/api/session/{SESSION}"), snapshot(SESSION, 30)),
                Reply {
                    path: format!("/api/session/{SESSION}/message?limit=50&order=desc"),
                    status: StatusCode::from_u16(status).unwrap(),
                    body: json!({"message": "PRIVATE BODY"}),
                },
            ],
            None,
        )
        .await;
        let error = server
            .client()
            .completion_for_anchor(SESSION, ANCHOR)
            .await
            .unwrap_err();
        assert!(matches!(error, ReadError::Http(code) if code.as_u16() == status));
        assert!(!error.to_string().contains("PRIVATE"));
        server.assert_done();
    }
    let server = Server::new(
        vec![Reply::json("/api/info", json!({"version": "1.9.9"}))],
        None,
    )
    .await;
    assert!(matches!(
        server.client().completion_for_anchor(SESSION, ANCHOR).await,
        Err(ReadError::UnsupportedVersion)
    ));
    server.assert_done();
}

#[tokio::test]
async fn repeated_cursor_duplicate_ids_and_invalid_outcome_are_errors_not_success() {
    let first_path = format!("/api/session/{SESSION}/message?limit=50&order=desc");
    let cursor_path = format!("/api/session/{SESSION}/message?limit=50&cursor=repeat");
    let server = Server::new(
        vec![
            Reply::json("/api/info", json!({"version": "2.2.7"})),
            Reply::json(format!("/api/session/{SESSION}"), snapshot(SESSION, 30)),
            Reply::json(&first_path, page(vec![], Some("repeat"))),
            Reply::json(&cursor_path, page(vec![], Some("repeat"))),
        ],
        None,
    )
    .await;
    assert!(matches!(
        server.client().completion_for_anchor(SESSION, ANCHOR).await,
        Err(ReadError::RepeatedCursor)
    ));
    server.assert_done();
    for messages in [
        vec![
            idle("msg_duplicate", "succeeded"),
            idle("msg_duplicate", "succeeded"),
        ],
        vec![idle("msg_idle", "future-outcome")],
        vec![json!({"type": "assistant", "id": "invalid"})],
        vec![
            idle("msg_idle", "succeeded"),
            json!({"type": "assistant", "id": "msg_malformed"}),
        ],
    ] {
        let server = Server::new(
            vec![
                Reply::json("/api/info", json!({"version": "2.2.7"})),
                Reply::json(format!("/api/session/{SESSION}"), snapshot(SESSION, 30)),
                Reply::json(&first_path, page(messages, None)),
            ],
            None,
        )
        .await;
        assert!(matches!(
            server.client().completion_for_anchor(SESSION, ANCHOR).await,
            Err(ReadError::InconsistentReply)
        ));
        server.assert_done();
    }
}

#[tokio::test]
async fn bounded_history_is_not_misreported_as_missing_or_latest_completion() {
    let mut replies = vec![
        Reply::json("/api/info", json!({"version": "2.2.7"})),
        Reply::json(format!("/api/session/{SESSION}"), snapshot(SESSION, 30)),
    ];
    for index in 0..200 {
        let query = if index == 0 {
            "order=desc".to_owned()
        } else {
            format!("cursor=page_{index}")
        };
        replies.push(Reply::json(
            format!("/api/session/{SESSION}/message?limit=50&{query}"),
            page(vec![], Some(&format!("page_{}", index + 1))),
        ));
    }
    let server = Server::new(replies, None).await;
    assert!(matches!(
        server.client().completion_for_anchor(SESSION, ANCHOR).await,
        Err(ReadError::CompletionHistoryLimit)
    ));
    server.assert_done();
}
