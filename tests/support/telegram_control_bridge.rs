//! Core owner API -> pinned adapter control -> fake Telegram, with separate identities.
use super::*;
use ainbox::{
    secrets::SecretStoreError,
    service::{core, telegram_control::TelegramControl},
};
use ainbox_telegram::{control::Control, manager::Manager, setup::Setup};

struct NoOwnerSecrets;
impl ainbox::secrets::SecretStore for NoOwnerSecrets {
    fn get(&self, _: &str) -> Result<Option<String>, SecretStoreError> {
        Err(SecretStoreError::Unavailable)
    }
    fn set(&self, _: &str, _: &str) -> Result<(), SecretStoreError> {
        Err(SecretStoreError::Unavailable)
    }
    fn delete(&self, _: &str) -> Result<(), SecretStoreError> {
        Err(SecretStoreError::Unavailable)
    }
}

#[tokio::test]
async fn owner_bridge_uses_its_own_control_key_and_explicit_grants_then_reports_outage() {
    let f = Fixture::new().await;
    let core_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", core_listener.local_addr().unwrap());
    let control_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let control_origin = format!("http://{}", control_listener.local_addr().unwrap());
    let directory = setup_directory(&f);
    let setup = Setup::open(&directory, Some(&origin), FixtureSecrets::default())
        .await
        .unwrap()
        .with_loopback_bot_fixture(&f.bot)
        .unwrap();
    let (manager, worker) = Manager::start(setup).await.unwrap();
    let key = format!("ainbox_control_{}", "d".repeat(64));
    let control = Control::new(directory, &control_origin, &key)
        .unwrap()
        .with_manager(manager.clone())
        .unwrap();
    let instance = control.instance_id().to_owned();
    let control_server = tokio::spawn(async move {
        axum::serve(control_listener, control.routes())
            .await
            .unwrap()
    });
    let bridge =
        TelegramControl::pinned(origin.clone(), &control_origin, instance, key.clone()).unwrap();
    let routes = http::core_router(InboxService::new(f.db.clone())).merge(
        core::owner_routes_with_telegram(f.db.clone(), NoOwnerSecrets, origin.clone(), bridge)
            .unwrap(),
    );
    let core_server =
        tokio::spawn(async move { axum::serve(core_listener, routes).await.unwrap() });
    let client = Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let status_url = format!("{origin}/admin/channels/telegram");
    assert_eq!(client.get(&status_url).send().await.unwrap().status(), 401);
    assert_eq!(
        client
            .get(&status_url)
            .bearer_auth(&f.reader_token)
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    assert_eq!(
        client
            .get(&status_url)
            .bearer_auth(&key)
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    assert!(f.state.lock().unwrap().calls.is_empty());
    let session: Value = client
        .post(format!("{origin}/admin/auth/register"))
        .header("origin", &origin)
        .header("x-ainbox-admin", "1")
        .json(&json!({"login":"owner","password":"bridge-test-password"}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let bearer = session["sessionToken"].as_str().unwrap();
    let request = |method, path: &str| {
        client
            .request(method, format!("{origin}{path}"))
            .bearer_auth(bearer)
            .header("origin", &origin)
            .header("x-ainbox-admin", "1")
    };
    let get = reqwest::Method::GET;
    let post = reqwest::Method::POST;
    let put = reqwest::Method::PUT;
    let before: Value = request(get.clone(), "/admin/channels/telegram")
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(before["connection"], "available");
    assert_eq!(before["status"]["setup"]["registration"], "notRegistered");
    assert!(!before.to_string().contains(&key));
    let registered: Value = request(post.clone(), "/admin/channels/telegram/register")
        .json(&json!({}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let id = registered["consumerId"].as_i64().unwrap();
    let bot = request(put.clone(), "/admin/channels/telegram/bot")
        .json(&json!({"token":BOT_TOKEN}))
        .send()
        .await
        .unwrap();
    assert_eq!(bot.status(), 200);
    assert!(!bot.text().await.unwrap().contains(BOT_TOKEN));
    let challenge: Value = request(post.clone(), "/admin/channels/telegram/pairing")
        .json(&json!({"pollingOwnershipConfirmed":true}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    f.state.lock().unwrap().updates = vec![pairing_message(
        1,
        42,
        challenge["command"].as_str().unwrap(),
        now() / 1000,
    )];
    request(post.clone(), "/admin/channels/telegram/pairing/check")
        .json(&json!({"pairingId":challenge["id"]}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    request(post.clone(), "/admin/channels/telegram/pairing/confirm")
        .json(&json!({"pairingId":challenge["id"],"userId":42,"chatId":42}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    assert_eq!(
        request(put.clone(), "/admin/channels/telegram/delivery")
            .json(&json!({"enabled":true}))
            .send()
            .await
            .unwrap()
            .status(),
        422
    );
    request(put.clone(), &format!("/admin/consumers/{id}/grants"))
        .json(&json!({"grants":[{"inbox":f.inbox,"canMarkRead":false}]}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    request(put.clone(), "/admin/channels/telegram/delivery")
        .json(&json!({"enabled":true}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    request(put, "/admin/channels/telegram/delivery")
        .json(&json!({"enabled":false}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let receipt: Value = request(post.clone(), "/admin/channels/telegram/test")
        .json(&json!({"requestId":"owner-test"}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(receipt["outcome"], "sent");
    let repeated: Value = request(post, "/admin/channels/telegram/test")
        .json(&json!({"requestId":"owner-test"}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(repeated, receipt);
    assert_eq!(f.calls("sendMessage").len(), 1);
    manager.shutdown().await.unwrap();
    worker.await.unwrap().unwrap();
    control_server.abort();
    let _ = control_server.await;
    let unavailable: Value = request(get.clone(), "/admin/channels/telegram")
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(unavailable["connection"], "unavailable");
    assert!(unavailable["status"].is_null());
    assert_eq!(
        request(get, "/admin/session")
            .send()
            .await
            .unwrap()
            .status(),
        204
    );
    core_server.abort();
}
