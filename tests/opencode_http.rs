use std::{
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    thread::{self, JoinHandle},
    time::Duration,
};

use ainbox::{
    latest_reply::LatestReply,
    opencode::{OpenCodeClient, ReadError},
};
use reqwest::StatusCode;
use serde_json::{Value, json};

struct Step {
    path: &'static str,
    status: u16,
    body: String,
    extra_headers: &'static str,
    content_type: &'static str,
    fragmented: bool,
}

impl Step {
    fn json(path: &'static str, body: Value) -> Self {
        Self {
            path,
            status: 200,
            body: body.to_string(),
            extra_headers: "",
            content_type: "application/json",
            fragmented: false,
        }
    }
}

/// A canned loopback HTTP fixture, not an application server or protocol parser.
fn server(steps: Vec<Step>, authorization: Option<&'static str>) -> (String, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let handle = thread::spawn(move || {
        for step in steps {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            stream
                .set_write_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut reader = BufReader::new(&stream);
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            assert_eq!(line.trim_end(), format!("GET {} HTTP/1.1", step.path));
            let mut seen_auth = None;
            loop {
                line.clear();
                assert_ne!(reader.read_line(&mut line).unwrap(), 0);
                if line == "\r\n" {
                    break;
                }
                if let Some((name, value)) = line.split_once(':')
                    && name.eq_ignore_ascii_case("authorization")
                {
                    seen_auth = Some(value.trim().to_owned());
                }
            }
            assert_eq!(seen_auth.as_deref(), authorization);
            if step.fragmented {
                let mut chunks = Vec::new();
                for chunk in step.body.as_bytes().chunks(7) {
                    write!(chunks, "{:x}\r\n", chunk.len()).unwrap();
                    chunks.extend_from_slice(chunk);
                    chunks.extend_from_slice(b"\r\n");
                }
                chunks.extend_from_slice(b"0\r\n\r\n");
                write!(stream, "HTTP/1.1 {} Fixture\r\nContent-Type: {}\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n{}\r\n",
                    step.status, step.content_type, step.extra_headers).unwrap();
                stream.write_all(&chunks).unwrap();
            } else {
                write!(stream, "HTTP/1.1 {} Fixture\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n{}\r\n{}",
                    step.status, step.content_type, step.body.len(), step.extra_headers, step.body).unwrap();
            }
        }
    });
    (origin, handle)
}

fn info() -> Step {
    Step::json("/api/info", json!({"version": "2.2.7"}))
}

fn page(messages: Value, next: Option<&str>) -> Value {
    json!({"data": messages, "cursor": {"previous": null, "next": next}})
}

fn assistant(id: &str, text: &str, finish: &str) -> Value {
    json!({
        "type": "assistant", "id": id,
        "time": {"created": 1, "completed": 2}, "finish": finish,
        "content": [
            {"type": "reasoning", "text": "PRIVATE REASONING"},
            {"type": "tool", "result": "PRIVATE TOOL OUTPUT"},
            {"type": "text", "text": text}
        ]
    })
}

fn pending_form(session_id: &str) -> Value {
    json!({
        "id": "frm_question", "sessionID": session_id, "title": "Вопросы",
        "metadata": {"kind": "question", "tool": {"messageID": "msg_question", "id": "call_question"}},
        "fields": [{"key": "q0", "type": "string", "title": "Выберите вариант",
            "description": "  Точный текст?\nНе сокращать. ", "required": true,
            "hidden": false, "when": [{"key": "enabled", "op": "eq", "value": true}],
            "options": [{"value": "a", "label": "Первый", "description": "Пояснение"}],
            "custom": true, "minLength": 1, "maxLength": 1000, "pattern": ".*",
            "placeholder": "Текст", "default": "a", "format": "email"}]
    })
}

fn pending_permission(session_id: &str) -> Value {
    json!({
        "id": "per_request", "sessionID": session_id, "action": "shell",
        "resources": ["cargo test", "cargo build"], "save": ["cargo *"],
        "metadata": {"description": "PRIVATE TOOL DATA"}, "message": "Разрешить?",
        "source": {"type": "tool", "messageID": "msg_permission", "id": "call_permission"}
    })
}

fn pending_session() -> Step {
    Step::json(
        "/api/session/ses_selected",
        json!({"data": {"id": "ses_selected"}}),
    )
}

#[tokio::test]
async fn passive_interactions_do_not_wake_an_unloaded_permission_location() {
    let (origin, handle) = server(
        vec![
            info(),
            Step::json("/api/debug/location", json!([])),
            info(),
            Step::json(
                "/api/session/ses_selected",
                json!({"data": {"id": "ses_selected", "location": {"directory": "C:/idle"}}}),
            ),
            Step::json(
                "/api/session/ses_selected/form",
                json!({"data": [pending_form("ses_selected")]}),
            ),
        ],
        None,
    );
    let (observed, items) = OpenCodeClient::new(&origin, None)
        .unwrap()
        .passive_interactions(&["ses_selected".into()])
        .await
        .unwrap();
    assert_eq!(observed, ["ses_selected"]);
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["kind"], "form");
    handle.join().unwrap();
}

