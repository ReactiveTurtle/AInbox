use super::question_fixture::*;
use super::*;
use std::io::Write;

#[tokio::test]
async fn temporary_identity_outage_recovers_before_question_reply_and_cleanup() {
    let f = Fixture::new().await;
    let (_native, output, mut adapter, ids) = setup(&f).await;
    let initial = card(&f, ids[0]);
    f.state.lock().unwrap().identity_failure_once = Some(StatusCode::SERVICE_UNAVAILABLE);
    let (stop, receiver) = tokio::sync::watch::channel(false);
    let mut failures = 0;
    let mut recovered = 0;
    tokio::time::timeout(
        std::time::Duration::from_secs(20),
        ainbox_telegram::runner::run_until(&mut adapter, receiver, |event| {
            if let Some(error) = event.error {
                assert_eq!(error, Error::Unavailable);
                failures += 1;
            } else {
                recovered += 1;
                stop.send_replace(true);
            }
            Ok(())
        }),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!((failures, recovered), (1, 1));
    assert!(adapter.status().await.unwrap().replies_enabled);
    assert_eq!(std::fs::read_to_string(&output).unwrap(), "[]");
    input(&f, &mut adapter, callback(1, 42, &initial, "Тест")).await;
    input(
        &f,
        &mut adapter,
        callback(2, 42, &card(&f, ids[0]), "Пропустить"),
    )
    .await;
    input(
        &f,
        &mut adapter,
        callback(3, 42, &card(&f, ids[0]), "Короткая"),
    )
    .await;
    input(
        &f,
        &mut adapter,
        callback(4, 42, &card(&f, ids[0]), "Далее"),
    )
    .await;
    input(
        &f,
        &mut adapter,
        callback(5, 42, &card(&f, ids[0]), "Отправить"),
    )
    .await;
    finish(&f, &mut adapter).await;
    let calls: Vec<Value> = serde_json::from_slice(&std::fs::read(&output).unwrap()).unwrap();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0]["sessionID"], "ses_one");
    assert_eq!(calls[0]["formID"], "frm_1");
    assert_eq!(calls[0]["answer"]["target"], "stable-test");
    assert_eq!(calls[0]["answer"]["checks"], json!(["smoke"]));
    assert!(
        f.calls("deleteMessage")
            .iter()
            .any(|body| body["message_id"] == initial.id)
    );
    adapter.close().await.unwrap();
}

