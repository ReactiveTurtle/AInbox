//! Isolated Bot API checks; PostgreSQL pipeline is explicitly opt-in. No real messages/model calls.
#![cfg(feature = "legacy-postgres")]
use ainbox::{
    inbox::NotificationDraft,
    postgres::PostgresInbox,
    secrets::SecretStore,
    service::{
        InboxService, ServiceError, admin::LocalAdmin, generate_token, telegram::TelegramSettings,
    },
    telegram::{BotIdentity, Connection, Recipient, TelegramState},
    telegram_api::TelegramApi,
};
use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    routing::post,
};
use futures_util::FutureExt;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

#[derive(Clone, Copy)]
enum DeleteError {
    Missing,
    TooOld,
    Transient,
    Rejected,
    FalseSuccess,
}
#[derive(Default)]
struct Fixture {
    errors: HashMap<i64, DeleteError>,
    deletes: Vec<Value>,
    edits: Vec<Value>,
    updates: Vec<Value>,
    edit_failed: bool,
    edit_unchanged: bool,
}
async fn bot(
    State(f): State<Arc<Mutex<Fixture>>>,
    Path(method): Path<String>,
    Json(body): Json<Value>,
) -> (StatusCode, Json<Value>) {
    let mut f = f.lock().unwrap();
    let result = match method.as_str() {
        "getUpdates" => json!(
            f.updates
                .iter()
                .filter(|u| u["update_id"].as_i64().unwrap() >= body["offset"].as_i64().unwrap())
                .collect::<Vec<_>>()
        ),
        "answerCallbackQuery" => json!(true),
        "editMessageReplyMarkup" => json!({"message_id":body["message_id"]}),
        "deleteMessage" => {
            f.deletes.push(body.clone());
            match f.errors.get(&body["message_id"].as_i64().unwrap()) {
                Some(DeleteError::Missing) => {
                    return (
                        StatusCode::BAD_REQUEST,
                        Json(
                            json!({"ok":false,"error_code":400,"description":"Bad Request: message to delete not found"}),
                        ),
                    );
                }
                Some(DeleteError::TooOld) => {
                    return (
                        StatusCode::BAD_REQUEST,
                        Json(
                            json!({"ok":false,"error_code":400,"description":"Bad Request: message can't be deleted for everyone"}),
                        ),
                    );
                }
                Some(DeleteError::Transient) => {
                    return (
                        StatusCode::SERVICE_UNAVAILABLE,
                        Json(json!({"ok":false,"error_code":503})),
                    );
                }
                Some(DeleteError::Rejected) => {
                    return (
                        StatusCode::BAD_REQUEST,
                        Json(
                            json!({"ok":false,"error_code":400,"description":"Bad Request: chat not found"}),
                        ),
                    );
                }
                Some(DeleteError::FalseSuccess) => json!(false),
                None => json!(true),
            }
        }
        "editMessageText" => {
            f.edits.push(body.clone());
            if f.edit_failed {
                return (
                    StatusCode::SERVICE_UNAVAILABLE,
                    Json(json!({"ok":false,"error_code":503})),
                );
            }
            if f.edit_unchanged {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(
                        json!({"ok":false,"error_code":400,"description":"Bad Request: message is not modified: same content"}),
                    ),
                );
            }
            json!({"message_id":body["message_id"]})
        }
        _ => panic!("Unexpected Bot API method in cleanup fixture"),
    };
    (StatusCode::OK, Json(json!({"ok":true,"result":result})))
}
async fn fixture() -> (
    Arc<Mutex<Fixture>>,
    TelegramApi,
    tokio::task::JoinHandle<()>,
) {
    let f = Arc::new(Mutex::new(Fixture::default()));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let api = TelegramApi::loopback_fixture(format!("http://{}", listener.local_addr().unwrap()))
        .unwrap();
    let routes = Router::new()
        .route("/botfixture/{method}", post(bot))
        .with_state(f.clone());
    let task = tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
    (f, api, task)
}

