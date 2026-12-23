//! Controlled continuous lifecycle. Parent fixture owns all endpoints, processes and state.
use super::*;
use ainbox_telegram::runner::run_until;
use std::{
    io::{BufRead, BufReader, Read, Write},
    time::{Duration, Instant},
};

#[tokio::test]
async fn pacing_and_part_rotation_survive_reopen() {
    let f = Fixture::new().await;
    let mut adapter = f.adapter().await.unwrap();
    adapter.set_enabled(true, 1).await.unwrap();
    f.active("a", &"A".repeat(8000)).await;
    f.active("b", "Independent B").await;
    assert_eq!(adapter.tick().await.unwrap().sent_parts, 1);
    let deadline = adapter.status().await.unwrap().send_not_before_millis;
    assert!(deadline > now());
    assert_eq!(adapter.tick().await.unwrap().sent_parts, 0);
    adapter.close().await.unwrap();
    let mut adapter = f.adapter().await.unwrap();
    assert_eq!(
        adapter.status().await.unwrap().send_not_before_millis,
        deadline
    );
    let wait = (deadline - now()).max(0) as u64;
    tokio::time::sleep(Duration::from_millis(wait + 20)).await;
    assert_eq!(adapter.tick().await.unwrap().sent_parts, 1);
    let calls = f.calls("sendMessage");
    assert!(calls[0]["text"].as_str().unwrap().contains("ses_a"));
    assert!(calls[1]["text"].as_str().unwrap().contains("ses_b"));
    let gap = {
        let state = f.state.lock().unwrap();
        state.send_times[1].duration_since(state.send_times[0])
    };
    assert!(gap >= Duration::from_millis(1100));
    adapter.close().await.unwrap();
}

#[tokio::test]
async fn confirmed_429_persists_deadline_and_retries_the_exact_part_only_after_expiry() {
    let f = Fixture::new().await;
    let mut adapter = f.adapter().await.unwrap();
    adapter.set_enabled(true, 1).await.unwrap();
    f.active("a", &"A".repeat(8000)).await;
    {
        let mut s = f.state.lock().unwrap();
        s.rate_method = Some("sendMessage");
        s.rate_seconds = Some(60);
        s.rate_remaining = 1;
    }
    let report = adapter.tick().await.unwrap();
    assert_eq!(report.rate_limited_parts, 1);
    let status = adapter.status().await.unwrap();
    assert_eq!(status.unknown + status.rejected + status.sending, 0);
    assert!(status.pending > 1);
    assert!(status.bot_not_before_millis >= now() + 59000);
    let method_count = f.state.lock().unwrap().calls.len();
    adapter.close().await.unwrap();
    let mut adapter = f.adapter().await.unwrap();
    adapter.tick().await.unwrap();
    assert_eq!(f.state.lock().unwrap().calls.len(), method_count);
    assert_eq!(
        adapter.status().await.unwrap().bot_not_before_millis,
        status.bot_not_before_millis
    );
    adapter.close().await.unwrap();
    expire_fixture_deadlines(&f);
    let mut adapter = f.adapter().await.unwrap();
    assert_eq!(adapter.tick().await.unwrap().sent_parts, 1);
    let calls = f.calls("sendMessage");
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0], calls[1]);
    assert_eq!(adapter.status().await.unwrap().sent, 1);
    adapter.close().await.unwrap();
}

#[tokio::test]
async fn flood_wait_still_reconciles_inactive_and_does_not_spam_bot_methods() {
    let f = Fixture::new().await;
    let mut adapter = f.adapter().await.unwrap();
    adapter.set_enabled(true, 1).await.unwrap();
    f.active("a", "Never send after obsolete").await;
    {
        let mut s = f.state.lock().unwrap();
        s.rate_method = Some("getMe");
        s.rate_seconds = Some(60);
        s.rate_remaining = 1;
    }
    adapter.tick().await.unwrap();
    assert_eq!(adapter.status().await.unwrap().pending, 1);
    let count = f.state.lock().unwrap().calls.len();
    f.obsolete("a").await;
    adapter.tick().await.unwrap();
    assert_eq!(adapter.status().await.unwrap().pending, 0);
    assert_eq!(f.state.lock().unwrap().calls.len(), count);
    adapter.close().await.unwrap();
    expire_fixture_deadlines(&f);
    let mut adapter = f.adapter().await.unwrap();
    adapter.tick().await.unwrap();
    assert!(f.calls("sendMessage").is_empty());
    adapter.close().await.unwrap();
}

