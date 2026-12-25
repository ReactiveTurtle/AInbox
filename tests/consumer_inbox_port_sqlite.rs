//! The narrow SQLite adapter must recheck authority after its initial key lookup.
use ainbox::{
    consumers::InboxGrant,
    inbox::NotificationDraft,
    integrations::IntegrationDraft,
    service::{InboxService, generate_token},
    sqlite::SqliteInbox,
};
use ainbox_application::consumers::inbox::{self, ConsumerInboxError as Error, ConsumerInboxStore};
use ainbox_domain::consumers::{
    credential::ConsumerCredential,
    inbox::{InboxEntryId, InboxWindow},
};

async fn database() -> SqliteInbox {
    let directory = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("artifacts/consumer-inbox-port")
        .join(generate_token().unwrap());
    std::fs::create_dir_all(&directory).unwrap();
    SqliteInbox::open(&directory.join("inbox.sqlite3"))
        .await
        .unwrap()
}

#[tokio::test]
async fn authenticated_identity_does_not_cache_read_or_mark_read_grants_or_revocation() {
    let db = database().await;
    let service = InboxService::new(db.clone());
    let source = service
        .register_integration(IntegrationDraft {
            name: "Source".into(),
            api_base_url: "http://127.0.0.1:1/provider/".into(),
        })
        .await
        .unwrap();
    let publisher = service.authenticate(&source.token).await.unwrap();
    let published = service
        .publish(
            &publisher,
            NotificationDraft {
                external_id: "fixture".into(),
                title: " Title ".into(),
                message: " Exact\n🦀 ".into(),
                session_id: None,
            },
        )
        .await
        .unwrap();
    let grant = |can_mark_read| InboxGrant {
        inbox: publisher.inbox.clone(),
        can_mark_read,
        ..InboxGrant::default()
    };
    let client = db
        .admin_create_inbox_client("Reader", &[grant(true)])
        .await
        .unwrap();
    let actor = db
        .authenticate(ConsumerCredential::parse(&client.token).unwrap())
        .await
        .unwrap();
    let id = InboxEntryId::parse(published.entry.id).unwrap();
    let window = InboxWindow::parse(0, 50).unwrap();
    let page = db.list(actor, window, false).await.unwrap();
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].read_at_millis, None);
    db.admin_replace_inbox_grants(client.id, &[grant(false)])
        .await
        .unwrap();
    assert!(matches!(
        db.mark_read(actor, id).await,
        Err(Error::Forbidden)
    ));
    assert!(!db.list(actor, window, false).await.unwrap().items[0].can_mark_read);
    db.admin_replace_inbox_grants(client.id, &[]).await.unwrap();
    assert!(matches!(
        db.list(actor, window, false).await,
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        db.mark_read(actor, id).await,
        Err(Error::NotFound)
    ));
    // Authenticated validation order remains distinct from transaction grant checks.
    assert!(matches!(
        inbox::list(&db, &client.token, -1, 50, false).await,
        Err(Error::InvalidPagination)
    ));
    db.admin_revoke_inbox_client(client.id).await.unwrap();
    assert!(matches!(
        db.list(actor, window, false).await,
        Err(Error::Unauthorized)
    ));
    assert!(matches!(
        db.mark_read(actor, id).await,
        Err(Error::Unauthorized)
    ));
    assert!(matches!(
        inbox::list(&db, &client.token, -1, 50, false).await,
        Err(Error::Unauthorized)
    ));
    assert!(matches!(
        inbox::mark_read(&db, &client.token, 0).await,
        Err(Error::Unauthorized)
    ));
    db.close().await;
}

#[tokio::test]
async fn unavailable_active_key_lookup_wins_over_invalid_numeric_arguments() {
    let db = database().await;
    let client = db.admin_create_inbox_client("Reader", &[]).await.unwrap();
    db.close().await;
    assert!(matches!(
        inbox::list(&db, &client.token, -1, 0, false).await,
        Err(Error::Unavailable)
    ));
    assert!(matches!(
        inbox::mark_read(&db, &client.token, 0).await,
        Err(Error::Unavailable)
    ));
}
