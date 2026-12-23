//! Explicitly authorized dedicated ainbox_test only. No Telegram worker or OpenCode adapter is started.
#![cfg(feature = "legacy-postgres")]
use ainbox::{
    choices::*,
    inbox::NotificationDraft,
    postgres::PostgresInbox,
    service::{InboxService, generate_token, http},
};
use reqwest::{Client, StatusCode};
use serde_json::json;

async fn serve(repository: PostgresInbox) -> (String, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        axum::serve(listener, http::router(InboxService::new(repository)))
            .await
            .unwrap();
    });
    (origin, server)
}
fn draft(external: &str) -> ChoiceDraft {
    ChoiceDraft {
        external_id: external.into(),
        title: "Выберите следующую связь".into(),
        message: "Работа агента завершена. Дальнейшее действие выбирает пользователь.".into(),
        session_id: Some("ses_attribution_only".into()),
        options: vec![
            ChoiceOption {
                id: "next".into(),
                label: "Продолжить".into(),
                description: Some("Результат принят".into()),
            },
            ChoiceOption {
                id: "revise".into(),
                label: "Исправить".into(),
                description: Some("Нужно учесть замечания".into()),
            },
        ],
    }
}
async fn publish(
    client: &Client,
    base: &str,
    key: &str,
    draft: &ChoiceDraft,
) -> (StatusCode, ChoiceRequest) {
    let response = client
        .post(format!("{base}/v1/requests"))
        .bearer_auth(key)
        .json(draft)
        .send()
        .await
        .unwrap();
    let status = response.status();
    assert!(status.is_success(), "Choice publication status {status}");
    (status, response.json().await.unwrap())
}
async fn request(client: &Client, base: &str, key: &str, id: i64) -> ChoiceRequest {
    let response = client
        .get(format!("{base}/v1/requests/{id}"))
        .bearer_auth(key)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    response.json().await.unwrap()
}

