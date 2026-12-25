use super::*;
use rusqlite::{TransactionBehavior, params};
use std::{path::PathBuf, process::Command, time::Duration};
#[allow(dead_code)]
#[path = "../../tests/support/sqlite_fixture.rs"]
mod native;

pub(super) fn fixture_file(label: &str) -> PathBuf {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("artifacts/sqlite-files")
        .join(crate::service::generate_token().unwrap());
    std::fs::create_dir_all(&folder).unwrap();
    folder.join(format!("{label} — локальная база.sqlite3"))
}

pub(super) async fn publisher(connection: &Connection) -> i64 {
    native::scalar(connection, "INSERT INTO consumers(name,inbox,key_hash,can_read,can_publish) VALUES('fixture','personal',?1,1,1) RETURNING id", vec![crate::service::token_hash("not-a-real-consumer-key").into()]).await.unwrap()
}

pub(super) fn pair(
    tx: &rusqlite::Connection,
    publisher: i64,
    external: &str,
) -> rusqlite::Result<i64> {
    let id = tx.query_row("INSERT INTO notifications(publisher_id,external_id,title,message,created_at_millis) VALUES(?1,?2,'Fixture',?3,?4) RETURNING id", params![publisher, external, "Точный текст 😀\n'sql' — данные", crate::service::admin::now()], |row| row.get::<_, i64>(0))?;
    tx.execute(
        "INSERT INTO notification_outbox(notification_id,created_at_millis) VALUES(?1,?2)",
        params![id, crate::service::admin::now()],
    )?;
    Ok(id)
}

fn supported_version(version: &str) -> bool {
    let mut parts = version.split('.').map(str::parse::<u32>);
    matches!((parts.next(), parts.next(), parts.next(), parts.next()),
        (Some(Ok(major)), Some(Ok(minor)), Some(Ok(patch)), None) if (major, minor, patch) >= (3, 51, 3))
}

#[tokio::test]
async fn local_file_migration_and_connection_settings_survive_reopen() {
    let path = fixture_file("settings");
    let db = SqliteInbox::open(&path).await.unwrap();
    assert!(path.is_file());
    let version: String = native::scalar(&db.connection, "SELECT sqlite_version()", vec![])
        .await
        .unwrap();
    assert!(supported_version(&version));
    // Independent production handles replace the retired driver's pool leases.
    for _ in 0..5 {
        let c = SqliteInbox::open(&path).await.unwrap();
        assert_eq!(
            native::scalar::<String>(&c.connection, "PRAGMA journal_mode", vec![])
                .await
                .unwrap(),
            "wal"
        );
        for (sql, expected) in [
            ("PRAGMA synchronous", 2),
            ("PRAGMA foreign_keys", 1),
            ("PRAGMA busy_timeout", 5000),
        ] {
            assert_eq!(
                native::scalar::<i64>(&c.connection, sql, vec![])
                    .await
                    .unwrap(),
                expected
            );
        }
        c.close().await;
    }
    assert_eq!(
        native::scalar::<i64>(&db.connection, "PRAGMA application_id", vec![])
            .await
            .unwrap(),
        APPLICATION_ID
    );
    assert_eq!(
        native::scalar::<i64>(
            &db.connection,
            "SELECT count(*) FROM _sqlx_migrations WHERE success",
            vec![]
        )
        .await
        .unwrap(),
        13
    );
    let p = publisher(&db.connection).await;
    db.connection
        .call(move |c| -> rusqlite::Result<()> {
            let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
            pair(&tx, p, "reopen")?;
            tx.commit()
        })
        .await
        .unwrap();
    let clone = db.clone();
    db.close().await;
    assert!(
        crate::service::InboxRepository::health(&clone)
            .await
            .is_err(),
        "close must close every clone"
    );
    let reopened = SqliteInbox::open(&path).await.unwrap();
    assert_eq!(
        native::scalar::<String>(
            &reopened.connection,
            "SELECT message FROM notifications",
            vec![]
        )
        .await
        .unwrap(),
        "Точный текст 😀\n'sql' — данные"
    );
    assert_eq!(
        native::scalar::<i64>(
            &reopened.connection,
            "SELECT count(*) FROM notification_outbox",
            vec![]
        )
        .await
        .unwrap(),
        1
    );
    reopened.close().await;
}

