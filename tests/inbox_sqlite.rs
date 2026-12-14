//! Actual loopback consumer HTTP API + disposable SQLite files. No PostgreSQL or external adapters.
use ainbox::{
    service::{InboxService, generate_token, http, token_hash},
    sqlite::SqliteInbox,
};
use reqwest::{Client, Method};
use serde_json::{Value, json};
use sqlx::{ConnectOptions, sqlite::SqliteConnectOptions};
use std::path::{Path, PathBuf};

fn file() -> PathBuf {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("artifacts/sqlite-api")
        .join(generate_token().unwrap());
    std::fs::create_dir_all(&directory).unwrap();
    directory.join("Inbox — локальная база.sqlite3")
}

async fn serve(repository: SqliteInbox) -> (String, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let task = tokio::spawn(async move {
        axum::serve(listener, http::router(InboxService::new(repository)))
            .await
            .unwrap();
    });
    (origin, task)
}

async fn call(
    client: &Client,
    base: &str,
    key: &str,
    method: Method,
    path: &str,
    body: Option<&Value>,
) -> (u16, Value) {
    let mut request = client
        .request(method, format!("{base}{path}"))
        .bearer_auth(key);
    if let Some(body) = body {
        request = request.json(body);
    }
    let response = request.send().await.unwrap();
    let status = response.status().as_u16();
    assert_eq!(response.headers()["cache-control"], "no-store");
    (status, response.json().await.unwrap())
}

fn draft(external: &str) -> Value {
    json!({"externalId":external,"title":"Точный заголовок","message":"Точный текст 😀\n'sql' — это данные","sessionId":"ses_source_only"})
}
fn choice(external: &str) -> Value {
    let mut value = draft(external);
    value["options"] = json!([
        {"id":"next","label":"Продолжить","description":"Результат принят"},
        {"id":"revise","label":"Исправить","description":null}
    ]);
    value
}

