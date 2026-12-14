use super::*;
use std::{path::PathBuf, process::Command};

fn fixture_file(label: &str) -> PathBuf {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("artifacts/sqlite-files")
        .join(crate::service::generate_token().unwrap());
    std::fs::create_dir_all(&folder).unwrap();
    folder.join(format!("{label} — локальная база.sqlite3"))
}

async fn publisher(pool: &SqlitePool) -> i64 {
    sqlx::query_scalar("INSERT INTO consumers(name,inbox,key_hash,can_read,can_publish) VALUES('fixture','personal',?1,1,1) RETURNING id")
        .bind(crate::service::token_hash("not-a-real-consumer-key"))
        .fetch_one(pool).await.unwrap()
}

async fn pair(tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>, publisher: i64, external: &str) -> i64 {
    let id = sqlx::query_scalar("INSERT INTO notifications(publisher_id,external_id,title,message,created_at_millis) VALUES(?1,?2,'Fixture',?3,?4) RETURNING id")
        .bind(publisher).bind(external).bind("Точный текст 😀\n'sql' — данные")
        .bind(crate::service::admin::now()).fetch_one(&mut **tx).await.unwrap();
    sqlx::query("INSERT INTO notification_outbox(notification_id,created_at_millis) VALUES(?1,?2)")
        .bind(id)
        .bind(crate::service::admin::now())
        .execute(&mut **tx)
        .await
        .unwrap();
    id
}

#[tokio::test]
async fn local_file_migration_and_connection_settings_survive_reopen() {
    let path = fixture_file("settings");
    let db = SqliteInbox::open(&path).await.unwrap();
    assert!(path.is_file());
    let version: String = sqlx::query_scalar("SELECT sqlite_version()")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert!(supported_version(&version));
    let mut connections = Vec::new();
    for _ in 0..5 {
        connections.push(db.pool.acquire().await.unwrap());
    }
    for mut c in connections {
        assert_eq!(
            sqlx::query_scalar::<_, String>("PRAGMA journal_mode")
                .fetch_one(&mut *c)
                .await
                .unwrap(),
            "wal"
        );
        assert_eq!(
            sqlx::query_scalar::<_, i64>("PRAGMA synchronous")
                .fetch_one(&mut *c)
                .await
                .unwrap(),
            2
        );
        assert_eq!(
            sqlx::query_scalar::<_, i64>("PRAGMA foreign_keys")
                .fetch_one(&mut *c)
                .await
                .unwrap(),
            1
        );
        assert_eq!(
            sqlx::query_scalar::<_, i64>("PRAGMA busy_timeout")
                .fetch_one(&mut *c)
                .await
                .unwrap(),
            5000
        );
    }
    assert_eq!(
        sqlx::query_scalar::<_, i64>("PRAGMA application_id")
            .fetch_one(&db.pool)
            .await
            .unwrap(),
        APPLICATION_ID
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM _sqlx_migrations WHERE success")
            .fetch_one(&db.pool)
            .await
            .unwrap(),
        6
    );
    let p = publisher(&db.pool).await;
    let mut tx = db.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    pair(&mut tx, p, "reopen").await;
    tx.commit().await.unwrap();
    db.close().await;
    let reopened = SqliteInbox::open(&path).await.unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT message FROM notifications")
            .fetch_one(&reopened.pool)
            .await
            .unwrap(),
        "Точный текст 😀\n'sql' — данные"
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM notification_outbox")
            .fetch_one(&reopened.pool)
            .await
            .unwrap(),
        1
    );
    reopened.close().await;
}

#[tokio::test]
async fn rollback_constraints_and_foreign_keys_do_not_admit_partial_records() {
    let db = SqliteInbox::open(&fixture_file("atomicity")).await.unwrap();
    let p = publisher(&db.pool).await;
    let mut tx = db.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    let id = pair(&mut tx, p, "rolled-back").await;
    assert!(
        sqlx::query(
            "INSERT INTO notification_outbox(notification_id,created_at_millis) VALUES(?1,1)"
        )
        .bind(id)
        .execute(&mut *tx)
        .await
        .is_err()
    );
    tx.rollback().await.unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM notifications")
            .fetch_one(&db.pool)
            .await
            .unwrap(),
        0
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM notification_outbox")
            .fetch_one(&db.pool)
            .await
            .unwrap(),
        0
    );
    assert!(
        sqlx::query(
            "INSERT INTO notification_outbox(notification_id,created_at_millis) VALUES(99999,1)"
        )
        .execute(&db.pool)
        .await
        .is_err()
    );
    assert!(sqlx::query("INSERT INTO consumers(name,inbox,key_hash,can_read,can_publish) VALUES('invalid','personal',X'00',1,0)").execute(&db.pool).await.is_err());
    let mut tx = db.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    pair(&mut tx, p, "committed").await;
    tx.commit().await.unwrap();
    let mut tx = db.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    assert!(sqlx::query("INSERT INTO notifications(publisher_id,external_id,title,message,created_at_millis) VALUES(?1,'committed','Other','Conflict',1)").bind(p).execute(&mut *tx).await.is_err());
    tx.rollback().await.unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM notifications")
            .fetch_one(&db.pool)
            .await
            .unwrap(),
        1
    );
    db.close().await;
}

