//! Dedicated ainbox_test only. Local HTTP API; no worker, native API or real Telegram.
#![cfg(feature = "legacy-postgres")]
use ainbox::{
    inbox::InboxPage,
    postgres::PostgresInbox,
    service::{InboxService, generate_token, http},
};
use reqwest::Client;
use serde_json::{Value, json};

async fn post(client: &Client, base: &str, key: &str, path: &str, body: Value) -> Value {
    client
        .post(format!("{base}{path}"))
        .bearer_auth(key)
        .json(&body)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap()
}

async fn feed(client: &Client, base: &str, key: &str, history: bool) -> Vec<i64> {
    let mut after = 0;
    let mut ids = Vec::new();
    loop {
        let page: InboxPage = client
            .get(format!(
                "{base}/v1/inbox?after={after}&limit=2&includeInactive={history}"
            ))
            .bearer_auth(key)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        ids.extend(page.items.into_iter().map(|entry| entry.id));
        match page.next_after {
            Some(next) => after = next,
            None => return ids,
        }
    }
}

#[tokio::test]
#[ignore = "requires explicit consent for dedicated AINBOX_TEST_DATABASE_URL"]
async fn terminal_requests_leave_active_feed_and_keep_history() {
    let url = std::env::var("AINBOX_TEST_DATABASE_URL").expect("Authorized test database required");
    let repository = PostgresInbox::connect(&url)
        .await
        .unwrap_or_else(|_| panic!("Test database unavailable; details redacted"));
    let nonce = generate_token().unwrap();
    let inbox = format!("terminal_{}", &nonce[7..23]);
    let (owner_id, owner) = repository
        .create_consumer("arbitrary-source", &inbox, true, true)
        .await
        .unwrap();
    let (reader_id, reader) = repository
        .create_consumer("reader", &inbox, true, false)
        .await
        .unwrap();
    let (foreign_id, foreign) = repository
        .create_consumer("foreign", &format!("other_{inbox}"), true, false)
        .await
        .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            http::router(InboxService::new(repository.clone())),
        )
        .await
        .unwrap();
    });
    let client = Client::new();
    let mut active = Vec::new();
    let mut history = Vec::new();
    for path in ["text-requests", "requests"] {
        for status in ["applied", "pending", "rejected", "answered", "cancelled"] {
            let mut draft = json!({"externalId":format!("{path}:{status}"),"title":"Fixture request","message":"Original request text","sessionId":"ses_attribution_only"});
            if path == "requests" {
                draft["options"] = json!([{"id":"continue","label":"Continue","description":null}]);
            }
            let request = post(&client, &base, &owner, &format!("/v1/{path}"), draft).await;
            let id = request["id"].as_i64().unwrap();
            history.push(id);
            if matches!(status, "pending" | "answered") {
                active.push(id);
            }
            if matches!(status, "answered" | "applied" | "rejected") {
                let reply = if path == "text-requests" {
                    json!({"text":"Explicit saved answer"})
                } else {
                    json!({"optionId":"continue","comment":null})
                };
                post(
                    &client,
                    &base,
                    &owner,
                    &format!("/v1/{path}/{id}/reply"),
                    reply,
                )
                .await;
            }
            if matches!(status, "applied" | "rejected") {
                let mut resolution = json!({"outcome":status,"message":"Fixture receipt"});
                if path == "requests" {
                    resolution["optionId"] = json!("continue");
                }
                post(
                    &client,
                    &base,
                    &owner,
                    &format!("/v1/{path}/{id}/resolve"),
                    resolution,
                )
                .await;
            } else if status == "cancelled" {
                post(
                    &client,
                    &base,
                    &owner,
                    &format!("/v1/{path}/{id}/cancel"),
                    json!({}),
                )
                .await;
            }
            let saved: Value = client
                .get(format!("{base}/v1/{path}/{id}"))
                .bearer_auth(&owner)
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            assert_eq!(saved["status"], status);
            assert_eq!(saved["message"], "Original request text");
        }
    }
    let plain = post(&client, &base, &owner, "/v1/notifications", json!({"externalId":"plain","title":"Plain completion","message":"Keep until explicit source lifecycle","sessionId":"ses_attribution_only"})).await;
    let plain_id = plain["id"].as_i64().unwrap();
    active.push(plain_id);
    history.push(plain_id);
    client
        .put(format!("{base}/v1/notifications/{plain_id}/read"))
        .bearer_auth(&reader)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let owner_active = feed(&client, &base, &owner, false).await;
    let reader_active = feed(&client, &base, &reader, false).await;
    let saved_history = feed(&client, &base, &reader, true).await;
    let foreign_history = feed(&client, &base, &foreign, true).await;
    server.abort();
    let _ = server.await;
    let restarted = PostgresInbox::connect(&url).await.unwrap();
    restarted.revoke_consumer(owner_id).await.unwrap();
    restarted.revoke_consumer(reader_id).await.unwrap();
    restarted.revoke_consumer(foreign_id).await.unwrap();
    assert_eq!(
        owner_active, active,
        "Terminal requests must leave active feed"
    );
    assert_eq!(reader_active, active, "Lifecycle is shared by all readers");
    assert_eq!(
        saved_history, history,
        "History must preserve every request"
    );
    assert!(foreign_history.is_empty(), "Inbox access remains isolated");
}
