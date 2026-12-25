//! Opt-in native HTTP/SQLite + external control + fake Bot backend for visible Chrome.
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
#[ignore = "internal visible Chrome fixture; own loopback endpoints, memory secrets and stdin stop only"]
async fn browser_bridge_worker() {
    use std::io::{Read, Write};
    assert_eq!(
        std::env::var("AINBOX_TELEGRAM_BROWSER_FIXTURE").as_deref(),
        Ok("own-loopback-fixture")
    );
    let assets = PathBuf::from(std::env::var_os("AINBOX_TELEGRAM_BROWSER_ASSETS").unwrap())
        .canonicalize()
        .unwrap();
    let allowed = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("web/dist")
        .canonicalize()
        .unwrap();
    assert!(assets.starts_with(allowed) && assets.join("index.html").is_file());
    let f = Fixture::new().await;
    let core_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", core_listener.local_addr().unwrap());
    let control_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let control_origin = format!("http://{}", control_listener.local_addr().unwrap());
    let setup = Setup::open(
        &setup_directory(&f),
        Some(&origin),
        FixtureSecrets::default(),
    )
    .await
    .unwrap()
    .with_loopback_bot_fixture(&f.bot)
    .unwrap();
    let (manager, worker) = Manager::start(setup).await.unwrap();
    let key = format!("ainbox_control_{}", "0".repeat(64));
    let control = Control::new(manager.state_directory().to_owned(), &control_origin, &key)
        .unwrap()
        .with_manager(manager.clone())
        .unwrap();
    let bridge = TelegramControl::pinned(
        origin.clone(),
        &control_origin,
        control.instance_id().to_owned(),
        key,
    )
    .unwrap();
    let control_task = Arc::new(Mutex::new(Some(tokio::spawn(async move {
        axum::serve(control_listener, control.routes())
            .await
            .unwrap()
    }))));
    let routes = http::core_router(InboxService::new(f.db.clone())).merge(
        core::owner_routes_with_telegram(f.db.clone(), NoOwnerSecrets, origin.clone(), bridge)
            .unwrap(),
    );
    let updates = f.state.clone();
    let receipts = f.state.clone();
    let unknown = f.state.clone();
    let offline = control_task.clone();
    let publish_origin = origin.clone();
    let publish_token = f.producer_token.clone();
    let obsolete_origin = origin.clone();
    let obsolete_token = f.producer_token.clone();
    let fixture=Router::new()
        .route("/fixture/telegram-proof",post(move |Json(body):Json<Value>| {
            let updates=updates.clone(); async move {
                let Some(command)=body["command"].as_str().filter(|s|s.len()<=256) else { return StatusCode::BAD_REQUEST; };
                let mut state=updates.lock().unwrap();let id=state.updates.len() as i64+1;
                state.updates.push(pairing_message(id,42,command,now()/1000)); StatusCode::NO_CONTENT
            }
        }))
        .route("/fixture/notification",post(move |Json(body):Json<Value>| {
            let origin=publish_origin.clone();let token=publish_token.clone();async move {
                let Some(id)=body["id"].as_str().filter(|id|matches!(*id,"ui-a"|"ui-b")) else { return StatusCode::BAD_REQUEST; };
                let Some(message)=body["message"].as_str().filter(|m|!m.is_empty() && m.len()<=16000) else { return StatusCode::BAD_REQUEST; };
                let response=Client::new().post(format!("{origin}/v1/producers/current/events")).bearer_auth(token)
                    .json(&json!({"externalId":id,"state":"active","title":"Итог","message":message,"sourceRef":{"sessionId":format!("ses_{id}"),"messageId":format!("msg_{id}")}})).send().await.unwrap();
                assert!(response.status().is_success());StatusCode::NO_CONTENT
            }
        }))
        .route("/fixture/obsolete",post(move |Json(body):Json<Value>| {
            let origin=obsolete_origin.clone();let token=obsolete_token.clone();async move {
                let Some(id)=body["id"].as_str().filter(|id|matches!(*id,"ui-a"|"ui-b")) else { return StatusCode::BAD_REQUEST; };
                let response=Client::new().post(format!("{origin}/v1/producers/current/events")).bearer_auth(token)
                    .json(&json!({"externalId":id,"state":"obsolete","reason":"sourceContinued"})).send().await.unwrap();
                assert!(response.status().is_success());StatusCode::NO_CONTENT
            }
        }))
        .route("/fixture/receipts",get(move || {let state=receipts.clone();async move {
            let state=state.lock().unwrap();
            Json(json!({"messages":state.calls.iter().filter(|(method,_)|method=="sendMessage").map(|(_,body)|body).collect::<Vec<_>>(),
                "deleted":state.calls.iter().filter(|(method,_)|method=="deleteMessage").count(),"polls":state.calls.iter().filter(|(method,_)|method=="getUpdates").count()}))
        }}))
        .route("/fixture/unknown",post(move |Json(body):Json<Value>| {let state=unknown.clone();async move {
            let Some(enabled)=body["enabled"].as_bool() else { return StatusCode::BAD_REQUEST; };
            state.lock().unwrap().unknown=enabled;StatusCode::NO_CONTENT
        }}))
        .route("/fixture/control-offline",post(move || {let task=offline.clone();async move {
            if let Some(task)=task.lock().unwrap().take(){task.abort();}StatusCode::NO_CONTENT
        }}));
    let server = tokio::spawn(async move {
        axum::serve(core_listener, http::with_ui(routes.merge(fixture), &assets))
            .await
            .unwrap()
    });
    println!("AINBOX_UI_READY {}", json!({"origin":origin}));
    std::io::stdout().flush().unwrap();
    tokio::task::spawn_blocking(|| {
        let mut byte = [0u8; 1];
        let _ = std::io::stdin().read(&mut byte);
    })
    .await
    .unwrap();
    manager.shutdown().await.unwrap();
    worker.await.unwrap().unwrap();
    if let Some(task) = control_task.lock().unwrap().take() {
        task.abort();
    }
    server.abort();
}