#[tokio::test]
async fn processed_delete_fallback_is_short_non_actionable_and_not_used_for_transient_errors() {
    let (f, api, task) = fixture().await;
    f.lock().unwrap().errors = HashMap::from([
        (2, DeleteError::Missing),
        (3, DeleteError::TooOld),
        (4, DeleteError::Transient),
        (5, DeleteError::Rejected),
        (6, DeleteError::FalseSuccess),
    ]);
    api.remove_processed("fixture", 42, 1, false).await.unwrap();
    api.remove_processed("fixture", 42, 2, false).await.unwrap();
    assert!(f.lock().unwrap().edits.is_empty());
    api.remove_processed("fixture", 42, 3, false).await.unwrap();
    assert_eq!(
        f.lock().unwrap().edits.last().unwrap(),
        &json!({"chat_id":42,"message_id":3,"text":"Прочитано","reply_markup":{"inline_keyboard":[]}})
    );
    api.remove_processed("fixture", 42, 3, true).await.unwrap();
    assert_eq!(
        f.lock().unwrap().edits.last().unwrap()["text"],
        "Ответ принят"
    );
    let edits = f.lock().unwrap().edits.len();
    for id in [4, 5, 6] {
        assert!(
            api.remove_processed("fixture", 42, id, false)
                .await
                .is_err()
        );
    }
    assert_eq!(f.lock().unwrap().edits.len(), edits);
    f.lock().unwrap().edit_failed = true;
    assert!(api.remove_processed("fixture", 42, 3, false).await.is_err());
    f.lock().unwrap().edit_failed = false;
    f.lock().unwrap().edit_unchanged = true;
    api.remove_processed("fixture", 42, 3, false).await.unwrap();
    assert!(f.lock().unwrap().deletes.iter().all(|v| v["chat_id"] == 42));
    task.abort();
}

#[derive(Clone, Copy)]
struct FixtureSecrets;
impl SecretStore for FixtureSecrets {
    fn get(&self, name: &str) -> Result<Option<String>, ServiceError> {
        Ok((name == "test:processed-cleanup").then(|| "fixture".into()))
    }
    fn set(&self, _: &str, _: &str) -> Result<(), ServiceError> {
        Ok(())
    }
    fn delete(&self, _: &str) -> Result<(), ServiceError> {
        Ok(())
    }
}

async fn notification(
    r: &PostgresInbox,
    pool: &sqlx::PgPool,
    c: &ainbox::inbox::Consumer,
    name: &str,
    parts: &[Option<i64>],
) -> i64 {
    let id = InboxService::new(r.clone())
        .publish(
            c,
            NotificationDraft {
                external_id: name.into(),
                title: "Cleanup fixture".into(),
                message: "Exact original completion".into(),
                session_id: Some(name.into()),
            },
        )
        .await
        .unwrap()
        .entry
        .id;
    sqlx::query("UPDATE ainbox.notifications SET opencode_origin='http://127.0.0.1:1/',completion_idle_id='idle',completion_message_id='answer' WHERE id=$1").bind(id).execute(pool).await.unwrap();
    for (part, message) in parts.iter().enumerate() {
        sqlx::query("INSERT INTO ainbox.telegram_delivery(notification_id,part,bot_id,token_ref,chat_id,body,state,message_id) VALUES($1,$2,4242,'test:processed-cleanup',42,'Fixture',$3,$4)")
            .bind(id).bind(part as i32).bind(if message.is_some() { "sent" } else { "pending" }).bind(message).execute(pool).await.unwrap();
    }
    id
}

