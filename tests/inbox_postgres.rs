//! Explicit opt-in only: point AINBOX_TEST_DATABASE_URL at a dedicated AInbox test database.
#![cfg(feature = "legacy-postgres")]

use ainbox::{
    inbox::{InboxEntry, InboxPage, NotificationDraft},
    postgres::PostgresInbox,
    service::{InboxService, generate_token, http},
};
use reqwest::StatusCode;
use sqlx::Row;

#[tokio::test]
#[ignore = "requires an explicitly configured dedicated AINBOX_TEST_DATABASE_URL"]
async fn legacy_read_backfill_keeps_earliest_explicit_receipt() {
    let url = std::env::var("AINBOX_TEST_DATABASE_URL").expect("Dedicated test DB required");
    let pool = sqlx::PgPool::connect(&url)
        .await
        .unwrap_or_else(|_| panic!("Test DB unavailable"));
    let mut tx = pool.begin().await.unwrap();
    sqlx::raw_sql("CREATE TEMP TABLE legacy_read_notifications(id BIGINT PRIMARY KEY); CREATE TEMP TABLE legacy_read_receipts(notification_id BIGINT,read_at_millis BIGINT); INSERT INTO legacy_read_notifications VALUES(1),(2); INSERT INTO legacy_read_receipts VALUES(1,200),(1,100);")
        .execute(&mut *tx).await.unwrap();
    let migration = include_str!("../migrations/202611200006_shared_notification_read.sql")
        .replace("ainbox.notifications", "legacy_read_notifications")
        .replace("ainbox.notification_receipts", "legacy_read_receipts");
    // Only fixed repository SQL and fixed temp-table names; no external input.
    sqlx::raw_sql(sqlx::AssertSqlSafe(migration))
        .execute(&mut *tx)
        .await
        .unwrap();
    let marks: Vec<Option<i64>> =
        sqlx::query_scalar("SELECT read_at_millis FROM legacy_read_notifications ORDER BY id")
            .fetch_all(&mut *tx)
            .await
            .unwrap();
    assert_eq!(marks, vec![Some(100), None]);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM legacy_read_receipts")
            .fetch_one(&mut *tx)
            .await
            .unwrap(),
        2
    );
    tx.rollback().await.unwrap();
    pool.close().await;
}

#[tokio::test]
#[ignore = "requires an explicitly configured AINBOX_TEST_DATABASE_URL; no database is guessed or created"]
async fn durable_postgres_admission_outbox_and_consumer_isolation() {
    let url = std::env::var("AINBOX_TEST_DATABASE_URL").unwrap_or_else(|_| panic!("Configure a dedicated Unicode AINBOX_TEST_DATABASE_URL without putting credentials in command arguments"));
    let repository = PostgresInbox::connect(&url).await.unwrap_or_else(|_| {
        panic!("Dedicated AInbox PostgreSQL test connection/migration failed (details redacted)")
    });
    let nonce = &generate_token().unwrap()[7..23];
    let inbox = format!("it_{nonce}");
    let (publisher_id, publisher) = repository
        .create_consumer("publisher", &inbox, true, true)
        .await
        .unwrap();
    let (reader_id, reader) = repository
        .create_consumer("reader", &inbox, true, false)
        .await
        .unwrap();
    let (other_id, other) = repository
        .create_consumer("other", &format!("other_{nonce}"), true, false)
        .await
        .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let app = http::router(InboxService::new(repository.clone()));
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let client = reqwest::Client::new();
    let draft = NotificationDraft {
        external_id: "event-1".into(),
        title: "Проверка PostgreSQL".into(),
        message: "Точный результат\nбез обрезания".into(),
        session_id: Some("ses_own_fixture".into()),
    };
    let post = || {
        client
            .post(format!("{origin}/v1/notifications"))
            .bearer_auth(&publisher)
            .json(&draft)
            .send()
    };
    let responses = futures_util::future::join_all((0..6).map(|_| post())).await;
    assert_eq!(
        responses
            .iter()
            .filter(|response| response.as_ref().unwrap().status() == StatusCode::CREATED)
            .count(),
        1
    );
    let mut ids = Vec::new();
    for response in responses {
        let response = response.unwrap();
        assert!(response.status().is_success());
        ids.push(response.json::<InboxEntry>().await.unwrap().id);
    }
    assert!(ids.iter().all(|id| *id == ids[0]));
    let id = ids[0];
    let check = sqlx::PgPool::connect(&url)
        .await
        .unwrap_or_else(|_| panic!("Test database unavailable (details redacted)"));
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM ainbox.notification_outbox WHERE notification_id=$1",
    )
    .bind(id)
    .fetch_one(&check)
    .await
    .unwrap();
    assert_eq!(
        count, 1,
        "message and one dispatch fact are committed together"
    );
    let key = sqlx::query("SELECT key_hash FROM ainbox.consumers WHERE id=$1")
        .bind(publisher_id)
        .fetch_one(&check)
        .await
        .unwrap();
    assert_eq!(
        key.get::<Vec<u8>, _>("key_hash").len(),
        32,
        "only a digest is persisted, never the bearer key"
    );
    let marked = client
        .put(format!("{origin}/v1/notifications/{id}/read"))
        .bearer_auth(&publisher)
        .send()
        .await
        .unwrap();
    let read_at = marked.json::<InboxEntry>().await.unwrap().read_at_millis;
    assert!(read_at.is_some());
    assert_eq!(
        post()
            .await
            .unwrap()
            .json::<InboxEntry>()
            .await
            .unwrap()
            .read_at_millis,
        read_at
    );
    let unread: InboxPage = client
        .get(format!("{origin}/v1/inbox"))
        .bearer_auth(&reader)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(unread.items.len(), 1);
    assert_eq!(unread.items[0].read_at_millis, read_at);
    // Both consumers can acknowledge the same human inbox item. Races retain
    // the first timestamp; shared read state does not remove either reader's item.
    let repeated = futures_util::future::join_all((0..6).map(|n| {
        client
            .put(format!("{origin}/v1/notifications/{id}/read"))
            .bearer_auth(if n % 2 == 0 { &reader } else { &publisher })
            .send()
    }))
    .await;
    for response in repeated {
        assert_eq!(
            response
                .unwrap()
                .json::<InboxEntry>()
                .await
                .unwrap()
                .read_at_millis,
            read_at
        );
    }
    assert_eq!(
        client
            .put(format!("{origin}/v1/notifications/{id}/read"))
            .bearer_auth(&other)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::NOT_FOUND
    );
    let hidden: InboxPage = client
        .get(format!("{origin}/v1/inbox"))
        .bearer_auth(&other)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(hidden.items.is_empty());
    server.abort();
    let _ = server.await;
    let restarted = PostgresInbox::connect(&url).await.unwrap();
    let app = http::router(InboxService::new(restarted.clone()));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let page: InboxPage = client
        .get(format!("{origin}/v1/inbox"))
        .bearer_auth(&reader)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(page.items[0].message, draft.message);
    assert_eq!(page.items[0].read_at_millis, read_at);
    restarted.revoke_consumer(reader_id).await.unwrap();
    assert_eq!(
        client
            .get(format!("{origin}/v1/inbox"))
            .bearer_auth(&reader)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    restarted.revoke_consumer(publisher_id).await.unwrap();
    restarted.revoke_consumer(other_id).await.unwrap();
    server.abort();
    let _ = server.await;
    check.close().await;
}