#[tokio::test]
async fn rollback_constraints_and_foreign_keys_do_not_admit_partial_records() {
    let db = SqliteInbox::open(&fixture_file("atomicity")).await.unwrap();
    let p = publisher(&db.connection).await;
    db.connection.call(move |c| -> rusqlite::Result<()> {
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let id = pair(&tx, p, "rolled-back")?;
        assert!(tx.execute("INSERT INTO notification_outbox(notification_id,created_at_millis) VALUES(?1,1)", [id]).is_err());
        tx.rollback()
    }).await.unwrap();
    for table in ["notifications", "notification_outbox"] {
        assert_eq!(
            native::scalar::<i64>(
                &db.connection,
                &format!("SELECT count(*) FROM {table}"),
                vec![]
            )
            .await
            .unwrap(),
            0
        );
    }
    assert!(
        native::execute(
            &db.connection,
            "INSERT INTO notification_outbox(notification_id,created_at_millis) VALUES(99999,1)",
            vec![]
        )
        .await
        .is_err()
    );
    assert!(native::execute(&db.connection, "INSERT INTO consumers(name,inbox,key_hash,can_read,can_publish) VALUES('invalid','personal',X'00',1,0)", vec![]).await.is_err());
    db.connection.call(move |c| -> rusqlite::Result<()> {
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        pair(&tx, p, "committed")?;
        tx.commit()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        assert!(tx.execute("INSERT INTO notifications(publisher_id,external_id,title,message,created_at_millis) VALUES(?1,'committed','Other','Conflict',1)", [p]).is_err());
        tx.rollback()
    }).await.unwrap();
    assert_eq!(
        native::scalar::<i64>(&db.connection, "SELECT count(*) FROM notifications", vec![])
            .await
            .unwrap(),
        1
    );
    db.close().await;
}

#[tokio::test]
async fn wal_reader_sees_only_committed_rows_and_writers_keep_cursor_order() {
    let path = fixture_file("concurrency");
    let db = SqliteInbox::open(&path).await.unwrap();
    let second_db = SqliteInbox::open(&path).await.unwrap();
    let reader = SqliteInbox::open(&path).await.unwrap();
    let p = publisher(&db.connection).await;
    let (started, ready) = tokio::sync::oneshot::channel();
    let (commit, gate) = std::sync::mpsc::channel();
    let first_connection = db.connection.clone();
    let first = tokio::spawn(async move {
        first_connection
            .call(move |c| -> rusqlite::Result<i64> {
                let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
                let id = pair(&tx, p, "first")?;
                started.send(()).unwrap();
                gate.recv_timeout(Duration::from_secs(5)).unwrap();
                tx.commit()?;
                Ok(id)
            })
            .await
            .unwrap()
    });
    ready.await.unwrap();
    let (started, ready) = tokio::sync::oneshot::channel();
    let second_connection = second_db.connection.clone();
    let mut second = tokio::spawn(async move {
        started.send(()).unwrap();
        second_connection
            .call(move |c| -> rusqlite::Result<i64> {
                let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
                let id = pair(&tx, p, "second")?;
                tx.commit()?;
                Ok(id)
            })
            .await
            .unwrap()
    });
    ready.await.unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(50), &mut second)
            .await
            .is_err()
    );
    let visible: i64 = tokio::time::timeout(
        Duration::from_secs(1),
        native::scalar(
            &reader.connection,
            "SELECT count(*) FROM notifications",
            vec![],
        ),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(visible, 0);
    commit.send(()).unwrap();
    let first_id = first.await.unwrap();
    let second_id = second.await.unwrap();
    assert!(second_id > first_id);
    assert_eq!(
        native::scalar::<i64>(
            &db.connection,
            "SELECT count(*) FROM notification_outbox",
            vec![]
        )
        .await
        .unwrap(),
        2
    );
    db.connection
        .call(move |c| -> rusqlite::Result<()> {
            let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
            tx.execute(
                "DELETE FROM notification_outbox WHERE notification_id=?1",
                [second_id],
            )?;
            tx.execute("DELETE FROM notifications WHERE id=?1", [second_id])?;
            assert!(
                pair(&tx, p, "third")? > second_id,
                "A deleted high ID must never be reused behind a consumer cursor"
            );
            tx.commit()
        })
        .await
        .unwrap();
    db.close().await;
    second_db.close().await;
    reader.close().await;
}

