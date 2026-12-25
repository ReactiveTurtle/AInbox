//! Disposable actual HTTP/SQLite identity, legacy-source policy and transactional rechecks.
use ainbox::{service::token_hash, sqlite::SqliteInbox};
use ainbox_application::producers::{
    ProducerIdentityError as Error, ProducerIdentityStore, SourcePrincipal,
};
use ainbox_domain::producers::ProducerCredential;
use reqwest::Method;
use serde_json::{Value, json};
#[path = "support/producer_identity.rs"]
mod fixture;
#[allow(dead_code)]
#[path = "support/sqlite_fixture.rs"]
mod native;
use fixture::Fixture;

async fn source(db: &SqliteInbox, token: &str) -> SourcePrincipal {
    ProducerIdentityStore::authenticate(db, ProducerCredential::parse(token).unwrap())
        .await
        .unwrap()
}
async fn count(probe: &native::Connection, sql: &str) -> i64 {
    native::scalar(probe, sql, vec![]).await.unwrap()
}

#[tokio::test]
async fn exact_source_keys_role_separation_metadata_and_event_body_limit_survive_restart() {
    let mut f = Fixture::new().await;
    let one = f.register("/v1/producers").await;
    let two = f.register("/v1/integrations").await;
    assert_ne!(one["id"], two["id"]);
    assert_ne!(one["token"], two["token"]);
    let probe = native::open(&f.path, false).await;
    let token = format!("ainbox_{}", "aB".repeat(32));
    native::execute(
        &probe,
        "UPDATE consumers SET key_hash=?1 WHERE id=?2",
        vec![
            token_hash(&token).into(),
            one["id"].as_i64().unwrap().into(),
        ],
    )
    .await
    .unwrap();
    let info = f.current(&token).await;
    assert_eq!(info["name"], "Агент 😀");
    assert_eq!(info["apiBaseUrl"], "http://localhost:123/api/");
    assert_eq!(info["includeChildSessions"], false);
    assert!(info["enabledSinceMillis"].is_null());
    assert_eq!(info.as_object().unwrap().len(), 6);
    assert!(info.get("token").is_none() && info.get("keyHash").is_none());
    for changed in [
        token.to_lowercase(),
        format!(" {token}"),
        one["token"].as_str().unwrap().into(),
    ] {
        assert_eq!(
            f.call(Method::GET, "/v1/producers/current", &changed, None)
                .await
                .status(),
            401
        );
    }
    assert!(native::scalar::<bool>(&probe, "SELECT (SELECT inbox FROM consumers WHERE id=?1)<>(SELECT inbox FROM consumers WHERE id=?2)", vec![one["id"].as_i64().unwrap().into(), two["id"].as_i64().unwrap().into()]).await.unwrap());
    assert_eq!(
        native::scalar::<Vec<u8>>(
            &probe,
            "SELECT key_hash FROM consumers WHERE id=?1",
            vec![one["id"].as_i64().unwrap().into()]
        )
        .await
        .unwrap(),
        token_hash(&token)
    );
    let consumer_token = separate_consumer_role(&f, one["id"].as_i64().unwrap(), &token).await;
    event_routes_keep_outer_body_limit(&f, &token).await;
    probe.close().await.unwrap();
    f.restart().await;
    assert_eq!(f.current(&token).await, info);
    assert_eq!(
        f.current(two["token"].as_str().unwrap()).await["id"],
        two["id"]
    );
    assert_eq!(
        f.call(Method::DELETE, "/v1/integrations/current", &token, None)
            .await
            .status(),
        204
    );
    f.restart().await;
    assert_eq!(
        f.call(Method::DELETE, "/v1/producers/current", &token, None)
            .await
            .status(),
        401
    );
    assert_eq!(
        f.call(Method::GET, "/v1/producers/current", &token, None)
            .await
            .status(),
        401
    );
    assert_eq!(
        f.call(Method::GET, "/v1/consumers/current", &consumer_token, None)
            .await
            .status(),
        200
    );
    assert_eq!(
        f.current(two["token"].as_str().unwrap()).await["id"],
        two["id"]
    );
}

