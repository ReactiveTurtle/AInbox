//! Local HTTP checks with memory repository/secrets. No PostgreSQL, native model or messenger calls.
use ainbox::{
    secrets::{SecretStore, SecretStoreError},
    service::{
        ServiceError,
        admin::{LocalAdmin, prepare_grant},
        workspace::{
            self, WorkspaceEntry, WorkspacePage, WorkspaceQuery, WorkspaceReadReceipt,
            WorkspaceRepository,
        },
    },
};
use serde_json::Value;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

#[derive(Clone, Default)]
struct Memory(Arc<Mutex<HashMap<String, String>>>);
impl SecretStore for Memory {
    fn get(&self, name: &str) -> Result<Option<String>, SecretStoreError> {
        Ok(self.0.lock().unwrap().get(name).cloned())
    }
    fn set(&self, name: &str, value: &str) -> Result<(), SecretStoreError> {
        self.0.lock().unwrap().insert(name.into(), value.into());
        Ok(())
    }
    fn delete(&self, name: &str) -> Result<(), SecretStoreError> {
        self.0.lock().unwrap().remove(name);
        Ok(())
    }
}
struct Repository;
impl WorkspaceRepository for Repository {
    async fn workspace_mark_read(&self, _: i64) -> Result<WorkspaceReadReceipt, ServiceError> {
        Err(ServiceError::NotFound)
    }

    async fn workspace(&self, query: &WorkspaceQuery) -> Result<WorkspacePage, ServiceError> {
        let (bucket, _, _) = query.bounds()?;
        Ok(WorkspacePage {
            items: if bucket == 2 {
                vec![WorkspaceEntry {
                    id: "q:2".into(),
                    kind: "permission".into(),
                    status: "pending".into(),
                    source: "OpenCode".into(),
                    title: "Разрешение <script>".into(),
                    message: "Точный текст\n<script>not executable</script>".into(),
                    session_id: Some("ses_exact".into()),
                    created_at_millis: None,
                    read_at_millis: None,
                    source_id: Some(1),
                    session_title: Some("Exact session".into()),
                    project_id: Some("project_exact".into()),
                    execution_id: None,
                    message_id: None,
                    request_id: None,
                    question_fields: Vec::new(),
                }]
            } else {
                vec![]
            },
            next_before: if query.history {
                None
            } else {
                Some("q:2".into())
            },
        })
    }
}

#[test]
fn workspace_cursor_and_page_size_are_explicitly_bounded() {
    assert_eq!(
        WorkspaceQuery::default().bounds().unwrap(),
        (2, i64::MAX, 10)
    );
    for cursor in [
        "",
        "other:1",
        "q:0",
        "n:-1",
        "q:9223372036854775808",
        "q:2:3",
    ] {
        assert!(
            WorkspaceQuery {
                before: Some(cursor.into()),
                ..Default::default()
            }
            .bounds()
            .is_err()
        );
    }
    for limit in [0, -1, 21, i64::MAX] {
        assert!(
            WorkspaceQuery {
                limit: Some(limit),
                ..Default::default()
            }
            .bounds()
            .is_err()
        );
    }
    assert_eq!(
        WorkspaceQuery {
            before: Some("n:42".into()),
            limit: Some(20),
            history: true
        }
        .bounds()
        .unwrap(),
        (0, 42, 20)
    );
}

#[tokio::test]
async fn workspace_is_owner_only_read_only_uncached_and_relocks() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let secrets = Memory::default();
    let admin = Arc::new(LocalAdmin::new(secrets.clone(), origin.clone()).unwrap());
    let routes = admin
        .clone()
        .routes()
        .merge(workspace::routes(Repository, admin));
    let server = tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let endpoint = format!("{origin}/admin/inbox");
    let response = client.get(&endpoint).send().await.unwrap();
    assert_eq!(response.status(), 401);
    assert_eq!(response.headers()["cache-control"], "no-store");
    let directory =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("artifacts/workspace-http");
    std::fs::create_dir_all(&directory).unwrap();
    let file = directory.join(format!(
        "{}.html",
        ainbox::service::generate_token().unwrap()
    ));
    prepare_grant(&secrets, &origin, &file).unwrap();
    let html = std::fs::read_to_string(&file).unwrap();
    std::fs::remove_file(file).unwrap();
    let grant = html
        .split("name=grant value=\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap();
    let response = client
        .post(format!("{origin}/admin/unlock"))
        .header("origin", "null")
        .header("content-type", "application/x-www-form-urlencoded")
        .body(format!("grant={grant}"))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 303);
    let cookie = response.headers()["set-cookie"]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned();
    for headers in [
        [
            ("origin", "https://evil.example"),
            ("sec-fetch-site", "cross-site"),
        ],
        [("origin", origin.as_str()), ("host", "evil.example")],
    ] {
        let mut request = client.get(&endpoint).header("cookie", &cookie);
        for (name, value) in headers {
            request = request.header(name, value);
        }
        assert_eq!(request.send().await.unwrap().status(), 403);
    }
    let response = client
        .get(&endpoint)
        .header("cookie", &cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    assert_eq!(response.headers()["cache-control"], "no-store");
    let page: WorkspacePage = response.json().await.unwrap();
    assert_eq!(page.items[0].session_id.as_deref(), Some("ses_exact"));
    assert!(
        page.items[0]
            .message
            .contains("<script>not executable</script>")
    );
    assert_eq!(page.next_before.as_deref(), Some("q:2"));
    let next: Value = client
        .get(format!("{endpoint}?before=q%3A2&history=true"))
        .header("cookie", &cookie)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(next["items"], serde_json::json!([]));
    assert!(next["nextBefore"].is_null());
    for query in ["limit=21", "before=wrong", "unknown=true"] {
        assert_eq!(
            client
                .get(format!("{endpoint}?{query}"))
                .header("cookie", &cookie)
                .send()
                .await
                .unwrap()
                .status(),
            400
        );
    }
    assert_eq!(
        client
            .post(&endpoint)
            .header("cookie", &cookie)
            .send()
            .await
            .unwrap()
            .status(),
        405
    );
    let response = client
        .post(format!("{origin}/admin/lock"))
        .header("cookie", &cookie)
        .header("origin", &origin)
        .header("x-ainbox-admin", "1")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 204);
    assert_eq!(
        client
            .get(&endpoint)
            .header("cookie", &cookie)
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    server.abort();
}