#[tokio::test]
async fn wal_reader_sees_only_committed_rows_and_writers_keep_cursor_order() {
    let db = SqliteInbox::open(&fixture_file("concurrency"))
        .await
        .unwrap();
    let p = publisher(&db.pool).await;
    let mut first = db.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    let first_id = pair(&mut first, p, "first").await;
    let pool = db.pool.clone();
    let (started, ready) = tokio::sync::oneshot::channel();
    let mut second = tokio::spawn(async move {
        started.send(()).unwrap();
        let mut tx = pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
        let id = pair(&mut tx, p, "second").await;
        tx.commit().await.unwrap();
        id
    });
    ready.await.unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(50), &mut second)
            .await
            .is_err()
    );
    let visible: i64 = tokio::time::timeout(
        Duration::from_secs(1),
        sqlx::query_scalar("SELECT count(*) FROM notifications").fetch_one(&db.pool),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(visible, 0);
    first.commit().await.unwrap();
    let second_id = second.await.unwrap();
    assert!(second_id > first_id);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM notification_outbox")
            .fetch_one(&db.pool)
            .await
            .unwrap(),
        2
    );
    let mut tx = db.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    sqlx::query("DELETE FROM notification_outbox WHERE notification_id=?1")
        .bind(second_id)
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query("DELETE FROM notifications WHERE id=?1")
        .bind(second_id)
        .execute(&mut *tx)
        .await
        .unwrap();
    let next = pair(&mut tx, p, "third").await;
    assert!(
        next > second_id,
        "A deleted high ID must never be reused behind a consumer cursor"
    );
    tx.commit().await.unwrap();
    db.close().await;
}

#[tokio::test]
async fn opening_a_foreign_file_is_rejected_without_changing_its_bytes() {
    let path = fixture_file("foreign");
    let mut c = SqliteConnectOptions::new()
        .filename(&path)
        .create_if_missing(true)
        .connect()
        .await
        .unwrap();
    sqlx::query("CREATE TABLE unrelated(id INTEGER PRIMARY KEY,body TEXT); INSERT INTO unrelated VALUES(1,'untouched');")
        .execute(&mut c).await.unwrap();
    c.close().await.unwrap();
    let before = std::fs::read(&path).unwrap();
    assert!(matches!(
        SqliteInbox::open(&path).await,
        Err(ServiceError::Invalid(
            "The selected file is not an AInbox database"
        ))
    ));
    assert_eq!(std::fs::read(&path).unwrap(), before);
    // LIKE 'sqlite_%' would treat '_' as a wildcard and miss this foreign table.
    let lookalike = fixture_file("foreign-prefix-lookalike");
    let mut c = SqliteConnectOptions::new()
        .filename(&lookalike)
        .create_if_missing(true)
        .connect()
        .await
        .unwrap();
    sqlx::query(
        "CREATE TABLE sqliteXnotes(body TEXT); INSERT INTO sqliteXnotes VALUES('untouched');",
    )
    .execute(&mut c)
    .await
    .unwrap();
    c.close().await.unwrap();
    let before = std::fs::read(&lookalike).unwrap();
    assert!(matches!(
        SqliteInbox::open(&lookalike).await,
        Err(ServiceError::Invalid(
            "The selected file is not an AInbox database"
        ))
    ));
    assert_eq!(std::fs::read(&lookalike).unwrap(), before);
    assert!(
        SqliteInbox::open(Path::new("relative.sqlite3"))
            .await
            .is_err()
    );
    #[cfg(windows)]
    assert!(
        SqliteInbox::open(Path::new(r"\\server\share\file.sqlite3"))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn concurrent_initialization_and_newer_migrations_are_not_silently_reset() {
    let path = fixture_file("migration");
    let (a, b) = tokio::join!(SqliteInbox::open(&path), SqliteInbox::open(&path));
    let a = a.unwrap();
    let b = b.unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM _sqlx_migrations")
            .fetch_one(&a.pool)
            .await
            .unwrap(),
        6
    );
    sqlx::query("INSERT INTO _sqlx_migrations(version,description,success,checksum,execution_time) VALUES(999999999999,'Unknown future version',TRUE,X'00',0)")
        .execute(&a.pool).await.unwrap();
    a.close().await;
    b.close().await;
    assert!(SqliteInbox::open(&path).await.is_err());
    let mut c = SqliteConnectOptions::new()
        .filename(&path)
        .read_only(true)
        .connect()
        .await
        .unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM _sqlx_migrations")
            .fetch_one(&mut c)
            .await
            .unwrap(),
        7
    );
    c.close().await.unwrap();
}