#[tokio::test]
async fn short_429_retries_after_real_deadline_without_rewriting_journal() {
    let f = Fixture::new().await;
    let mut adapter = f.adapter().await.unwrap();
    adapter.set_enabled(true, 1).await.unwrap();
    f.active("a", "One confirmed retry").await;
    {
        let mut state = f.state.lock().unwrap();
        state.rate_method = Some("sendMessage");
        state.rate_seconds = Some(1);
        state.rate_remaining = 1;
    }
    assert_eq!(adapter.tick().await.unwrap().rate_limited_parts, 1);
    let status = adapter.status().await.unwrap();
    let deadline = status
        .bot_not_before_millis
        .max(status.send_not_before_millis);
    assert_eq!(adapter.tick().await.unwrap().sent_parts, 0);
    assert_eq!(f.calls("sendMessage").len(), 1);
    adapter.close().await.unwrap();
    tokio::time::sleep(Duration::from_millis((deadline - now()).max(0) as u64 + 20)).await;
    let mut adapter = f.adapter().await.unwrap();
    assert_eq!(adapter.tick().await.unwrap().sent_parts, 1);
    let calls = f.calls("sendMessage");
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0], calls[1]);
    let gap = {
        let state = f.state.lock().unwrap();
        state.send_times[1].duration_since(state.send_times[0])
    };
    assert!(gap >= Duration::from_millis(1100));
    adapter.close().await.unwrap();
}

#[tokio::test]
async fn cleanup_429_keeps_mapping_until_idempotent_cleanup_can_resume() {
    let f = Fixture::new().await;
    let mut adapter = f.adapter().await.unwrap();
    adapter.set_enabled(true, 1).await.unwrap();
    f.active("a", "Sent").await;
    adapter.tick().await.unwrap();
    f.obsolete("a").await;
    {
        let mut s = f.state.lock().unwrap();
        s.rate_method = Some("deleteMessage");
        s.rate_seconds = Some(60);
        s.rate_remaining = 1;
    }
    adapter.tick().await.unwrap();
    assert_eq!(adapter.status().await.unwrap().cleanup, 1);
    let count = f.state.lock().unwrap().calls.len();
    adapter.tick().await.unwrap();
    assert_eq!(f.state.lock().unwrap().calls.len(), count);
    adapter.close().await.unwrap();
    expire_fixture_deadlines(&f);
    let mut adapter = f.adapter().await.unwrap();
    assert_eq!(adapter.tick().await.unwrap().cleaned_parts, 1);
    let deletes = f.calls("deleteMessage");
    assert_eq!(deletes.len(), 2);
    assert_eq!(deletes[0], deletes[1]);
    assert_eq!(f.calls("sendMessage").len(), 1);
    adapter.close().await.unwrap();
}

#[tokio::test]
async fn malformed_429_never_authorizes_an_automatic_send_retry() {
    for (seconds, bad_json) in [
        (None, false),
        (Some(0), false),
        (Some(-1), false),
        (Some(i64::MAX), false),
        (Some(1), true),
    ] {
        let f = Fixture::new().await;
        let mut adapter = f.adapter().await.unwrap();
        adapter.set_enabled(true, 1).await.unwrap();
        f.active("a", "One attempt").await;
        {
            let mut s = f.state.lock().unwrap();
            s.rate_method = Some("sendMessage");
            s.rate_seconds = seconds;
            s.rate_remaining = 1;
            s.rate_bad_json = bad_json;
        }
        adapter.tick().await.unwrap();
        let status = adapter.status().await.unwrap();
        assert_eq!(status.unknown + status.rejected, 1);
        adapter.close().await.unwrap();
        expire_fixture_deadlines(&f);
        let mut adapter = f.adapter().await.unwrap();
        adapter.tick().await.unwrap();
        assert_eq!(f.calls("sendMessage").len(), 1);
        adapter.close().await.unwrap();
    }
}