async fn separate_consumer_role(f: &Fixture, producer_id: i64, token: &str) -> String {
    let client =
        f.db.admin_create_inbox_client("same name", &[])
            .await
            .unwrap();
    assert_eq!(client.id, producer_id);
    assert_eq!(
        f.call(Method::GET, "/v1/producers/current", &client.token, None)
            .await
            .status(),
        401
    );
    assert_eq!(
        f.call(Method::GET, "/v1/consumers/current", token, None)
            .await
            .status(),
        401
    );
    let consumer: Value = f
        .call(Method::GET, "/v1/consumers/current", &client.token, None)
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(consumer["grants"], json!([]));
    assert_eq!(
        f.call(Method::GET, "/v1/consumers/inbox", &client.token, None)
            .await
            .status(),
        403
    );
    client.token
}

async fn event_routes_keep_outer_body_limit(f: &Fixture, token: &str) {
    for (role, id) in [
        ("producers", "large-canonical"),
        ("integrations", "large-compat"),
    ] {
        let event = json!({"state":"active","externalId":id,"title":"Done","message":"x".repeat(20000),"sourceRef":{"projectId":"p","sessionId":"ses","messageId":id}});
        assert_eq!(
            f.call(
                Method::POST,
                &format!("/v1/{role}/current/events"),
                token,
                Some(event)
            )
            .await
            .status(),
            201
        );
    }
}

#[tokio::test]
async fn legacy_sources_preserve_flag_error_precedence_without_registered_role_prefilter() {
    let f = Fixture::new().await;
    let probe = native::open(&f.path, false).await;
    for (index, read, publish) in [
        (1_i64, false, false),
        (2, true, false),
        (3, false, true),
        (4, true, true),
    ] {
        let token = format!("ainbox_{index:064x}");
        let inserted = native::execute(&probe, "INSERT INTO consumers(name,inbox,key_hash,can_read,can_publish) VALUES(?1,?1,?2,?3,?4)", vec![format!("legacy-{index}").into(), token_hash(&token).into(), read.into(), publish.into()]).await;
        if !read && !publish {
            // This state is covered by pure/HTTP fakes, but cannot exist in real storage.
            assert!(
                inserted
                    .unwrap_err()
                    .to_string()
                    .contains("CHECK constraint failed: can_read OR can_publish")
            );
            continue;
        }
        inserted.unwrap();
        let principal = source(&f.db, &token).await;
        assert_eq!((principal.can_read, principal.can_publish), (read, publish));
        for role in ["producers", "integrations"] {
            assert_eq!(
                f.call(Method::GET, &format!("/v1/{role}/current"), &token, None)
                    .await
                    .status(),
                if read { 404 } else { 403 }
            );
            assert_eq!(
                f.call(Method::DELETE, &format!("/v1/{role}/current"), &token, None)
                    .await
                    .status(),
                if publish { 404 } else { 403 }
            );
        }
    }
    let registration = f.register("/v1/producers").await;
    let token = registration["token"].as_str().unwrap();
    native::execute(
        &probe,
        "UPDATE consumers SET can_read=0 WHERE id=?1",
        vec![registration["id"].as_i64().unwrap().into()],
    )
    .await
    .unwrap();
    assert_eq!(
        f.call(Method::GET, "/v1/producers/current", token, None)
            .await
            .status(),
        403
    );
    // Self revoke needs publish only; it must not reuse action-connection's read+publish check.
    assert_eq!(
        f.call(Method::DELETE, "/v1/producers/current", token, None)
            .await
            .status(),
        204
    );
    probe.close().await.unwrap();
}

