#![cfg(feature = "legacy-postgres")]
use ainbox::{
    choices::ChoiceStatus,
    inbox::NotificationDraft,
    postgres::PostgresInbox,
    secrets::{SecretStore, WindowsSecrets},
    service::{
        InboxRepository, InboxService, admin::LocalAdmin, generate_token, http,
        telegram::TelegramSettings,
    },
    telegram::*,
    telegram_api::TelegramApi,
};
use axum::{
    Json, Router,
    extract::{Path, State},
    routing::post,
};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
#[derive(Default)]
struct Fixture {
    sent: Vec<String>,
    edits: Vec<Value>,
    updates: Vec<Value>,
    deleted: Vec<i64>,
    delete_fail: bool,
    delete_forbidden: bool,
}
async fn bot(
    State(f): State<Arc<Mutex<Fixture>>>,
    Path(method): Path<String>,
    Json(body): Json<Value>,
) -> Json<Value> {
    let mut f = f.lock().unwrap();
    match method.as_str() {
        "getUpdates" => Json(
            json!({"ok":true,"result":f.updates.iter().filter(|u|u["update_id"].as_i64().unwrap()>=body["offset"].as_i64().unwrap()).collect::<Vec<_>>()}),
        ),
        "sendMessage" => {
            f.sent.push(body["text"].as_str().unwrap().into());
            Json(json!({"ok":true,"result":{"message_id":f.sent.len()}}))
        }
        "editMessageText" => {
            f.edits.push(body);
            Json(json!({"ok":true,"result":{}}))
        }
        "deleteMessage" => {
            if f.delete_fail {
                return Json(json!({"ok":false,"error_code":503}));
            }
            if f.delete_forbidden {
                return Json(
                    json!({"ok":false,"error_code":400,"description":"Bad Request: message can't be deleted"}),
                );
            }
            f.deleted.push(body["message_id"].as_i64().unwrap());
            Json(json!({"ok":true,"result":true}))
        }
        _ => panic!("unexpected fixture method"),
    }
}
fn answer(update: i64, message: i64, user: i64, text: &str) -> Value {
    json!({"update_id":update,"message":{"from":{"id":user,"is_bot":false,"first_name":"Owner"},"chat":{"id":42,"type":"private"},"date":1,"text":text,"reply_to_message":{"message_id":message}}})
}
#[tokio::test]
#[ignore = "Requires explicit consent for dedicated ainbox_test; local HTTP/Bot API fixtures only"]
async fn addressed_workflow_text_delivery_and_reply() {
    let url = std::env::var("AINBOX_TEST_DATABASE_URL").unwrap();
    let r = PostgresInbox::connect(&url).await.unwrap();
    let (generation, previous) = r.telegram_settings().await.unwrap();
    if let Some(c) = &previous.connection
        && c.token_ref.starts_with("test:text:")
        && c.bot.username == "textfixture"
        && c.bot.name == "fixture"
    {
        WindowsSecrets.delete(&c.token_ref).unwrap();
        r.save_telegram_settings(generation, &TelegramState::default())
            .await
            .unwrap();
    }
    let (generation, previous) = r.telegram_settings().await.unwrap();
    assert!(
        previous.connection.is_none(),
        "Dedicated test settings must be unbound"
    );
    let suffix = ainbox::service::admin::now();
    let publisher = format!("text-fixture-{suffix}");
    let (owner, key) = r
        .create_consumer(&publisher, "personal", true, true)
        .await
        .unwrap();
    let (other_id, other) = r
        .create_consumer(&format!("other-{suffix}"), "personal", true, true)
        .await
        .unwrap();
    let (reader_id, reader) = r
        .create_consumer(&format!("reader-{suffix}"), "personal", true, false)
        .await
        .unwrap();
    let state = Arc::new(Mutex::new(Fixture::default()));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let app = http::router(InboxService::new(r.clone())).merge(
        Router::new()
            .route("/bott/{method}", post(bot))
            .with_state(state.clone()),
    );
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let secret = format!("test:text:{}", generate_token().unwrap());
    WindowsSecrets.set(&secret, "t").unwrap();
    let settings = TelegramState {
        enabled: true,
        connection: Some(Connection {
            revision: "text-fixture".into(),
            bot: BotIdentity {
                id: suffix,
                username: "textfixture".into(),
                name: "fixture".into(),
            },
            token_ref: secret.clone(),
            recipient: Some(Recipient {
                user_id: 42,
                chat_id: 42,
                name: "Owner".into(),
            }),
        }),
        ..Default::default()
    };
    r.save_telegram_settings(generation, &settings)
        .await
        .unwrap();
    let make = || {
        TelegramSettings::new(
            r.clone(),
            WindowsSecrets,
            TelegramApi::loopback_fixture(origin.clone()).unwrap(),
            Arc::new(LocalAdmin::new(WindowsSecrets, "http://127.0.0.1:5218".into()).unwrap()),
        )
        .text_publisher(publisher.clone())
    };
    let client = reqwest::Client::new();
    let draft = NotificationDraft {
        external_id: "wf:exact-original-wait".into(),
        title: "Task 1 · Нужен ответ".into(),
        message: "Проект: fixture\nСессия: ses_workflow\n\nУкажите MR URL".into(),
        session_id: Some("ses_workflow".into()),
    };
    let response = client
        .post(format!("{origin}/v1/text-requests"))
        .bearer_auth(&key)
        .json(&draft)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 201);
    let request: Value = response.json().await.unwrap();
    let id = request["id"].as_i64().unwrap();
    let same: Value = client
        .post(format!("{origin}/v1/text-requests"))
        .bearer_auth(&key)
        .json(&draft)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(same["id"], id);
    let mut foreign = draft.clone();
    foreign.external_id = "wf:foreign-source".into();
    client
        .post(format!("{origin}/v1/text-requests"))
        .bearer_auth(&other)
        .json(&foreign)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    assert_eq!(
        client
            .post(format!("{origin}/v1/notifications"))
            .bearer_auth(&key)
            .json(&draft)
            .send()
            .await
            .unwrap()
            .status(),
        409
    );
    let mut changed = draft.clone();
    changed.message = "Different wait text".into();
    assert_eq!(
        client
            .post(format!("{origin}/v1/text-requests"))
            .bearer_auth(&key)
            .json(&changed)
            .send()
            .await
            .unwrap()
            .status(),
        409
    );
    assert_eq!(
        client
            .post(format!("{origin}/v1/text-requests/{id}/reply"))
            .bearer_auth(&key)
            .json(&json!({"text":"ok","channel":"telegram"}))
            .send()
            .await
            .unwrap()
            .status(),
        422
    );
    assert_eq!(
        client
            .get(format!("{origin}/v1/text-requests/{id}"))
            .bearer_auth(&other)
            .send()
            .await
            .unwrap()
            .status(),
        404
    );
    assert_eq!(
        client
            .post(format!("{origin}/v1/text-requests/{id}/reply"))
            .bearer_auth(&reader)
            .json(&json!({"text":"forbidden"}))
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    make().tick().await.unwrap();
    assert_eq!(state.lock().unwrap().sent.len(), 1);
    assert!(state.lock().unwrap().sent[0].starts_with("🟡"));
    // Unauthorized Telegram sender cannot answer even in the configured chat.
    state.lock().unwrap().updates = vec![answer(1, 1, 99, "wrong sender")];
    make().tick().await.unwrap();
    let owner_consumer = ainbox::inbox::Consumer {
        id: owner,
        name: publisher.clone(),
        inbox: "personal".into(),
        can_read: true,
        can_publish: true,
    };
    assert!(
        r.text_request(&owner_consumer, id)
            .await
            .unwrap()
            .reply
            .is_none()
    );
    state.lock().unwrap().updates = vec![answer(
        2,
        1,
        42,
        "https://gitlab.example/test/-/merge_requests/1",
    )];
    make().tick().await.unwrap();
    let saved = r.text_request(&owner_consumer, id).await.unwrap();
    assert_eq!(saved.status, ChoiceStatus::Answered);
    assert_eq!(saved.reply.as_ref().unwrap().channel, "telegram");
    let stamp = saved.reply.as_ref().unwrap().replied_at_millis;
    make().tick().await.unwrap();
    assert_eq!(
        r.text_request(&owner_consumer, id)
            .await
            .unwrap()
            .reply
            .unwrap()
            .replied_at_millis,
        stamp
    );
    assert!(state.lock().unwrap().deleted.contains(&1));
    let page: Value = client
        .get(format!("{origin}/v1/text-requests?status=answered&after=0"))
        .bearer_auth(&key)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(page["items"][0]["id"], id);
    client
        .post(format!("{origin}/v1/text-requests/{id}/resolve"))
        .bearer_auth(&key)
        .json(&json!({"outcome":"applied","message":null}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let deleted = state.lock().unwrap().deleted.len();
    make().tick().await.unwrap();
    assert_eq!(state.lock().unwrap().deleted.len(), deleted); // Resolving never recreates an answered message.
    let mut second = draft.clone();
    second.external_id = "wf:second-wait".into();
    let second: Value = client
        .post(format!("{origin}/v1/text-requests"))
        .bearer_auth(&key)
        .json(&second)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let second = second["id"].as_i64().unwrap();
    make().tick().await.unwrap();
    client
        .post(format!("{origin}/v1/text-requests/{second}/cancel"))
        .bearer_auth(&key)
        .json(&json!({}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    state.lock().unwrap().updates = vec![answer(3, 2, 42, "stale answer")];
    state.lock().unwrap().delete_fail = true;
    make().tick().await.unwrap();
    let closed = r.text_request(&owner_consumer, second).await.unwrap();
    assert_eq!(closed.status, ChoiceStatus::Cancelled);
    assert!(closed.reply.is_none());
    assert!(!state.lock().unwrap().deleted.contains(&2));
    state.lock().unwrap().delete_fail = false;
    make().tick().await.unwrap();
    assert!(state.lock().unwrap().deleted.contains(&2));
    // Full content across Telegram chunks; no truncation of a long Unicode question.
    let before = state.lock().unwrap().sent.len();
    let mut long = draft.clone();
    long.external_id = "wf:long-wait".into();
    long.message = format!("START{}END", "😀".repeat(5000));
    let long_response: Value = client
        .post(format!("{origin}/v1/text-requests"))
        .bearer_auth(&key)
        .json(&long)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let long_id = long_response["id"].as_i64().unwrap();
    make().tick().await.unwrap();
    {
        let f = state.lock().unwrap();
        let parts = &f.sent[before..];
        assert!(parts.len() > 1);
        assert!(parts.iter().all(|s| s.encode_utf16().count() <= 4096));
        let joined = parts
            .iter()
            .map(|s| {
                s.split_once('\n')
                    .unwrap()
                    .1
                    .strip_suffix("\n\n↩️ Ответьте на это сообщение текстом.")
                    .unwrap()
            })
            .collect::<String>();
        assert_eq!(
            joined,
            format!("Источник: {publisher}\n{}\n\n{}", long.title, long.message)
        );
    }
    let last_message = state.lock().unwrap().sent.len() as i64;
    state.lock().unwrap().delete_forbidden = true;
    state.lock().unwrap().updates = vec![answer(4, last_message, 42, "Reply to the final part")];
    make().tick().await.unwrap();
    assert_eq!(
        r.text_request(&owner_consumer, long_id)
            .await
            .unwrap()
            .reply
            .unwrap()
            .text,
        "Reply to the final part"
    );
    client
        .post(format!("{origin}/v1/text-requests/{long_id}/resolve"))
        .bearer_auth(&key)
        .json(&json!({"outcome":"rejected","message":"Fixture owner rejected the stale wait"}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    make().tick().await.unwrap();
    assert_eq!(
        state.lock().unwrap().edits.last().unwrap()["text"],
        "Ответ принят"
    );
    assert_eq!(
        state.lock().unwrap().edits.last().unwrap()["reply_markup"],
        json!({"inline_keyboard":[]})
    );
    for message in before as i64 + 1..=last_message {
        assert!(
            state
                .lock()
                .unwrap()
                .edits
                .iter()
                .any(|edit| edit["message_id"] == message && edit["text"] == "Ответ принят")
        );
    }
    let edits = state.lock().unwrap().edits.len();
    make().tick().await.unwrap();
    assert_eq!(state.lock().unwrap().edits.len(), edits);
    // The HTTP consumer API has the same cleanup behavior, independently of workflow application.
    state.lock().unwrap().delete_forbidden = false;
    let mut api_draft = draft.clone();
    api_draft.external_id = "wf:api-reply".into();
    let api_request: Value = client
        .post(format!("{origin}/v1/text-requests"))
        .bearer_auth(&key)
        .json(&api_draft)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let api_id = api_request["id"].as_i64().unwrap();
    make().tick().await.unwrap();
    let api_message = state.lock().unwrap().sent.len() as i64;
    let api_reply: Value = client
        .post(format!("{origin}/v1/text-requests/{api_id}/reply"))
        .bearer_auth(&key)
        .json(&json!({"text":"Answer from consumer API"}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(api_reply["status"], "answered");
    make().tick().await.unwrap();
    assert!(state.lock().unwrap().deleted.contains(&api_message));
    let saved = r.text_request(&owner_consumer, api_id).await.unwrap();
    assert_eq!(saved.status, ChoiceStatus::Answered);
    assert_eq!(saved.reply.unwrap().text, "Answer from consumer API");
    let (generation, _) = r.telegram_settings().await.unwrap();
    r.save_telegram_settings(generation, &previous)
        .await
        .unwrap();
    WindowsSecrets.delete(&secret).unwrap();
    server.abort();
    // Keep immutable source history; revoke only this fixture's consumer keys.
    r.revoke_consumer(owner).await.unwrap();
    r.revoke_consumer(other_id).await.unwrap();
    r.revoke_consumer(reader_id).await.unwrap();
}