#[tokio::test]
async fn graceful_stop_drains_the_started_send_and_starts_no_further_part() {
    let f = Fixture::new().await;
    let mut adapter = f.adapter().await.unwrap();
    adapter.set_enabled(true, 1).await.unwrap();
    f.active("a", &"A".repeat(8000)).await;
    let (sender, receiver) = tokio::sync::watch::channel(false);
    f.state.lock().unwrap().stop_on_send = Some(sender.clone());
    let mut events = Vec::new();
    run_until(&mut adapter, receiver, |e| {
        events.push(serde_json::to_value(e).unwrap());
        Ok(())
    })
    .await
    .unwrap();
    assert_eq!(f.calls("sendMessage").len(), 1);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["report"]["sentParts"], 1);
    assert_eq!(events[0]["report"]["stopped"], true);
    let status = adapter.status().await.unwrap();
    assert_eq!(status.sent, 1);
    assert_eq!(status.sending + status.unknown, 0);
    assert!(status.pending > 0);
    adapter.close().await.unwrap();
    let mut adapter = f.adapter().await.unwrap();
    assert_eq!(adapter.status().await.unwrap().sent, 1);
    run_until(&mut adapter, sender.subscribe(), |_| {
        panic!("Stopped worker must not start a pass")
    })
    .await
    .unwrap();
    assert_eq!(f.calls("sendMessage").len(), 1);
    adapter.close().await.unwrap();
}

#[tokio::test]
async fn fatal_grant_failure_stops_run_without_reenrollment_or_disable() {
    let f = Fixture::new().await;
    let mut adapter = f.adapter().await.unwrap();
    adapter.set_enabled(true, 1).await.unwrap();
    f.grants(false).await;
    let (_sender, receiver) = tokio::sync::watch::channel(false);
    let mut events = 0;
    assert_eq!(
        run_until(&mut adapter, receiver, |e| {
            events += 1;
            assert_eq!(e.error, Some(Error::Forbidden));
            Ok(())
        })
        .await,
        Err(Error::Forbidden)
    );
    assert_eq!(events, 1);
    assert!(adapter.status().await.unwrap().enabled);
    assert_eq!(f.db.list_inbox_clients().await.unwrap().len(), 1);
    assert!(f.calls("sendMessage").is_empty());
    adapter.close().await.unwrap();
}

#[tokio::test]
async fn stop_after_delete_defers_fallback_edit_until_restart() {
    let f = Fixture::new().await;
    let mut adapter = f.adapter().await.unwrap();
    adapter.set_enabled(true, 1).await.unwrap();
    f.active("a", "Cleanup must survive stop").await;
    adapter.tick().await.unwrap();
    f.obsolete("a").await;
    let (sender, receiver) = tokio::sync::watch::channel(false);
    {
        let mut state = f.state.lock().unwrap();
        state.forbid_delete = true;
        state.stop_on_delete = Some(sender);
    }
    run_until(&mut adapter, receiver, |event| {
        assert!(event.report.as_ref().unwrap().stopped);
        Ok(())
    })
    .await
    .unwrap();
    assert!(f.calls("editMessageText").is_empty());
    assert_eq!(adapter.status().await.unwrap().cleanup, 1);
    adapter.close().await.unwrap();
    let mut adapter = f.adapter().await.unwrap();
    assert_eq!(adapter.tick().await.unwrap().cleaned_parts, 1);
    assert_eq!(f.calls("editMessageText").len(), 1);
    assert_eq!(f.calls("sendMessage").len(), 1);
    adapter.close().await.unwrap();
}