#[tokio::test]
async fn question_buttons_text_multiselect_restart_and_parallel_child_reach_exact_native_forms() {
    let f = Fixture::new().await;
    let (_native, output, mut adapter, ids) = setup(&f).await;
    assert_eq!(ids.len(), 2);
    let initial = card(&f, ids[0]);
    assert!(initial.text.contains("💬 Session ses_one"));
    assert!(f.calls("sendMessage").iter().any(|body| {
        body["text"]
            .as_str()
            .is_some_and(|text| text.starts_with("❓ Вопрос от агента\n💬 Session ses_one"))
    }));
    let data = button(&initial, "Тест");
    assert!(
        data.len() <= 64
            && !data.contains("ses_")
            && !data.contains("frm_")
            && !data.contains("stable-test")
    );
    input(&f, &mut adapter, callback(1, 42, &initial, "Тест")).await;
    let note = card(&f, ids[0]);
    assert!(note.text.contains("Комментарий"));
    assert!(note.text.contains("Выбрано:") && note.text.contains("Куда?: Тест"));
    input(&f, &mut adapter, text(2, &note, "  Точный root\n😀  ")).await;
    adapter.close().await.unwrap();
    let mut adapter = f.adapter().await.unwrap();
    input(&f, &mut adapter, callback(3, 42, &initial, "Тест")).await; // Old revision cannot jump fields.
    let checks = card(&f, ids[0]);
    assert!(checks.text.contains("Проверки"));
    input(&f, &mut adapter, callback(4, 99, &checks, "Короткая")).await; // Wrong user.
    assert_eq!(std::fs::read_to_string(&output).unwrap(), "[]");
    input(&f, &mut adapter, callback(5, 42, &checks, "Короткая")).await;
    input(
        &f,
        &mut adapter,
        callback(6, 42, &card(&f, ids[0]), "Полная"),
    )
    .await;
    input(
        &f,
        &mut adapter,
        callback(7, 42, &card(&f, ids[0]), "Далее"),
    )
    .await;
    let confirm = card(&f, ids[0]);
    assert!(confirm.text.contains("Черновик заполнен"));
    assert_eq!(std::fs::read_to_string(&output).unwrap(), "[]"); // Explicit submit only.
    input(&f, &mut adapter, callback(8, 42, &confirm, "Отправить")).await;
    finish(&f, &mut adapter).await;
    let calls: Vec<Value> = serde_json::from_slice(&std::fs::read(&output).unwrap()).unwrap();
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0],
        json!({"sessionID":"ses_one","formID":"frm_1","answer":{"target":"stable-test","note":"  Точный root\n😀  ","checks":["smoke","full"]}})
    );

    let child = card(&f, ids[1]);
    input(&f, &mut adapter, callback(9, 42, &child, "Свой вариант")).await;
    input(
        &f,
        &mut adapter,
        text(10, &card(&f, ids[1]), "  child custom  "),
    )
    .await;
    input(
        &f,
        &mut adapter,
        callback(11, 42, &card(&f, ids[1]), "Пропустить"),
    )
    .await;
    input(
        &f,
        &mut adapter,
        callback(12, 42, &card(&f, ids[1]), "Свой вариант"),
    )
    .await;
    input(
        &f,
        &mut adapter,
        text(13, &card(&f, ids[1]), "custom-check"),
    )
    .await;
    input(
        &f,
        &mut adapter,
        callback(14, 42, &card(&f, ids[1]), "Короткая"),
    )
    .await;
    input(
        &f,
        &mut adapter,
        callback(15, 42, &card(&f, ids[1]), "Далее"),
    )
    .await;
    input(
        &f,
        &mut adapter,
        callback(16, 42, &card(&f, ids[1]), "Отправить"),
    )
    .await;
    finish(&f, &mut adapter).await;
    let calls: Vec<Value> = serde_json::from_slice(&std::fs::read(&output).unwrap()).unwrap();
    assert_eq!(calls.len(), 2);
    assert_eq!(
        calls[1],
        json!({"sessionID":"ses_two","formID":"frm_2","answer":{"target":"  child custom  ","checks":["custom-check","smoke"]}})
    );
    assert!(
        f.feed().await["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|entry| entry["state"] == "inactive" && entry["readAtMillis"].is_null())
    );
    assert_eq!(f.calls("deleteMessage").len(), 7);
    for message in [202, 210, 213] {
        assert!(
            f.calls("deleteMessage")
                .iter()
                .any(|body| body["message_id"] == message)
        );
    }
    assert!(!f.calls("sendMessage").iter().any(|body| {
        body["text"]
            .as_str()
            .is_some_and(|text| text.starts_with("✅ Ответ передан источнику."))
    }));
    assert!(
        f.calls("getUpdates")
            .iter()
            .all(|call| call["allowed_updates"] == json!(["message", "callback_query"]))
    );
    adapter.close().await.unwrap();
    let mut adapter = f.adapter().await.unwrap();
    let sends = f.calls("sendMessage").len();
    finish(&f, &mut adapter).await;
    assert_eq!(f.calls("sendMessage").len(), sends);
    adapter.close().await.unwrap();
}

