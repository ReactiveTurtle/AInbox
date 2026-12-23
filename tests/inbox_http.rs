use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use ainbox::{
    inbox::{Consumer, InboxEntry, InboxPage, NotificationDraft, PublishedNotification},
    service::{InboxRepository, InboxService, ServiceError, generate_token, http, token_hash},
};
use reqwest::StatusCode;

#[derive(Clone, Default)]
struct FixtureRepository(Arc<Mutex<FixtureState>>);
#[derive(Default)]
struct FixtureState {
    consumers: HashMap<Vec<u8>, Consumer>,
    entries: Vec<(i64, String, InboxEntry)>,
    receipts: HashMap<i64, i64>,
}

impl InboxRepository for FixtureRepository {
    // This notification-only fixture is not used to claim choice persistence; that has real PostgreSQL/HTTP coverage.
    async fn publish_choice(
        &self,
        _: &Consumer,
        _: ainbox::choices::ChoiceDraft,
    ) -> Result<ainbox::choices::PublishedChoice, ServiceError> {
        Err(ServiceError::Unavailable)
    }
    async fn choice(
        &self,
        _: &Consumer,
        _: i64,
    ) -> Result<ainbox::choices::ChoiceRequest, ServiceError> {
        Err(ServiceError::Unavailable)
    }
    async fn choices(
        &self,
        _: &Consumer,
        _: Option<ainbox::choices::ChoiceStatus>,
        _: i64,
        _: i64,
    ) -> Result<ainbox::choices::ChoicePage, ServiceError> {
        Err(ServiceError::Unavailable)
    }
    async fn reply_choice(
        &self,
        _: &Consumer,
        _: i64,
        _: ainbox::choices::ChoiceReplyDraft,
    ) -> Result<ainbox::choices::ChoiceRequest, ServiceError> {
        Err(ServiceError::Unavailable)
    }
    async fn resolve_choice(
        &self,
        _: &Consumer,
        _: i64,
        _: ainbox::choices::ChoiceResolution,
    ) -> Result<ainbox::choices::ChoiceRequest, ServiceError> {
        Err(ServiceError::Unavailable)
    }
    async fn cancel_choice(
        &self,
        _: &Consumer,
        _: i64,
    ) -> Result<ainbox::choices::ChoiceRequest, ServiceError> {
        Err(ServiceError::Unavailable)
    }
    async fn health(&self) -> Result<(), ServiceError> {
        Ok(())
    }
    async fn consumer(&self, hash: &[u8]) -> Result<Option<Consumer>, ServiceError> {
        Ok(self.0.lock().unwrap().consumers.get(hash).cloned())
    }
    async fn publish(
        &self,
        consumer: &Consumer,
        draft: NotificationDraft,
    ) -> Result<PublishedNotification, ServiceError> {
        let mut state = self.0.lock().unwrap();
        if let Some((_, _, entry)) = state.entries.iter().find(|(publisher, _, item)| {
            *publisher == consumer.id && item.external_id == draft.external_id
        }) {
            if entry.title != draft.title
                || entry.message != draft.message
                || entry.session_id != draft.session_id
            {
                return Err(ServiceError::Conflict);
            }
            let mut entry = entry.clone();
            entry.read_at_millis = state.receipts.get(&entry.id).copied();
            return Ok(PublishedNotification {
                entry,
                created: false,
            });
        }
        let entry = InboxEntry {
            id: state.entries.len() as i64 + 1,
            source: consumer.name.clone(),
            external_id: draft.external_id,
            title: draft.title,
            message: draft.message,
            session_id: draft.session_id,
            created_at_millis: 1234,
            read_at_millis: None,
            superseded_at_millis: None,
            completion: None,
        };
        state
            .entries
            .push((consumer.id, consumer.inbox.clone(), entry.clone()));
        Ok(PublishedNotification {
            entry,
            created: true,
        })
    }
    async fn list(
        &self,
        consumer: &Consumer,
        after: i64,
        limit: i64,
        include_inactive: bool,
    ) -> Result<InboxPage, ServiceError> {
        let state = self.0.lock().unwrap();
        let all: Vec<_> = state
            .entries
            .iter()
            .filter(|(_, inbox, item)| {
                *inbox == consumer.inbox
                    && item.id > after
                    && (include_inactive || item.superseded_at_millis.is_none())
            })
            .collect();
        let items: Vec<_> = all
            .iter()
            .take(limit as usize)
            .map(|(_, _, entry)| {
                let mut entry = entry.clone();
                entry.read_at_millis = state.receipts.get(&entry.id).copied();
                entry
            })
            .collect();
        let next_after = if all.len() > limit as usize {
            items.last().map(|item| item.id)
        } else {
            None
        };
        Ok(InboxPage { items, next_after })
    }
    async fn mark_read(&self, consumer: &Consumer, id: i64) -> Result<InboxEntry, ServiceError> {
        let mut state = self.0.lock().unwrap();
        let mut entry = state
            .entries
            .iter()
            .find(|(_, inbox, entry)| *inbox == consumer.inbox && entry.id == id)
            .map(|(_, _, entry)| entry.clone())
            .ok_or(ServiceError::NotFound)?;
        entry.read_at_millis = Some(*state.receipts.entry(id).or_insert(2345));
        Ok(entry)
    }
}

