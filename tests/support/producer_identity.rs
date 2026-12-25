use ainbox::{
    service::{InboxService, generate_token, http},
    sqlite::SqliteInbox,
};
use reqwest::{Client, Method, Response};
use serde_json::{Value, json};
use std::path::PathBuf;

pub struct Fixture {
    pub db: SqliteInbox,
    pub path: PathBuf,
    pub base: String,
    pub server: tokio::task::JoinHandle<()>,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.server.abort();
    }
}
async fn serve(db: SqliteInbox) -> (String, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        axum::serve(listener, http::core_router(InboxService::new(db)))
            .await
            .unwrap();
    });
    (base, server)
}
impl Fixture {
    pub async fn new() -> Self {
        let directory = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("artifacts/producer-identity")
            .join(generate_token().unwrap());
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("producer.sqlite3");
        let db = SqliteInbox::open(&path).await.unwrap();
        let (base, server) = serve(db.clone()).await;
        Self {
            db,
            path,
            base,
            server,
        }
    }
    pub async fn call(
        &self,
        method: Method,
        path: &str,
        token: &str,
        body: Option<Value>,
    ) -> Response {
        let mut request = Client::new()
            .request(method, format!("{}{path}", self.base))
            .bearer_auth(token);
        if let Some(body) = body {
            request = request.json(&body);
        }
        let response = request.send().await.unwrap();
        assert_eq!(response.headers()["cache-control"], "no-store");
        response
    }
    pub async fn register(&self, path: &str) -> Value {
        self.call(
            Method::POST,
            path,
            "",
            Some(json!({"name":" \n Агент 😀 \t", "apiBaseUrl":"http://LOCALHOST:123/api"})),
        )
        .await
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap()
    }
    pub async fn current(&self, token: &str) -> Value {
        self.call(Method::GET, "/v1/producers/current", token, None)
            .await
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap()
    }
    pub async fn restart(&mut self) {
        self.server.abort();
        let _ = (&mut self.server).await;
        self.db.close().await;
        self.db = SqliteInbox::open(&self.path).await.unwrap();
        (self.base, self.server) = serve(self.db.clone()).await;
    }
}