#[tokio::test]
async fn passive_interactions_keep_permissions_of_idle_sessions_in_loaded_locations() {
    let (origin, handle) = server(
        vec![
            info(),
            Step::json("/api/debug/location", json!([{"directory": "C:/loaded"}])),
            info(),
            Step::json(
                "/api/session/ses_selected",
                json!({"data": {"id": "ses_selected", "location": {"directory": "C:/loaded"}, "time": {"busy": 1, "idle": 2}}}),
            ),
            Step::json("/api/session/ses_selected/form", json!({"data": []})),
            Step::json(
                "/api/session/ses_selected/permission",
                json!({"data": [pending_permission("ses_selected")]}),
            ),
        ],
        Some("Basic b3BlbmNvZGU6dGVzdA=="),
    );
    let (observed, items) = OpenCodeClient::new(&origin, Some("test"))
        .unwrap()
        .passive_interactions(&["ses_selected".into()])
        .await
        .unwrap();
    assert_eq!(observed, ["ses_selected"]);
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["kind"], "permission");
    assert_eq!(items[0]["sessionID"], "ses_selected");
    assert_eq!(items[0]["source"]["id"], "call_permission");
    handle.join().unwrap();
}

#[tokio::test]
async fn passive_interactions_recheck_locations_after_unload_and_reload() {
    let mut steps = Vec::new();
    for loaded in [true, false, true] {
        steps.extend([
            info(),
            Step::json(
                "/api/debug/location",
                if loaded {
                    json!([{"directory": "C:/selected"}])
                } else {
                    json!([])
                },
            ),
            info(),
            Step::json(
                "/api/session/ses_selected",
                json!({"data": {"id": "ses_selected", "location": {"directory": "C:/selected"}}}),
            ),
            Step::json("/api/session/ses_selected/form", json!({"data": []})),
        ]);
        if loaded {
            steps.push(Step::json(
                "/api/session/ses_selected/permission",
                json!({"data": [pending_permission("ses_selected")]}),
            ));
        }
    }
    let (origin, handle) = server(steps, None);
    let client = OpenCodeClient::new(&origin, None).unwrap();
    for loaded in [true, false, true] {
        let (observed, items) = client
            .passive_interactions(&["ses_selected".into()])
            .await
            .unwrap();
        assert_eq!(observed, ["ses_selected"]);
        assert_eq!(items.len(), usize::from(loaded));
    }
    handle.join().unwrap();
}

#[tokio::test]
async fn passive_interactions_do_not_turn_failed_or_malformed_locations_into_empty_snapshots() {
    for body in [
        json!({}),
        json!([{}]),
        json!([{"directory": ""}]),
        json!(null),
    ] {
        let (origin, handle) = server(vec![info(), Step::json("/api/debug/location", body)], None);
        assert!(
            OpenCodeClient::new(&origin, None)
                .unwrap()
                .passive_interactions(&["ses_selected".into()])
                .await
                .is_err()
        );
        handle.join().unwrap();
    }
    for status in [401, 403, 404, 503] {
        let (origin, handle) = server(
            vec![
                info(),
                Step {
                    path: "/api/debug/location",
                    status,
                    body: "PRIVATE".into(),
                    extra_headers: "",
                    content_type: "application/json",
                    fragmented: false,
                },
            ],
            None,
        );
        let error = OpenCodeClient::new(&origin, None)
            .unwrap()
            .passive_interactions(&["ses_selected".into()])
            .await
            .unwrap_err();
        assert!(matches!(error, ReadError::Http(code) if code.as_u16() == status));
        assert!(!error.to_string().contains("PRIVATE"));
        handle.join().unwrap();
    }
}

#[tokio::test]
async fn passive_interactions_preserve_unread_session_state_without_a_known_location() {
    let (origin, handle) = server(
        vec![
            info(),
            Step::json("/api/debug/location", json!([])),
            info(),
            pending_session(),
        ],
        None,
    );
    let (observed, items) = OpenCodeClient::new(&origin, None)
        .unwrap()
        .passive_interactions(&["ses_selected".into()])
        .await
        .unwrap();
    assert!(observed.is_empty() && items.is_empty());
    handle.join().unwrap();
}

fn observation_session(revision: i64, busy: bool, managed: bool) -> Value {
    json!({"data": {"id": "ses_selected", "title": "TodoGraph is only a title, not ownership",
        "metadata": if managed { json!({"ainbox": {"createdBy": "todograph"}}) } else { json!({}) },
        "time": {"updated": revision, "busy": if busy { 20 } else { 1 }, "idle": 10}}})
}

#[tokio::test]
async fn observation_preserves_the_current_idle_and_exact_final_answer() {
    let state = observation_session(30, false, false);
    let (origin, handle) = server(
        vec![
            info(),
            Step::json("/api/session/ses_selected", state.clone()),
            Step::json(
                "/api/session/ses_selected/message?limit=50&order=desc",
                page(
                    json!([
                        {"type":"idle", "id":"msg_idle", "outcome":"succeeded"},
                        assistant("msg_answer", "  Точный итог\n", "stop"),
                    ]),
                    None,
                ),
            ),
            Step::json("/api/session/ses_selected", state),
        ],
        None,
    );
    let observed = OpenCodeClient::new(&origin, None)
        .unwrap()
        .observe_session("ses_selected")
        .await
        .unwrap();
    assert!(!observed.created_by_todograph); // A title never suppresses a user session.
    let completion = observed.completion.unwrap();
    assert_eq!(completion.idle_message_id, "msg_idle");
    assert_eq!(completion.message_id, "msg_answer");
    assert_eq!(completion.text, "  Точный итог\n");
    handle.join().unwrap();
}

