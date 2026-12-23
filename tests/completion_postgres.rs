#![cfg(feature = "legacy-postgres")]
use ainbox::{
    inbox::{InboxPage, NotificationDraft},
    postgres::PostgresInbox,
    service::{InboxService, generate_token},
    session_completion::{Completion, SessionObservation},
};

fn observation(revision: i64, idle: Option<&str>, managed: bool) -> SessionObservation {
    SessionObservation {
        session_id: "ses_lifecycle".into(),
        revision,
        created_by_todograph: managed,
        completion: idle.map(|id| Completion {
            idle_message_id: id.into(),
            message_id: format!("msg_answer_{revision}"),
            text: format!("Итог {revision}\nбез сокращения"),
        }),
    }
}

#[tokio::test]
#[ignore = "requires the explicitly selected AINBOX_TEST_DATABASE_URL"]
async fn completion_supersession_is_durable_scoped_and_independent_of_read_receipts() {
    let url = std::env::var("AINBOX_TEST_DATABASE_URL").expect("Select a dedicated test database");
    let repo = PostgresInbox::connect(&url)
        .await
        .unwrap_or_else(|_| panic!("Test PostgreSQL connection failed"));
    let inbox = format!("completion_{}", &generate_token().unwrap()[7..23]);
    let (publisher_id, key) = repo
        .create_consumer("opencode", &inbox, true, true)
        .await
        .unwrap();
    let (reader_id, reader_key) = repo
        .create_consumer("reader", &inbox, true, false)
        .await
        .unwrap();
    let service = InboxService::new(repo.clone());
    let publisher = service.authenticate(&key).await.unwrap();
    let reader = service.authenticate(&reader_key).await.unwrap();
    let origin = "http://127.0.0.1:19991/";
    repo.reconcile_completion(&publisher, origin, &observation(1, None, false))
        .await
        .unwrap();
    let completed = observation(2, Some("msg_idle_a"), false);
    let results = futures_util::future::join_all(
        (0..6).map(|_| repo.reconcile_completion(&publisher, origin, &completed)),
    )
    .await;
    assert!(results.into_iter().all(|result| result.is_ok()));
    let first: InboxPage = service.list(&reader, 0, 100, false).await.unwrap();
    assert_eq!(first.items.len(), 1);
    let old = first.items[0].clone();
    assert_eq!(
        old.completion.as_ref().unwrap().idle_message_id,
        "msg_idle_a"
    );
    assert_eq!(old.message, completed.completion.as_ref().unwrap().text);
    service.mark_read(&reader, old.id).await.unwrap();
    service
        .publish(
            &publisher,
            NotificationDraft {
                external_id: "ordinary".into(),
                title: "Не completion".into(),
                message: "Сохранить при продолжении".into(),
                session_id: Some("ses_lifecycle".into()),
            },
        )
        .await
        .unwrap();

    repo.reconcile_completion(&publisher, origin, &observation(3, None, false))
        .await
        .unwrap();
    let active = service.list(&reader, 0, 100, false).await.unwrap();
    assert_eq!(active.items.len(), 1);
    assert_eq!(active.items[0].external_id, "ordinary");
    let history = service.list(&reader, 0, 100, true).await.unwrap();
    assert_eq!(history.items.len(), 2);
    assert!(history.items[0].superseded_at_millis.is_some());
    assert!(history.items[0].read_at_millis.is_some());
    assert_eq!(
        service.list(&publisher, 0, 100, true).await.unwrap().items[0].read_at_millis,
        history.items[0].read_at_millis
    );
    let check = sqlx::PgPool::connect(&url)
        .await
        .unwrap_or_else(|_| panic!("Test DB check failed"));
    let cancelled: Option<i64> = sqlx::query_scalar(
        "SELECT cancelled_at_millis FROM ainbox.notification_outbox WHERE notification_id=$1",
    )
    .bind(old.id)
    .fetch_one(&check)
    .await
    .unwrap();
    assert!(cancelled.is_some());

    let next = observation(4, Some("msg_idle_b"), false);
    repo.reconcile_completion(&publisher, origin, &next)
        .await
        .unwrap();
    repo.reconcile_completion(&publisher, origin, &completed)
        .await
        .unwrap(); // Delayed duplicate cannot restore A.
    let active = service.list(&reader, 0, 100, false).await.unwrap();
    assert_eq!(active.items.len(), 2);
    assert_eq!(
        active.items[1].completion.as_ref().unwrap().idle_message_id,
        "msg_idle_b"
    );
    let restarted = PostgresInbox::connect(&url)
        .await
        .unwrap_or_else(|_| panic!("Reconstruction failed"));
    restarted
        .reconcile_completion(&publisher, origin, &next)
        .await
        .unwrap();
    assert_eq!(
        service
            .list(&reader, 0, 100, true)
            .await
            .unwrap()
            .items
            .len(),
        3
    );

    // Same session ID on another connection has an independent lifecycle.
    let other_origin = "http://127.0.0.1:19992/";
    restarted
        .reconcile_completion(&publisher, other_origin, &observation(1, None, false))
        .await
        .unwrap();
    restarted
        .reconcile_completion(
            &publisher,
            other_origin,
            &observation(2, Some("msg_other_idle"), false),
        )
        .await
        .unwrap();
    restarted
        .reconcile_completion(&publisher, origin, &observation(5, None, true))
        .await
        .unwrap();
    restarted
        .reconcile_completion(
            &publisher,
            origin,
            &observation(6, Some("msg_never_publish"), false),
        )
        .await
        .unwrap();
    let active = service.list(&reader, 0, 100, false).await.unwrap();
    assert_eq!(active.items.len(), 2); // Ordinary + other connection; no TodoGraph completion.
    assert_eq!(
        active.items[1].completion.as_ref().unwrap().idle_message_id,
        "msg_other_idle"
    );
    assert_eq!(
        service
            .list(&reader, 0, 100, true)
            .await
            .unwrap()
            .items
            .len(),
        4
    );

    // A first snapshot of an already completed turn is only a baseline, not a backlog blast.
    restarted
        .reconcile_completion(&publisher, "http://127.0.0.1:19993/", &completed)
        .await
        .unwrap();
    assert_eq!(
        service
            .list(&reader, 0, 100, true)
            .await
            .unwrap()
            .items
            .len(),
        4
    );
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM ainbox.notification_outbox WHERE notification_id=$1",
    )
    .bind(old.id)
    .fetch_one(&check)
    .await
    .unwrap();
    assert_eq!(count, 1);
    repo.revoke_consumer(publisher_id).await.unwrap();
    repo.revoke_consumer(reader_id).await.unwrap();
}
