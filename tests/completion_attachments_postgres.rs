//! Opt-in storage check. No Telegram/OpenCode/model calls or OS secrets.
#![cfg(feature = "legacy-postgres")]
use ainbox::{
    postgres::PostgresInbox,
    screenshots::{ScreenshotSource, ScreenshotState, ScreenshotTarget, attachment_reference},
    service::{InboxService, ServiceError, generate_token},
    session_completion::{Completion, SessionObservation},
    telegram::{BotIdentity, Connection, Recipient, TelegramState},
};
use futures_util::FutureExt;
use std::sync::{Arc, Mutex};

#[derive(Clone, Default)]
struct MemorySecrets(Arc<Mutex<std::collections::HashMap<String, String>>>);
impl ainbox::secrets::SecretStore for MemorySecrets {
    fn get(&self, key: &str) -> Result<Option<String>, ServiceError> {
        Ok(self.0.lock().unwrap().get(key).cloned())
    }
    fn set(&self, key: &str, value: &str) -> Result<(), ServiceError> {
        self.0.lock().unwrap().insert(key.into(), value.into());
        Ok(())
    }
    fn delete(&self, key: &str) -> Result<(), ServiceError> {
        self.0.lock().unwrap().remove(key);
        Ok(())
    }
}

fn observation(session: &str, revision: i64, text: Option<String>) -> SessionObservation {
    SessionObservation {
        session_id: session.into(),
        revision,
        created_by_todograph: false,
        completion: text.map(|text| Completion {
            idle_message_id: format!("msg_idle_{revision}"),
            message_id: format!("msg_final_{revision}"),
            text,
        }),
    }
}