#[tokio::test]
async fn child_completions_are_excluded_but_questions_and_permissions_still_arrive() {
    for nested in [false, true] {
        let mut state = observation_session(30, false, false);
        state["data"]["parentID"] = json!("ses_parent");
        let mut parent = json!({"data":{"id":"ses_parent", "time":{"updated":1}}});
        if nested {
            parent["data"]["parentID"] = json!("ses_grandparent");
        }
        let mut steps = vec![
            info(),
            Step::json("/api/session/ses_selected", state.clone()),
            Step::json("/api/session/ses_parent", parent),
        ];
        if nested {
            steps.push(Step::json(
                "/api/session/ses_grandparent",
                json!({"data":{"id":"ses_grandparent", "time":{"updated":1}}}),
            ));
        }
        // A message-history read here fails the exact HTTP fixture. No child
        // final/previous turn is fetched merely to decide it must not be sent.
        steps.extend([
            Step::json("/api/session/ses_selected", state),
            info(),
            Step::json("/api/debug/location", json!([{"directory":"C:/child"}])),
            info(),
            Step::json(
                "/api/session/ses_selected",
                json!({"data":{"id":"ses_selected", "parentID":"ses_parent",
                    "location":{"directory":"C:/child"}, "time":{"busy":1,"idle":2}}}),
            ),
            Step::json(
                "/api/session/ses_selected/form",
                json!({"data":[pending_form("ses_selected")]}),
            ),
            Step::json(
                "/api/session/ses_selected/permission",
                json!({"data":[pending_permission("ses_selected")]}),
            ),
        ]);
        let (origin, handle) = server(steps, Some("Basic b3BlbmNvZGU6dGVzdA=="));
        let client = OpenCodeClient::new(&origin, Some("test")).unwrap();
        let observed = client.observe_session("ses_selected").await.unwrap();
        assert!(observed.completion.is_none());
        assert!(!observed.created_by_todograph); // Child is not a fake managed owner.
        let (sessions, requests) = client
            .passive_interactions(&["ses_selected".into()])
            .await
            .unwrap();
        assert_eq!(sessions, ["ses_selected"]);
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[0]["kind"], "form");
        assert_eq!(requests[0]["id"], "frm_question");
        assert_eq!(requests[1]["kind"], "permission");
        assert_eq!(requests[1]["id"], "per_request");
        assert!(
            requests
                .iter()
                .all(|item| item["sessionID"] == "ses_selected")
        );
        handle.join().unwrap();
    }
}

#[tokio::test]
async fn observation_suppresses_todograph_and_hides_old_results_while_busy() {
    for (busy, managed) in [(true, false), (false, true)] {
        let state = observation_session(30, busy, managed);
        let (origin, handle) = server(
            vec![
                info(),
                Step::json("/api/session/ses_selected", state.clone()),
                // No final message or tools are read for a managed/running session.
                Step::json("/api/session/ses_selected", state),
            ],
            None,
        );
        let observed = OpenCodeClient::new(&origin, None)
            .unwrap()
            .observe_session("ses_selected")
            .await
            .unwrap();
        assert_eq!(observed.created_by_todograph, managed);
        assert!(observed.completion.is_none());
        handle.join().unwrap();
    }
}

#[tokio::test]
async fn observation_inherits_todograph_provenance_from_the_selected_sessions_parent() {
    let mut state = observation_session(30, false, false);
    state["data"]["parentID"] = json!("ses_parent");
    let (origin, handle) = server(
        vec![
            info(),
            Step::json("/api/session/ses_selected", state.clone()),
            Step::json(
                "/api/session/ses_parent",
                json!({"data":{"id":"ses_parent", "metadata":{"ainbox":{"createdBy":"todograph"}}, "time":{"updated":1}}}),
            ),
            Step::json("/api/session/ses_selected", state),
        ],
        None,
    );
    let observed = OpenCodeClient::new(&origin, None)
        .unwrap()
        .observe_session("ses_selected")
        .await
        .unwrap();
    assert!(observed.created_by_todograph && observed.completion.is_none());
    handle.join().unwrap();
}

#[tokio::test]
async fn observation_rejects_changed_source_without_returning_the_preceding_completion() {
    let (origin, handle) = server(
        vec![
            info(),
            Step::json(
                "/api/session/ses_selected",
                observation_session(30, false, false),
            ),
            Step::json(
                "/api/session/ses_selected/message?limit=50&order=desc",
                page(
                    json!([
                        {"type":"idle", "id":"msg_idle", "outcome":"succeeded"}, assistant("msg_answer", "Старый итог", "stop")
                    ]),
                    None,
                ),
            ),
            Step::json(
                "/api/session/ses_selected",
                observation_session(31, true, false),
            ),
        ],
        None,
    );
    assert!(matches!(
        OpenCodeClient::new(&origin, None)
            .unwrap()
            .observe_session("ses_selected")
            .await,
        Err(ReadError::ChangedObservation)
    ));
    handle.join().unwrap();
}

#[tokio::test]
async fn observation_does_not_borrow_a_previous_turn_for_running_or_failed_work() {
    for messages in [
        json!([{"type":"user"}, {"type":"idle", "id":"msg_old", "outcome":"succeeded"}]),
        json!([assistant("msg_running", "Работаю", "tool-calls"), {"type":"idle", "id":"msg_old", "outcome":"succeeded"}]),
        json!([{"type":"idle", "id":"msg_failed", "outcome":"failed"}, assistant("msg_old", "Не отправлять", "stop")]),
    ] {
        let state = observation_session(30, false, false);
        let (origin, handle) = server(
            vec![
                info(),
                Step::json("/api/session/ses_selected", state.clone()),
                Step::json(
                    "/api/session/ses_selected/message?limit=50&order=desc",
                    page(messages, None),
                ),
                Step::json("/api/session/ses_selected", state),
            ],
            None,
        );
        assert!(
            OpenCodeClient::new(&origin, None)
                .unwrap()
                .observe_session("ses_selected")
                .await
                .unwrap()
                .completion
                .is_none()
        );
        handle.join().unwrap();
    }
}