#[tokio::test]
async fn public_ui_does_not_expose_files_or_turn_private_api_into_public_html() {
    let directory = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("artifacts/ui-http-fixtures")
        .join(&generate_token().unwrap()[7..23]);
    std::fs::create_dir_all(&directory).unwrap();
    std::fs::write(
        directory.join("index.html"),
        "<!doctype html><title>AInbox public UI</title>",
    )
    .unwrap();
    std::fs::write(directory.join("main.js"), "console.log('fixture');").unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let app = http::with_ui(
        http::router(InboxService::new(FixtureRepository::default())),
        &directory,
    );
    let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let client = reqwest::Client::new();
    let root = client.get(&origin).send().await.unwrap();
    assert_eq!(root.status(), StatusCode::OK);
    assert_eq!(root.headers()["cache-control"], "no-store");
    assert_eq!(root.headers()["x-content-type-options"], "nosniff");
    assert!(
        root.headers()["content-security-policy"]
            .to_str()
            .unwrap()
            .contains("frame-ancestors 'none'")
    );
    assert!(root.headers().get("set-cookie").is_none());
    assert!(root.text().await.unwrap().contains("AInbox public UI"));
    let asset = client
        .get(format!("{origin}/ui-assets/main.js"))
        .send()
        .await
        .unwrap();
    assert_eq!(asset.status(), StatusCode::OK);
    assert!(
        asset.headers()["content-type"]
            .to_str()
            .unwrap()
            .contains("javascript")
    );
    for path in [
        "/v1/unknown",
        "/unknown",
        "/Cargo.toml",
        "/ui-assets/missing.js",
        "/ui-assets/..%5c..%5cCargo.toml",
    ] {
        assert_eq!(
            client
                .get(format!("{origin}{path}"))
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::NOT_FOUND
        );
    }
    assert_eq!(
        client
            .get(format!("{origin}/v1/inbox"))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        client.post(&origin).send().await.unwrap().status(),
        StatusCode::METHOD_NOT_ALLOWED
    );
    task.abort();
    let _ = task.await;
}

