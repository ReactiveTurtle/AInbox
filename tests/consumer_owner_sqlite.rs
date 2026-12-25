//! Actual owner HTTP -> Application -> SQLite atomic admission and grant/revoke checks.
use ainbox::{
    service::{consumer_admin::ConsumerAdminRepository, generate_token},
    sqlite::SqliteInbox,
};
use reqwest::Method;
use serde_json::{Value, json};
#[path = "support/consumer_owner.rs"]
mod support;
use support::{ID, Server};
#[path = "support/sqlite_fixture.rs"]
pub mod native;

async fn database() -> SqliteInbox {
    database_at().await.0
}

async fn database_at() -> (SqliteInbox, std::path::PathBuf) {
    let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("artifacts/consumer-owner")
        .join(generate_token().unwrap());
    std::fs::create_dir_all(&path).unwrap();
    let path = path.join("fixture.sqlite3");
    (SqliteInbox::open(&path).await.unwrap(), path)
}

#[tokio::test]
async fn admitted_retry_precedes_invalid_name_duplicate_and_unknown_grants_without_reissuing_key() {
    let db = database().await;
    db.create_consumer("Source", "personal", true, true)
        .await
        .unwrap();
    let s = Server::start(db.clone()).await;
    let draft = json!({"name":"Owner channel","grants":[{"inbox":"personal","canMarkRead":false}]});
    let response = s
        .owner(Method::POST, "/admin/consumers")
        .header("idempotency-key", ID)
        .json(&draft)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 201);
    let created: Value = response.json().await.unwrap();
    let token = created["token"].as_str().unwrap();
    assert_eq!(token.len(), 71);
    for body in [
        draft.clone(),
        json!({"name":"bad\nname","grants":[]}),
        json!({"name":"ok","grants":[{"inbox":"personal","canMarkRead":false},{"inbox":"personal","canMarkRead":true}]}),
        json!({"name":"ok","grants":[{"inbox":"missing","canMarkRead":false}]}),
        json!({"name":"ok","grants":[{"inbox":"","canMarkRead":false}]}),
    ] {
        let response = s
            .owner(Method::POST, "/admin/consumers")
            .header("idempotency-key", ID)
            .json(&body)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 409);
        assert_eq!(response.headers()["cache-control"], "no-store");
        assert_eq!(
            response.json::<Value>().await.unwrap(),
            json!({"error":"creation_already_admitted"})
        );
    }
    let listed: Value = s
        .owner(Method::GET, "/admin/consumers")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(listed.as_array().unwrap().len(), 1);
    assert_eq!(listed[0]["grants"], draft["grants"]);
    assert!(!listed.to_string().contains(token));
    assert_eq!(db.list_inbox_clients().await.unwrap().len(), 1);
    drop(s);
    db.close().await;
}

async fn seed_owner_actions(probe: &tokio_rusqlite::Connection, own: i64, other: i64) {
    let source: i64 = native::scalar(
        probe,
        "SELECT id FROM consumers WHERE inbox='source'",
        vec![],
    )
    .await
    .unwrap();
    for (index, client, state, started) in [
        (1_i64, own, "pending", None),
        (2, own, "dispatching", Some(1_i64)),
        (3, own, "unknown", Some(1)),
        (4, other, "pending", None),
    ] {
        native::execute(probe, "INSERT INTO notifications(publisher_id,external_id,title,message,created_at_millis) VALUES(?1,?2,'Title','Owner history',1)", vec![source.into(), index.to_string().into()]).await.unwrap();
        let notification: i64 = native::scalar(
            probe,
            "SELECT id FROM notifications WHERE external_id=?1",
            vec![index.to_string().into()],
        )
        .await
        .unwrap();
        native::execute(probe, "INSERT INTO consumer_actions(client_id,operation_id,notification_id,dispatch_id,payload,state,created_at_millis) VALUES(?1,?2,?3,?2,'{\"type\":\"newTask\",\"text\":\"task\"}',?4,1)", vec![client.into(), index.to_string().into(), notification.into(), state.to_owned().into()]).await.unwrap();
        native::execute(probe, "INSERT INTO consumer_action_outbox(dispatch_id,created_at_millis,started_at_millis) VALUES(?1,1,?2)", vec![index.to_string().into(), started.map_or(rusqlite::types::Value::Null, Into::into)]).await.unwrap();
    }
}

async fn assert_preserved_owner_history(probe: &tokio_rusqlite::Connection) {
    let states: String = native::scalar(probe, "SELECT group_concat(state,',') FROM (SELECT state FROM consumer_actions ORDER BY dispatch_id)", vec![]).await.unwrap();
    assert_eq!(states, "rejected,dispatching,unknown,pending");
    for (query, expected) in [
        ("SELECT count(*) FROM consumer_action_outbox", 3),
        (
            "SELECT count(*) FROM notifications WHERE message='Owner history'",
            4,
        ),
        (
            "SELECT count(*) FROM consumers WHERE revoked_at_millis IS NULL",
            1,
        ),
    ] {
        assert_eq!(
            native::scalar::<i64>(probe, query, vec![]).await.unwrap(),
            expected
        );
    }
}