#[tokio::test]
async fn pending_reader_preserves_forms_permissions_and_original_tool_links() {
    let mut form = pending_form("ses_selected");
    form["fields"].as_array_mut().unwrap().extend([
        json!({"key": "n", "type": "number", "minimum": "-Infinity", "maximum": "Infinity", "default": "NaN"}),
        json!({"key": "i", "type": "integer", "minimum": 0, "maximum": 10, "default": 2}),
        json!({"key": "b", "type": "boolean", "default": false}),
        json!({"key": "m", "type": "multiselect", "options": [{"value": "a", "label": "A"}],
            "minItems": 0, "maxItems": 2, "custom": false, "default": ["a"],
            "when": [{"key": "i", "op": "neq", "value": 3}, {"key": "q0", "op": "eq", "value": "a"}]}),
        // No request to this display-only URL is allowed by the fixture.
        json!({"key": "e", "type": "external", "url": "http://127.0.0.1:1/do-not-fetch", "title": "Внешняя форма"}),
    ]);
    let permission = pending_permission("ses_selected");
    let (origin, handle) = server(
        vec![
            info(),
            pending_session(),
            Step::json(
                "/api/session/ses_selected/form",
                json!({"data": [form.clone()]}),
            ),
            Step::json(
                "/api/session/ses_selected/permission",
                json!({"data": [permission.clone()]}),
            ),
        ],
        Some("Basic b3BlbmNvZGU6dGVzdA=="),
    );
    let pending = OpenCodeClient::new(&origin, Some("test"))
        .unwrap()
        .pending_requests("ses_selected")
        .await
        .unwrap();
    assert_eq!(
        serde_json::to_value(pending).unwrap(),
        json!({
            "sessionId": "ses_selected", "forms": [form], "permissions": [permission]
        })
    );
    handle.join().unwrap();
}

#[tokio::test]
async fn pending_reader_keeps_parallel_sessions_separate() {
    let mut steps = Vec::new();
    for (session, session_path, form_path, permission_path) in [
        (
            "ses_selected",
            "/api/session/ses_selected",
            "/api/session/ses_selected/form",
            "/api/session/ses_selected/permission",
        ),
        (
            "ses_other",
            "/api/session/ses_other",
            "/api/session/ses_other/form",
            "/api/session/ses_other/permission",
        ),
    ] {
        steps.extend([
            info(),
            Step::json(session_path, json!({"data": {"id": session}})),
            Step::json(form_path, json!({"data": [pending_form(session)]})),
            Step::json(
                permission_path,
                json!({"data": [pending_permission(session)]}),
            ),
        ]);
    }
    let (origin, handle) = server(steps, None);
    let client = OpenCodeClient::new(&origin, None).unwrap();
    for session in ["ses_selected", "ses_other"] {
        let pending = client.pending_requests(session).await.unwrap();
        assert_eq!(pending.session_id, session);
        assert_eq!(pending.forms[0].session_id, session);
        assert_eq!(pending.permissions[0].session_id, session);
    }
    handle.join().unwrap();
}

#[tokio::test]
async fn pending_reader_accepts_an_explicit_empty_snapshot() {
    let (origin, handle) = server(
        vec![
            info(),
            pending_session(),
            Step::json("/api/session/ses_selected/form", json!({"data": []})),
            Step::json("/api/session/ses_selected/permission", json!({"data": []})),
        ],
        None,
    );
    let pending = OpenCodeClient::new(&origin, None)
        .unwrap()
        .pending_requests("ses_selected")
        .await
        .unwrap();
    assert!(pending.forms.is_empty() && pending.permissions.is_empty());
    handle.join().unwrap();
}

#[tokio::test]
async fn pending_reader_rejects_foreign_or_duplicate_forms_and_ambiguous_keys() {
    let form = pending_form("ses_selected");
    let mut invalid_id = form.clone();
    invalid_id["id"] = json!("frm_../foreign");
    let mut empty_fields = form.clone();
    empty_fields["fields"] = json!([]);
    let mut duplicate_keys = form.clone();
    duplicate_keys["fields"] = json!([form["fields"][0].clone(), form["fields"][0].clone()]);
    for forms in [
        json!([pending_form("ses_other")]),
        json!([form.clone(), form]),
        json!([invalid_id]),
        json!([empty_fields]),
        json!([duplicate_keys]),
    ] {
        let (origin, handle) = server(
            vec![
                info(),
                pending_session(),
                Step::json("/api/session/ses_selected/form", json!({"data": forms})),
            ],
            None,
        );
        let error = OpenCodeClient::new(&origin, None)
            .unwrap()
            .pending_requests("ses_selected")
            .await
            .unwrap_err();
        assert!(matches!(error, ReadError::InconsistentPendingRequests));
        assert!(!error.to_string().contains("ses_other"));
        handle.join().unwrap();
    }
}

#[tokio::test]
async fn pending_reader_rejects_foreign_or_duplicate_permissions_without_partial_results() {
    let permission = pending_permission("ses_selected");
    let mut invalid_id = permission.clone();
    invalid_id["id"] = json!("per/foreign");
    for permissions in [
        json!([pending_permission("ses_other")]),
        json!([permission.clone(), permission]),
        json!([invalid_id]),
    ] {
        let (origin, handle) = server(
            vec![
                info(),
                pending_session(),
                Step::json(
                    "/api/session/ses_selected/form",
                    json!({"data": [pending_form("ses_selected")]}),
                ),
                Step::json(
                    "/api/session/ses_selected/permission",
                    json!({"data": permissions}),
                ),
            ],
            None,
        );
        assert!(matches!(
            OpenCodeClient::new(&origin, None)
                .unwrap()
                .pending_requests("ses_selected")
                .await,
            Err(ReadError::InconsistentPendingRequests)
        ));
        handle.join().unwrap();
    }
}