async fn text_notification(
    r: &PostgresInbox,
    pool: &sqlx::PgPool,
    c: &ainbox::inbox::Consumer,
    name: &str,
    parts: &[Option<i64>],
) -> i64 {
    let id = InboxService::new(r.clone())
        .publish_text(
            c,
            NotificationDraft {
                external_id: name.into(),
                title: "Text cleanup fixture".into(),
                message: "Exact original text request".into(),
                session_id: Some(name.into()),
            },
        )
        .await
        .unwrap()
        .request
        .id;
    for (part, message) in parts.iter().enumerate() {
        sqlx::query("INSERT INTO ainbox.text_telegram_delivery(request_id,part,bot_id,token_ref,chat_id,body,state,message_id) VALUES($1,$2,4242,'test:processed-cleanup',42,'Text fixture',$3,$4)")
            .bind(id).bind(part as i32).bind(if message.is_some() { "sent" } else { "pending" }).bind(message).execute(pool).await.unwrap();
    }
    id
}

async fn cleanup_consumer(pool: &sqlx::PgPool, r: &PostgresInbox, consumer: i64) {
    let ids: Vec<i64> =
        sqlx::query_scalar("SELECT id FROM ainbox.notifications WHERE publisher_id=$1")
            .bind(consumer)
            .fetch_all(pool)
            .await
            .unwrap();
    sqlx::query("DELETE FROM ainbox.replies WHERE message_id IN (SELECT native_message_id FROM ainbox.completion_replies WHERE notification_id=ANY($1))")
        .bind(&ids).execute(pool).await.unwrap();
    sqlx::query("DELETE FROM ainbox.completion_replies WHERE notification_id=ANY($1)")
        .bind(&ids)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM ainbox.telegram_delivery WHERE notification_id=ANY($1)")
        .bind(&ids)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM ainbox.text_telegram_delivery WHERE request_id=ANY($1)")
        .bind(&ids)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM ainbox.text_requests WHERE notification_id=ANY($1)")
        .bind(&ids)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM ainbox.notification_outbox WHERE notification_id=ANY($1)")
        .bind(&ids)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM ainbox.notifications WHERE id=ANY($1)")
        .bind(&ids)
        .execute(pool)
        .await
        .unwrap();
    r.revoke_consumer(consumer).await.unwrap();
}

