use super::question_fixture::*;
use super::*;

/// Authentic old schemas exclude v9 read storage, not merely its version number.
pub(super) fn fixture_remove_v5_question_assets(db: &rusqlite::Connection) {
    db.execute_batch("ALTER TABLE items DROP COLUMN read_at_millis; DROP TABLE question_message_cleanup; DROP TABLE question_notices;
        DROP TABLE question_callbacks; DROP TABLE question_drafts; ALTER TABLE items DROP COLUMN question_content;
        ALTER TABLE adapter DROP COLUMN last_question_entry; PRAGMA user_version=4;").unwrap();
}
pub(super) fn fixture_remove_v4_reply_assets(db: &rusqlite::Connection) {
    fixture_remove_v5_question_assets(db);
    db.execute_batch("DROP TABLE reply_actions; ALTER TABLE items DROP COLUMN reply_allowed;
        ALTER TABLE adapter DROP COLUMN last_reply_update; ALTER TABLE adapter DROP COLUMN replies_since;
        ALTER TABLE adapter DROP COLUMN reply_offset; ALTER TABLE adapter DROP COLUMN replies_enabled; PRAGMA user_version=3;").unwrap();
}

async fn mark(f: &Fixture, id: i64) -> Value {
    let grants =
        f.db.grantable_inboxes()
            .await
            .unwrap()
            .into_iter()
            .map(|inbox| InboxGrant {
                inbox: inbox.inbox,
                can_mark_read: true,
                ..InboxGrant::default()
            })
            .collect::<Vec<_>>();
    let reader =
        f.db.admin_create_inbox_client("Explicit separate reader", &grants)
            .await
            .unwrap();
    let response: Value = Client::new()
        .put(format!("{}/v1/consumers/inbox/{id}/read", f.core))
        .bearer_auth(&reader.token)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(response["id"], id);
    assert!(response["readAtMillis"].as_i64().unwrap() > 0);
    response
}

async fn active(f: &Fixture) -> Value {
    Client::new()
        .get(format!("{}/v1/consumers/inbox", f.core))
        .bearer_auth(&f.reader_token)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap()
}

async fn assert_question_history(f: &Fixture, ids: &[i64], receipt: &Value, before: &Value) {
    let page = active(f).await;
    assert_eq!(page["items"].as_array().unwrap().len(), 1);
    assert_eq!(page["items"][0]["id"], ids[1]);
    let history = f.feed().await;
    let read = history["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == ids[0])
        .unwrap();
    let mut expected = before["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == ids[0])
        .unwrap()
        .clone();
    expected["readAtMillis"] = receipt["readAtMillis"].clone();
    assert_eq!(
        read, &expected,
        "same Consumer retains source payload, grants and history actions"
    );
    assert_eq!(read["state"], "active");
    assert_eq!(read["question"], expected["question"]);
    assert_eq!(read["availableActions"], json!(["answerQuestion"]));
    assert_eq!(receipt["availableActions"], json!([]));
}

#[tokio::test]
async fn explicit_read_retires_question_cards_without_answering_source_or_touching_parallel_question()
 {
    let f = Fixture::new().await;
    let (_native, output, mut adapter, ids) = setup(&f).await;
    let original = card(&f, ids[0]);
    let parallel = card(&f, ids[1]);
    let before = f.feed().await;
    assert!(
        before["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row["readAtMillis"].is_null())
    );
    input(&f, &mut adapter, callback(1, 42, &original, "Тест")).await;
    let sends = f.calls("sendMessage").len();
    f.state.lock().unwrap().forbid_delete = true;
    let receipt = mark(&f, ids[0]).await;
    tick(&f, &mut adapter).await;
    let fallback = f
        .calls("editMessageText")
        .into_iter()
        .find(|body| {
            body["message_id"] == original.id
                && body["text"]
                    .as_str()
                    .is_some_and(|text| text.contains("Прочитано"))
        })
        .unwrap();
    assert_eq!(fallback["reply_markup"], json!({"inline_keyboard":[]}));
    assert!(!fallback["text"].as_str().unwrap().contains("Неактуально"));
    assert!(
        !f.calls("deleteMessage")
            .iter()
            .any(|body| body["message_id"] == parallel.id)
    );
    assert_question_history(&f, &ids, &receipt, &before).await;
    input(&f, &mut adapter, callback(2, 42, &original, "Тест")).await;
    finish(&f, &mut adapter).await;
    assert_eq!(
        std::fs::read_to_string(&output).unwrap(),
        "[]",
        "read/stale buttons must not answer, approve, cancel or prompt"
    );
    assert_eq!(f.calls("sendMessage").len(), sends);
    let edits = f.calls("editMessageText").len();
    adapter.close().await.unwrap();
    let mut adapter = f.adapter().await.unwrap();
    tick(&f, &mut adapter).await;
    assert_eq!(f.calls("sendMessage").len(), sends);
    assert_eq!(
        f.calls("editMessageText").len(),
        edits,
        "cleaned cards must not reappear after restart"
    );
    adapter.close().await.unwrap();
}

#[tokio::test]
async fn explicit_read_before_first_send_or_between_parts_cancels_pending_delivery_without_replay()
{
    for midway in [false, true] {
        let f = Fixture::new().await;
        let mut adapter = f.adapter().await.unwrap();
        adapter.set_enabled(true, 1).await.unwrap();
        f.active("long-read", &"Exact long text 😀 ".repeat(1500))
            .await;
        let id = f.feed().await["items"][0]["id"].as_i64().unwrap();
        if midway {
            assert_eq!(adapter.tick().await.unwrap().sent_parts, 1);
            assert!(adapter.status().await.unwrap().pending > 0);
        }
        mark(&f, id).await;
        tick(&f, &mut adapter).await;
        assert_eq!(f.calls("sendMessage").len(), usize::from(midway));
        assert_eq!(adapter.status().await.unwrap().pending, 0);
        assert_eq!(f.calls("deleteMessage").len(), usize::from(midway));
        assert!(active(&f).await["items"].as_array().unwrap().is_empty());
        assert_eq!(f.feed().await["items"][0]["state"], "active");
        adapter.close().await.unwrap();
        let mut adapter = f.adapter().await.unwrap();
        tick(&f, &mut adapter).await;
        assert_eq!(f.calls("sendMessage").len(), usize::from(midway));
        assert_eq!(f.calls("deleteMessage").len(), usize::from(midway));
        adapter.close().await.unwrap();
    }
}

#[tokio::test]
async fn read_preserves_already_submitted_question_operation_for_reconciliation_without_replay() {
    let f = Fixture::new().await;
    let (_native, output) = minimum_reply::native_questions(&f, true).await;
    let mut adapter = f.adapter().await.unwrap();
    adapter.set_enabled(true, 1).await.unwrap();
    adapter.set_replies_enabled(true, 0).await.unwrap();
    for _ in 0..8 {
        tick(&f, &mut adapter).await;
    }
    let entry = f.feed().await["items"][0]["id"].as_i64().unwrap();
    for (index, label) in ["Тест", "Пропустить", "Короткая", "Далее", "Отправить"]
        .into_iter()
        .enumerate()
    {
        input(
            &f,
            &mut adapter,
            callback(index as i64 + 1, 42, &card(&f, entry), label),
        )
        .await;
    }
    let db = rusqlite::Connection::open(&f.path).unwrap();
    let operation: (String, i64) = db
        .query_row(
            "SELECT operation_id,submitted FROM question_drafts WHERE entry_id=?1",
            [entry],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(operation.1, 1);
    drop(db);
    mark(&f, entry).await;
    finish(&f, &mut adapter).await;
    adapter.close().await.unwrap();
    let mut adapter = f.adapter().await.unwrap();
    finish(&f, &mut adapter).await;
    let calls: Vec<Value> = serde_json::from_slice(&std::fs::read(output).unwrap()).unwrap();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0]["sessionID"], "ses_one");
    assert_eq!(calls[0]["formID"], "frm_1");
    let db = rusqlite::Connection::open(&f.path).unwrap();
    let saved: (String, i64, String) = db
        .query_row(
            "SELECT operation_id,submitted,outcome FROM question_drafts WHERE entry_id=?1",
            [entry],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!((saved.0, saved.1), operation);
    assert_eq!(saved.2, "unknown");
    adapter.close().await.unwrap();
}

#[tokio::test]
async fn v8_upgrade_preserves_project_context_and_delivery_before_adding_nullable_read_state() {
    let f = Fixture::new().await;
    let mut adapter = f.adapter().await.unwrap();
    adapter.set_enabled(true, 1).await.unwrap();
    f.active("v8", "Preserved delivery").await;
    drain_parts(&mut adapter).await;
    adapter.close().await.unwrap();
    let db = rusqlite::Connection::open(&f.path).unwrap();
    let before: String = db
        .query_row("SELECT content FROM items", [], |row| row.get(0))
        .unwrap();
    db.execute_batch("ALTER TABLE items DROP COLUMN read_at_millis; PRAGMA user_version=8;")
        .unwrap();
    drop(db);
    let sends = f.calls("sendMessage").len();
    let mut adapter = f.adapter().await.unwrap();
    tick(&f, &mut adapter).await;
    assert_eq!(f.calls("sendMessage").len(), sends);
    adapter.close().await.unwrap();
    let db = rusqlite::Connection::open(&f.path).unwrap();
    assert_eq!(
        db.query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))
            .unwrap(),
        9
    );
    assert_eq!(
        db.query_row(
            "SELECT content FROM items WHERE read_at_millis IS NULL",
            [],
            |row| row.get::<_, String>(0)
        )
        .unwrap(),
        before
    );
    assert!(
        db.prepare("SELECT project_context FROM question_drafts")
            .is_ok()
    );
}
