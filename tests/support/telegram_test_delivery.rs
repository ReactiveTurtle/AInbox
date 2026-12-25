//! Durable diagnostic sends are independent of notification counters and never replay.
use super::*;
use ainbox_telegram::TestOutcome;

#[tokio::test]
async fn fixed_test_send_is_deduplicated_for_sent_unknown_rejected_and_rate_limited() {
    for expected in [
        TestOutcome::Sent,
        TestOutcome::Unknown,
        TestOutcome::Rejected,
        TestOutcome::RateLimited,
    ] {
        let f = Fixture::new().await;
        {
            let mut state = f.state.lock().unwrap();
            state.unknown = expected == TestOutcome::Unknown;
            state.rejected = expected == TestOutcome::Rejected;
            if expected == TestOutcome::RateLimited {
                state.rate_method = Some("sendMessage");
                state.rate_seconds = Some(60);
                state.rate_remaining = 1;
            }
        }
        let mut adapter = f.adapter().await.unwrap();
        assert_eq!(
            adapter.send_test("not/a/request".into()).await,
            Err(Error::Configuration)
        );
        let receipt = adapter
            .send_test("fixed-test-request".into())
            .await
            .unwrap();
        assert_eq!(receipt.outcome, expected);
        assert_eq!(receipt.message_id.is_some(), expected == TestOutcome::Sent);
        assert_eq!(
            receipt.retry_at_millis.is_some(),
            expected == TestOutcome::RateLimited
        );
        let count = f.state.lock().unwrap().calls.len();
        assert_eq!(
            adapter.send_test(receipt.request_id.clone()).await.unwrap(),
            receipt
        );
        assert_eq!(f.state.lock().unwrap().calls.len(), count);
        let status = adapter.status().await.unwrap();
        assert!(!status.enabled);
        assert_eq!(
            status.sent + status.unknown + status.pending + status.sending,
            0
        );
        assert_eq!(status.last_test, Some(receipt.clone()));
        assert_eq!(f.calls("sendMessage")[0]["chat_id"], 42);
        assert_eq!(
            f.calls("sendMessage")[0]["text"],
            "AInbox: Telegram подключён. Это тестовое сообщение."
        );
        adapter.close().await.unwrap();
        let mut adapter = f.adapter().await.unwrap();
        assert_eq!(
            adapter.send_test(receipt.request_id.clone()).await.unwrap(),
            receipt
        );
        assert_eq!(f.calls("sendMessage").len(), 1);
        adapter.close().await.unwrap();
    }
}

#[tokio::test]
async fn test_send_requires_durable_reservation_and_lost_receipt_recovers_only_as_unknown() {
    let f = Fixture::new().await;
    let mut adapter = f.adapter().await.unwrap();
    let db = rusqlite::Connection::open(&f.path).unwrap();
    db.execute_batch("CREATE TRIGGER deny_test BEFORE INSERT ON test_sends BEGIN SELECT RAISE(FAIL,'fixture'); END;").unwrap();
    assert_eq!(
        adapter.send_test("reservation".into()).await,
        Err(Error::Storage)
    );
    assert!(f.calls("sendMessage").is_empty());
    db.execute_batch("DROP TRIGGER deny_test; CREATE TRIGGER lose_receipt BEFORE UPDATE ON test_sends WHEN NEW.outcome='sent' BEGIN SELECT RAISE(FAIL,'fixture'); END;").unwrap();
    assert_eq!(
        adapter.send_test("receipt-lost".into()).await,
        Err(Error::Storage)
    );
    assert_eq!(f.calls("sendMessage").len(), 1);
    assert_eq!(
        adapter.status().await.unwrap().last_test.unwrap().outcome,
        TestOutcome::Sending
    );
    adapter.close().await.unwrap();
    db.execute_batch("DROP TRIGGER lose_receipt;").unwrap();
    drop(db);
    let mut adapter = f.adapter().await.unwrap();
    let count = f.state.lock().unwrap().calls.len();
    assert_eq!(
        adapter
            .send_test("receipt-lost".into())
            .await
            .unwrap()
            .outcome,
        TestOutcome::Unknown
    );
    assert_eq!(f.state.lock().unwrap().calls.len(), count);
    assert_eq!(f.calls("sendMessage").len(), 1);
    adapter.close().await.unwrap();
}

#[tokio::test]
async fn v2_to_v3_test_receipt_migration_is_binding_checked_and_preserves_delivery() {
    let f = Fixture::new().await;
    let mut adapter = f.adapter().await.unwrap();
    adapter.set_enabled(true, 1).await.unwrap();
    adapter.close().await.unwrap();
    let db = rusqlite::Connection::open(&f.path).unwrap();
    fixture_remove_v4_reply_assets(&db);
    db.execute_batch("DROP TABLE test_sends; PRAGMA user_version=2;")
        .unwrap();
    drop(db);
    assert!(matches!(
        Adapter::open(
            &f.path,
            Consumer::new(&f.core, f.reader_id + 1, &f.reader_token).unwrap(),
            Bot::loopback_fixture(7, BOT_TOKEN.into(), &f.bot).unwrap(),
            42,
            42
        )
        .await,
        Err(Error::ForeignState)
    ));
    let db = rusqlite::Connection::open(&f.path).unwrap();
    assert_eq!(
        db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        2
    );
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM sqlite_schema WHERE name='test_sends'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
    drop(db);
    let adapter = f.adapter().await.unwrap();
    let status = adapter.status().await.unwrap();
    assert!(status.enabled);
    assert_eq!(status.cutoff_millis, 1);
    assert!(status.last_test.is_none());
    assert!(!status.replies_enabled);
    adapter.close().await.unwrap();
    let db = rusqlite::Connection::open(&f.path).unwrap();
    assert_eq!(
        db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        9
    );
}
