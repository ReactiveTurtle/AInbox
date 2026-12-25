use super::*;

pub(super) async fn fixture() -> (
    FixtureRepository,
    [String; 3],
    String,
    tokio::task::JoinHandle<()>,
) {
    let repository = FixtureRepository::default();
    let keys = [
        generate_token().unwrap(),
        generate_token().unwrap(),
        generate_token().unwrap(),
    ];
    for (token, id, inbox, publish) in [
        (&keys[0], 1, "personal", true),
        (&keys[1], 2, "personal", false),
        (&keys[2], 3, "other", true),
    ] {
        repository.0.lock().unwrap().consumers.insert(
            token_hash(token),
            Consumer {
                id,
                name: format!("source-{id}"),
                inbox: inbox.into(),
                can_read: true,
                can_publish: publish,
            },
        );
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let app = http::router(InboxService::new(repository.clone()));
    let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    assert_eq!(
        reqwest::get(format!("{origin}/health"))
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    (repository, keys, origin, task)
}

pub(super) async fn mark_and_check(
    client: &reqwest::Client,
    origin: &str,
    keys: [&str; 2],
    draft: &NotificationDraft,
    id: i64,
) {
    let marked: InboxEntry = client
        .put(format!("{origin}/v1/notifications/{id}/read"))
        .bearer_auth(keys[0])
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(marked.read_at_millis, Some(2345));
    let replay: InboxEntry = client
        .post(format!("{origin}/v1/notifications"))
        .bearer_auth(keys[0])
        .json(draft)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(replay.read_at_millis, marked.read_at_millis);
    let active: InboxPage = client
        .get(format!("{origin}/v1/inbox"))
        .bearer_auth(keys[1])
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(active.items.is_empty());
    let history: InboxPage = client
        .get(format!("{origin}/v1/inbox?includeInactive=true"))
        .bearer_auth(keys[1])
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(history.items.len(), 1);
    assert_eq!(history.items[0].read_at_millis, marked.read_at_millis);
}