#[tokio::test]
async fn question_unknown_operation_survives_restart_without_a_second_native_answer() {
    let f = Fixture::new().await;
    let (_native, output) = minimum_reply::native_questions(&f, true).await;
    let mut adapter = f.adapter().await.unwrap();
    adapter.set_enabled(true, 1).await.unwrap();
    adapter.set_replies_enabled(true, 0).await.unwrap();
    for _ in 0..8 {
        tick(&f, &mut adapter).await;
    }
    let entry = f.feed().await["items"][0]["id"].as_i64().unwrap();
    input(&f, &mut adapter, callback(1, 42, &card(&f, entry), "Тест")).await;
    input(
        &f,
        &mut adapter,
        callback(2, 42, &card(&f, entry), "Пропустить"),
    )
    .await;
    input(
        &f,
        &mut adapter,
        callback(3, 42, &card(&f, entry), "Короткая"),
    )
    .await;
    input(&f, &mut adapter, callback(4, 42, &card(&f, entry), "Далее")).await;
    let confirm = card(&f, entry);
    input(&f, &mut adapter, callback(5, 42, &confirm, "Отправить")).await;
    finish(&f, &mut adapter).await;
    assert!(
        card(&f, entry)
            .text
            .contains("Результат передачи неизвестен")
    );
    adapter.close().await.unwrap();
    let mut adapter = f.adapter().await.unwrap();
    input(&f, &mut adapter, callback(6, 42, &confirm, "Отправить")).await;
    finish(&f, &mut adapter).await;
    let calls: Vec<Value> = serde_json::from_slice(&std::fs::read(output).unwrap()).unwrap();
    assert_eq!(calls.len(), 1);
    assert!(
        card(&f, entry).markup["inline_keyboard"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    adapter.close().await.unwrap();
}

#[tokio::test]
async fn question_receipt_429_retries_but_unknown_and_crash_never_replay_the_notice_or_action() {
    let f = Fixture::new().await;
    let (_native, output, mut adapter, ids) = setup(&f).await;
    // Transport-only fixture: stage known outcomes without submitting any native action.
    let db = rusqlite::Connection::open(&f.path).unwrap();
    db.execute(
        "INSERT INTO question_notices(entry_id,outcome,status) VALUES(?1,'stale','pending')",
        [ids[0]],
    )
    .unwrap();
    drop(db);
    {
        let mut state = f.state.lock().unwrap();
        state.rate_method = Some("sendMessage");
        state.rate_remaining = 1;
        state.rate_seconds = Some(1);
    }
    tick(&f, &mut adapter).await;
    let db = rusqlite::Connection::open(&f.path).unwrap();
    assert_eq!(
        db.query_row(
            "SELECT status FROM question_notices WHERE entry_id=?1",
            [ids[0]],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        "pending"
    );
    drop(db);
    tick(&f, &mut adapter).await;
    let db = rusqlite::Connection::open(&f.path).unwrap();
    assert_eq!(
        db.query_row(
            "SELECT status FROM question_notices WHERE entry_id=?1",
            [ids[0]],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        "sent"
    );
    db.execute(
        "INSERT INTO question_notices(entry_id,outcome,status) VALUES(?1,'rejected','pending')",
        [ids[1]],
    )
    .unwrap();
    drop(db);
    f.state.lock().unwrap().unknown = true;
    tick(&f, &mut adapter).await;
    adapter.close().await.unwrap();
    let db = rusqlite::Connection::open(&f.path).unwrap();
    assert_eq!(
        db.query_row(
            "SELECT status FROM question_notices WHERE entry_id=?1",
            [ids[1]],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        "unknown"
    );
    db.execute(
        "INSERT INTO question_notices(entry_id,outcome,status) VALUES(?1,'unknown','sending')",
        [ids[1]],
    )
    .unwrap();
    drop(db);
    f.state.lock().unwrap().unknown = false;
    let mut adapter = f.adapter().await.unwrap();
    let sends = f.calls("sendMessage").len();
    for _ in 0..3 {
        tick(&f, &mut adapter).await;
    }
    assert_eq!(f.calls("sendMessage").len(), sends);
    assert_eq!(std::fs::read_to_string(output).unwrap(), "[]");
    adapter.close().await.unwrap();
    let db = rusqlite::Connection::open(&f.path).unwrap();
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM question_notices WHERE entry_id=?1 AND status='unknown'",
            [ids[1]],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        2
    );
}

#[tokio::test]
async fn question_feedback_v5_migration_preserves_drafts_and_flags_without_historical_receipts() {
    let f = Fixture::new().await;
    let (_native, _output, mut adapter, ids) = setup(&f).await;
    let initial = card(&f, ids[0]);
    input(&f, &mut adapter, callback(1, 42, &initial, "Тест")).await;
    adapter.close().await.unwrap();
    let db = rusqlite::Connection::open(&f.path).unwrap();
    let draft: String = db
        .query_row(
            "SELECT draft FROM question_drafts WHERE entry_id=?1",
            [ids[0]],
            |r| r.get(0),
        )
        .unwrap();
    db.execute_batch("ALTER TABLE items DROP COLUMN read_at_millis; DROP TABLE question_message_cleanup; DROP TABLE question_notices; ALTER TABLE question_drafts DROP COLUMN session_title; ALTER TABLE question_drafts DROP COLUMN project_context; PRAGMA user_version=5;").unwrap();
    drop(db);
    let mut adapter = f.adapter().await.unwrap();
    let status = adapter.status().await.unwrap();
    assert!(status.enabled && status.replies_enabled);
    let sends = f.calls("sendMessage").len();
    tick(&f, &mut adapter).await;
    assert_eq!(f.calls("sendMessage").len(), sends);
    adapter.close().await.unwrap();
    let db = rusqlite::Connection::open(&f.path).unwrap();
    assert_eq!(
        db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        9
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM question_notices", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert_eq!(
        db.query_row(
            "SELECT draft FROM question_drafts WHERE entry_id=?1",
            [ids[0]],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        draft
    );
}

#[tokio::test]
async fn question_cancelled_before_dispatch_reports_unsent_result_after_cleanup() {
    let f = Fixture::new().await;
    let (mut native, output, mut adapter, ids) = setup(&f).await;
    let db = rusqlite::Connection::open(&f.path).unwrap();
    let raw: String = db
        .query_row(
            "SELECT draft FROM question_drafts WHERE entry_id=?1",
            [ids[0]],
            |r| r.get(0),
        )
        .unwrap();
    let mut draft: Value = serde_json::from_str(&raw).unwrap();
    draft["field"] = json!(3);
    draft["answers"] = json!({"target":"stable-test","checks":["smoke"]});
    db.execute(
        "UPDATE question_drafts SET draft=?2,outcome='pending' WHERE entry_id=?1",
        rusqlite::params![ids[0], draft.to_string()],
    )
    .unwrap();
    drop(db);
    writeln!(native.0.stdin.as_mut().unwrap(), "cancel:ses_one").unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while f.feed().await["items"][0]["state"] != "inactive" {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    tick(&f, &mut adapter).await;
    let notices: Vec<_> = f
        .calls("sendMessage")
        .into_iter()
        .filter(|body| {
            body["text"].as_str().is_some_and(|text| {
                text.starts_with("Вопрос уже неактуален. Ответ не передан.")
                    && text.contains(&format!("Вопрос AInbox #{}", ids[0]))
            })
        })
        .collect();
    assert_eq!(notices.len(), 1);
    assert_eq!(f.calls("deleteMessage").len(), 2);
    assert_eq!(std::fs::read_to_string(output).unwrap(), "[]");
    tick(&f, &mut adapter).await;
    adapter.close().await.unwrap();
}

#[tokio::test]
async fn stale_text_is_not_applied_and_its_explanation_expires_after_five_seconds_and_restart() {
    let f = Fixture::new().await;
    let (mut native, output, mut adapter, ids) = setup(&f).await;
    let original = card(&f, ids[0]);
    writeln!(native.0.stdin.as_mut().unwrap(), "cancel:ses_one").unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while f.feed().await["items"][0]["state"] != "inactive" {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let mut foreign = text(10, &original, "Not the bound user");
    foreign["message"]["from"]["id"] = json!(99);
    input(&f, &mut adapter, foreign).await;
    assert!(
        !f.calls("deleteMessage")
            .iter()
            .any(|body| body["message_id"] == 210)
    );
    let before = now();
    input(&f, &mut adapter, text(11, &original, "Late private answer")).await;
    assert_eq!(std::fs::read_to_string(&output).unwrap(), "[]");
    assert!(
        f.calls("deleteMessage")
            .iter()
            .any(|body| body["message_id"] == 211)
    );
    let notices: Vec<_> = f
        .calls("sendMessage")
        .into_iter()
        .filter(|body| {
            body["text"]
                .as_str()
                .is_some_and(|text| text.starts_with("Вопрос уже неактуален. Ответ не передан."))
        })
        .collect();
    assert_eq!(notices.len(), 1);
    assert!(
        !notices[0]["text"]
            .as_str()
            .unwrap()
            .contains("Late private answer")
    );
    let message = 100 + f.calls("sendMessage").len() as i64;
    let db = rusqlite::Connection::open(&f.path).unwrap();
    let due: i64 = db
        .query_row(
            "SELECT due_at_millis FROM question_message_cleanup WHERE message_id=?1",
            [message],
            |r| r.get(0),
        )
        .unwrap();
    assert!(due >= before + 5000 && due <= now() + 5000);
    assert!(
        !f.calls("deleteMessage")
            .iter()
            .any(|body| body["message_id"] == message)
    );
    drop(db);
    adapter.close().await.unwrap();
    let mut adapter = f.adapter().await.unwrap();
    let (stop, receiver) = tokio::sync::watch::channel(false);
    f.state.lock().unwrap().stop_on_delete = Some(stop);
    tokio::time::timeout(
        std::time::Duration::from_secs(20),
        ainbox_telegram::runner::run_until(&mut adapter, receiver, |event| {
            assert!(event.error.is_none());
            Ok(())
        }),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(now() >= due);
    assert!(
        f.calls("deleteMessage")
            .iter()
            .any(|body| body["message_id"] == message)
    );
    assert_eq!(f.calls("sendMessage").len(), 5);
    assert_eq!(std::fs::read_to_string(&output).unwrap(), "[]");
    adapter.close().await.unwrap();
    let db = rusqlite::Connection::open(&f.path).unwrap();
    assert_eq!(
        db.query_row(
            "SELECT status FROM question_message_cleanup WHERE message_id=?1",
            [message],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        "deleted"
    );
}

#[tokio::test]
async fn denied_human_message_delete_is_not_edited_or_retried_and_does_not_stop_polling() {
    let f = Fixture::new().await;
    let (_native, output, mut adapter, ids) = setup(&f).await;
    input(&f, &mut adapter, callback(1, 42, &card(&f, ids[0]), "Тест")).await;
    f.state.lock().unwrap().forbid_delete = true;
    input(
        &f,
        &mut adapter,
        text(2, &card(&f, ids[0]), "Private draft answer"),
    )
    .await;
    assert_eq!(
        f.calls("deleteMessage")
            .iter()
            .filter(|body| body["message_id"] == 202)
            .count(),
        1
    );
    assert!(
        !f.calls("editMessageText")
            .iter()
            .any(|body| body["message_id"] == 202)
    );
    let polls = f.calls("getUpdates").len();
    tick(&f, &mut adapter).await;
    assert!(f.calls("getUpdates").len() > polls);
    assert_eq!(
        f.calls("deleteMessage")
            .iter()
            .filter(|body| body["message_id"] == 202)
            .count(),
        1
    );
    assert_eq!(std::fs::read_to_string(output).unwrap(), "[]");
    adapter.close().await.unwrap();
    let db = rusqlite::Connection::open(&f.path).unwrap();
    assert_eq!(
        db.query_row(
            "SELECT status FROM question_message_cleanup WHERE message_id=202",
            [],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        "blocked"
    );
}

#[tokio::test]
async fn v6_migration_keeps_history_and_retires_known_confirmations_without_replaying_them() {
    let f = Fixture::new().await;
    let (_native, output, adapter, ids) = setup(&f).await;
    adapter.close().await.unwrap();
    let db = rusqlite::Connection::open(&f.path).unwrap();
    let draft: String = db
        .query_row(
            "SELECT draft FROM question_drafts WHERE entry_id=?1",
            [ids[0]],
            |r| r.get(0),
        )
        .unwrap();
    db.execute("INSERT INTO question_notices(entry_id,outcome,status,message_id) VALUES(?1,'accepted','sent',9001)", [ids[0]]).unwrap();
    db.execute(
        "INSERT INTO question_notices(entry_id,outcome,status) VALUES(?1,'accepted','pending')",
        [ids[1]],
    )
    .unwrap();
    db.execute_batch("ALTER TABLE items DROP COLUMN read_at_millis; DROP TABLE question_message_cleanup; ALTER TABLE question_drafts DROP COLUMN project_context; PRAGMA user_version=6;")
        .unwrap();
    drop(db);
    let mut adapter = f.adapter().await.unwrap();
    assert!(adapter.status().await.unwrap().replies_enabled);
    assert_eq!(adapter.status().await.unwrap().cutoff_millis, 1);
    tick(&f, &mut adapter).await;
    tick(&f, &mut adapter).await;
    assert_eq!(f.calls("sendMessage").len(), 4);
    assert_eq!(
        f.calls("deleteMessage")
            .iter()
            .filter(|body| body["message_id"] == 9001)
            .count(),
        1
    );
    assert_eq!(std::fs::read_to_string(output).unwrap(), "[]");
    adapter.close().await.unwrap();
    let db = rusqlite::Connection::open(&f.path).unwrap();
    assert_eq!(
        db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        9
    );
    assert_eq!(
        db.query_row(
            "SELECT draft FROM question_drafts WHERE entry_id=?1",
            [ids[0]],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        draft
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM question_notices", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        2
    );
}

#[tokio::test]
async fn externally_closed_question_removes_buttons_even_when_delete_is_forbidden() {
    let f = Fixture::new().await;
    let (mut native, output, mut adapter, ids) = setup(&f).await;
    let original = card(&f, ids[0]);
    f.state.lock().unwrap().forbid_delete = true;
    writeln!(native.0.stdin.as_mut().unwrap(), "cancel:ses_one").unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            if f.feed().await["items"][0]["state"] == "inactive" {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    input(&f, &mut adapter, callback(1, 42, &original, "Тест")).await;
    assert_eq!(std::fs::read_to_string(output).unwrap(), "[]");
    assert!(
        f.calls("editMessageText")
            .iter()
            .any(|body| body["message_id"] == original.id
                && body["text"] == "🗃️ Неактуально."
                && body["reply_markup"]["inline_keyboard"] == json!([]))
    );
    adapter.close().await.unwrap();
}

#[tokio::test]
async fn v4_upgrade_preserves_delivery_reply_consent_and_existing_messages() {
    let f = Fixture::new().await;
    let mut adapter = f.adapter().await.unwrap();
    adapter.set_enabled(true, 1).await.unwrap();
    adapter.set_replies_enabled(true, 0).await.unwrap();
    f.active("old-journal", "Preserved").await;
    adapter.tick().await.unwrap();
    adapter.close().await.unwrap();
    let db = rusqlite::Connection::open(&f.path).unwrap();
    fixture_remove_v5_question_assets(&db);
    drop(db);
    let mut adapter = f.adapter().await.unwrap();
    let status = adapter.status().await.unwrap();
    assert!(status.enabled && status.replies_enabled);
    assert_eq!(status.sent, 1);
    tick(&f, &mut adapter).await;
    assert_eq!(f.calls("sendMessage").len(), 1);
    adapter.close().await.unwrap();
}