#[tokio::test]
async fn file_backed_http_preserves_auth_addressing_lifecycles_and_history_after_reopen() {
    let path = file();
    let db = SqliteInbox::open(&path).await.unwrap();
    let (owner_id, key) = db
        .create_consumer("publisher", "personal", true, true)
        .await
        .unwrap();
    let (reader_id, reader) = db
        .create_consumer("reader", "personal", true, false)
        .await
        .unwrap();
    let (_, other) = db
        .create_consumer("other", "personal", true, true)
        .await
        .unwrap();
    let (_, foreign) = db
        .create_consumer("foreign", "elsewhere", true, true)
        .await
        .unwrap();
    let (_, publish_only) = db
        .create_consumer("writer", "personal", false, true)
        .await
        .unwrap();
    assert!(matches!(
        db.create_consumer("publisher", "personal", true, true)
            .await,
        Err(ainbox::service::ServiceError::Conflict)
    ));
    assert!(
        db.create_consumer("bad name", "personal", true, true)
            .await
            .is_err()
    );
    assert!(
        db.create_consumer("no-rights", "personal", false, false)
            .await
            .is_err()
    );
    let (base, server) = serve(db.clone()).await;
    let client = Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .unwrap();
    assert_eq!(
        call(&client, &base, "", Method::GET, "/health", None).await,
        (200, json!({"status":"ok"}))
    );
    assert_eq!(
        call(&client, &base, "", Method::GET, "/v1/inbox", None)
            .await
            .0,
        401
    );
    assert_eq!(
        call(
            &client,
            &base,
            &publish_only,
            Method::GET,
            "/v1/inbox",
            None
        )
        .await
        .0,
        403
    );
    assert_eq!(
        call(
            &client,
            &base,
            &reader,
            Method::POST,
            "/v1/notifications",
            Some(&draft("forbidden"))
        )
        .await
        .0,
        403
    );
    assert_eq!(
        client
            .get(format!("{base}/v1/inbox"))
            .bearer_auth(&key)
            .header("Origin", "http://other.invalid")
            .send()
            .await
            .unwrap()
            .status(),
        403
    );

    let notification = draft("ordinary");
    let (status, saved) = call(
        &client,
        &base,
        &key,
        Method::POST,
        "/v1/notifications",
        Some(&notification),
    )
    .await;
    assert_eq!(status, 201);
    let ordinary_id = saved["id"].as_i64().unwrap();
    assert_eq!(saved["message"], notification["message"]);
    assert_eq!(saved["source"], "publisher");
    assert!(saved["readAtMillis"].is_null());
    assert!(saved["completion"].is_null()); // sessionId never creates a native command capability.
    assert_eq!(
        call(
            &client,
            &base,
            &key,
            Method::POST,
            "/v1/notifications",
            Some(&notification)
        )
        .await,
        (200, saved.clone())
    );
    let mut changed = notification.clone();
    changed["message"] = "Different".into();
    assert_eq!(
        call(
            &client,
            &base,
            &key,
            Method::POST,
            "/v1/notifications",
            Some(&changed)
        )
        .await
        .0,
        409
    );
    assert_eq!(
        call(
            &client,
            &base,
            &key,
            Method::POST,
            "/v1/requests",
            Some(&choice("ordinary"))
        )
        .await
        .0,
        409
    );
    assert_eq!(
        call(
            &client,
            &base,
            &key,
            Method::POST,
            "/v1/text-requests",
            Some(&notification)
        )
        .await
        .0,
        409
    );
    let (status, parallel) = call(
        &client,
        &base,
        &other,
        Method::POST,
        "/v1/notifications",
        Some(&notification),
    )
    .await;
    assert_eq!(status, 201);
    assert_ne!(parallel["id"], saved["id"]);
    let page = call(
        &client,
        &base,
        &reader,
        Method::GET,
        "/v1/inbox?limit=1",
        None,
    )
    .await
    .1;
    assert_eq!(page["items"], json!([saved]));
    assert_eq!(page["nextAfter"], ordinary_id);
    assert_eq!(
        call(
            &client,
            &base,
            &reader,
            Method::GET,
            &format!("/v1/inbox?after={ordinary_id}&limit=1"),
            None
        )
        .await
        .1["items"],
        json!([parallel])
    );
    let read = call(
        &client,
        &base,
        &reader,
        Method::PUT,
        &format!("/v1/notifications/{ordinary_id}/read"),
        None,
    )
    .await;
    assert_eq!(read.0, 200);
    assert!(read.1["readAtMillis"].is_i64());
    assert_eq!(
        call(
            &client,
            &base,
            &key,
            Method::PUT,
            &format!("/v1/notifications/{ordinary_id}/read"),
            None
        )
        .await
        .1,
        read.1
    );
    assert_eq!(
        call(
            &client,
            &base,
            &foreign,
            Method::PUT,
            &format!("/v1/notifications/{ordinary_id}/read"),
            None
        )
        .await
        .0,
        404
    );

    // Both addressed kinds keep the publisher, not just inbox, as their action owner.
    let mut terminal = Vec::new();
    for (route, payload, answer, resolution) in [
        (
            "/v1/requests",
            choice("choice"),
            json!({"optionId":"next","comment":"Согласовано"}),
            json!({"optionId":"next","outcome":"applied","message":null}),
        ),
        (
            "/v1/text-requests",
            draft("text"),
            json!({"text":"Точный ответ 😀\nбез обрезки"}),
            json!({"outcome":"rejected","message":"Исходное ожидание уже изменилось"}),
        ),
    ] {
        let (status, pending) =
            call(&client, &base, &key, Method::POST, route, Some(&payload)).await;
        assert_eq!(status, 201);
        assert_eq!(pending["status"], "pending");
        let id = pending["id"].as_i64().unwrap();
        let addressed = format!("{route}/{id}");
        assert_eq!(
            call(&client, &base, &key, Method::POST, route, Some(&payload)).await,
            (200, pending.clone())
        );
        assert_eq!(
            call(
                &client,
                &base,
                &key,
                Method::POST,
                "/v1/notifications",
                Some(&draft(if route == "/v1/requests" {
                    "choice"
                } else {
                    "text"
                }))
            )
            .await
            .0,
            409
        );
        assert_eq!(
            call(&client, &base, &other, Method::GET, &addressed, None)
                .await
                .0,
            404
        );
        assert_eq!(
            call(
                &client,
                &base,
                &other,
                Method::POST,
                &format!("{addressed}/reply"),
                Some(&answer)
            )
            .await
            .0,
            404
        );
        assert_eq!(
            call(
                &client,
                &base,
                &reader,
                Method::POST,
                &format!("{addressed}/reply"),
                Some(&answer)
            )
            .await
            .0,
            403
        );
        assert_eq!(
            call(
                &client,
                &base,
                &key,
                Method::POST,
                &format!("{addressed}/resolve"),
                Some(&resolution)
            )
            .await
            .0,
            409
        );
        let (status, answered) = call(
            &client,
            &base,
            &key,
            Method::POST,
            &format!("{addressed}/reply"),
            Some(&answer),
        )
        .await;
        assert_eq!(status, 200);
        assert_eq!(answered["status"], "answered");
        assert!(answered["resolvedAtMillis"].is_null());
        assert_eq!(answered["reply"]["channel"], "consumerApi");
        assert_eq!(
            call(
                &client,
                &base,
                &key,
                Method::POST,
                &format!("{addressed}/reply"),
                Some(&answer)
            )
            .await,
            (200, answered.clone())
        );
        assert_eq!(
            call(
                &client,
                &base,
                &key,
                Method::GET,
                &format!("{route}?status=answered&limit=1"),
                None
            )
            .await
            .1["items"],
            json!([answered])
        );
        let (status, resolved) = call(
            &client,
            &base,
            &key,
            Method::POST,
            &format!("{addressed}/resolve"),
            Some(&resolution),
        )
        .await;
        assert_eq!(status, 200);
        assert_eq!(resolved["status"], resolution["outcome"]);
        assert!(resolved["resolvedAtMillis"].is_i64());
        assert_eq!(
            call(
                &client,
                &base,
                &key,
                Method::POST,
                &format!("{addressed}/resolve"),
                Some(&resolution)
            )
            .await,
            (200, resolved.clone())
        );
        assert_eq!(
            call(
                &client,
                &base,
                &key,
                Method::POST,
                &format!("{addressed}/cancel"),
                None
            )
            .await
            .0,
            409
        );
        terminal.push((addressed, resolved));
    }
    for (route, payload, answer) in [
        (
            "/v1/requests",
            choice("cancel-choice"),
            json!({"optionId":"next"}),
        ),
        (
            "/v1/text-requests",
            draft("cancel-text"),
            json!({"text":"Too late"}),
        ),
    ] {
        let pending = call(&client, &base, &key, Method::POST, route, Some(&payload))
            .await
            .1;
        let addressed = format!("{route}/{}", pending["id"]);
        let cancelled = call(
            &client,
            &base,
            &key,
            Method::POST,
            &format!("{addressed}/cancel"),
            None,
        )
        .await;
        assert_eq!(cancelled.0, 200);
        assert_eq!(cancelled.1["status"], "cancelled");
        assert_eq!(
            call(
                &client,
                &base,
                &key,
                Method::POST,
                &format!("{addressed}/cancel"),
                None
            )
            .await,
            cancelled
        );
        assert_eq!(
            call(
                &client,
                &base,
                &key,
                Method::POST,
                &format!("{addressed}/reply"),
                Some(&answer)
            )
            .await
            .0,
            409
        );
    }
    let active = call(&client, &base, &reader, Method::GET, "/v1/inbox", None)
        .await
        .1;
    assert_eq!(active["items"].as_array().unwrap().len(), 2);
    let history = call(
        &client,
        &base,
        &key,
        Method::GET,
        "/v1/inbox?includeInactive=true",
        None,
    )
    .await
    .1;
    assert_eq!(history["items"].as_array().unwrap().len(), 6);
    assert_eq!(
        call(
            &client,
            &base,
            &foreign,
            Method::GET,
            "/v1/inbox?includeInactive=true",
            None
        )
        .await
        .1["items"],
        json!([])
    );
    assert_eq!(
        call(&client, &base, &key, Method::GET, "/v1/inbox?limit=0", None)
            .await
            .0,
        400
    );

    let mut probe = SqliteConnectOptions::new()
        .filename(&path)
        .read_only(true)
        .disable_statement_logging()
        .connect()
        .await
        .unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, Vec<u8>>("SELECT key_hash FROM consumers WHERE id=?1")
            .bind(owner_id)
            .fetch_one(&mut probe)
            .await
            .unwrap(),
        token_hash(&key)
    );
    let outbox: i64 = sqlx::query_scalar("SELECT count(*) FROM notification_outbox")
        .fetch_one(&mut probe)
        .await
        .unwrap();
    assert_eq!(outbox, 6);
    let cleanup: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM telegram_cleanup_requests WHERE reason='answered'",
    )
    .fetch_one(&mut probe)
    .await
    .unwrap();
    assert_eq!(cleanup, 1); // Text answer, not ordinary read or choice.
    sqlx::Connection::close(probe).await.unwrap();
    db.revoke_consumer(reader_id).await.unwrap();
    assert_eq!(
        call(&client, &base, &reader, Method::GET, "/v1/inbox", None)
            .await
            .0,
        401
    );
    server.abort();
    let _ = server.await;
    db.close().await;

    let reopened = SqliteInbox::open(&path).await.unwrap();
    let (base, server) = serve(reopened.clone()).await;
    assert_eq!(
        call(
            &client,
            &base,
            &key,
            Method::GET,
            "/v1/inbox?includeInactive=true",
            None
        )
        .await
        .1,
        history
    );
    assert_eq!(
        call(&client, &base, &reader, Method::GET, "/v1/inbox", None)
            .await
            .0,
        401
    );
    for (addressed, resolved) in terminal {
        assert_eq!(
            call(&client, &base, &key, Method::GET, &addressed, None).await,
            (200, resolved)
        );
    }
    assert_eq!(
        call(
            &client,
            &base,
            &key,
            Method::POST,
            "/v1/notifications",
            Some(&notification)
        )
        .await
        .0,
        200
    );
    server.abort();
    let _ = server.await;
    reopened.close().await;
}