#[tokio::test]
#[ignore = "requires explicitly approved dedicated ainbox_test; local Bot API only"]
async fn durable_cleanup_only_new_actions_all_parts_addressing_retries_and_restart() {
    let url =
        std::env::var("AINBOX_TEST_DATABASE_URL").expect("Explicit dedicated test DB required");
    let r = PostgresInbox::connect(&url)
        .await
        .expect("Test database unavailable (details redacted)");
    let pool = sqlx::PgPool::connect(&url)
        .await
        .expect("Test database unavailable (details redacted)");
    let (generation, before) = r.telegram_settings().await.unwrap();
    if let Some(connection) = &before.connection
        && connection.token_ref == "test:processed-cleanup"
        && connection.bot.id == 4242
        && connection.bot.username == "test"
        && connection.revision == "fixture"
    {
        // Recover only a previous interrupted run of this fixed fixture, never a configured bot.
        let consumers: Vec<i64> = sqlx::query_scalar("SELECT DISTINCT c.id FROM ainbox.consumers c JOIN ainbox.notifications n ON n.publisher_id=c.id JOIN ainbox.telegram_delivery d ON d.notification_id=n.id WHERE c.inbox='personal' AND c.name ~ '^cleanup-[0-9a-f]{16}$' AND d.token_ref='test:processed-cleanup' AND d.bot_id=4242")
            .fetch_all(&pool).await.unwrap();
        for consumer in consumers {
            cleanup_consumer(&pool, &r, consumer).await;
        }
        r.save_telegram_settings(generation, &TelegramState::default())
            .await
            .unwrap();
    }
    let (generation, before) = r.telegram_settings().await.unwrap();
    assert!(
        before.connection.is_none(),
        "Use an unconfigured dedicated test database"
    );
    let name = format!("cleanup-{}", &generate_token().unwrap()[7..23]);
    let (consumer_id, key) = r
        .create_consumer(&name, "personal", true, true)
        .await
        .unwrap();
    let service = InboxService::new(r.clone());
    let c = service.authenticate(&key).await.unwrap();
    let (f, api, task) = fixture().await;
    let state = TelegramState {
        enabled: true,
        connection: Some(Connection {
            revision: "fixture".into(),
            bot: BotIdentity {
                id: 4242,
                username: "test".into(),
                name: "test".into(),
            },
            token_ref: "test:processed-cleanup".into(),
            recipient: Some(Recipient {
                user_id: 42,
                chat_id: 42,
                name: "Owner".into(),
            }),
        }),
        ..Default::default()
    };
    r.save_telegram_settings(generation, &state).await.unwrap();
    let make = |repository: PostgresInbox| {
        TelegramSettings::new(
            repository,
            FixtureSecrets,
            api.clone(),
            Arc::new(LocalAdmin::new(FixtureSecrets, "http://127.0.0.1:5218".into()).unwrap()),
        )
        .text_publisher(name.clone())
    };

    let outcome = std::panic::AssertUnwindSafe(async {
    let historical = notification(&r, &pool, &c, "historical", &[Some(10)]).await;
    sqlx::query("UPDATE ainbox.notifications SET read_at_millis=1 WHERE id=$1")
        .bind(historical)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE ainbox.telegram_delivery SET answered=TRUE WHERE notification_id=$1")
        .bind(historical)
        .execute(&pool)
        .await
        .unwrap();
    service.mark_read(&c, historical).await.unwrap(); // Duplicate of an old action must not enqueue.
    make(r.clone()).tick().await.unwrap();
    assert!(f.lock().unwrap().deletes.is_empty());

    let read = notification(&r, &pool, &c, "new-read", &[Some(11), Some(12), None]).await;
    let parallel = notification(&r, &pool, &c, "parallel", &[Some(13)]).await;
    // Even an outbox request must not authorize an unrelated bot, token or chat.
    for (part, bot, token, chat) in [
        (3, 9999, "test:processed-cleanup", 42),
        (4, 4242, "foreign-token", 42),
        (5, 4242, "test:processed-cleanup", 99),
    ] {
        sqlx::query("INSERT INTO ainbox.telegram_delivery(notification_id,part,bot_id,token_ref,chat_id,body,state,message_id) VALUES($1,$2,$3,$4,$5,'Other binding','sent',999)")
            .bind(read).bind(part).bind(bot).bind(token).bind(chat).execute(&pool).await.unwrap();
    }
    f.lock().unwrap().errors.insert(12, DeleteError::Transient);
    let marked = service.mark_read(&c, read).await.unwrap();
    assert!(marked.read_at_millis.is_some());
    make(r.clone()).tick().await.unwrap();
    assert_eq!(
        f.lock()
            .unwrap()
            .deletes
            .iter()
            .map(|d| d["message_id"].as_i64().unwrap())
            .collect::<Vec<_>>(),
        vec![11, 12]
    );
    assert_eq!(
        service.mark_read(&c, read).await.unwrap().read_at_millis,
        marked.read_at_millis
    );
    let pending: String = sqlx::query_scalar(
        "SELECT state FROM ainbox.telegram_delivery WHERE notification_id=$1 AND part=2",
    )
    .bind(read)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(pending, "removed");
    sqlx::query("UPDATE ainbox.telegram_delivery SET next_attempt=0 WHERE notification_id=$1")
        .bind(read)
        .execute(&pool)
        .await
        .unwrap();
    f.lock().unwrap().errors.insert(12, DeleteError::Missing); // Successful delete with a lost acknowledgement.
    let restarted = PostgresInbox::connect(&url).await.unwrap();
    make(restarted).tick().await.unwrap();
    let calls = f.lock().unwrap().deletes.len();
    make(r.clone()).tick().await.unwrap();
    assert_eq!(f.lock().unwrap().deletes.len(), calls);
    assert_eq!(
        service
            .list(&c, read - 1, 1, true)
            .await
            .unwrap()
            .items
            .iter()
            .find(|n| n.id == read)
            .unwrap()
            .message,
        "Exact original completion"
    );

    let answered = notification(&r, &pool, &c, "api-answer", &[Some(20), Some(21)]).await;
    r.claim_completion_reply(answered, "Continue", "consumerApi", Some(c.id), None)
        .await
        .unwrap();
    make(r.clone()).tick().await.unwrap();
    assert!(
        !f.lock()
            .unwrap()
            .deletes
            .iter()
            .any(|d| d["message_id"] == 20)
    ); // Merely pending is not accepted.
    r.completion_reply_sent(answered).await.unwrap();
    f.lock().unwrap().errors.insert(20, DeleteError::TooOld);
    f.lock().unwrap().edit_failed = true;
    make(r.clone()).tick().await.unwrap();
    f.lock().unwrap().edit_failed = false;
    sqlx::query("UPDATE ainbox.telegram_delivery SET next_attempt=0 WHERE notification_id=$1")
        .bind(answered)
        .execute(&pool)
        .await
        .unwrap();
    make(PostgresInbox::connect(&url).await.unwrap())
        .tick()
        .await
        .unwrap();
    assert_eq!(
        f.lock().unwrap().edits.last().unwrap(),
        &json!({"chat_id":42,"message_id":20,"text":"Ответ принят","reply_markup":{"inline_keyboard":[]}})
    );
    let calls = f.lock().unwrap().deletes.len();
    r.completion_reply_sent(answered).await.unwrap();
    make(r.clone()).tick().await.unwrap();
    assert_eq!(f.lock().unwrap().deletes.len(), calls);

    let telegram = notification(&r, &pool, &c, "telegram-read", &[Some(30), Some(31)]).await;
    let forged = json!({"update_id":1,"callback_query":{"id":"forged","from":{"id":99,"is_bot":false,"first_name":"Other"},"message":{"message_id":30,"chat":{"id":42,"type":"private"}},"data":"ainbox:read"}});
    f.lock().unwrap().updates = vec![forged.clone()];
    make(r.clone()).tick().await.unwrap();
    assert!(
        !f.lock()
            .unwrap()
            .deletes
            .iter()
            .any(|d| d["message_id"] == 30)
    );
    let mut valid = forged;
    valid["update_id"] = 2.into();
    valid["callback_query"]["from"]["id"] = 42.into();
    f.lock().unwrap().updates = vec![valid];
    make(r.clone()).tick().await.unwrap();
    assert!(
        f.lock()
            .unwrap()
            .deletes
            .iter()
            .any(|d| d["message_id"] == 30)
    );
    assert!(
        f.lock()
            .unwrap()
            .deletes
            .iter()
            .any(|d| d["message_id"] == 31)
    );

    let reply = notification(&r, &pool, &c, "telegram-answer", &[Some(40), Some(41)]).await;
    r.claim_completion_reply(reply, "Continue", "telegram", None, Some((4242, 100)))
        .await
        .unwrap();
    r.reply_done(4242, 100, 42, 40).await.unwrap();
    make(r.clone()).tick().await.unwrap();
    assert!(
        f.lock()
            .unwrap()
            .deletes
            .iter()
            .any(|d| d["message_id"] == 40)
    );
    assert!(
        f.lock()
            .unwrap()
            .deletes
            .iter()
            .any(|d| d["message_id"] == 41)
    );
    assert!(
        !f.lock()
            .unwrap()
            .deletes
            .iter()
            .any(|d| [10, 13, 999].iter().any(|id| d["message_id"] == *id))
    );
    assert!(f.lock().unwrap().deletes.iter().all(|d| d["chat_id"] == 42));
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM ainbox.telegram_cleanup_requests WHERE notification_id=$1"
        )
        .bind(historical)
        .fetch_one(&pool)
        .await
        .unwrap(),
        0
    );
    assert_eq!(
        sqlx::query_scalar::<_, String>(
            "SELECT state FROM ainbox.telegram_delivery WHERE notification_id=$1"
        )
        .bind(parallel)
        .fetch_one(&pool)
        .await
        .unwrap(),
        "sent"
    );
    assert!(
        service
            .list(&c, telegram - 1, 1, true)
            .await
            .unwrap()
            .items
            .iter()
            .any(|n| n.id == telegram)
    );

    // Workflow text: preserve historical processed messages, but retire all parts on new read/reply.
    use ainbox::{choices::ChoiceStatus, text_requests::TextReplyDraft};
    let old_text = text_notification(&r, &pool, &c, "historical-text", &[Some(50)]).await;
    sqlx::query("UPDATE ainbox.notifications SET read_at_millis=1 WHERE id=$1").bind(old_text).execute(&pool).await.unwrap();
    sqlx::query("UPDATE ainbox.text_requests SET status='answered',reply_text='Old reply',reply_channel='consumerApi',replied_at_millis=1 WHERE notification_id=$1").bind(old_text).execute(&pool).await.unwrap();
    service.mark_read(&c, old_text).await.unwrap();
    service.reply_text(&c, old_text, TextReplyDraft { text:"Old reply".into() }).await.unwrap();
    make(r.clone()).tick().await.unwrap();
    assert!(!f.lock().unwrap().deletes.iter().any(|d| d["message_id"] == 50));
    assert_eq!(sqlx::query_scalar::<_,i64>("SELECT count(*) FROM ainbox.telegram_cleanup_requests WHERE notification_id=$1").bind(old_text).fetch_one(&pool).await.unwrap(),0);

    let text_read = text_notification(&r, &pool, &c, "text-read", &[Some(60),Some(61),None]).await;
    let text_parallel = text_notification(&r, &pool, &c, "text-parallel", &[Some(65)]).await;
    for (part, bot, token, chat, message) in [
        (3,9999,"test:processed-cleanup",42,620),
        (4,4242,"other-token",42,621),
        (5,4242,"test:processed-cleanup",99,622),
    ] {
        sqlx::query("INSERT INTO ainbox.text_telegram_delivery(request_id,part,bot_id,token_ref,chat_id,body,state,message_id) VALUES($1,$2,$3,$4,$5,'Foreign binding','sent',$6)")
            .bind(text_read).bind(part).bind(bot).bind(token).bind(chat).bind(message).execute(&pool).await.unwrap();
    }
    f.lock().unwrap().errors.insert(60,DeleteError::Transient);
    f.lock().unwrap().errors.insert(61,DeleteError::TooOld);
    service.mark_read(&c,text_read).await.unwrap();
    make(r.clone()).tick().await.unwrap();
    assert!(f.lock().unwrap().edits.iter().any(|e| e == &json!({"chat_id":42,"message_id":61,"text":"Прочитано","reply_markup":{"inline_keyboard":[]}})));
    assert_eq!(sqlx::query_scalar::<_,String>("SELECT state FROM ainbox.text_telegram_delivery WHERE request_id=$1 AND part=2").bind(text_read).fetch_one(&pool).await.unwrap(),"removed");
    f.lock().unwrap().errors.insert(60,DeleteError::Missing);
    sqlx::query("UPDATE ainbox.text_telegram_delivery SET next_attempt=0 WHERE request_id=$1").bind(text_read).execute(&pool).await.unwrap();
    make(PostgresInbox::connect(&url).await.unwrap()).tick().await.unwrap();
    assert_eq!(service.text_request(&c,text_read).await.unwrap().status,ChoiceStatus::Pending);
    let calls = f.lock().unwrap().deletes.len();
    service.mark_read(&c,text_read).await.unwrap();
    make(r.clone()).tick().await.unwrap();
    assert_eq!(f.lock().unwrap().deletes.len(),calls);

    let text_api = text_notification(&r,&pool,&c,"text-api-reply",&[Some(70),Some(71)]).await;
    let reply = service.reply_text(&c,text_api,TextReplyDraft { text:"API text reply".into() }).await.unwrap();
    assert_eq!(reply.status,ChoiceStatus::Answered);
    assert!(reply.resolved_at_millis.is_none());
    f.lock().unwrap().errors.insert(70,DeleteError::TooOld);
    make(r.clone()).tick().await.unwrap();
    assert!(f.lock().unwrap().edits.iter().any(|e| e["message_id"] == 70 && e["text"] == "Ответ принят" && e["reply_markup"] == json!({"inline_keyboard":[]})));
    assert!(f.lock().unwrap().deletes.iter().any(|e| e["message_id"] == 71));
    let calls = f.lock().unwrap().deletes.len();
    service.reply_text(&c,text_api,TextReplyDraft { text:"API text reply".into() }).await.unwrap();
    make(r.clone()).tick().await.unwrap();
    assert_eq!(f.lock().unwrap().deletes.len(),calls);

    let text_tg = text_notification(&r,&pool,&c,"text-telegram-reply",&[Some(80),Some(81)]).await;
    f.lock().unwrap().updates = vec![json!({"update_id":3,"message":{"from":{"id":42,"is_bot":false,"first_name":"Owner"},"chat":{"id":42,"type":"private"},"text":"Telegram text reply","reply_to_message":{"message_id":81},"date":1}})];
    make(r.clone()).tick().await.unwrap();
    let saved = service.text_request(&c,text_tg).await.unwrap();
    assert_eq!(saved.status,ChoiceStatus::Answered);
    assert_eq!(saved.reply.unwrap().text,"Telegram text reply");
    for id in [80,81] { assert!(f.lock().unwrap().deletes.iter().any(|e| e["message_id"] == id)); }

    let concurrent = text_notification(&r,&pool,&c,"concurrent-read-reply",&[Some(90)]).await;
    let (read, reply) = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        tokio::join!(service.mark_read(&c,concurrent),service.reply_text(&c,concurrent,TextReplyDraft { text:"Concurrent reply".into() }))
    }).await.expect("Read and reply must not deadlock");
    read.unwrap(); reply.unwrap();
    assert_eq!(sqlx::query_scalar::<_,String>("SELECT reason FROM ainbox.telegram_cleanup_requests WHERE notification_id=$1").bind(concurrent).fetch_one(&pool).await.unwrap(),"answered");
    make(r.clone()).tick().await.unwrap();

    let unsent = text_notification(&r,&pool,&c,"read-before-queue",&[]).await;
    service.mark_read(&c,unsent).await.unwrap();
    make(r.clone()).tick().await.unwrap(); // The fixture rejects sendMessage: read requests must not be sent later.
    assert_eq!(sqlx::query_scalar::<_,i64>("SELECT count(*) FROM ainbox.text_telegram_delivery WHERE request_id=$1").bind(unsent).fetch_one(&pool).await.unwrap(),0);
    assert_eq!(sqlx::query_scalar::<_,String>("SELECT state FROM ainbox.text_telegram_delivery WHERE request_id=$1").bind(text_parallel).fetch_one(&pool).await.unwrap(),"sent");
    assert!(!f.lock().unwrap().deletes.iter().any(|e| [50,65,620,621,622].iter().any(|id| e["message_id"] == *id)));
    let history = service.text_request(&c,text_api).await.unwrap();
    assert_eq!(history.message,"Exact original text request");
    assert_eq!(history.reply.unwrap().text,"API text reply");

    }).catch_unwind().await;
    let (generation, _) = r.telegram_settings().await.unwrap();
    r.save_telegram_settings(generation, &before).await.unwrap();
    task.abort();
    cleanup_consumer(&pool, &r, consumer_id).await;
    if let Err(panic) = outcome {
        std::panic::resume_unwind(panic);
    }
}