#[tokio::test]
async fn swagger_documents_real_routes_and_serves_only_local_assets_without_relaxing_auth() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let app = http::router(InboxService::new(FixtureRepository::default()));
    let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let client = reqwest::Client::new();
    let response = client
        .get(format!("{origin}/api-docs/openapi.json"))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["cache-control"], "no-store");
    let spec: serde_json::Value = response.json().await.unwrap();
    assert_eq!(spec["openapi"], "3.1.0");
    assert_eq!(spec["info"]["title"], "AInbox API");
    // ApiDoc always documents the shared routes; only a legacy build merges LegacyApiDoc.
    let legacy_routes = [
        ("/v1/notifications/{id}/completion", "get"),
        ("/v1/notifications/{id}/reply", "post"),
        ("/v1/native/sessions/{session}/permissions", "get"),
        (
            "/v1/native/sessions/{session}/permissions/{id}/reply",
            "post",
        ),
    ];
    assert_eq!(
        spec["paths"].as_object().unwrap().len(),
        if cfg!(feature = "legacy-postgres") {
            18
        } else {
            14
        }
    );
    assert!(spec["security"].is_null());
    assert!(spec["paths"]["/health"]["get"]["security"].is_null());
    for (path, method) in [
        ("/v1/inbox", "get"),
        ("/v1/notifications", "post"),
        ("/v1/notifications/{id}/read", "put"),
        ("/v1/requests", "get"),
        ("/v1/requests", "post"),
        ("/v1/requests/{id}", "get"),
        ("/v1/requests/{id}/reply", "post"),
        ("/v1/requests/{id}/resolve", "post"),
        ("/v1/requests/{id}/cancel", "post"),
        ("/v1/text-requests", "get"),
        ("/v1/text-requests", "post"),
        ("/v1/text-requests/{id}", "get"),
        ("/v1/text-requests/{id}/reply", "post"),
        ("/v1/text-requests/{id}/resolve", "post"),
        ("/v1/text-requests/{id}/cancel", "post"),
    ]
    .into_iter()
    .chain(
        legacy_routes
            .into_iter()
            .filter(|_| cfg!(feature = "legacy-postgres")),
    ) {
        let operation = &spec["paths"][path][method];
        assert_eq!(
            operation["security"],
            serde_json::json!([{"consumerBearer": []}])
        );
        for status in ["401", "403", "503"] {
            assert!(operation["responses"][status].is_object());
        }
    }
    #[cfg(not(feature = "legacy-postgres"))]
    for (path, _) in legacy_routes {
        assert!(
            spec["paths"].get(path).is_none(),
            "Legacy-only path exposed: {path}"
        );
    }
    assert_eq!(
        spec["components"]["securitySchemes"]["consumerBearer"]["scheme"],
        "bearer"
    );
    let schemas = &spec["components"]["schemas"];
    assert_eq!(schemas["NotificationDraft"]["additionalProperties"], false);
    assert!(schemas["NotificationDraft"]["properties"]["externalId"].is_object());
    assert!(schemas["NotificationDraft"]["properties"]["sessionId"].is_object());
    assert!(schemas["InboxEntry"]["properties"]["readAtMillis"].is_object());
    assert!(
        spec["paths"]["/v1/inbox"]["get"]["description"]
            .as_str()
            .unwrap()
            .contains("explicit read state is shared")
    );
    assert!(
        schemas["InboxEntry"]["properties"]["readAtMillis"]["description"]
            .as_str()
            .unwrap()
            .contains("shared by all authorized readers")
    );
    assert_eq!(schemas["ChoiceDraft"]["additionalProperties"], false);
    assert_eq!(schemas["ChoiceReplyDraft"]["additionalProperties"], false);
    assert!(schemas["ChoiceDraft"]["properties"]["options"].is_object());
    for private in [
        "Consumer",
        "PendingForm",
        "PendingPermission",
        "PostgresInbox",
    ] {
        assert!(schemas[private].is_null());
    }
    let html = client
        .get(format!("{origin}/swagger-ui/"))
        .send()
        .await
        .unwrap();
    assert_eq!(html.status(), StatusCode::OK);
    assert_eq!(html.headers()["cache-control"], "no-store");
    let html = html.text().await.unwrap();
    assert!(html.contains("swagger-ui-bundle.js"));
    for asset in [
        "swagger-ui.css",
        "swagger-ui-bundle.js",
        "swagger-ui-standalone-preset.js",
    ] {
        let response = client
            .get(format!("{origin}/swagger-ui/{asset}"))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()["cache-control"], "no-store");
        assert!(!response.bytes().await.unwrap().is_empty());
    }
    let initializer = client
        .get(format!("{origin}/swagger-ui/swagger-initializer.js"))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    let compact: String = initializer.split_whitespace().collect();
    for setting in [
        r#""supportedSubmitMethods":["get"]"#,
        r#""persistAuthorization":false"#,
        r#""queryConfigEnabled":false"#,
        r#""withCredentials":false"#,
        r#""validatorUrl":"none""#,
    ] {
        assert!(
            compact.contains(setting),
            "Missing safe Swagger setting: {setting}"
        );
    }
    assert!(!html.contains("https://") && !html.contains("http://"));
    for asset in [
        "swagger-ui.css",
        "swagger-ui-bundle.js",
        "swagger-initializer.js",
    ] {
        let response = client
            .get(format!("{origin}/swagger-ui/{asset}"))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let text = response.text().await.unwrap();
        assert!(!text.is_empty());
        if asset == "swagger-initializer.js" {
            let compact: String = text
                .chars()
                .filter(|character| !character.is_whitespace())
                .collect();
            for setting in [
                r#""url":"/api-docs/openapi.json""#,
                r#""supportedSubmitMethods":["get"]"#,
                r#""persistAuthorization":false"#,
                r#""queryConfigEnabled":false"#,
                r#""withCredentials":false"#,
                r#""validatorUrl":"none""#,
            ] {
                assert!(
                    compact.contains(setting),
                    "Missing Swagger setting: {setting}"
                );
            }
        }
    }
    assert_eq!(
        client
            .get(format!("{origin}/v1/inbox"))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        client
            .get(format!("{origin}/v1/inbox"))
            .header("Origin", &origin)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    let unauthorized = client
        .post(format!("{origin}/v1/notifications"))
        .json(&serde_json::json!({"externalId":"doc-test", "title":"x", "message":"x"}))
        .send()
        .await
        .unwrap();
    assert_eq!(unauthorized.status(), StatusCode::UNAUTHORIZED);
    let blocked = client
        .post(format!("{origin}/v1/notifications"))
        .header("Origin", &origin)
        .json(&serde_json::json!({"externalId":"doc-test", "title":"x", "message":"x"}))
        .send()
        .await
        .unwrap();
    assert_eq!(blocked.status(), StatusCode::FORBIDDEN);
    task.abort();
    let _ = task.await;
}