#[tokio::test]
async fn owner_replace_and_revoke_commit_cancellation_atomically_without_touching_started_or_other_work()
 {
    use ainbox::consumers::InboxGrant;
    use ainbox::service::{InboxService, consumers::ConsumerRepository};

    for revoke in [false, true] {
        let (db, path) = database_at().await;
        db.create_consumer("Source", "source", true, true)
            .await
            .unwrap();
        let own = db
            .admin_create_inbox_client(
                "own",
                &[InboxGrant {
                    inbox: "source".into(),
                    can_create_task: true,
                    ..InboxGrant::default()
                }],
            )
            .await
            .unwrap();
        let other = db.admin_create_inbox_client("other", &[]).await.unwrap();
        let probe = native::open(&path, false).await;
        seed_owner_actions(&probe, own.id, other.id).await;
        let s = Server::start(db.clone()).await;
        let (method, suffix) = if revoke {
            (Method::POST, "revoke")
        } else {
            (Method::PUT, "grants")
        };
        let path = format!("/admin/consumers/{}/{suffix}", own.id);
        native::batch(&probe, "CREATE TRIGGER owner_cancel_failure BEFORE UPDATE ON consumer_actions BEGIN SELECT RAISE(ABORT,'owner-cancel-fixture'); END;").await.unwrap();
        assert_eq!(
            s.owner(method.clone(), &path)
                .json(&json!({"grants":[]}))
                .send()
                .await
                .unwrap()
                .status(),
            503
        );
        let rows = db.list_inbox_clients().await.unwrap();
        assert!(rows[0].revoked_at_millis.is_none());
        assert_eq!(
            rows[0].grants.len(),
            1,
            "failed cancellation must roll back grant deletion too"
        );
        assert_eq!(
            native::scalar::<i64>(
                &probe,
                "SELECT count(*) FROM consumer_actions WHERE state='pending'",
                vec![]
            )
            .await
            .unwrap(),
            2
        );
        native::batch(&probe, "DROP TRIGGER owner_cancel_failure;")
            .await
            .unwrap();
        assert_eq!(
            s.owner(method, &path)
                .json(&json!({"grants":[]}))
                .send()
                .await
                .unwrap()
                .status(),
            204
        );
        assert_preserved_owner_history(&probe).await;
        let rows = db.list_inbox_clients().await.unwrap();
        assert_eq!(rows[0].revoked_at_millis.is_some(), revoke);
        assert_eq!(rows[0].grants.len(), usize::from(revoke));
        assert!(rows[1].revoked_at_millis.is_none());
        let client = InboxService::new(db.clone())
            .authenticate_inbox_client(&other.token)
            .await
            .unwrap();
        assert_eq!(db.inbox_client_info(&client).await.unwrap().id, other.id);
        assert_eq!(
            InboxService::new(db.clone())
                .authenticate_inbox_client(&own.token)
                .await
                .is_ok(),
            !revoke
        );
        probe.close().await.unwrap();
        drop(s);
        db.close().await;
    }
}

#[tokio::test]
async fn failed_replacement_preserves_grants_and_revoked_conflicts_keep_first_timestamp() {
    let db = database().await;
    db.create_consumer("Source", "personal", true, true)
        .await
        .unwrap();
    let s = Server::start(db.clone()).await;
    let initial = json!([{ "inbox":"personal","canMarkRead":true,"canCreateTask":true,"canAnswerQuestions":true }]);
    let created: Value = s
        .owner(Method::POST, "/admin/consumers")
        .header("idempotency-key", ID)
        .json(&json!({"name":"Channel","grants":initial}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let id = created["id"].as_i64().unwrap();
    for (grants, status) in [
        (json!([{"inbox":"missing","canMarkRead":false}]), 404),
        (
            json!([{"inbox":"personal","canMarkRead":false},{"inbox":"personal","canMarkRead":false}]),
            400,
        ),
    ] {
        assert_eq!(
            s.owner(Method::PUT, &format!("/admin/consumers/{id}/grants"))
                .json(&json!({"grants":grants}))
                .send()
                .await
                .unwrap()
                .status(),
            status
        );
        let rows: Value = s
            .owner(Method::GET, "/admin/consumers")
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(rows[0]["grants"], initial);
    }
    for id in [-1, 0, id + 1] {
        assert_eq!(
            s.owner(Method::POST, &format!("/admin/consumers/{id}/revoke"))
                .send()
                .await
                .unwrap()
                .status(),
            404
        );
    }
    assert_eq!(
        s.owner(Method::POST, &format!("/admin/consumers/{id}/revoke"))
            .send()
            .await
            .unwrap()
            .status(),
        204
    );
    let first = db.list_inbox_clients().await.unwrap()[0]
        .revoked_at_millis
        .unwrap();
    assert_eq!(
        s.owner(Method::POST, &format!("/admin/consumers/{id}/revoke"))
            .send()
            .await
            .unwrap()
            .status(),
        204
    );
    assert_eq!(
        db.list_inbox_clients().await.unwrap()[0].revoked_at_millis,
        Some(first)
    );
    assert_eq!(
        s.owner(Method::PUT, &format!("/admin/consumers/{id}/grants"))
            .json(&json!({"grants":[]}))
            .send()
            .await
            .unwrap()
            .status(),
        409
    );
    // Domain grant validation remains BEFORE the active-client transaction check.
    assert_eq!(
        s.owner(Method::PUT, &format!("/admin/consumers/{id}/grants"))
            .json(&json!({"grants":[{"inbox":"","canMarkRead":false}]}))
            .send()
            .await
            .unwrap()
            .status(),
        400
    );
    assert_eq!(db.list_inbox_clients().await.unwrap()[0].grants.len(), 1);
    drop(s);
    db.close().await;
}