#[tokio::test]
async fn pending_reader_rejects_malformed_envelopes_and_unknown_field_semantics() {
    let mut unknown_type = pending_form("ses_selected");
    unknown_type["fields"][0]["type"] = json!("future-executable-action");
    let mut invalid_options = pending_form("ses_selected");
    invalid_options["fields"][0]["options"] = json!([{"label": "Missing value"}]);
    let mut invalid_condition = pending_form("ses_selected");
    invalid_condition["fields"][0]["when"][0]["op"] = json!("execute");
    let mut missing_key = pending_form("ses_selected");
    missing_key["fields"][0]
        .as_object_mut()
        .unwrap()
        .remove("key");
    for response in [
        json!({}),
        json!({"data": null}),
        json!({"data": [unknown_type]}),
        json!({"data": [invalid_options]}),
        json!({"data": [invalid_condition]}),
        json!({"data": [missing_key]}),
    ] {
        let (origin, handle) = server(
            vec![
                info(),
                pending_session(),
                Step::json("/api/session/ses_selected/form", response),
            ],
            None,
        );
        let error = OpenCodeClient::new(&origin, None)
            .unwrap()
            .pending_requests("ses_selected")
            .await
            .unwrap_err();
        assert!(matches!(&error, ReadError::Transport(error) if error.is_decode()));
        assert!(!error.to_string().contains("PRIVATE"));
        handle.join().unwrap();
    }
}

#[tokio::test]
async fn pending_reader_checks_session_identity_and_version_before_reading_requests() {
    let (origin, handle) = server(
        vec![
            info(),
            Step::json(
                "/api/session/ses_selected",
                json!({"data": {"id": "ses_other"}}),
            ),
        ],
        None,
    );
    assert!(matches!(
        OpenCodeClient::new(&origin, None)
            .unwrap()
            .pending_requests("ses_selected")
            .await,
        Err(ReadError::InconsistentPendingRequests)
    ));
    handle.join().unwrap();
    let (origin, handle) = server(
        vec![Step::json("/api/info", json!({"version": "1.19.6"}))],
        None,
    );
    assert!(matches!(
        OpenCodeClient::new(&origin, None)
            .unwrap()
            .pending_requests("ses_selected")
            .await,
        Err(ReadError::UnsupportedVersion)
    ));
    handle.join().unwrap();
    assert!(matches!(
        OpenCodeClient::new("http://127.0.0.1:1", None)
            .unwrap()
            .pending_requests("ses_selected/../other")
            .await,
        Err(ReadError::InvalidSession)
    ));
}

#[tokio::test]
async fn pending_reader_returns_no_snapshot_on_a_denied_or_failed_permission_read() {
    for status in [401, 403, 404, 503, 302] {
        let (origin, handle) = server(
            vec![
                info(),
                pending_session(),
                Step::json(
                    "/api/session/ses_selected/form",
                    json!({"data": [pending_form("ses_selected")]}),
                ),
                Step {
                    path: "/api/session/ses_selected/permission",
                    status,
                    body: "PRIVATE RESPONSE WITH QUESTION AND CREDENTIAL".into(),
                    extra_headers: "Location: http://127.0.0.1:1/do-not-follow\r\n",
                    content_type: "application/json",
                    fragmented: false,
                },
            ],
            Some("Basic b3BlbmNvZGU6dGVzdA=="),
        );
        let error = OpenCodeClient::new(&origin, Some("test"))
            .unwrap()
            .pending_requests("ses_selected")
            .await
            .unwrap_err();
        assert!(matches!(error, ReadError::Http(code) if code.as_u16() == status));
        assert!(!error.to_string().contains("PRIVATE"));
        handle.join().unwrap();
    }
}

#[test]
fn cli_pending_emits_only_the_explicit_sessions_structured_requests() {
    let form = pending_form("ses_selected");
    let (origin, handle) = server(
        vec![
            info(),
            pending_session(),
            Step::json(
                "/api/session/ses_selected/form",
                json!({"data": [form.clone()]}),
            ),
            Step::json("/api/session/ses_selected/permission", json!({"data": []})),
        ],
        None,
    );
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_ainbox"))
        .args(["pending", &origin, "ses_selected"])
        .env_remove("AINBOX_OPENCODE_PASSWORD")
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(output.stderr.is_empty());
    let actual: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        actual,
        json!({"sessionId": "ses_selected", "forms": [form], "permissions": []})
    );
    handle.join().unwrap();
}

#[test]
fn cli_pending_empty_is_success_not_the_no_final_reply_exit_code() {
    let (origin, handle) = server(
        vec![
            info(),
            pending_session(),
            Step::json("/api/session/ses_selected/form", json!({"data": []})),
            Step::json("/api/session/ses_selected/permission", json!({"data": []})),
        ],
        None,
    );
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_ainbox"))
        .args(["pending", &origin, "ses_selected"])
        .env_remove("AINBOX_OPENCODE_PASSWORD")
        .output()
        .unwrap();
    assert!(output.status.success());
    let actual: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        actual,
        json!({"sessionId": "ses_selected", "forms": [], "permissions": []})
    );
    handle.join().unwrap();
}