#[tokio::test]
async fn transient_reads_use_bounded_backoff_and_recover_without_overlapping_passes() {
    let f = Fixture::new().await;
    let times = Arc::new(Mutex::new(Vec::new()));
    let called = times.clone();
    let id = f.reader_id;
    let (core, task) = serve(
        Router::new()
            .route(
                "/v1/consumers/current",
                get(move || {
                    let called = called.clone();
                    async move {
                        let count = {
                            let mut t = called.lock().unwrap();
                            t.push(Instant::now());
                            t.len()
                        };
                        if count <= 2 {
                            StatusCode::SERVICE_UNAVAILABLE.into_response()
                        } else {
                            Json(json!({"id":id,"revokedAtMillis":null})).into_response()
                        }
                    }
                }),
            )
            .route(
                "/v1/consumers/inbox",
                get(|| async { Json(json!({"items":[],"nextAfter":null})) }),
            ),
    )
    .await;
    let mut adapter = Adapter::open(
        &f.path,
        Consumer::new(&core, f.reader_id, &f.reader_token).unwrap(),
        Bot::loopback_fixture(7, BOT_TOKEN.into(), &f.bot).unwrap(),
        42,
        42,
    )
    .await
    .unwrap();
    let (sender, receiver) = tokio::sync::watch::channel(false);
    let mut events = 0;
    run_until(&mut adapter, receiver, |e| {
        events += 1;
        if events == 3 {
            assert!(e.error.is_none());
            sender.send(true).unwrap();
        } else {
            assert_eq!(e.error, Some(Error::Unavailable));
        }
        Ok(())
    })
    .await
    .unwrap();
    assert_eq!(events, 3);
    {
        let t = times.lock().unwrap();
        assert_eq!(t.len(), 3);
        assert!(t[1].duration_since(t[0]) >= Duration::from_millis(1990));
        assert!(t[2].duration_since(t[1]) >= Duration::from_millis(3990));
    }
    assert!(!adapter.status().await.unwrap().enabled);
    adapter.close().await.unwrap();
    task.abort();
}

#[tokio::test]
async fn v1_upgrade_is_additive_bound_and_atomic_and_status_never_migrates() {
    let f = Fixture::new().await;
    let mut adapter = f.adapter().await.unwrap();
    adapter.set_enabled(true, 1).await.unwrap();
    f.active("a", "Preserve").await;
    adapter.tick().await.unwrap();
    adapter.close().await.unwrap();
    let db = rusqlite::Connection::open(&f.path).unwrap();
    fixture_remove_v4_reply_assets(&db);
    db.execute_batch("DROP TABLE test_sends;ALTER TABLE adapter DROP COLUMN last_attempt_entry;ALTER TABLE adapter DROP COLUMN bot_not_before_millis;ALTER TABLE adapter DROP COLUMN send_not_before_millis;PRAGMA user_version=1;").unwrap();
    drop(db);
    let foreign = Consumer::new(&f.core, f.reader_id + 1, &f.reader_token).unwrap();
    assert!(matches!(
        Adapter::open(
            &f.path,
            foreign,
            Bot::loopback_fixture(7, BOT_TOKEN.into(), &f.bot).unwrap(),
            42,
            42
        )
        .await,
        Err(Error::ForeignState)
    ));
    let db = rusqlite::Connection::open(&f.path).unwrap();
    assert_eq!(
        db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        1
    );
    db.execute_batch(
        "ALTER TABLE adapter ADD COLUMN bot_not_before_millis INTEGER NOT NULL DEFAULT 0;",
    )
    .unwrap();
    drop(db);
    assert!(matches!(f.adapter().await, Err(Error::Storage)));
    let db = rusqlite::Connection::open(&f.path).unwrap();
    assert_eq!(
        db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        1
    );
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM pragma_table_info('adapter') WHERE name='send_not_before_millis'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
    db.execute_batch("ALTER TABLE adapter DROP COLUMN bot_not_before_millis;")
        .unwrap();
    drop(db);
    let adapter = f.adapter().await.unwrap();
    let status = adapter.status().await.unwrap();
    assert!(status.enabled);
    assert_eq!(status.cutoff_millis, 1);
    assert_eq!(status.sent, 1);
    adapter.close().await.unwrap();
}