#[tokio::test]
async fn cached_source_rechecks_exact_id_inbox_active_and_registration_not_display_name() {
    let f = Fixture::new().await;
    let registration = f.register("/v1/producers").await;
    let token = registration["token"].as_str().unwrap();
    let mut cached = source(&f.db, token).await;
    let id = cached.id;
    cached.id = 0;
    assert_eq!(
        ProducerIdentityStore::current(&f.db, &cached).await,
        Err(Error::NotFound)
    );
    assert_eq!(
        ProducerIdentityStore::revoke(&f.db, &cached).await,
        Err(Error::NotFound)
    );
    cached.id = id;
    let inbox = cached.inbox.clone();
    cached.inbox = "not-this-source".into();
    assert_eq!(
        ProducerIdentityStore::current(&f.db, &cached).await,
        Err(Error::NotFound)
    );
    assert_eq!(
        ProducerIdentityStore::revoke(&f.db, &cached).await,
        Err(Error::NotFound)
    );
    cached.inbox = inbox;
    assert_eq!(
        ProducerIdentityStore::current(&f.db, &cached)
            .await
            .unwrap()
            .name,
        "Агент 😀"
    );
    let probe = native::open(&f.path, false).await;
    native::execute(
        &probe,
        "UPDATE consumers SET name='renamed source' WHERE id=?1",
        vec![cached.id.into()],
    )
    .await
    .unwrap();
    assert_eq!(
        ProducerIdentityStore::current(&f.db, &cached)
            .await
            .unwrap()
            .name,
        "renamed source"
    );
    ProducerIdentityStore::revoke(&f.db, &cached).await.unwrap();
    let first: i64 = native::scalar(
        &probe,
        "SELECT revoked_at_millis FROM consumers WHERE id=?1",
        vec![cached.id.into()],
    )
    .await
    .unwrap();
    assert_eq!(
        ProducerIdentityStore::current(&f.db, &cached).await,
        Err(Error::NotFound)
    );
    ProducerIdentityStore::revoke(&f.db, &cached).await.unwrap();
    assert_eq!(
        native::scalar::<i64>(
            &probe,
            "SELECT revoked_at_millis FROM consumers WHERE id=?1",
            vec![cached.id.into()]
        )
        .await
        .unwrap(),
        first
    );
    assert!(matches!(
        ProducerIdentityStore::authenticate(&f.db, ProducerCredential::parse(token).unwrap()).await,
        Err(Error::Unauthorized)
    ));
    probe.close().await.unwrap();
}

#[tokio::test]
async fn registration_commit_failure_rolls_back_both_source_and_registration() {
    let f = Fixture::new().await;
    let probe = native::open(&f.path, false).await;
    deferred_failure_tables(&probe).await;
    native::batch(&probe, "CREATE TRIGGER fail_registration_commit AFTER INSERT ON integrations BEGIN INSERT INTO fixture_deferred_guard VALUES(42); END;").await.unwrap();
    let response = f
        .call(
            Method::POST,
            "/v1/producers",
            "",
            Some(json!({"name":"Agent","apiBaseUrl":"https://example.test/"})),
        )
        .await;
    assert_eq!(response.status(), 503);
    assert_eq!(count(&probe, "SELECT count(*) FROM consumers").await, 0);
    assert_eq!(count(&probe, "SELECT count(*) FROM integrations").await, 0);
    assert_eq!(
        count(&probe, "SELECT count(*) FROM fixture_deferred_guard").await,
        0
    );
    native::batch(&probe, "DROP TRIGGER fail_registration_commit")
        .await
        .unwrap();
    assert_eq!(f.register("/v1/producers").await["id"], 1);
    probe.close().await.unwrap();
}

async fn deferred_failure_tables(probe: &native::Connection) {
    native::batch(probe, "CREATE TABLE fixture_commit_parent(id INTEGER PRIMARY KEY); CREATE TABLE fixture_deferred_guard(parent INTEGER REFERENCES fixture_commit_parent(id) DEFERRABLE INITIALLY DEFERRED);").await.unwrap();
}