#[tokio::test]
async fn reads_across_pages_without_repeating_order_or_leaking_reasoning() {
    let (origin, handle) = server(
        vec![
            info(),
            Step::json(
                "/api/session/ses_selected/message?limit=50&order=desc",
                page(
                    json!([
                        assistant("msg_running", "Still running", "stop"),
                        {"type": "idle", "outcome": "succeeded"}
                    ]),
                    Some("older/+="),
                ),
            ),
            Step::json(
                "/api/session/ses_selected/message?limit=50&cursor=older%2F%2B%3D",
                page(
                    json!([
                        assistant("msg_tool", "Intermediate text", "tool-calls"),
                        assistant("msg_final", "Готово.\nПроверено.", "stop")
                    ]),
                    None,
                ),
            ),
        ],
        Some("Basic b3BlbmNvZGU6dGVzdA=="),
    );

    let actual = OpenCodeClient::new(&origin, Some("test"))
        .unwrap()
        .latest_reply("ses_selected")
        .await
        .unwrap();
    assert_eq!(
        actual,
        Some(LatestReply {
            message_id: "msg_final".into(),
            text: "Готово.\nПроверено.".into(),
        })
    );
    handle.join().unwrap();
}

#[tokio::test]
async fn does_not_accept_unfinished_errored_or_truncated_assistant_text() {
    let mut unfinished = assistant("msg_unfinished", "Not completed", "stop");
    unfinished["time"] = json!({"created": 1});
    let mut errored = assistant("msg_error", "Error output", "stop");
    errored["error"] = json!({"message": "PRIVATE ERROR"});
    let (origin, handle) = server(
        vec![
            info(),
            Step::json(
                "/api/session/ses_selected/message?limit=50&order=desc",
                page(
                    json!([
                        {"type": "idle", "outcome": "succeeded"},
                        unfinished, errored, assistant("msg_length", "Truncated", "length"),
                        {"type": "user", "text": "Boundary"}
                    ]),
                    None,
                ),
            ),
        ],
        None,
    );
    assert!(
        OpenCodeClient::new(&origin, None)
            .unwrap()
            .latest_reply("ses_selected")
            .await
            .unwrap()
            .is_none()
    );
    handle.join().unwrap();
}

#[tokio::test]
async fn rejects_repeated_cursors_instead_of_looping() {
    let (origin, handle) = server(
        vec![
            info(),
            Step::json(
                "/api/session/ses_selected/message?limit=50&order=desc",
                page(json!([]), Some("same")),
            ),
            Step::json(
                "/api/session/ses_selected/message?limit=50&cursor=same",
                page(json!([]), Some("same")),
            ),
        ],
        None,
    );
    assert!(matches!(
        OpenCodeClient::new(&origin, None)
            .unwrap()
            .latest_reply("ses_selected")
            .await,
        Err(ReadError::RepeatedCursor)
    ));
    handle.join().unwrap();
}

#[tokio::test]
async fn handles_denied_access_without_echoing_private_response() {
    let (origin, handle) = server(
        vec![Step {
            path: "/api/info",
            status: 401,
            body: "PRIVATE SERVER RESPONSE".into(),
            extra_headers: "",
            content_type: "application/json",
            fragmented: false,
        }],
        None,
    );
    let error = OpenCodeClient::new(&origin, None)
        .unwrap()
        .latest_reply("ses_selected")
        .await
        .unwrap_err();
    assert!(matches!(error, ReadError::Http(StatusCode::UNAUTHORIZED)));
    assert!(!error.to_string().contains("PRIVATE"));
    handle.join().unwrap();
}

#[tokio::test]
async fn handles_unknown_sessions() {
    let (origin, handle) = server(
        vec![
            info(),
            Step {
                path: "/api/session/ses_missing/message?limit=50&order=desc",
                status: 404,
                body: "{}".into(),
                extra_headers: "",
                content_type: "application/json",
                fragmented: false,
            },
        ],
        None,
    );
    assert!(matches!(
        OpenCodeClient::new(&origin, None)
            .unwrap()
            .latest_reply("ses_missing")
            .await,
        Err(ReadError::Http(StatusCode::NOT_FOUND))
    ));
    handle.join().unwrap();
}

#[tokio::test]
async fn rejects_malformed_page_instead_of_treating_it_as_empty() {
    let (origin, handle) = server(
        vec![
            info(),
            Step::json(
                "/api/session/ses_selected/message?limit=50&order=desc",
                json!({"unexpected": []}),
            ),
        ],
        None,
    );
    let error = OpenCodeClient::new(&origin, None)
        .unwrap()
        .latest_reply("ses_selected")
        .await
        .unwrap_err();
    assert!(matches!(&error, ReadError::Transport(error) if error.is_decode()));
    handle.join().unwrap();
}

#[tokio::test]
async fn does_not_follow_redirects_with_credentials() {
    let (origin, handle) = server(
        vec![Step {
            path: "/api/info",
            status: 302,
            body: "".into(),
            extra_headers: "Location: http://127.0.0.1:1/should-not-be-called\r\n",
            content_type: "application/json",
            fragmented: false,
        }],
        Some("Basic b3BlbmNvZGU6dGVzdA=="),
    );
    assert!(matches!(
        OpenCodeClient::new(&origin, Some("test"))
            .unwrap()
            .latest_reply("ses_selected")
            .await,
        Err(ReadError::Http(StatusCode::FOUND))
    ));
    handle.join().unwrap();
}

#[tokio::test]
async fn does_not_guess_legacy_contracts() {
    let (origin, handle) = server(
        vec![Step::json("/api/info", json!({"version": "1.19.6"}))],
        None,
    );
    assert!(matches!(
        OpenCodeClient::new(&origin, None)
            .unwrap()
            .latest_reply("ses_selected")
            .await,
        Err(ReadError::UnsupportedVersion)
    ));
    handle.join().unwrap();
}

