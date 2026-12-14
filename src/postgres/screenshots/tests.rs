//! Opt-in ainbox_test storage only; no settings changes, Telegram or OpenCode.
use super::*;
use crate::service::generate_token;
use futures_util::FutureExt;
use sqlx::{ConnectOptions, PgPool, postgres::PgConnectOptions};
use std::sync::Mutex;

struct Fixture {
    pool: PgPool,
    suffix: String,
    ids: Mutex<Vec<String>>,
    png: Vec<u8>,
    target: ScreenshotTarget,
    binding: ScreenshotBinding,
}

impl Fixture {
    fn new(pool: PgPool) -> Self {
        let suffix = generate_token().unwrap()[7..23].to_owned();
        let mut png = vec![0; 45];
        png[..16].copy_from_slice(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR");
        png[16..20].copy_from_slice(&1_u32.to_be_bytes());
        png[20..24].copy_from_slice(&1_u32.to_be_bytes());
        Self {
            pool,
            ids: Mutex::default(),
            png,
            target: ScreenshotTarget {
                revision: format!("binding-fixture-{suffix}"),
                bot: crate::service::admin::now(),
                chat: 42,
                user: 42,
                token_ref: format!("fixture:binding:{suffix}"),
            },
            binding: ScreenshotBinding {
                origin: "http://127.0.0.1:19992/".into(),
                session_id: format!("ses_binding_{suffix}"),
                anchor_message_id: format!("msg_upload_{suffix}"),
            },
            suffix,
        }
    }

    fn id(&self, label: &str) -> String {
        let id = format!("binding_{}_{label}", self.suffix);
        self.ids.lock().unwrap().push(id.clone());
        id
    }

    fn source(&self) -> ScreenshotSource {
        ScreenshotSource {
            origin: self.binding.origin.clone(),
            session: self.binding.session_id.clone(),
        }
    }

    async fn legacy_available(&self, id: &str) -> bool {
        // Execute the actual guarded SQL used by the legacy queue, not a copied
        // expression. No Telegram settings or whole-queue side effects are needed.
        sqlx::query(super::super::delivery::LEGACY_SCREENSHOT_FOR_UPDATE)
            .bind(id)
            .bind(&self.binding.origin)
            .bind(&self.binding.session_id)
            .bind(&self.target.revision)
            .bind(self.target.bot)
            .bind(self.target.chat)
            .bind(self.target.user)
            .bind(&self.target.token_ref)
            .fetch_optional(&self.pool)
            .await
            .unwrap()
            .is_some()
    }

    async fn cleanup(&self) {
        let ids = self.ids.lock().unwrap().clone();
        // Exact cryptographically unique fixture IDs only, including after panic.
        sqlx::query("DELETE FROM ainbox.telegram_screenshots WHERE request_id=ANY($1)")
            .bind(&ids)
            .execute(&self.pool)
            .await
            .unwrap();
    }
}

async fn approved_database() -> (String, PgPool) {
    let url = std::env::var("AINBOX_TEST_DATABASE_URL")
        .expect("Explicit ainbox_test consent and protected test profile are required");
    let options = url
        .parse::<PgConnectOptions>()
        .unwrap_or_else(|_| panic!("Invalid protected test database connection"));
    assert!(
        options.get_database() == Some("ainbox_test")
            && options.get_host() == "127.0.0.1"
            && options.get_port() == 5433,
        "Only the explicitly approved local ainbox_test is supported"
    );
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(5)
        .connect_with(options.disable_statement_logging())
        .await
        .map_err(|_| ServiceError::Unavailable)
        .unwrap();
    assert!(
        sqlx::query_scalar::<_, bool>("SELECT current_database()='ainbox_test'")
            .fetch_one(&pool)
            .await
            .unwrap()
    );
    (url, pool)
}

fn assert_bound(saved: &ScreenshotView, binding: &ScreenshotBinding) {
    assert_eq!(saved.binding.as_ref(), Some(binding));
    assert!(saved.attachment.is_none());
}

#[tokio::test]
#[ignore = "requires explicit consent for existing local ainbox_test; does not change settings"]
async fn bindings_are_atomic_immutable_replay_safe_and_survive_reconnection() {
    let (url, pool) = approved_database().await;
    let fixture = Fixture::new(pool.clone());
    // Take delivery ownership before migration/fixture writes, without creating
    // schema first. All queries before this point only read the selected database.
    let raw = PostgresInbox { pool: pool.clone() };
    let owner = raw.lock().await.unwrap().expect("Test database is in use");
    let result = std::panic::AssertUnwindSafe(async {
        let legacy = fixture.id("legacy");
        let existed: bool = sqlx::query_scalar("SELECT to_regclass('ainbox.telegram_screenshots') IS NOT NULL")
            .fetch_one(&pool).await.unwrap();
        if existed {
            // Old-column INSERT works before the new migration and on repeated
            // runs. No source/anchor is inferred for an existing legacy row.
            sqlx::query("INSERT INTO ainbox.telegram_screenshots(request_id,revision,bot_id,chat_id,user_id,token_ref,png,state,opencode_origin,session_id) VALUES($1,$2,$3,$4,$5,$6,$7,'staged',$8,$9)")
                .bind(&legacy).bind(&fixture.target.revision).bind(fixture.target.bot)
                .bind(fixture.target.chat).bind(fixture.target.user).bind(&fixture.target.token_ref)
                .bind(&fixture.png).bind(&fixture.binding.origin).bind(&fixture.binding.session_id)
                .execute(&pool).await.unwrap();
        }
        let repo = PostgresInbox::connect(&url).await.unwrap();
        if !existed {
            repo.admit_screenshot_from(&legacy, &fixture.target, &fixture.png, Some(&fixture.source())).await.unwrap();
        }
        let legacy_saved = repo.screenshot(&legacy).await.unwrap();
        assert_eq!(legacy_saved.state, ScreenshotState::Staged);
        assert!(legacy_saved.binding.is_none());
        assert_eq!(legacy_saved.attachment.as_deref(), Some(crate::screenshots::attachment_reference(&legacy).as_str()));
        assert!(fixture.legacy_available(&legacy).await);

        let chosen = fixture.id("chosen");
        let first = repo.admit_anchored_screenshot(&chosen, &fixture.target, &fixture.png, &fixture.binding).await.unwrap();
        assert_eq!(first.state, ScreenshotState::Staged);
        assert_eq!(first.message_id, None);
        assert_bound(&first, &fixture.binding);
        assert!(!fixture.legacy_available(&chosen).await);
        let repeated = repo.admit_anchored_screenshot(&chosen, &fixture.target, &fixture.png, &fixture.binding).await.unwrap();
        assert_eq!(first.created_at_millis, repeated.created_at_millis);
        assert_bound(&repeated, &fixture.binding);

        for binding in [
            ScreenshotBinding { origin: "http://127.0.0.1:19993/".into(), ..fixture.binding.clone() },
            ScreenshotBinding { session_id: "ses_other".into(), ..fixture.binding.clone() },
            ScreenshotBinding { anchor_message_id: "msg_other".into(), ..fixture.binding.clone() },
        ] {
            assert!(matches!(repo.admit_anchored_screenshot(&chosen, &fixture.target, &fixture.png, &binding).await, Err(ServiceError::Conflict)));
        }
        let mut other_png = fixture.png.clone();
        other_png[44] = 1;
        assert!(matches!(repo.admit_anchored_screenshot(&chosen, &fixture.target, &other_png, &fixture.binding).await, Err(ServiceError::Conflict)));
        for target in [
            ScreenshotTarget { revision: "other".into(), ..fixture.target.clone() },
            ScreenshotTarget { bot: fixture.target.bot + 1, ..fixture.target.clone() },
            ScreenshotTarget { chat: 43, ..fixture.target.clone() },
            ScreenshotTarget { user: 43, ..fixture.target.clone() },
            ScreenshotTarget { token_ref: "fixture:other".into(), ..fixture.target.clone() },
        ] {
            assert!(matches!(repo.admit_anchored_screenshot(&chosen, &target, &fixture.png, &fixture.binding).await, Err(ServiceError::Conflict)));
        }
        // Same ID cannot change delivery mode in either direction.
        assert!(matches!(repo.admit_screenshot_from(&chosen, &fixture.target, &fixture.png, Some(&fixture.source())).await, Err(ServiceError::Conflict)));
        assert!(matches!(repo.admit_screenshot(&chosen, &fixture.target, &fixture.png).await, Err(ServiceError::Conflict)));
        assert!(matches!(repo.admit_anchored_screenshot(&legacy, &fixture.target, &fixture.png, &fixture.binding).await, Err(ServiceError::Conflict)));
        let standalone = fixture.id("standalone");
        let standalone_saved = repo.admit_screenshot(&standalone, &fixture.target, &fixture.png).await.unwrap();
        assert_eq!(standalone_saved.state, ScreenshotState::Pending);
        assert!(standalone_saved.attachment.is_none() && standalone_saved.binding.is_none());
        assert!(matches!(repo.admit_anchored_screenshot(&standalone, &fixture.target, &fixture.png, &fixture.binding).await, Err(ServiceError::Conflict)));

        // A dropped repository result models lost admission acknowledgement.
        // Reconnecting/replaying must read the persisted identity, not a new run.
        let lost = fixture.id("lost_ack");
        repo.admit_anchored_screenshot(&lost, &fixture.target, &fixture.png, &fixture.binding).await.unwrap();
        let saved_lost = repo.screenshot(&lost).await.unwrap();
        drop(repo);
        let repo = PostgresInbox::connect(&url).await.unwrap();
        let replayed = repo.admit_anchored_screenshot(&lost, &fixture.target, &fixture.png, &fixture.binding).await.unwrap();
        assert_eq!(saved_lost.created_at_millis, replayed.created_at_millis);
        assert_eq!(saved_lost.state, replayed.state);
        assert_bound(&replayed, &fixture.binding);

        let same = fixture.id("same_race");
        let (a, b) = tokio::join!(
            repo.admit_anchored_screenshot(&same, &fixture.target, &fixture.png, &fixture.binding),
            repo.admit_anchored_screenshot(&same, &fixture.target, &fixture.png, &fixture.binding),
        );
        let (a, b) = (a.unwrap(), b.unwrap());
        assert_eq!(a.created_at_millis, b.created_at_millis);
        assert_bound(&a, &fixture.binding);
        assert_bound(&b, &fixture.binding);

        let different = fixture.id("different_race");
        let other_binding = ScreenshotBinding { anchor_message_id: "msg_competing".into(), ..fixture.binding.clone() };
        let (a, b) = tokio::join!(
            repo.admit_anchored_screenshot(&different, &fixture.target, &fixture.png, &fixture.binding),
            repo.admit_anchored_screenshot(&different, &fixture.target, &fixture.png, &other_binding),
        );
        let winner = match (a, b) {
            (Ok(saved), Err(ServiceError::Conflict)) => { assert_bound(&saved, &fixture.binding); fixture.binding.clone() },
            (Err(ServiceError::Conflict), Ok(saved)) => { assert_bound(&saved, &other_binding); other_binding },
            _ => panic!("Exactly one competing binding must be admitted"),
        };
        assert_bound(&repo.screenshot(&different).await.unwrap(), &winner);

        for state in [ScreenshotState::Staged, ScreenshotState::Pending, ScreenshotState::Sending, ScreenshotState::Sent, ScreenshotState::Failed, ScreenshotState::Unknown, ScreenshotState::Cancelled] {
            let id = fixture.id(state.as_str());
            let saved = repo.admit_anchored_screenshot(&id, &fixture.target, &fixture.png, &fixture.binding).await.unwrap();
            let message = (state == ScreenshotState::Sent).then_some(101_i64);
            let changed = sqlx::query("UPDATE ainbox.telegram_screenshots SET state=$2,message_id=$3 WHERE request_id=$1")
                .bind(&id).bind(state.as_str()).bind(message).execute(&pool).await.unwrap();
            assert_eq!(changed.rows_affected(), 1);
            let replayed = repo.admit_anchored_screenshot(&id, &fixture.target, &fixture.png, &fixture.binding).await.unwrap();
            assert_eq!(replayed.state, state);
            assert_eq!(replayed.message_id, message);
            assert_eq!(replayed.created_at_millis, saved.created_at_millis);
            assert_bound(&replayed, &fixture.binding);
        }

        // New database constraints reject orphan/invalid anchored attribution.
        for (index, (origin, session, anchor)) in [
            (None, Some(fixture.binding.session_id.as_str()), "msg_orphan".to_owned()),
            (Some(fixture.binding.origin.as_str()), None, "msg_orphan".to_owned()),
            (Some(""), Some(fixture.binding.session_id.as_str()), "msg_empty_origin".to_owned()),
            (Some(fixture.binding.origin.as_str()), Some("not_a_session"), "msg_bad_session".to_owned()),
            (Some(fixture.binding.origin.as_str()), Some(fixture.binding.session_id.as_str()), "msg_".to_owned()),
            (Some(fixture.binding.origin.as_str()), Some(fixture.binding.session_id.as_str()), format!("msg_{}", "a".repeat(125))),
        ].into_iter().enumerate() {
            let bad_id = fixture.id(&format!("bad_sql_{index}"));
            let error = sqlx::query("INSERT INTO ainbox.telegram_screenshots(request_id,revision,bot_id,chat_id,user_id,token_ref,png,state,opencode_origin,session_id,anchor_message_id) SELECT $2,revision,bot_id,chat_id,user_id,token_ref,png,'staged',$3,$4,$5 FROM ainbox.telegram_screenshots WHERE request_id=$1")
                .bind(&chosen).bind(&bad_id).bind(origin).bind(session).bind(anchor)
                .execute(&pool).await.unwrap_err();
            assert!(error.as_database_error().and_then(|error| error.code()).as_deref() == Some("23514"), "Expected a check constraint refusal");
            assert!(matches!(repo.screenshot(&bad_id).await, Err(ServiceError::NotFound)));
        }
        let ids = fixture.ids.lock().unwrap().clone();
        let jobs: i64 = sqlx::query_scalar("SELECT count(*) FROM ainbox.telegram_delivery WHERE screenshot_request_id=ANY($1)")
            .bind(&ids).fetch_one(&pool).await.unwrap();
        assert_eq!(jobs, 0, "Staging must not create sending work");
        assert!(!repo.pending_screenshots().await.unwrap().iter().any(|(id, _)| id == &chosen || id == &lost));
        let bytes: Vec<u8> = sqlx::query_scalar("SELECT png FROM ainbox.telegram_screenshots WHERE request_id=$1")
            .bind(&chosen).fetch_one(&pool).await.unwrap();
        assert_eq!(bytes, fixture.png);
        assert_bound(&repo.screenshot(&chosen).await.unwrap(), &fixture.binding);
        assert_eq!(repo.screenshot(&chosen).await.unwrap().created_at_millis, first.created_at_millis);
    }).catch_unwind().await;
    fixture.cleanup().await;
    drop(owner);
    pool.close().await;
    if let Err(panic) = result {
        std::panic::resume_unwind(panic);
    }
}

#[tokio::test]
async fn invalid_binding_and_png_are_rejected_before_database_access() {
    let repo = PostgresInbox::disconnected_fixture();
    // A disconnected pool makes an accidental network read fail this assertion.
    let binding = ScreenshotBinding {
        origin: "http://127.0.0.1:19992/".into(),
        session_id: "ses_selected".into(),
        anchor_message_id: "msg_".into(),
    };
    let target = ScreenshotTarget {
        revision: "fixture".into(),
        bot: 1,
        chat: 1,
        user: 1,
        token_ref: "fixture".into(),
    };
    assert!(matches!(
        repo.admit_anchored_screenshot("chosen", &target, &[0; 45], &binding)
            .await,
        Err(ServiceError::Invalid(_))
    ));
    let binding = ScreenshotBinding {
        anchor_message_id: "msg_upload".into(),
        ..binding
    };
    assert!(matches!(
        repo.admit_anchored_screenshot("chosen", &target, &[0; 45], &binding)
            .await,
        Err(ServiceError::Invalid(_))
    ));
    let mut png = vec![0; 45];
    png[..16].copy_from_slice(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR");
    png[16..20].copy_from_slice(&1_u32.to_be_bytes());
    png[20..24].copy_from_slice(&1_u32.to_be_bytes());
    assert!(matches!(
        repo.admit_anchored_screenshot("../bad", &target, &png, &binding)
            .await,
        Err(ServiceError::Invalid(_))
    ));
}