#[tokio::test]
async fn revoke_cancellation_and_commit_failures_roll_back_then_cancel_only_own_unstarted_jobs() {
    let mut f = Fixture::new().await;
    let one = f.register("/v1/producers").await;
    let two = f.register("/v1/integrations").await;
    let own = one["id"].as_i64().unwrap();
    let other = two["id"].as_i64().unwrap();
    let token = one["token"].as_str().unwrap();
    let probe = native::open(&f.path, false).await;
    seed_actions(&probe, own, other).await;
    deferred_failure_tables(&probe).await;
    for (trigger, sql) in [
        (
            "cancel_failure",
            "CREATE TRIGGER cancel_failure BEFORE UPDATE ON consumer_actions BEGIN SELECT RAISE(ABORT,'fixture-cancel'); END;",
        ),
        (
            "revoke_commit_failure",
            "CREATE TRIGGER revoke_commit_failure AFTER UPDATE OF revoked_at_millis ON consumers BEGIN INSERT INTO fixture_deferred_guard VALUES(42); END;",
        ),
    ] {
        native::batch(&probe, sql).await.unwrap();
        assert_eq!(
            f.call(Method::DELETE, "/v1/producers/current", token, None)
                .await
                .status(),
            503
        );
        assert_revoke_rolled_back(&f, &probe, token, own).await;
        native::batch(&probe, &format!("DROP TRIGGER {trigger}"))
            .await
            .unwrap();
    }
    assert_eq!(
        f.call(Method::DELETE, "/v1/integrations/current", token, None)
            .await
            .status(),
        204
    );
    let states: String = native::scalar(&probe, "SELECT group_concat(state,',') FROM (SELECT state FROM consumer_actions ORDER BY dispatch_id)", vec![]).await.unwrap();
    assert_eq!(states, "rejected,rejected,dispatching,unknown,pending");
    assert_eq!(
        count(&probe, "SELECT count(*) FROM consumer_action_outbox").await,
        4
    );
    assert_eq!(
        count(
            &probe,
            "SELECT count(*) FROM consumer_action_outbox WHERE dispatch_id='1'"
        )
        .await,
        0
    );
    assert_eq!(
        count(
            &probe,
            "SELECT count(*) FROM notifications WHERE message='Exact history'"
        )
        .await,
        5
    );
    assert_eq!(
        count(
            &probe,
            "SELECT count(*) FROM producer_action_connections WHERE disabled_at_millis IS NULL"
        )
        .await,
        1
    );
    assert_eq!(
        count(
            &probe,
            "SELECT count(*) FROM inbox_clients WHERE revoked_at_millis IS NULL"
        )
        .await,
        1
    );
    assert_eq!(f.current(two["token"].as_str().unwrap()).await["id"], other);
    probe.close().await.unwrap();
    f.restart().await;
    assert_eq!(
        f.call(Method::GET, "/v1/producers/current", token, None)
            .await
            .status(),
        401
    );
    assert_eq!(f.current(two["token"].as_str().unwrap()).await["id"], other);
}

async fn assert_revoke_rolled_back(f: &Fixture, probe: &native::Connection, token: &str, own: i64) {
    assert_eq!(f.current(token).await["id"], own);
    assert_eq!(
        count(
            probe,
            "SELECT count(*) FROM consumer_actions WHERE state='pending'"
        )
        .await,
        3
    );
    assert_eq!(
        count(probe, "SELECT count(*) FROM consumer_action_outbox").await,
        5
    );
    assert_eq!(
        count(
            probe,
            "SELECT count(*) FROM producer_action_connections WHERE disabled_at_millis IS NULL"
        )
        .await,
        2
    );
    assert_eq!(
        count(probe, "SELECT count(*) FROM fixture_deferred_guard").await,
        0
    );
}

async fn seed_actions(probe: &native::Connection, own: i64, other: i64) {
    native::execute(
        probe,
        "INSERT INTO inbox_clients(id,name,key_hash,created_at_millis) VALUES(1,'Client',?1,1)",
        vec![token_hash("fixture-client").into()],
    )
    .await
    .unwrap();
    for publisher in [own, other] {
        native::execute(probe, "INSERT INTO producer_action_connections(publisher_id,route_key,credential_ref,key_hash) VALUES(?1,?3,'fixture-reference',?2)", vec![publisher.into(), token_hash("fixture-callback").into(), "a".repeat(64).into()]).await.unwrap();
    }
    for (index, publisher, state, started) in [
        (1_i64, own, "pending", None),
        (2, own, "pending", Some(1_i64)),
        (3, own, "dispatching", Some(1)),
        (4, own, "unknown", Some(1)),
        (5, other, "pending", None),
    ] {
        native::execute(probe, "INSERT INTO notifications(id,publisher_id,external_id,title,message,created_at_millis) VALUES(?1,?2,?3,'Title','Exact history',1)", vec![index.into(), publisher.into(), index.to_string().into()]).await.unwrap();
        native::execute(probe, "INSERT INTO consumer_actions(client_id,operation_id,notification_id,dispatch_id,payload,state,created_at_millis) VALUES(1,?1,?2,?1,'{\"type\":\"newTask\",\"text\":\"task\"}',?3,1)", vec![index.to_string().into(), index.into(), state.to_owned().into()]).await.unwrap();
        native::execute(probe, "INSERT INTO consumer_action_outbox(dispatch_id,created_at_millis,started_at_millis) VALUES(?1,1,?2)", vec![index.to_string().into(), started.map_or(rusqlite::types::Value::Null, Into::into)]).await.unwrap();
    }
}
