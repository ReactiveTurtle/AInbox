use super::question_fixture::*;
use super::*;
use std::sync::atomic::Ordering;
#[path = "telegram_read_claim/preflight.rs"]
mod preflight;

struct Prepared {
    native: minimum_reply::Native,
    output: PathBuf,
    adapter: Adapter,
    ids: Vec<i64>,
    proxy: String,
    gate: Arc<preflight::Gate>,
}

async fn prepare(f: &mut Fixture) -> Prepared {
    let (native, output) = minimum_reply::native_questions(f, false).await;
    let ids = f.feed().await["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["id"].as_i64().unwrap())
        .collect::<Vec<_>>();
    let (proxy, gate) = preflight::start(f, ids[0]).await;
    // The very first journal open uses this origin; never rewrite a saved binding.
    let mut adapter = Adapter::open(
        &f.path,
        Consumer::new(&proxy, f.reader_id, &f.reader_token).unwrap(),
        Bot::loopback_fixture(7, BOT_TOKEN.into(), &f.bot).unwrap(),
        42,
        42,
    )
    .await
    .unwrap();
    adapter.set_enabled(true, 1).await.unwrap();
    adapter.set_replies_enabled(true, 0).await.unwrap();
    for _ in 0..8 {
        tick(f, &mut adapter).await;
        if adapter.status().await.unwrap().pending == 0 {
            break;
        }
    }
    Prepared {
        native,
        output,
        adapter,
        ids,
        proxy,
        gate,
    }
}

fn draft(path: &std::path::Path, entry: i64) -> (i64, String, i64, String, String) {
    let db =
        rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .unwrap();
    db.query_row("SELECT submitted,outcome,allowed,draft,operation_id FROM question_drafts WHERE entry_id=?1", [entry], |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?,row.get(4)?))).unwrap()
}

fn core_actions(f: &Fixture) -> i64 {
    let db = rusqlite::Connection::open_with_flags(
        f.path.parent().unwrap().join("core.sqlite3"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    db.query_row("SELECT count(*) FROM consumer_actions", [], |row| {
        row.get(0)
    })
    .unwrap()
}

async fn assert_no_submission(
    f: &Fixture,
    output: &std::path::Path,
    entry: i64,
    gate: &preflight::Gate,
) {
    assert_eq!(
        gate.fired.load(Ordering::SeqCst),
        1,
        "exact selected-work preflight window was exercised"
    );
    assert_eq!(
        gate.posts.load(Ordering::SeqCst),
        0,
        "confirmed read must stop the selected unsubmitted Work before POST"
    );
    assert_eq!(
        core_actions(f),
        0,
        "no new core action admitted by stale Work"
    );
    assert_eq!(
        std::fs::read_to_string(output).unwrap(),
        "[]",
        "read is not a native answer/approval/closure"
    );
    let saved = draft(&f.path, entry);
    assert_eq!(
        (saved.0, saved.1.as_str()),
        (0, "rejected"),
        "the rejected local draft must not be resurrected"
    );
    let history = f.feed().await;
    let read = history["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == entry)
        .unwrap();
    assert_eq!(read["state"], "active");
    assert!(read["readAtMillis"].as_i64().unwrap() > 0);
    assert!(read["question"].is_object());
    assert_eq!(
        read["availableActions"],
        json!(["answerQuestion"]),
        "do not remove history permissions to mask the race"
    );
}

fn sent_parts(f: &Fixture, entry: i64) -> Vec<i64> {
    let db =
        rusqlite::Connection::open_with_flags(&f.path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .unwrap();
    let mut statement = db
        .prepare(
            "SELECT message_id FROM parts WHERE entry_id=?1 AND status='sent' ORDER BY ordinal",
        )
        .unwrap();
    statement
        .query_map([entry], |row| row.get(0))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap()
}

fn assert_immediate_cleanup(
    f: &Fixture,
    report: &ainbox_telegram::TickReport,
    known: &[i64],
    parallel: &[i64],
    earlier_deletes: usize,
) {
    assert!(
        !known.is_empty(),
        "the preflight must have known sent delivery/control parts"
    );
    assert_eq!(
        report.cleaned_parts,
        known.len(),
        "confirmed preflight read must retire all known sent parts in this ONE tick, not next tick"
    );
    let deletes = f.calls("deleteMessage");
    let new_deletes = &deletes[earlier_deletes..];
    for id in known {
        assert!(
            new_deletes
                .iter()
                .any(|body| body["message_id"] == *id && body["chat_id"] == 42)
        );
    }
    assert!(
        !new_deletes
            .iter()
            .any(|body| parallel.iter().any(|id| body["message_id"] == *id)),
        "parallel unread delivery must not be retired"
    );
}

#[tokio::test]
async fn selected_unsubmitted_work_read_at_exact_preflight_is_not_posted_or_resurrected() {
    let mut f = Fixture::new().await;
    let Prepared {
        native: _native,
        output,
        mut adapter,
        ids,
        proxy,
        gate,
    } = prepare(&mut f).await;
    for (index, label) in ["Тест", "Пропустить", "Короткая", "Далее"]
        .into_iter()
        .enumerate()
    {
        input(
            &f,
            &mut adapter,
            callback(index as i64 + 1, 42, &card(&f, ids[0]), label),
        )
        .await;
    }
    let confirm = card(&f, ids[0]);
    let parallel = draft(&f.path, ids[1]);
    assert_eq!(
        adapter.status().await.unwrap().pending,
        0,
        "all deliveries already sent, so a pending-part loop cannot mask cleanup delay"
    );
    let known = sent_parts(&f, ids[0]);
    assert!(
        known.contains(&confirm.id),
        "the control card must be included"
    );
    let parallel_parts = sent_parts(&f, ids[1]);
    let earlier_deletes = f.calls("deleteMessage").len();
    f.state.lock().unwrap().updates = vec![callback(5, 42, &confirm, "Отправить")];
    expire_fixture_deadlines(&f);
    let immediate = adapter.tick().await.unwrap(); // exactly ONE gated tick, no sleeps/finish pass
    assert_no_submission(&f, &output, ids[0], &gate).await;
    assert_immediate_cleanup(&f, &immediate, &known, &parallel_parts, earlier_deletes);
    assert_eq!(
        draft(&f.path, ids[1]),
        parallel,
        "parallel unsubmitted question untouched"
    );
    finish(&f, &mut adapter).await; // additional ticks only AFTER the immediate proof
    adapter.close().await.unwrap();
    let mut adapter = Adapter::open(
        &f.path,
        Consumer::new(&proxy, f.reader_id, &f.reader_token).unwrap(),
        Bot::loopback_fixture(7, BOT_TOKEN.into(), &f.bot).unwrap(),
        42,
        42,
    )
    .await
    .unwrap();
    finish(&f, &mut adapter).await;
    assert_no_submission(&f, &output, ids[0], &gate).await;
    assert_eq!(draft(&f.path, ids[1]), parallel);
    adapter.close().await.unwrap();
}