#[tokio::test]
async fn process_exit_keeps_committed_wal_and_rolls_back_uncommitted_work() {
    let path = fixture_file("crash");
    let executable = std::env::current_exe().unwrap();
    let child_path = path.clone();
    let output = tokio::task::spawn_blocking(move || {
        Command::new(executable)
            .args([
                "--exact",
                "sqlite::tests::crash_child_commit_and_exit",
                "--ignored",
            ])
            .env("AINBOX_SQLITE_CRASH_FIXTURE", child_path)
            .output()
            .unwrap()
    })
    .await
    .unwrap();
    assert!(output.status.success(), "SQLite crash fixture child failed");
    let reopened = SqliteInbox::open(&path).await.unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM notifications")
            .fetch_one(&reopened.pool)
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM notification_outbox")
            .fetch_one(&reopened.pool)
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT external_id FROM notifications")
            .fetch_one(&reopened.pool)
            .await
            .unwrap(),
        "committed-before-crash"
    );
    assert_eq!(
        sqlx::query_scalar::<_, String>("PRAGMA quick_check")
            .fetch_one(&reopened.pool)
            .await
            .unwrap(),
        "ok"
    );
    reopened.close().await;
}

#[tokio::test]
#[ignore = "internal subprocess fixture invoked by the crash test; requires its explicit file path"]
async fn crash_child_commit_and_exit() {
    let Some(path) = std::env::var_os("AINBOX_SQLITE_CRASH_FIXTURE") else {
        return;
    };
    let db = SqliteInbox::open(Path::new(&path)).await.unwrap();
    let p = publisher(&db.pool).await;
    let mut tx = db.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    pair(&mut tx, p, "committed-before-crash").await;
    tx.commit().await.unwrap();
    let mut tx = db.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    pair(&mut tx, p, "never-committed").await;
    // No Drop/close/checkpoint: mimic loss of the process while a second transaction is open.
    std::process::exit(0);
}

#[test]
fn versions_before_the_wal_reset_fix_are_not_used() {
    assert!(!supported_version("3.51.2"));
    assert!(supported_version("3.51.3"));
    assert!(supported_version("3.52.0"));
    assert!(!supported_version("unexpected"));
}

#[tokio::test]
async fn inbox_api_schema_upgrades_an_existing_foundation_file_without_losing_data() {
    use crate::{
        inbox::NotificationDraft,
        service::{InboxService, token_hash},
    };
    let path = fixture_file("upgrade");
    let mut connection = SqliteConnectOptions::new()
        .filename(&path)
        .create_if_missing(true)
        .foreign_keys(true)
        .disable_statement_logging()
        .connect()
        .await
        .unwrap();
    sqlx::query("PRAGMA application_id = 0x41494e42")
        .execute(&mut connection)
        .await
        .unwrap();
    let original = sqlx::migrate!("./migrations/sqlite");
    sqlx::migrate::Migrator::with_migrations(original.iter().take(1).cloned().collect())
        .run(&mut connection)
        .await
        .unwrap();
    let key = crate::service::generate_token().unwrap();
    sqlx::query("INSERT INTO consumers(id,name,inbox,key_hash,can_read,can_publish) VALUES(1,'existing','personal',?1,1,1)")
        .bind(token_hash(&key)).execute(&mut connection).await.unwrap();
    sqlx::query("INSERT INTO notifications(id,publisher_id,external_id,title,message,created_at_millis,read_at_millis) VALUES(41,1,'legacy','Existing','Original text',123,456)")
        .execute(&mut connection).await.unwrap();
    sqlx::query(
        "INSERT INTO notification_outbox(notification_id,created_at_millis) VALUES(41,123)",
    )
    .execute(&mut connection)
    .await
    .unwrap();
    connection.close().await.unwrap();

    let db = SqliteInbox::open(&path).await.unwrap();
    let service = InboxService::new(db.clone());
    let consumer = service.authenticate(&key).await.unwrap();
    let list = service.list(&consumer, 0, 100, true).await.unwrap();
    assert_eq!(list.items.len(), 1);
    assert_eq!(list.items[0].id, 41);
    assert_eq!(list.items[0].message, "Original text");
    assert_eq!(list.items[0].created_at_millis, 123);
    assert_eq!(list.items[0].read_at_millis, Some(456));
    assert!(list.items[0].completion.is_none());
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM telegram_cleanup_requests")
            .fetch_one(&db.pool)
            .await
            .unwrap(),
        0
    );
    let published = service
        .publish_text(
            &consumer,
            NotificationDraft {
                external_id: "new".into(),
                title: "New".into(),
                message: "After upgrade".into(),
                session_id: None,
            },
        )
        .await
        .unwrap();
    assert!(published.request.id > 41);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM notification_outbox")
            .fetch_one(&db.pool)
            .await
            .unwrap(),
        2
    );
    db.close().await;
}