#[tokio::test]
#[ignore = "requires explicit consent and AINBOX_TEST_DATABASE_URL for a dedicated test DB"]
async fn addressed_choices_are_atomic_owned_idempotent_and_restart_safe() {
    let url = std::env::var("AINBOX_TEST_DATABASE_URL")
        .expect("Configure the authorized test connection without printing credentials");
    let repository = PostgresInbox::connect(&url)
        .await
        .unwrap_or_else(|_| panic!("Dedicated test connection/migration failed; details redacted"));
    let nonce = generate_token().unwrap();
    let inbox = format!("choices_{}", &nonce[7..23]);
    let (publisher_id, key) = repository
        .create_consumer("publisher", &inbox, true, true)
        .await
        .unwrap();
    let (reader_id, reader) = repository
        .create_consumer("reader", &inbox, true, false)
        .await
        .unwrap();
    let (other_id, other) = repository
        .create_consumer("other", &inbox, true, true)
        .await
        .unwrap();
    let (mut base, mut server) = serve(repository.clone()).await;
    let client = Client::new();
    let initial = draft("run:execution:interaction-v1");
    let responses =
        futures_util::future::join_all((0..6).map(|_| publish(&client, &base, &key, &initial)))
            .await;
    assert_eq!(
        responses
            .iter()
            .filter(|(status, _)| *status == StatusCode::CREATED)
            .count(),
        1
    );
    let saved = responses[0].1.clone();
    let id = saved.id;
    assert!(responses.iter().all(|(_, item)| item == &saved));
    assert_eq!(saved.status, ChoiceStatus::Pending);
    assert!(saved.reply.is_none());
    let pool = sqlx::PgPool::connect(&url)
        .await
        .unwrap_or_else(|_| panic!("Test connection failed; details redacted"));
    let outbox: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM ainbox.notification_outbox WHERE notification_id=$1",
    )
    .bind(id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(outbox, 1);
    assert_eq!(
        client
            .post(format!("{base}/v1/notifications"))
            .bearer_auth(&key)
            .json(&initial.notification())
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::CONFLICT
    );
    let mut changed = initial.clone();
    let mut nul = initial.clone();
    nul.external_id = "nul-input".into();
    nul.message.push('\0');
    assert_eq!(
        client
            .post(format!("{base}/v1/requests"))
            .bearer_auth(&key)
            .json(&nul)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::BAD_REQUEST
    );
    changed.options.reverse();
    assert_eq!(
        client
            .post(format!("{base}/v1/requests"))
            .bearer_auth(&key)
            .json(&changed)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::CONFLICT
    );
    let mut invalid = initial.clone();
    invalid.external_id = "invalid".into();
    invalid.options.push(invalid.options[0].clone());
    assert_eq!(
        client
            .post(format!("{base}/v1/requests"))
            .bearer_auth(&key)
            .json(&invalid)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::BAD_REQUEST
    );
    let ordinary = NotificationDraft {
        external_id: "plain".into(),
        title: "Plain".into(),
        message: "Not an action".into(),
        session_id: None,
    };
    assert_eq!(
        client
            .post(format!("{base}/v1/notifications"))
            .bearer_auth(&key)
            .json(&ordinary)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::CREATED
    );
    let mut promotion = draft("plain");
    promotion.title = ordinary.title;
    promotion.message = ordinary.message;
    promotion.session_id = None;
    assert_eq!(
        client
            .post(format!("{base}/v1/requests"))
            .bearer_auth(&key)
            .json(&promotion)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::CONFLICT
    );
    let reply =
        json!({"optionId":"next","comment":"Согласовано пользователем через интерфейс владельца"});
    assert_eq!(
        client
            .post(format!("{base}/v1/requests/{id}/reply"))
            .bearer_auth(&key)
            .json(&json!({"optionId":"next","comment":"bad\0text"}))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::BAD_REQUEST
    );
    for foreign in [&reader, &other] {
        assert_eq!(
            client
                .get(format!("{base}/v1/requests/{id}"))
                .bearer_auth(foreign)
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::NOT_FOUND
        );
        let status = client
            .post(format!("{base}/v1/requests/{id}/reply"))
            .bearer_auth(foreign)
            .json(&reply)
            .send()
            .await
            .unwrap()
            .status();
        assert_eq!(
            status,
            if foreign == &reader {
                StatusCode::FORBIDDEN
            } else {
                StatusCode::NOT_FOUND
            }
        );
    }
    assert_eq!(
        client
            .post(format!("{base}/v1/requests/{id}/reply"))
            .bearer_auth(&key)
            .header("Origin", "http://other.invalid")
            .json(&reply)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        client
            .post(format!("{base}/v1/requests/{id}/reply"))
            .bearer_auth(&key)
            .json(&json!({"optionId":"invented"}))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::BAD_REQUEST
    );
    let replies = futures_util::future::join_all((0..6).map(|_| {
        client
            .post(format!("{base}/v1/requests/{id}/reply"))
            .bearer_auth(&key)
            .json(&reply)
            .send()
    }))
    .await;
    let mut answered = Vec::new();
    for response in replies {
        let response = response.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        answered.push(response.json::<ChoiceRequest>().await.unwrap());
    }
    assert!(answered.iter().all(|item| item == &answered[0]));
    assert_eq!(answered[0].status, ChoiceStatus::Answered);
    assert_eq!(
        answered[0].reply.as_ref().unwrap().channel,
        "consumerApi",
        "No fabricated human/native authority"
    );
    assert_eq!(
        client
            .post(format!("{base}/v1/requests/{id}/reply"))
            .bearer_auth(&key)
            .json(&json!({"optionId":"revise"}))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::CONFLICT
    );
    let page = client
        .get(format!(
            "{base}/v1/requests?status=answered&after=0&limit=1"
        ))
        .bearer_auth(&key)
        .send()
        .await
        .unwrap()
        .json::<ChoicePage>()
        .await
        .unwrap();
    assert_eq!(page.items[0], answered[0]);
    // Independent server and pool see the saved response; no in-memory queue is authoritative.
    server.abort();
    let _ = server.await;
    let restarted = PostgresInbox::connect(&url)
        .await
        .unwrap_or_else(|_| panic!("Restart test connection failed; details redacted"));
    (base, server) = serve(restarted.clone()).await;
    assert_eq!(request(&client, &base, &key, id).await, answered[0]);
    let wrong = json!({"optionId":"revise","outcome":"applied"});
    assert_eq!(
        client
            .post(format!("{base}/v1/requests/{id}/resolve"))
            .bearer_auth(&key)
            .json(&wrong)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::CONFLICT
    );
    let resolution = json!({"optionId":"next","outcome":"applied"});
    let applied = client
        .post(format!("{base}/v1/requests/{id}/resolve"))
        .bearer_auth(&key)
        .json(&resolution)
        .send()
        .await
        .unwrap()
        .json::<ChoiceRequest>()
        .await
        .unwrap();
    assert_eq!(applied.status, ChoiceStatus::Applied);
    let repeated = client
        .post(format!("{base}/v1/requests/{id}/resolve"))
        .bearer_auth(&key)
        .json(&resolution)
        .send()
        .await
        .unwrap()
        .json::<ChoiceRequest>()
        .await
        .unwrap();
    assert_eq!(applied, repeated);
    assert_eq!(
        client
            .post(format!("{base}/v1/requests/{id}/cancel"))
            .bearer_auth(&key)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::CONFLICT
    );
    assert_eq!(
        client
            .post(format!("{base}/v1/requests/{id}/reply"))
            .bearer_auth(&key)
            .json(&reply)
            .send()
            .await
            .unwrap()
            .json::<ChoiceRequest>()
            .await
            .unwrap(),
        applied
    );
    let (_, cancelled) = publish(&client, &base, &key, &draft("cancelled")).await;
    assert_eq!(
        client
            .post(format!("{base}/v1/requests/{}/cancel", cancelled.id))
            .bearer_auth(&key)
            .send()
            .await
            .unwrap()
            .json::<ChoiceRequest>()
            .await
            .unwrap()
            .status,
        ChoiceStatus::Cancelled
    );
    assert_eq!(
        client
            .post(format!("{base}/v1/requests/{}/reply", cancelled.id))
            .bearer_auth(&key)
            .json(&reply)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::CONFLICT
    );
    let (_, competing) = publish(&client, &base, &key, &draft("race")).await;
    let race = futures_util::future::join_all(["next", "revise"].iter().map(|option| {
        client
            .post(format!("{base}/v1/requests/{}/reply", competing.id))
            .bearer_auth(&key)
            .json(&json!({"optionId":option}))
            .send()
    }))
    .await;
    assert_eq!(
        race.iter()
            .filter(|response| response.as_ref().unwrap().status() == StatusCode::OK)
            .count(),
        1
    );
    assert_eq!(
        race.iter()
            .filter(|response| response.as_ref().unwrap().status() == StatusCode::CONFLICT)
            .count(),
        1
    );
    let before_cancel = request(&client, &base, &key, competing.id).await;
    let after_cancel = client
        .post(format!("{base}/v1/requests/{}/cancel", competing.id))
        .bearer_auth(&key)
        .send()
        .await
        .unwrap()
        .json::<ChoiceRequest>()
        .await
        .unwrap();
    assert_eq!(
        after_cancel.reply, before_cancel.reply,
        "Cancelling does not erase the saved answer"
    );
    assert_eq!(
        client
            .post(format!("{base}/v1/requests/{}/resolve", competing.id))
            .bearer_auth(&key)
            .json(&json!({"optionId":after_cancel.reply.unwrap().option_id,"outcome":"applied"}))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::CONFLICT
    );
    let (_, rejected) = publish(&client, &base, &key, &draft("rejected")).await;
    client
        .post(format!("{base}/v1/requests/{}/reply", rejected.id))
        .bearer_auth(&key)
        .json(&reply)
        .send()
        .await
        .unwrap();
    let resolved = client.post(format!("{base}/v1/requests/{}/resolve", rejected.id)).bearer_auth(&key).json(&json!({"optionId":"next","outcome":"rejected","message":"Owning execution has changed; no workflow action applied"})).send().await.unwrap().json::<ChoiceRequest>().await.unwrap();
    assert_eq!(resolved.status, ChoiceStatus::Rejected);
    let first_page = client
        .get(format!("{base}/v1/requests?limit=1"))
        .bearer_auth(&key)
        .send()
        .await
        .unwrap()
        .json::<ChoicePage>()
        .await
        .unwrap();
    assert_eq!(first_page.items.len(), 1);
    assert_eq!(first_page.next_after, Some(id));
    let next = client
        .get(format!("{base}/v1/requests?limit=100&after={id}"))
        .bearer_auth(&key)
        .send()
        .await
        .unwrap()
        .json::<ChoicePage>()
        .await
        .unwrap();
    assert!(next.items.iter().all(|item| item.id > id));
    let foreign = client
        .get(format!("{base}/v1/requests"))
        .bearer_auth(&other)
        .send()
        .await
        .unwrap()
        .json::<ChoicePage>()
        .await
        .unwrap();
    assert!(foreign.items.is_empty());
    restarted.revoke_consumer(publisher_id).await.unwrap();
    assert_eq!(
        client
            .get(format!("{base}/v1/requests/{id}"))
            .bearer_auth(&key)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    restarted.revoke_consumer(reader_id).await.unwrap();
    restarted.revoke_consumer(other_id).await.unwrap();
    server.abort();
    let _ = server.await;
    pool.close().await;
}