#[tokio::test]
#[ignore = "requires explicit consent and an unpaired dedicated AINBOX_TEST_DATABASE_URL"]
async fn attachments_are_durable_scoped_once_and_unknown_blocks_continuation() {
    let url = std::env::var("AINBOX_TEST_DATABASE_URL")
        .expect("Select an unpaired dedicated test database");
    let repo = PostgresInbox::connect(&url).await.unwrap();
    let _owner = repo
        .lock()
        .await
        .unwrap()
        .expect("Test delivery ownership must be exclusive");
    let (generation, original) = repo.telegram_settings().await.unwrap();
    assert!(
        original.connection.is_none(),
        "Do not replace an existing Telegram connection, even in the test database"
    );
    let suffix = generate_token().unwrap()[7..23].to_owned();
    let inbox = format!("attachments_{suffix}");
    let (consumer_id, key) = repo
        .create_consumer("fixture", &inbox, true, true)
        .await
        .unwrap();
    let consumer = InboxService::new(repo.clone())
        .authenticate(&key)
        .await
        .unwrap();
    let target = ScreenshotTarget {
        revision: inbox.clone(),
        bot: ainbox::service::admin::now(),
        chat: 42,
        user: 42,
        token_ref: format!("fixture:{suffix}"),
    };
    let a = format!("ses_a_{suffix}");
    let b = format!("ses_b_{suffix}");
    let origin = "http://127.0.0.1:19992/";
    let settings = TelegramState {
        enabled: true,
        watch: Some(ainbox::telegram::Watch {
            all: false,
            origin: origin.into(),
            sessions: vec![a.clone(), b.clone()],
        }),
        connection: Some(Connection {
            revision: target.revision.clone(),
            bot: BotIdentity {
                id: target.bot,
                username: "fixture_bot".into(),
                name: "fixture".into(),
            },
            token_ref: target.token_ref.clone(),
            recipient: Some(Recipient {
                user_id: 42,
                chat_id: 42,
                name: "fixture".into(),
            }),
        }),
        ..Default::default()
    };
    repo.save_telegram_settings(generation, &settings)
        .await
        .unwrap();
    let result = std::panic::AssertUnwindSafe(async {
        let source_a = ScreenshotSource { origin:origin.into(),session:a.clone() };
        let source_b = ScreenshotSource { origin:origin.into(),session:b.clone() };
        let mut png = vec![0;45];
        png[..16].copy_from_slice(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR");
        png[16..20].copy_from_slice(&1u32.to_be_bytes());
        png[20..24].copy_from_slice(&1u32.to_be_bytes());
        let id1 = format!("one_{suffix}");
        let id2 = format!("two_{suffix}");
        let foreign = format!("foreign_{suffix}");
        let unbound = format!("unbound_{suffix}");
        let other_origin = format!("other_origin_{suffix}");
        // Exercise successful LocalAdmin HTTP admission too, not only repository methods.
        use ainbox::secrets::SecretStore;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let admin_origin = format!("http://{}",listener.local_addr().unwrap());
        let secrets = MemorySecrets::default();
        let admin = Arc::new(ainbox::service::admin::LocalAdmin::new(secrets.clone(),admin_origin.clone()).unwrap());
        let telegram = Arc::new(ainbox::service::telegram::TelegramSettings::new(repo.clone(),secrets.clone(),ainbox::telegram_api::TelegramApi::loopback_fixture("http://127.0.0.1:1".into()).unwrap(),admin.clone()).native(origin.into(),"".into()));
        let server = tokio::spawn(axum::serve(listener,admin.routes().merge(telegram.routes())).into_future());
        let client = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).build().unwrap();
        let grant = generate_token().unwrap();
        secrets.set(&format!("admin-grant:{admin_origin}"),&serde_json::json!({"hash":ainbox::service::token_hash(&grant),"expires":ainbox::service::admin::now()+60000}).to_string()).unwrap();
        let unlock = client.post(format!("{admin_origin}/admin/unlock")).header("origin","null").form(&[("grant",grant)]).send().await.unwrap();
        assert_eq!(unlock.status(),303);
        let cookie = unlock.headers()["set-cookie"].to_str().unwrap().split(';').next().unwrap().to_owned();
        let upload = client.post(format!("{admin_origin}/admin/telegram/screenshots"))
            .query(&[("requestId",id1.as_str()),("revision",target.revision.as_str()),("sessionId",a.as_str())])
            .header("cookie",&cookie).header("origin",&admin_origin).header("x-ainbox-admin","1")
            .header("content-type","image/png").body(png.clone()).send().await.unwrap();
        assert_eq!(upload.status(),202);
        let response:serde_json::Value = upload.json().await.unwrap();
        assert_eq!(response["state"],"staged");
        assert_eq!(response["attachment"],attachment_reference(&id1));
        server.abort();
        let saved = repo.admit_screenshot_from(&id1,&target,&png,Some(&source_a)).await.unwrap();
        assert_eq!(saved.state,ScreenshotState::Staged);
        assert_eq!(saved.attachment.as_deref(),Some(attachment_reference(&id1).as_str()));
        let repeated = repo.admit_screenshot_from(&id1,&target,&png,Some(&source_a)).await.unwrap();
        assert_eq!(saved.created_at_millis,repeated.created_at_millis);
        assert!(matches!(repo.admit_screenshot_from(&id1,&target,&png,Some(&source_b)).await,Err(ServiceError::Conflict)));
        repo.admit_screenshot_from(&id2,&target,&png,Some(&source_a)).await.unwrap();
        repo.admit_screenshot_from(&foreign,&target,&png,Some(&source_b)).await.unwrap();
        repo.admit_screenshot_from(&unbound,&target,&png,Some(&source_a)).await.unwrap();
        let wrong_origin = ScreenshotSource { origin:"http://127.0.0.1:19993/".into(),..source_b.clone() };
        repo.admit_screenshot_from(&other_origin,&target,&png,Some(&wrong_origin)).await.unwrap();
        assert!(!repo.pending_screenshots().await.unwrap().iter().any(|(id,_)|id == &id1 || id == &id2 || id == &foreign));
        for session in [&a,&b] { repo.reconcile_completion(&consumer,origin,&observation(session,1,None)).await.unwrap(); }
        let text = "Полный текст 😀 без потерь\n".repeat(400);
        let final_a = format!("{text}\n{}\n{}",attachment_reference(&id1),attachment_reference(&id2));
        repo.reconcile_completion(&consumer,origin,&observation(&a,2,Some(final_a))).await.unwrap();
        for _ in 0..2 { repo.queue(target.bot,&target.token_ref,target.chat,0,std::slice::from_ref(&a),origin).await.unwrap(); }
        let next = repo.next(true,&target.token_ref,std::slice::from_ref(&a)).await.unwrap().unwrap();
        assert!(next.screenshot);
        let docs = repo.claim_completion_documents(next.id,&target).await.unwrap();
        assert_eq!(docs.len(),2);
        assert!(docs.iter().all(|d|d.png == png && d.caption.encode_utf16().count() <= 1024));
        let ids:Vec<_> = docs.iter().map(|d|d.delivery).collect();
        repo.finish_completion_documents(&ids,Some(&[101,102])).await.unwrap();
        for message in [101,102] {
            let address = repo.target(target.bot,42,message).await.unwrap().unwrap();
            assert_eq!(address.0,origin);
            assert_eq!(address.1,a);
        }
        assert_eq!(repo.screenshot(&id1).await.unwrap().state,ScreenshotState::Sent);
        assert_eq!(repo.screenshot(&id2).await.unwrap().message_id,Some(102));
        let mut rendered = docs[0].caption.clone();
        let mut message = 103;
        while let Some(part) = repo.next(true,&target.token_ref,std::slice::from_ref(&a)).await.unwrap() {
            assert!(!part.screenshot);
            rendered.push_str(part.body.strip_prefix("✅ Выполнение завершено\n").unwrap());
            repo.finish(part.id,"sent",Some(message)).await.unwrap();
            assert_eq!(repo.target(target.bot,42,message).await.unwrap().unwrap().1,a);
            message += 1;
        }
        assert_eq!(rendered,ainbox::format::completion("OpenCode",&a,&a,"неизвестен",&(text + "\n")));

        // Even an explicit reference from another session cannot consume a PNG.
        let mixed = [&unbound,&foreign,&other_origin].map(|id| attachment_reference(id)).join("\n");
        repo.reconcile_completion(&consumer,origin,&observation(&b,2,Some(mixed))).await.unwrap();
        repo.queue(target.bot,&target.token_ref,42,0,std::slice::from_ref(&b),origin).await.unwrap();
        let refused = repo.next(true,&target.token_ref,std::slice::from_ref(&b)).await.unwrap().unwrap();
        assert!(!refused.screenshot && refused.body.contains("Не удалось прикрепить скриншоты"));
        assert_eq!(repo.screenshot(&id1).await.unwrap().message_id,Some(101));
        for id in [&unbound,&foreign,&other_origin] { assert_eq!(repo.screenshot(id).await.unwrap().state,ScreenshotState::Staged); }
        repo.finish(refused.id,"removed",None).await.unwrap();
        repo.reconcile_completion(&consumer,origin,&observation(&b,4,Some(format!("{}\n{}","Ещё текст 😀".repeat(500),attachment_reference(&foreign))))).await.unwrap();
        repo.queue(target.bot,&target.token_ref,42,0,std::slice::from_ref(&b),origin).await.unwrap();
        let job = repo.next(true,&target.token_ref,std::slice::from_ref(&b)).await.unwrap().unwrap();
        assert_eq!(repo.claim_completion_documents(job.id,&target).await.unwrap().len(),1);
        repo.recover().await.unwrap(); // Interrupted request: never presume it was not sent.
        assert_eq!(repo.screenshot(&foreign).await.unwrap().state,ScreenshotState::Unknown);
        assert!(repo.next(true,&target.token_ref,std::slice::from_ref(&b)).await.unwrap().is_none());
        let reopened = PostgresInbox::connect(&url).await.unwrap();
        assert_eq!(reopened.screenshot(&foreign).await.unwrap().state,ScreenshotState::Unknown);
        assert_eq!(reopened.screenshot(&id1).await.unwrap().message_id,Some(101));

        let cancelled = format!("cancelled_{suffix}");
        repo.admit_screenshot_from(&cancelled,&target,&png,Some(&source_b)).await.unwrap();
        repo.reconcile_completion(&consumer,origin,&observation(&b,6,Some(attachment_reference(&cancelled)))).await.unwrap();
        repo.queue(target.bot,&target.token_ref,42,0,std::slice::from_ref(&b),origin).await.unwrap();
        let job = loop {
            let next = repo.next(true,&target.token_ref,std::slice::from_ref(&b)).await.unwrap().unwrap();
            if !next.stale { break next; }
            repo.finish(next.id,"removed",None).await.unwrap();
        };
        let changed = ScreenshotTarget { revision:"changed".into(),..target.clone() };
        assert!(repo.claim_completion_documents(job.id,&changed).await.unwrap().is_empty());
        assert_eq!(repo.screenshot(&cancelled).await.unwrap().state,ScreenshotState::Cancelled);
    }).catch_unwind().await;
    // Restore only our fixture, also after a failed assertion; never overwrite someone else's change.
    let (generation, current) = repo.telegram_settings().await.unwrap();
    assert_eq!(
        current.connection.as_ref().map(|c| c.revision.as_str()),
        Some(target.revision.as_str())
    );
    repo.save_telegram_settings(generation, &original)
        .await
        .unwrap();
    repo.revoke_consumer(consumer_id).await.unwrap();
    if let Err(panic) = result {
        std::panic::resume_unwind(panic);
    }
}