#[tokio::test]
async fn independent_file_handles_serialize_repeated_publication_and_conflicting_answers() {
    let path = file();
    let first = SqliteInbox::open(&path).await.unwrap();
    let second = SqliteInbox::open(&path).await.unwrap();
    let (_, key) = first
        .create_consumer("owner", "personal", true, true)
        .await
        .unwrap();
    let (a, server_a) = serve(first.clone()).await;
    let (b, server_b) = serve(second.clone()).await;
    let client = Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .unwrap();
    for (route, payload) in [
        ("/v1/notifications", draft("parallel-notice")),
        ("/v1/requests", choice("parallel-choice")),
        ("/v1/text-requests", draft("parallel-text")),
    ] {
        let results = futures_util::future::join_all((0..6).map(|i| {
            call(
                &client,
                if i % 2 == 0 { &a } else { &b },
                &key,
                Method::POST,
                route,
                Some(&payload),
            )
        }))
        .await;
        assert_eq!(
            results.iter().filter(|(status, _)| *status == 201).count(),
            1
        );
        assert!(
            results
                .iter()
                .all(|(status, item)| [200, 201].contains(status) && item == &results[0].1)
        );
        let id = results[0].1["id"].as_i64().unwrap();
        if route == "/v1/notifications" {
            continue;
        }
        let reply_path = format!("{route}/{id}/reply");
        let answers = if route == "/v1/requests" {
            [json!({"optionId":"next"}), json!({"optionId":"revise"})]
        } else {
            [json!({"text":"First"}), json!({"text":"Second"})]
        };
        let (one, two) = tokio::join!(
            call(
                &client,
                &a,
                &key,
                Method::POST,
                &reply_path,
                Some(&answers[0])
            ),
            call(
                &client,
                &b,
                &key,
                Method::POST,
                &reply_path,
                Some(&answers[1])
            )
        );
        assert!((one.0 == 200 && two.0 == 409) || (one.0 == 409 && two.0 == 200));
        let winner = if one.0 == 200 { &one } else { &two };
        let answer = &answers[usize::from(one.0 != 200)];
        let repeats = futures_util::future::join_all((0..6).map(|i| {
            call(
                &client,
                if i % 2 == 0 { &a } else { &b },
                &key,
                Method::POST,
                &reply_path,
                Some(answer),
            )
        }))
        .await;
        assert!(repeats.iter().all(|item| item == winner));
        if route == "/v1/text-requests" {
            let read_path = format!("/v1/notifications/{id}/read");
            let (read, reply) = tokio::join!(
                call(&client, &a, &key, Method::PUT, &read_path, None),
                call(&client, &b, &key, Method::POST, &reply_path, Some(answer))
            );
            assert_eq!(read.0, 200);
            assert_eq!(&reply, winner);
        }
    }
    // Concurrent first read + first reply must not downgrade answered to read in durable cleanup.
    let pending = call(
        &client,
        &a,
        &key,
        Method::POST,
        "/v1/text-requests",
        Some(&draft("race-read-reply")),
    )
    .await
    .1;
    let id = pending["id"].as_i64().unwrap();
    let read_path = format!("/v1/notifications/{id}/read");
    let reply_path = format!("/v1/text-requests/{id}/reply");
    let answer = json!({"text":"Одновременный ответ"});
    let (read, reply) = tokio::join!(
        call(&client, &a, &key, Method::PUT, &read_path, None),
        call(&client, &b, &key, Method::POST, &reply_path, Some(&answer))
    );
    assert_eq!((read.0, reply.0), (200, 200));
    let mut probe = SqliteConnectOptions::new()
        .filename(&path)
        .read_only(true)
        .disable_statement_logging()
        .connect()
        .await
        .unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM notifications")
            .fetch_one(&mut probe)
            .await
            .unwrap(),
        4
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM notification_outbox")
            .fetch_one(&mut probe)
            .await
            .unwrap(),
        4
    );
    assert_eq!(
        sqlx::query_scalar::<_, String>(
            "SELECT reason FROM telegram_cleanup_requests WHERE notification_id=?1"
        )
        .bind(id)
        .fetch_one(&mut probe)
        .await
        .unwrap(),
        "answered"
    );
    sqlx::Connection::close(probe).await.unwrap();
    server_a.abort();
    server_b.abort();
    let _ = server_a.await;
    let _ = server_b.await;
    first.close().await;
    second.close().await;
}