#[test]
fn rejects_unsafe_server_origins() {
    for origin in [
        "http://example.com",
        "http://user:secret@localhost",
        "http://localhost/api",
        "http://localhost/?token=secret",
        "http://localhost/#fragment",
        "file:///tmp/server",
    ] {
        assert!(matches!(
            OpenCodeClient::new(origin, None),
            Err(ReadError::InvalidServer)
        ));
    }
}

#[test]
fn cli_help_and_missing_arguments_have_distinct_exit_codes() {
    let help = std::process::Command::new(env!("CARGO_BIN_EXE_ainbox"))
        .arg("--help")
        .output()
        .unwrap();
    assert!(help.status.success());
    assert!(String::from_utf8(help.stdout).unwrap().contains("Usage:"));
    let missing = std::process::Command::new(env!("CARGO_BIN_EXE_ainbox"))
        .output()
        .unwrap();
    assert_eq!(missing.status.code(), Some(2));
    assert!(missing.stdout.is_empty());
}

#[test]
fn cli_emits_only_the_selected_reply_as_json() {
    let (origin, handle) = server(
        vec![
            info(),
            Step::json(
                "/api/session/ses_selected/message?limit=50&order=desc",
                page(
                    json!([
                        {"type": "idle", "outcome": "succeeded"},
                        assistant("msg_final", "Готово.\nПроверено.", "stop")
                    ]),
                    None,
                ),
            ),
        ],
        None,
    );
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_ainbox"))
        .args([&origin, "ses_selected"])
        .env_remove("AINBOX_OPENCODE_PASSWORD")
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(output.stderr.is_empty());
    let result: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        result,
        json!({
            "sessionId": "ses_selected", "messageId": "msg_final", "text": "Готово.\nПроверено."
        })
    );
    handle.join().unwrap();
}

#[test]
fn cli_uses_exit_code_three_when_no_successful_reply_exists() {
    let (origin, handle) = server(
        vec![
            info(),
            Step::json(
                "/api/session/ses_selected/message?limit=50&order=desc",
                page(json!([]), None),
            ),
        ],
        None,
    );
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_ainbox"))
        .args([&origin, "ses_selected"])
        .env_remove("AINBOX_OPENCODE_PASSWORD")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(3));
    assert!(output.stdout.is_empty());
    handle.join().unwrap();
}

#[tokio::test]
async fn rejects_path_injection_before_network_access() {
    let client = OpenCodeClient::new("http://127.0.0.1:1", None).unwrap();
    for id in [
        "",
        "ses_",
        "../other",
        "ses_x/../other",
        "ses_x?query",
        "ses_x\n",
    ] {
        assert!(matches!(
            client.latest_reply(id).await,
            Err(ReadError::InvalidSession)
        ));
    }
}

const STREAM_PATH: &str = "/api/event?types=session.execution.started&types=session.step.started&types=session.step.ended&types=session.execution.succeeded&types=session.execution.failed&types=session.execution.interrupted";

fn session() -> Step {
    Step::json(
        "/api/session/ses_selected",
        json!({"data": {"id": "ses_selected"}}),
    )
}

fn event(kind: &str, session: &str, seq: u64, extra: Value) -> Value {
    let mut data = json!({"sessionID": session});
    data.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    json!({"id": format!("evt_{seq}"), "created": seq, "type": kind,
        "durable": {"aggregateID": session, "seq": seq, "version": 1}, "data": data})
}

fn events(frames: Vec<Value>) -> Step {
    let mut body = ": heartbeat\r\n\r\n".to_owned();
    for frame in frames {
        // Multiline JSON data and seven-byte HTTP chunks exercise SSE/UTF-8 framing.
        for line in serde_json::to_string_pretty(&frame).unwrap().lines() {
            body.push_str(&format!("data: {line}\r\n"));
        }
        body.push_str("\r\n");
    }
    Step {
        path: STREAM_PATH,
        status: 200,
        body,
        extra_headers: "",
        content_type: "text/event-stream; charset=utf-8",
        fragmented: true,
    }
}

fn connected() -> Value {
    json!({"type": "server.connected", "label": "Подключено"})
}

#[tokio::test]
async fn correlates_stream_completions_by_message_id_despite_a_newer_run_and_duplicates() {
    let (origin, handle) = server(
        vec![
            info(),
            session(),
            events(vec![
                connected(),
                event(
                    "session.step.ended",
                    "ses_other",
                    1,
                    json!({"assistantMessageID":"msg_other", "finish":"stop"}),
                ),
                event("session.execution.succeeded", "ses_other", 2, json!({})),
                event("session.execution.started", "ses_selected", 1, json!({})),
                event(
                    "session.step.ended",
                    "ses_selected",
                    2,
                    json!({"assistantMessageID":"msg_tool", "finish":"tool-calls"}),
                ),
                event("session.step.started", "ses_selected", 3, json!({})),
                event(
                    "session.step.ended",
                    "ses_selected",
                    4,
                    json!({"assistantMessageID":"msg_first", "finish":"stop"}),
                ),
                event("session.execution.succeeded", "ses_selected", 5, json!({})),
                event("session.execution.succeeded", "ses_selected", 5, json!({})),
                event("session.execution.started", "ses_selected", 6, json!({})),
                event(
                    "session.step.ended",
                    "ses_selected",
                    7,
                    json!({"assistantMessageID":"msg_second", "finish":"stop"}),
                ),
                event("session.execution.succeeded", "ses_selected", 8, json!({})),
            ]),
            Step::json(
                "/api/session/ses_selected/message/msg_first",
                json!({"data":assistant("msg_first", "Первый итог", "stop")}),
            ),
            Step::json(
                "/api/session/ses_selected/message/msg_second",
                json!({"data":assistant("msg_second", "Второй итог", "stop")}),
            ),
        ],
        Some("Basic b3BlbmNvZGU6dGVzdA=="),
    );
    let client = OpenCodeClient::new(&origin, Some("test")).unwrap();
    let mut subscription = client.subscribe_completions("ses_selected").await.unwrap();
    let first = subscription.next_reply().await.unwrap();
    assert_eq!(first.event_id, "evt_5");
    assert_eq!(
        first.reply.unwrap(),
        LatestReply {
            message_id: "msg_first".into(),
            text: "Первый итог".into()
        }
    );
    let second = subscription.next_reply().await.unwrap();
    assert_eq!(second.event_id, "evt_8");
    assert_eq!(second.reply.unwrap().message_id, "msg_second");
    handle.join().unwrap();
}