#[tokio::test]
async fn authenticated_http_contract_and_independent_consumers() {
    let repository = FixtureRepository::default();
    let publisher = generate_token().unwrap();
    let reader = generate_token().unwrap();
    let other = generate_token().unwrap();
    for (token, id, inbox, publish) in [
        (&publisher, 1, "personal", true),
        (&reader, 2, "personal", false),
        (&other, 3, "other", true),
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
    let task = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let client = reqwest::Client::new();
    let get = |key: &str| client.get(format!("{origin}/v1/inbox")).bearer_auth(key);
    assert_eq!(
        client
            .get(format!("{origin}/health"))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    assert_eq!(
        client
            .get(format!("{origin}/v1/inbox"))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        get("invalid").send().await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        get(&publisher)
            .header("Origin", "http://elsewhere")
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    let draft = NotificationDraft {
        external_id: "completion-1".into(),
        title: "Итог сессии".into(),
        message: "  Точный итог\n<script>данные</script>\n".into(),
        session_id: Some("ses_fixture".into()),
    };
    let post = |key: &str, body: &NotificationDraft| {
        client
            .post(format!("{origin}/v1/notifications"))
            .bearer_auth(key)
            .json(body)
    };
    assert_eq!(
        post(&reader, &draft).send().await.unwrap().status(),
        StatusCode::FORBIDDEN
    );
    let response = post(&publisher, &draft).send().await.unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    assert_eq!(response.headers()["cache-control"], "no-store");
    let original: InboxEntry = response.json().await.unwrap();
    assert_eq!(original.message, draft.message);
    assert_eq!(original.source, "source-1");
    let repeated = post(&publisher, &draft).send().await.unwrap();
    assert_eq!(repeated.status(), StatusCode::OK);
    assert!(repeated.json::<InboxEntry>().await.unwrap() == original);
    let mut different = draft.clone();
    different.message = "Другой результат".into();
    assert_eq!(
        post(&publisher, &different).send().await.unwrap().status(),
        StatusCode::CONFLICT
    );
    let mut invalid = draft.clone();
    invalid.title = " ".into();
    assert_eq!(
        post(&publisher, &invalid).send().await.unwrap().status(),
        StatusCode::BAD_REQUEST
    );
    let marked = client
        .put(format!("{origin}/v1/notifications/{}/read", original.id))
        .bearer_auth(&publisher)
        .send()
        .await
        .unwrap();
    assert!(
        marked
            .json::<InboxEntry>()
            .await
            .unwrap()
            .read_at_millis
            .is_some()
    );
    assert!(
        post(&publisher, &draft)
            .send()
            .await
            .unwrap()
            .json::<InboxEntry>()
            .await
            .unwrap()
            .read_at_millis
            .is_some()
    );
    let unread: InboxPage = get(&reader).send().await.unwrap().json().await.unwrap();
    assert_eq!(unread.items.len(), 1);
    assert_eq!(unread.items[0].read_at_millis, Some(2345));
    let hidden: InboxPage = get(&other).send().await.unwrap().json().await.unwrap();
    assert!(hidden.items.is_empty());
    assert_eq!(
        client
            .put(format!("{origin}/v1/notifications/{}/read", original.id))
            .bearer_auth(&other)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        client
            .get(format!("{origin}/v1/inbox?limit=0"))
            .bearer_auth(&reader)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::BAD_REQUEST
    );
    repository
        .0
        .lock()
        .unwrap()
        .consumers
        .remove(&token_hash(&reader));
    assert_eq!(
        get(&reader).send().await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
    task.abort();
    let _ = task.await;
}