#[tokio::test]
async fn local_status_observes_running_delivery_and_unknown_without_secrets_or_side_effects() {
    use ainbox_telegram::setup::Setup;
    let f = Fixture::new().await;
    let directory = setup_directory(&f);
    let secrets = FixtureSecrets::default();
    let mut setup = Setup::open(&directory, Some(&f.core), secrets)
        .await
        .unwrap()
        .with_loopback_bot_fixture(&f.bot)
        .unwrap();
    setup.connect_bot(BOT_TOKEN.into()).await.unwrap();
    let id = setup.register_consumer().await.unwrap();
    let start = now();
    let challenge = setup.begin_pairing(true, start).await.unwrap();
    f.state.lock().unwrap().updates =
        vec![pairing_message(1, 42, &challenge.command, start / 1000)];
    setup.poll_pairing(start).await.unwrap();
    setup
        .confirm_pairing(&challenge.id, 42, 42, start)
        .await
        .unwrap();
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
    let mut adapter = setup.adapter().await.unwrap();
    adapter.set_enabled(true, 1).await.unwrap();
    f.active("a", "Unknown status must remain visible").await;
    f.state.lock().unwrap().unknown = true;
    adapter.tick().await.unwrap();
    let count = f.state.lock().unwrap().calls.len();
    let view = Setup::<FixtureSecrets>::read_status(&directory, now()).unwrap();
    assert_eq!(view.delivery.unwrap().unknown, 1);
    assert_eq!(f.state.lock().unwrap().calls.len(), count);
    adapter.close().await.unwrap();
    setup.close().await.unwrap();
    let journal = directory.join("telegram-consumer.sqlite3");
    let db = rusqlite::Connection::open(&journal).unwrap();
    db.execute_batch("DROP TABLE test_sends;ALTER TABLE adapter DROP COLUMN last_attempt_entry;ALTER TABLE adapter DROP COLUMN bot_not_before_millis;ALTER TABLE adapter DROP COLUMN send_not_before_millis;PRAGMA user_version=1;").unwrap();
    drop(db);
    let before = std::fs::read(&journal).unwrap();
    let view = Setup::<FixtureSecrets>::read_status(&directory, now()).unwrap();
    assert_eq!(view.delivery.unwrap().unknown, 1);
    assert_eq!(std::fs::read(&journal).unwrap(), before);
}

#[tokio::test]
#[ignore = "internal child run fixture; parent supplies owned loopback endpoints and stdin stop"]
async fn fixture_run_worker() {
    assert_eq!(
        std::env::var("AINBOX_TELEGRAM_FIXTURE_WORKER").as_deref(),
        Ok("owned-loopback-fixture")
    );
    let path = PathBuf::from(std::env::var_os("AINBOX_TELEGRAM_FIXTURE_STATE").unwrap());
    let allowed = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("artifacts/telegram-consumer-tests")
        .canonicalize()
        .unwrap();
    assert!(path.canonicalize().unwrap().starts_with(allowed));
    let core = std::env::var("AINBOX_TELEGRAM_FIXTURE_CORE").unwrap();
    let bot = std::env::var("AINBOX_TELEGRAM_FIXTURE_BOT").unwrap();
    let id = std::env::var("AINBOX_TELEGRAM_FIXTURE_ID")
        .unwrap()
        .parse()
        .unwrap();
    let token = std::env::var("AINBOX_TELEGRAM_FIXTURE_KEY").unwrap();
    let mut adapter = Adapter::open(
        &path,
        Consumer::new(&core, id, &token).unwrap(),
        Bot::loopback_fixture(7, BOT_TOKEN.into(), &bot).unwrap(),
        42,
        42,
    )
    .await
    .unwrap();
    let (sender, receiver) = tokio::sync::watch::channel(false);
    let reader = tokio::task::spawn_blocking(move || {
        let mut byte = [0u8; 1];
        let _ = std::io::stdin().read(&mut byte);
        let _ = sender.send(true);
    });
    run_until(&mut adapter, receiver, |e| {
        writeln!(std::io::stdout(), "{}", serde_json::to_string(e).unwrap())
            .map_err(|_| Error::Unavailable)
    })
    .await
    .unwrap();
    adapter.close().await.unwrap();
    reader.await.unwrap();
}