#[tokio::test]
async fn missing_step_does_not_fall_back_to_a_previous_latest_reply() {
    let (origin, handle) = server(
        vec![
            info(),
            session(),
            events(vec![
                connected(),
                event("session.execution.succeeded", "ses_selected", 9, json!({})),
            ]),
        ],
        None,
    );
    let client = OpenCodeClient::new(&origin, None).unwrap();
    let mut subscription = client.subscribe_completions("ses_selected").await.unwrap();
    assert!(matches!(
        subscription.next_reply().await,
        Err(ReadError::MissingCompletionContext)
    ));
    handle.join().unwrap();
}

#[tokio::test]
async fn stream_closure_does_not_return_an_existing_reply() {
    let (origin, handle) = server(
        vec![
            info(),
            session(),
            events(vec![
                connected(),
                event("session.execution.succeeded", "ses_other", 9, json!({})),
            ]),
        ],
        None,
    );
    let client = OpenCodeClient::new(&origin, None).unwrap();
    let mut subscription = client.subscribe_completions("ses_selected").await.unwrap();
    assert!(matches!(
        subscription.next_reply().await,
        Err(ReadError::StreamClosed)
    ));
    handle.join().unwrap();
}

#[tokio::test]
async fn failed_and_interrupted_executions_clear_the_previous_candidate() {
    for outcome in ["session.execution.failed", "session.execution.interrupted"] {
        let (origin, handle) = server(
            vec![
                info(),
                session(),
                events(vec![
                    connected(),
                    event(
                        "session.step.ended",
                        "ses_selected",
                        1,
                        json!({"assistantMessageID":"msg_failed", "finish":"stop"}),
                    ),
                    event(outcome, "ses_selected", 2, json!({})),
                    event("session.execution.succeeded", "ses_selected", 3, json!({})),
                ]),
            ],
            None,
        );
        let client = OpenCodeClient::new(&origin, None).unwrap();
        let mut subscription = client.subscribe_completions("ses_selected").await.unwrap();
        assert!(matches!(
            subscription.next_reply().await,
            Err(ReadError::MissingCompletionContext)
        ));
        handle.join().unwrap();
    }
}

#[tokio::test]
async fn unsupported_finish_has_no_replacement_text() {
    let (origin, handle) = server(
        vec![
            info(),
            session(),
            events(vec![
                connected(),
                event(
                    "session.step.ended",
                    "ses_selected",
                    1,
                    json!({"assistantMessageID":"msg_truncated", "finish":"length"}),
                ),
                event("session.execution.succeeded", "ses_selected", 2, json!({})),
            ]),
        ],
        None,
    );
    let client = OpenCodeClient::new(&origin, None).unwrap();
    let mut subscription = client.subscribe_completions("ses_selected").await.unwrap();
    assert!(subscription.next_reply().await.unwrap().reply.is_none());
    handle.join().unwrap();
}

#[tokio::test]
async fn subscription_checks_that_the_selected_session_exists() {
    let (origin, handle) = server(
        vec![
            info(),
            Step {
                path: "/api/session/ses_selected",
                status: 404,
                body: "{}".into(),
                extra_headers: "",
                content_type: "application/json",
                fragmented: false,
            },
        ],
        None,
    );
    let client = OpenCodeClient::new(&origin, None).unwrap();
    assert!(matches!(
        client.subscribe_completions("ses_selected").await,
        Err(ReadError::Http(StatusCode::NOT_FOUND))
    ));
    handle.join().unwrap();
}

#[test]
fn cli_next_emits_a_new_completion_with_its_event_id() {
    for diagnostics in [false, true] {
        let (origin, handle) = server(
            vec![
                info(),
                session(),
                events(vec![
                    connected(),
                    event(
                        "session.step.ended",
                        "ses_selected",
                        1,
                        json!({"assistantMessageID":"msg_new", "finish":"stop"}),
                    ),
                    event("session.execution.succeeded", "ses_selected", 2, json!({})),
                ]),
                Step::json(
                    "/api/session/ses_selected/message/msg_new",
                    json!({"data":assistant("msg_new", "Новый итог", "stop")}),
                ),
            ],
            None,
        );
        let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_ainbox"));
        command.arg("next");
        if diagnostics {
            command.arg("--diagnostics");
        }
        let output = command
            .args([&origin, "ses_selected"])
            .env_remove("AINBOX_OPENCODE_PASSWORD")
            .output()
            .unwrap();
        assert!(output.status.success());
        let result: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(
            result,
            json!({"eventId":"evt_2", "sessionId":"ses_selected", "messageId":"msg_new", "text":"Новый итог"})
        );
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(stderr.contains("AInbox: subscribed to session ses_selected"));
        assert_eq!(
            stderr.contains("AInbox event: type=session.step.ended seq=1"),
            diagnostics
        );
        assert!(!stderr.contains("PRIVATE"));
        handle.join().unwrap();
    }
}
