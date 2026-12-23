//! Management owns the setup lock and drains the already-existing delivery runner.
use super::*;
use ainbox_telegram::{
    manager::{Manager, Operation},
    setup::Setup,
};
use std::time::Duration;

async fn start(
    f: &Fixture,
    bot: &str,
) -> (PathBuf, Manager, tokio::task::JoinHandle<Result<(), Error>>) {
    let directory = setup_directory(f);
    let setup = Setup::open(&directory, Some(&f.core), FixtureSecrets::default())
        .await
        .unwrap()
        .with_loopback_bot_fixture(bot)
        .unwrap();
    let (manager, worker) = Manager::start(setup).await.unwrap();
    (directory, manager, worker)
}

async fn configure(f: &Fixture, manager: &Manager) -> i64 {
    let registered = manager.execute(Operation::Register).await.unwrap();
    let id = registered["consumerId"].as_i64().unwrap();
    assert_eq!(
        manager.execute(Operation::Register).await.unwrap()["consumerId"],
        id
    );
    manager
        .execute(Operation::ConnectBot(BOT_TOKEN.into()))
        .await
        .unwrap();
    assert_eq!(
        manager
            .execute(Operation::BeginPairing {
                polling_ownership_confirmed: false
            })
            .await,
        Err(Error::Configuration)
    );
    assert!(f.calls("getUpdates").is_empty());
    let challenge = manager
        .execute(Operation::BeginPairing {
            polling_ownership_confirmed: true,
        })
        .await
        .unwrap();
    let pair_id = challenge["id"].as_str().unwrap().to_owned();
    f.state.lock().unwrap().updates = vec![pairing_message(
        1,
        42,
        challenge["command"].as_str().unwrap(),
        now() / 1000,
    )];
    let candidate = manager
        .execute(Operation::CheckPairing {
            pairing_id: pair_id.clone(),
        })
        .await
        .unwrap();
    assert_eq!(candidate["candidate"]["userId"], 42);
    assert_eq!(
        manager
            .execute(Operation::ConfirmPairing {
                pairing_id: pair_id.clone(),
                user_id: 43,
                chat_id: 43
            })
            .await,
        Err(Error::Conflict)
    );
    manager
        .execute(Operation::ConfirmPairing {
            pairing_id: pair_id,
            user_id: 42,
            chat_id: 42,
        })
        .await
        .unwrap();
    id
}

async fn grant(f: &Fixture, id: i64) {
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
}

#[tokio::test]
async fn manager_setup_requires_private_proof_and_grants_and_retains_one_owner() {
    let f = Fixture::new().await;
    let (directory, manager, worker) = start(&f, &f.bot).await;
    assert_eq!(manager.state_directory(), directory);
    assert_eq!(manager.instance_id().len(), 64);
    assert!(!manager.worker_status().active);
    assert!(f.state.lock().unwrap().calls.is_empty());
    assert!(matches!(
        Setup::open(&directory, None, FixtureSecrets::default()).await,
        Err(Error::AlreadyRunning)
    ));
    let id = configure(&f, &manager).await;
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
    assert_eq!(
        manager.execute(Operation::Delivery(true)).await,
        Err(Error::Forbidden)
    );
    assert!(f.calls("sendMessage").is_empty());
    assert!(
        !Setup::<FixtureSecrets>::read_status(&directory, now())
            .unwrap()
            .delivery
            .unwrap()
            .enabled
    );
    grant(&f, id).await;
    manager.execute(Operation::Delivery(true)).await.unwrap();
    tokio::time::sleep(Duration::from_millis(5)).await;
    f.active("managed", "A new managed notification").await;
    tokio::time::timeout(Duration::from_secs(8), async {
        while f.calls("sendMessage").is_empty() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    manager.execute(Operation::Delivery(false)).await.unwrap();
    assert_eq!(f.calls("sendMessage").len(), 1);
    // Revocation stops the worker visibly; it never reenrolls or hides enabled state.
    f.db.admin_replace_inbox_grants(id, &[]).await.unwrap();
    tokio::time::timeout(Duration::from_secs(8), async {
        while manager.worker_status().last_error != Some(Error::Forbidden)
            || manager.worker_status().active
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(f.db.list_inbox_clients().await.unwrap().len(), 2);
    manager.shutdown().await.unwrap();
    worker.await.unwrap().unwrap();
    let setup = Setup::open(&directory, None, FixtureSecrets::default())
        .await
        .unwrap();
    setup.close().await.unwrap();
}

#[tokio::test]
async fn cancelled_pause_caller_still_drains_inflight_send_and_excludes_another_writer() {
    let f = Fixture::new().await;
    let entered = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let started = entered.clone();
    let unblock = release.clone();
    let state = f.state.clone();
    let (bot, server) = serve(Router::new().route(
        &format!("/bot{BOT_TOKEN}/{{method}}"),
        post(move |Path(method): Path<String>, Json(body): Json<Value>| {
            let state = state.clone();
            let entered = started.clone();
            let release = unblock.clone();
            async move {
                if method == "sendMessage" {
                    entered.notify_one();
                    release.notified().await;
                }
                bot_call(State(state), Path(method), Json(body)).await
            }
        }),
    ))
    .await;
    let (directory, manager, worker) = start(&f, &bot).await;
    let id = configure(&f, &manager).await;
    grant(&f, id).await;
    manager.execute(Operation::Delivery(true)).await.unwrap();
    tokio::time::sleep(Duration::from_millis(5)).await;
    f.active("drain", &"Long message ".repeat(900)).await;
    tokio::time::timeout(Duration::from_secs(8), entered.notified())
        .await
        .unwrap();
    let paused = manager.clone();
    let caller = tokio::spawn(async move { paused.execute(Operation::Delivery(false)).await });
    tokio::task::yield_now().await;
    assert_eq!(
        manager.execute(Operation::Register).await,
        Err(Error::AlreadyRunning)
    );
    caller.abort();
    let _ = caller.await;
    assert_eq!(
        manager.execute(Operation::Register).await,
        Err(Error::AlreadyRunning)
    );
    release.notify_one();
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let status = Setup::<FixtureSecrets>::read_status(&directory, now()).unwrap();
            if status
                .delivery
                .is_some_and(|s| !s.enabled && s.sent == 1 && s.pending == 0)
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    manager.shutdown().await.unwrap();
    worker.await.unwrap().unwrap();
    let delivery = Setup::<FixtureSecrets>::read_status(&directory, now())
        .unwrap()
        .delivery
        .unwrap();
    assert_eq!(delivery.sent, 1);
    assert_eq!(delivery.sending + delivery.unknown + delivery.pending, 0);
    assert_eq!(f.calls("sendMessage").len(), 1);
    server.abort();
}