struct OwnedRunChild {
    child: std::process::Child,
    _stdout: BufReader<std::process::ChildStdout>,
}
impl Drop for OwnedRunChild {
    fn drop(&mut self) {
        if self.child.try_wait().ok().flatten().is_none() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}
async fn start_child(f: &Fixture) -> (OwnedRunChild, Value) {
    let exe = std::env::current_exe().unwrap();
    let path = f.path.clone();
    let core = f.core.clone();
    let bot = f.bot.clone();
    let id = f.reader_id;
    let token = f.reader_token.clone();
    tokio::task::spawn_blocking(move || {
        let mut child = std::process::Command::new(exe)
            .args([
                "--exact",
                "continuous::fixture_run_worker",
                "--ignored",
                "--nocapture",
            ])
            .env("AINBOX_TELEGRAM_FIXTURE_WORKER", "owned-loopback-fixture")
            .env("AINBOX_TELEGRAM_FIXTURE_STATE", path)
            .env("AINBOX_TELEGRAM_FIXTURE_CORE", core)
            .env("AINBOX_TELEGRAM_FIXTURE_BOT", bot)
            .env("AINBOX_TELEGRAM_FIXTURE_ID", id.to_string())
            .env("AINBOX_TELEGRAM_FIXTURE_KEY", token)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut reader = BufReader::new(child.stdout.take().unwrap());
        let mut observed = Value::Null;
        for _ in 0..10 {
            let mut line = String::new();
            if reader.read_line(&mut line).unwrap() == 0 {
                break;
            }
            if let Ok(event) = serde_json::from_str::<Value>(&line) {
                let done = event["report"]["sentParts"].as_u64().unwrap_or(0) > 0
                    || !event["error"].is_null();
                observed = event;
                if done {
                    break;
                }
            }
        }
        (
            OwnedRunChild {
                child,
                _stdout: reader,
            },
            observed,
        )
    })
    .await
    .unwrap()
}
async fn stop_child(mut child: OwnedRunChild) {
    tokio::task::spawn_blocking(move || {
        child.child.stdin.take().unwrap().write_all(b"s").unwrap();
        assert!(child.child.wait().unwrap().success());
    })
    .await
    .unwrap();
}
#[tokio::test]
async fn separate_continuous_process_stops_and_resumes_without_duplicate_delivery() {
    let f = Fixture::new().await;
    let mut adapter = f.adapter().await.unwrap();
    adapter.set_enabled(true, 1).await.unwrap();
    adapter.close().await.unwrap();
    f.active("a", "First process").await;
    let (child, event) = start_child(&f).await;
    assert_eq!(event["report"]["sentParts"], 1);
    stop_child(child).await;
    f.active("b", "Second process").await;
    let (child, event) = start_child(&f).await;
    assert_eq!(event["report"]["sentParts"], 1);
    stop_child(child).await;
    let calls = f.calls("sendMessage");
    assert_eq!(calls.len(), 2);
    assert!(calls[0]["text"].as_str().unwrap().contains("First process"));
    assert!(
        calls[1]["text"]
            .as_str()
            .unwrap()
            .contains("Second process")
    );
}