#[tokio::test]
async fn failed_outbox_request_or_cleanup_rolls_back_the_entire_inbox_action() {
    use crate::{
        choices::ChoiceStatus, inbox::NotificationDraft, service::InboxService,
        text_requests::TextReplyDraft,
    };
    let db = SqliteInbox::open(&fixture_file("api-rollback"))
        .await
        .unwrap();
    let (_, key) = db
        .create_consumer("owner", "personal", true, true)
        .await
        .unwrap();
    let service = InboxService::new(db.clone());
    let consumer = service.authenticate(&key).await.unwrap();
    let draft = NotificationDraft {
        external_id: "atomic".into(),
        title: "Exact".into(),
        message: "Original".into(),
        session_id: None,
    };
    sqlx::query("CREATE TRIGGER reject_outbox BEFORE INSERT ON notification_outbox BEGIN SELECT RAISE(ABORT,'fixture'); END")
        .execute(&db.pool).await.unwrap();
    assert!(matches!(
        service.publish(&consumer, draft.clone()).await,
        Err(ServiceError::Unavailable)
    ));
    assert!(
        service
            .list(&consumer, 0, 100, true)
            .await
            .unwrap()
            .items
            .is_empty()
    );
    sqlx::query("DROP TRIGGER reject_outbox")
        .execute(&db.pool)
        .await
        .unwrap();
    for (table, is_choice) in [("choice_requests", true), ("text_requests", false)] {
        let trigger = if is_choice {
            "CREATE TRIGGER reject_request BEFORE INSERT ON choice_requests BEGIN SELECT RAISE(ABORT,'fixture'); END"
        } else {
            "CREATE TRIGGER reject_request BEFORE INSERT ON text_requests BEGIN SELECT RAISE(ABORT,'fixture'); END"
        };
        sqlx::query(trigger).execute(&db.pool).await.unwrap();
        if is_choice {
            let choice = crate::choices::ChoiceDraft {
                external_id: draft.external_id.clone(),
                title: draft.title.clone(),
                message: draft.message.clone(),
                session_id: None,
                options: vec![crate::choices::ChoiceOption {
                    id: "next".into(),
                    label: "Next".into(),
                    description: None,
                }],
            };
            assert!(matches!(
                service.publish_choice(&consumer, choice).await,
                Err(ServiceError::Unavailable)
            ));
        } else {
            assert!(matches!(
                service.publish_text(&consumer, draft.clone()).await,
                Err(ServiceError::Unavailable)
            ));
        }
        assert!(
            service
                .list(&consumer, 0, 100, true)
                .await
                .unwrap()
                .items
                .is_empty(),
            "{table} failure left a notification"
        );
        assert_eq!(
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM notification_outbox")
                .fetch_one(&db.pool)
                .await
                .unwrap(),
            0
        );
        sqlx::query("DROP TRIGGER reject_request")
            .execute(&db.pool)
            .await
            .unwrap();
    }
    let pending = service
        .publish_text(&consumer, draft)
        .await
        .unwrap()
        .request;
    let id = pending.id;
    sqlx::query("CREATE TRIGGER reject_cleanup BEFORE INSERT ON telegram_cleanup_requests BEGIN SELECT RAISE(ABORT,'fixture'); END")
        .execute(&db.pool).await.unwrap();
    assert!(matches!(
        service.mark_read(&consumer, id).await,
        Err(ServiceError::Unavailable)
    ));
    let reply = TextReplyDraft {
        text: "Exact answer".into(),
    };
    assert!(matches!(
        service.reply_text(&consumer, id, reply.clone()).await,
        Err(ServiceError::Unavailable)
    ));
    let persisted = service.text_request(&consumer, id).await.unwrap();
    assert_eq!(persisted.status, ChoiceStatus::Pending);
    assert!(persisted.reply.is_none());
    assert!(
        service.list(&consumer, 0, 100, true).await.unwrap().items[0]
            .read_at_millis
            .is_none()
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM telegram_cleanup_requests")
            .fetch_one(&db.pool)
            .await
            .unwrap(),
        0
    );
    sqlx::query("DROP TRIGGER reject_cleanup")
        .execute(&db.pool)
        .await
        .unwrap();
    service.mark_read(&consumer, id).await.unwrap();
    service.reply_text(&consumer, id, reply).await.unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, String>(
            "SELECT reason FROM telegram_cleanup_requests WHERE notification_id=?1"
        )
        .bind(id)
        .fetch_one(&db.pool)
        .await
        .unwrap(),
        "answered"
    );
    db.close().await;
}
