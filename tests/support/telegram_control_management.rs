//! Full management wire path, separate control key and real core grant checks.
use super::*;
use ainbox_telegram::{control::Control, manager::Manager, setup::Setup};

#[tokio::test]
async fn control_http_configures_bot_private_recipient_and_explicit_delivery_without_secret_leaks()
{
    let f = Fixture::new().await;
    let directory = setup_directory(&f);
    let setup = Setup::open(&directory, Some(&f.core), FixtureSecrets::default())
        .await
        .unwrap()
        .with_loopback_bot_fixture(&f.bot)
        .unwrap();
    let (manager, worker) = Manager::start(setup).await.unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let key = format!("ainbox_control_{}", "c".repeat(64));
    let control = Control::new(directory, &origin, &key)
        .unwrap()
        .with_manager(manager.clone())
        .unwrap();
    let instance = control.instance_id().to_owned();
    let server =
        tokio::spawn(async move { axum::serve(listener, control.routes()).await.unwrap() });
    let client = Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let request = |method, path: &str| {
        client
            .request(method, format!("{origin}/control/v1/{path}"))
            .bearer_auth(&key)
            .header("x-ainbox-control-instance", &instance)
    };
    let post = reqwest::Method::POST;
    let put = reqwest::Method::PUT;
    let get = reqwest::Method::GET;
    // Authentication precedes malformed/oversized JSON, including on mutating routes.
    let unauthenticated = client
        .put(format!("{origin}/control/v1/bot"))
        .header("content-type", "application/json")
        .body(format!("{{broken:{BOT_TOKEN}}}"))
        .send()
        .await
        .unwrap();
    assert_eq!(unauthenticated.status(), 401);
    assert!(!unauthenticated.text().await.unwrap().contains(BOT_TOKEN));
    for (method, path) in [
        (post.clone(), "register"),
        (put.clone(), "bot"),
        (post.clone(), "pairing"),
        (post.clone(), "pairing/check"),
        (post.clone(), "pairing/confirm"),
        (put.clone(), "delivery"),
    ] {
        assert_eq!(
            request(method, path)
                .header("origin", "null")
                .json(&json!({}))
                .send()
                .await
                .unwrap()
                .status(),
            403
        );
    }
    let malformed = request(put.clone(), "bot")
        .json(&json!({"token":{"secret":BOT_TOKEN}}))
        .send()
        .await
        .unwrap();
    assert_eq!(malformed.status(), 400);
    assert!(!malformed.text().await.unwrap().contains(BOT_TOKEN));
    assert_eq!(
        request(put.clone(), "bot")
            .json(&json!({"token":BOT_TOKEN,"callback":"http://127.0.0.1:1"}))
            .send()
            .await
            .unwrap()
            .status(),
        400
    );
    for _ in 0..3 {
        let response = request(get.clone(), "status").send().await.unwrap();
        assert_eq!(response.headers()["cache-control"], "no-store");
        let status: Value = response.json().await.unwrap();
        assert_eq!(status["setup"]["registration"], "notRegistered");
        assert_eq!(status["worker"]["active"], false);
    }
    assert!(f.state.lock().unwrap().calls.is_empty());
    let registered: Value = request(post.clone(), "register")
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
    assert!(
        f.db.list_inbox_clients()
            .await
            .unwrap()
            .iter()
            .find(|c| c.id == id)
            .unwrap()
            .grants
            .is_empty()
    );
    let bot = request(put.clone(), "bot")
        .json(&json!({"token":BOT_TOKEN}))
        .send()
        .await
        .unwrap();
    assert_eq!(bot.status(), 200);
    assert!(!bot.text().await.unwrap().contains(BOT_TOKEN));
    assert_eq!(
        request(post.clone(), "pairing")
            .json(&json!({"pollingOwnershipConfirmed":false}))
            .send()
            .await
            .unwrap()
            .status(),
        400
    );
    assert!(f.calls("getUpdates").is_empty());
    let challenge: Value = request(post.clone(), "pairing")
        .json(&json!({"pollingOwnershipConfirmed":true}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        request(post.clone(), "pairing/check")
            .json(&json!({"pairingId":"stale"}))
            .send()
            .await
            .unwrap()
            .status(),
        409
    );
    assert!(f.calls("getUpdates").is_empty());
    f.state.lock().unwrap().updates = vec![pairing_message(1, 42, "/start wrong", now() / 1000)];
    let pending: Value = request(post.clone(), "pairing/check")
        .json(&json!({"pairingId":challenge["id"]}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(pending["candidate"].is_null());
    f.state.lock().unwrap().updates.push(pairing_message(
        2,
        42,
        challenge["command"].as_str().unwrap(),
        now() / 1000,
    ));
    let candidate: Value = request(post.clone(), "pairing/check")
        .json(&json!({"pairingId":challenge["id"]}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(candidate["candidate"]["userId"], 42);
    let status: Value = request(get, "status")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        !status
            .to_string()
            .contains(challenge["command"].as_str().unwrap())
    );
    assert_eq!(
        request(post.clone(), "pairing/confirm")
            .json(&json!({"pairingId":challenge["id"],"userId":43,"chatId":43}))
            .send()
            .await
            .unwrap()
            .status(),
        409
    );
    request(post.clone(), "pairing/confirm")
        .json(&json!({"pairingId":challenge["id"],"userId":42,"chatId":42}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    assert_eq!(
        request(put.clone(), "delivery")
            .json(&json!({"enabled":true}))
            .send()
            .await
            .unwrap()
            .status(),
        422
    );
    assert!(f.calls("sendMessage").is_empty());
    f.db.admin_replace_inbox_grants(
        id,
        &[InboxGrant {
            inbox: f.inbox.clone(),
            can_mark_read: false,
            ..InboxGrant::default()
        }],
    )
    .await
    .unwrap();
    let enabled: Value = request(put.clone(), "delivery")
        .json(&json!({"enabled":true}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(enabled["delivery"]["enabled"], true);
    let paused: Value = request(put, "delivery")
        .json(&json!({"enabled":false}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(paused["delivery"]["enabled"], false);
    assert_eq!(
        request(post.clone(), "test")
            .json(&json!({"requestId":"wire-test","text":"not accepted"}))
            .send()
            .await
            .unwrap()
            .status(),
        400
    );
    let receipt: Value = request(post.clone(), "test")
        .json(&json!({"requestId":"wire-test"}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(receipt["outcome"], "sent");
    assert!(receipt["messageId"].as_i64().unwrap() > 0);
    let repeated: Value = request(post, "test")
        .json(&json!({"requestId":"wire-test"}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(repeated, receipt);
    manager.shutdown().await.unwrap();
    worker.await.unwrap().unwrap();
    server.abort();
    assert_eq!(f.calls("sendMessage").len(), 1);
}
