use super::question_fixture::{callback, card, finish, input, setup, text, tick};
use super::*;

#[tokio::test]
async fn project_context_survives_typed_steps_adapter_restart_and_exact_native_reply() {
    let f = Fixture::new().await;
    let (_native, output) = minimum_reply::native_questions_project(&f).await;
    let mut adapter = f.adapter().await.unwrap();
    adapter.set_enabled(true, 1).await.unwrap();
    adapter.set_replies_enabled(true, 0).await.unwrap();
    for _ in 0..8 {
        tick(&f, &mut adapter).await;
        if adapter.status().await.unwrap().pending == 0 {
            break;
        }
    }
    let items = f.feed().await;
    let id = items["items"][0]["id"].as_i64().unwrap();
    let expected = "🧰 Project A <b>literal</b>";
    assert_eq!(
        items["items"][0]["projectContext"],
        json!({"title":"Project A <b>literal</b>","iconText":"🧰"})
    );
    let first = card(&f, id);
    assert!(first.text.contains(expected));
    assert!(
        f.calls("sendMessage")
            .iter()
            .filter(|body| body["text"]
                .as_str()
                .is_some_and(|text| text.starts_with("❓")))
            .all(|body| body["text"].as_str().unwrap().contains(expected)
                && body.get("parse_mode").is_none())
    );
    input(&f, &mut adapter, callback(1, 42, &first, "Тест")).await;
    let note = card(&f, id);
    assert!(note.text.contains(expected));
    adapter.close().await.unwrap();
    let sends = f.calls("sendMessage").len();
    let mut adapter = f.adapter().await.unwrap();
    tick(&f, &mut adapter).await;
    assert_eq!(f.calls("sendMessage").len(), sends);
    assert!(card(&f, id).text.contains(expected));
    input(&f, &mut adapter, text(2, &note, "Exact reply")).await;
    input(&f, &mut adapter, callback(3, 42, &card(&f, id), "Короткая")).await;
    input(&f, &mut adapter, callback(4, 42, &card(&f, id), "Далее")).await;
    let confirmation = card(&f, id);
    assert!(confirmation.text.contains(expected));
    input(
        &f,
        &mut adapter,
        callback(5, 42, &confirmation, "Отправить"),
    )
    .await;
    finish(&f, &mut adapter).await;
    let calls: Vec<Value> = serde_json::from_slice(&std::fs::read(output).unwrap()).unwrap();
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0],
        json!({"sessionID":"ses_one","formID":"frm_1","answer":{"target":"stable-test","note":"Exact reply","checks":["smoke"]}})
    );
    assert!(!calls[0].to_string().contains("Project A"));
    adapter.close().await.unwrap();
}

#[tokio::test]
async fn v7_journal_upgrade_keeps_legacy_content_drafts_and_flags_without_replay_or_synthetic_context()
 {
    let f = Fixture::new().await;
    let (_native, _output, mut adapter, ids) = setup(&f).await;
    let initial = card(&f, ids[0]);
    input(&f, &mut adapter, callback(1, 42, &initial, "Тест")).await;
    adapter.close().await.unwrap();
    let db = rusqlite::Connection::open(&f.path).unwrap();
    let before:(String,String,i64,i64)=db.query_row("SELECT i.content,q.draft,p.message_id,q.control_ordinal FROM items i JOIN question_drafts q ON q.entry_id=i.id JOIN parts p ON p.entry_id=i.id AND p.ordinal=q.control_ordinal WHERE i.id=?1",[ids[0]],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).unwrap();
    db.execute_batch(
        "ALTER TABLE items DROP COLUMN read_at_millis;ALTER TABLE question_drafts DROP COLUMN project_context;PRAGMA user_version=7;",
    )
    .unwrap();
    drop(db);
    let sends = f.calls("sendMessage").len();
    let mut adapter = f.adapter().await.unwrap();
    tick(&f, &mut adapter).await;
    assert_eq!(f.calls("sendMessage").len(), sends);
    assert!(adapter.status().await.unwrap().replies_enabled);
    adapter.close().await.unwrap();
    let db = rusqlite::Connection::open(&f.path).unwrap();
    assert_eq!(
        db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        9
    );
    let after=db.query_row("SELECT i.content,q.draft,p.message_id,q.control_ordinal FROM items i JOIN question_drafts q ON q.entry_id=i.id JOIN parts p ON p.entry_id=i.id AND p.ordinal=q.control_ordinal WHERE i.id=?1",[ids[0]],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,i64>(2)?,r.get::<_,i64>(3)?))).unwrap();
    assert_eq!(before, after);
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM question_drafts WHERE project_context IS NOT NULL",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
}