#[tokio::test]
async fn opening_a_foreign_file_is_rejected_without_changing_its_bytes() {
    for (label, sql) in [
        (
            "foreign",
            "CREATE TABLE unrelated(id INTEGER PRIMARY KEY,body TEXT); INSERT INTO unrelated VALUES(1,'untouched');",
        ),
        // LIKE 'sqlite_%' would miss this foreign lookalike because '_' is a wildcard.
        (
            "foreign-prefix-lookalike",
            "CREATE TABLE sqliteXnotes(body TEXT); INSERT INTO sqliteXnotes VALUES('untouched');",
        ),
    ] {
        let path = fixture_file(label);
        let c = native::open(&path, false).await;
        native::batch(&c, sql).await.unwrap();
        c.close().await.unwrap();
        let before = std::fs::read(&path).unwrap();
        assert!(matches!(
            SqliteInbox::open(&path).await,
            Err(ServiceError::Invalid(
                "The selected file is not an AInbox database"
            ))
        ));
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }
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
        native::scalar::<i64>(
            &a.connection,
            "SELECT count(*) FROM _sqlx_migrations",
            vec![]
        )
        .await
        .unwrap(),
        13
    );
    native::execute(&a.connection, "INSERT INTO _sqlx_migrations(version,description,success,checksum,execution_time) VALUES(999999999999,'Unknown future version',TRUE,X'00',0)", vec![]).await.unwrap();
    a.close().await;
    b.close().await;
    assert!(SqliteInbox::open(&path).await.is_err());
    let c = native::open(&path, true).await;
    assert_eq!(
        native::scalar::<i64>(&c, "SELECT count(*) FROM _sqlx_migrations", vec![])
            .await
            .unwrap(),
        14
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
    for table in ["notifications", "notification_outbox"] {
        assert_eq!(
            native::scalar::<i64>(
                &reopened.connection,
                &format!("SELECT count(*) FROM {table}"),
                vec![]
            )
            .await
            .unwrap(),
            1
        );
    }
    assert_eq!(
        native::scalar::<String>(
            &reopened.connection,
            "SELECT external_id FROM notifications",
            vec![]
        )
        .await
        .unwrap(),
        "committed-before-crash"
    );
    assert_eq!(
        native::scalar::<String>(&reopened.connection, "PRAGMA quick_check", vec![])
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
    let p = publisher(&db.connection).await;
    db.connection
        .call(move |c| -> rusqlite::Result<()> {
            let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
            pair(&tx, p, "committed-before-crash")?;
            tx.commit()?;
            let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
            pair(&tx, p, "never-committed")?;
            // No Drop/close/checkpoint: loss of process with a second transaction open.
            std::process::exit(0);
        })
        .await
        .unwrap();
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
    let connection = native::open(&path, false).await;
    native::old_prefix(&connection, 1).await;
    let key = crate::service::generate_token().unwrap();
    native::execute(&connection, "INSERT INTO consumers(id,name,inbox,key_hash,can_read,can_publish) VALUES(1,'existing','personal',?1,1,1)", vec![token_hash(&key).into()]).await.unwrap();
    native::execute(&connection, "INSERT INTO notifications(id,publisher_id,external_id,title,message,created_at_millis,read_at_millis) VALUES(41,1,'legacy','Existing','Original text',123,456)", vec![]).await.unwrap();
    native::execute(
        &connection,
        "INSERT INTO notification_outbox(notification_id,created_at_millis) VALUES(41,123)",
        vec![],
    )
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
        native::scalar::<i64>(
            &db.connection,
            "SELECT count(*) FROM telegram_cleanup_requests",
            vec![]
        )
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
        native::scalar::<i64>(
            &db.connection,
            "SELECT count(*) FROM notification_outbox",
            vec![]
        )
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
    native::execute(&db.connection, "CREATE TRIGGER reject_outbox BEFORE INSERT ON notification_outbox BEGIN SELECT RAISE(ABORT,'fixture'); END", vec![]).await.unwrap();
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
    native::execute(&db.connection, "DROP TRIGGER reject_outbox", vec![])
        .await
        .unwrap();
    for (table, is_choice) in [("choice_requests", true), ("text_requests", false)] {
        let trigger = if is_choice {
            "CREATE TRIGGER reject_request BEFORE INSERT ON choice_requests BEGIN SELECT RAISE(ABORT,'fixture'); END"
        } else {
            "CREATE TRIGGER reject_request BEFORE INSERT ON text_requests BEGIN SELECT RAISE(ABORT,'fixture'); END"
        };
        native::execute(&db.connection, trigger, vec![])
            .await
            .unwrap();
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
            native::scalar::<i64>(
                &db.connection,
                "SELECT count(*) FROM notification_outbox",
                vec![]
            )
            .await
            .unwrap(),
            0
        );
        native::execute(&db.connection, "DROP TRIGGER reject_request", vec![])
            .await
            .unwrap();
    }
    let id = service
        .publish_text(&consumer, draft)
        .await
        .unwrap()
        .request
        .id;
    native::execute(&db.connection, "CREATE TRIGGER reject_cleanup BEFORE INSERT ON telegram_cleanup_requests BEGIN SELECT RAISE(ABORT,'fixture'); END", vec![]).await.unwrap();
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
        native::scalar::<i64>(
            &db.connection,
            "SELECT count(*) FROM telegram_cleanup_requests",
            vec![]
        )
        .await
        .unwrap(),
        0
    );
    native::execute(&db.connection, "DROP TRIGGER reject_cleanup", vec![])
        .await
        .unwrap();
    service.mark_read(&consumer, id).await.unwrap();
    service.reply_text(&consumer, id, reply).await.unwrap();
    assert_eq!(
        native::scalar::<String>(
            &db.connection,
            "SELECT reason FROM telegram_cleanup_requests WHERE notification_id=?1",
            vec![id.into()]
        )
        .await
        .unwrap(),
        "answered"
    );
    db.close().await;
}
