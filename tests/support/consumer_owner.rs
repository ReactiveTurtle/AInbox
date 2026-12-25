use ainbox::{
    api::consumer_owner,
    secrets::{SecretStore, SecretStoreError},
    service::{
        admin::{LocalAdmin, now},
        generate_token, token_hash,
    },
};
use ainbox_application::consumers::owner_access::ConsumerOwnerStore;
use reqwest::{Client, Method, RequestBuilder};
use serde_json::json;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

#[derive(Clone, Default)]
pub struct Memory(Arc<Mutex<HashMap<String, String>>>);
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

pub const ID: &str = "01234567-89ab-4cde-8f01-23456789abcd";

pub struct Server {
    pub base: String,
    pub cookie: String,
    pub client: Client,
    task: tokio::task::JoinHandle<()>,
}
impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
    }
}
impl Server {
    pub async fn start(store: impl ConsumerOwnerStore + 'static) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let secrets = Memory::default();
        let grant = generate_token().unwrap();
        secrets
            .set(
                &format!("admin-grant:{base}"),
                &json!({"hash":token_hash(&grant),"expires":now()+60_000}).to_string(),
            )
            .unwrap();
        let admin = Arc::new(LocalAdmin::new(secrets, base.clone()).unwrap());
        let router = admin
            .clone()
            .routes()
            .merge(consumer_owner::routes(store, admin));
        let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let client = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(std::time::Duration::from_secs(10))
            .build()
            .unwrap();
        let response = client
            .post(format!("{base}/admin/unlock"))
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
        Self {
            base,
            cookie,
            client,
            task,
        }
    }

    pub fn owner(&self, method: Method, path: &str) -> RequestBuilder {
        self.client
            .request(method, format!("{}{path}", self.base))
            .header("cookie", &self.cookie)
            .header("origin", &self.base)
            .header("x-ainbox-admin", "1")
    }
}
