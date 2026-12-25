use super::*;

async fn fixture() -> Journal {
    let directory = std::env::temp_dir()
        .join("opencode")
        .join(format!("ainbox-read-claim-{}", operation_id().unwrap()));
    std::fs::create_dir_all(&directory).unwrap();
    let journal = Journal::open(
        &directory.join("telegram-consumer.sqlite3"),
        "read-claim-fixture".into(),
    )
    .await
    .unwrap();
    journal.set_enabled(true, 1).await.unwrap();
    journal.set_replies_enabled(true, 0).await.unwrap();
    let entry = serde_json::from_value(serde_json::json!({"id":1,"source":{"id":1,"name":"Fixture"},"title":"Question","message":"Exact body","createdAtMillis":2,"state":"active",
        "question":{"fields":[{"key":"note","type":"text","title":"Note","required":false}]},"availableActions":["answerQuestion"]})).unwrap();
    journal.observe(&entry).await.unwrap();
    journal
}

async fn pending(journal: &Journal) -> Work {
    journal.call(|db| {
        db.execute_batch("UPDATE question_drafts SET submitted=0,outcome='pending',allowed=1;
            UPDATE items SET obsolete=0,read_at_millis=NULL; UPDATE adapter SET last_question_entry=0;").map_err(storage)
    }).await.unwrap();
    journal.next_question_action().await.unwrap().unwrap()
}

#[tokio::test]
async fn read_claim_rejects_selected_draft_after_reject_disable_obsolete_or_read_without_advancing_cursor()
 {
    let journal = fixture().await;
    for (outcome, allowed, obsolete, read) in [
        ("rejected", 1, 0, None),
        ("pending", 0, 0, None),
        ("pending", 1, 1, None),
        ("pending", 1, 0, Some(3_i64)),
        ("unknown", 1, 0, None),
        ("dispatching", 1, 0, None),
    ] {
        let work = pending(&journal).await;
        let outcome = outcome.to_owned();
        let expected = outcome.clone();
        journal
            .call(move |db| {
                db.execute(
                    "UPDATE question_drafts SET outcome=?1,allowed=?2",
                    params![outcome, allowed],
                )
                .map_err(storage)?;
                db.execute(
                    "UPDATE items SET obsolete=?1,read_at_millis=?2",
                    params![obsolete, read],
                )
                .map_err(storage)?;
                Ok(())
            })
            .await
            .unwrap();
        assert!(
            !journal
                .begin_question_action(work.entry, &work.operation, work.submitted)
                .await
                .unwrap()
        );
        let saved:(i64,String,i64)=journal.call(|db|db.query_row("SELECT submitted,outcome,(SELECT last_question_entry FROM adapter) FROM question_drafts",[],|row|Ok((row.get(0)?,row.get(1)?,row.get(2)?))).map_err(storage)).await.unwrap();
        assert_eq!(
            saved,
            (0, expected, 0),
            "stale selected Work cannot resurrect a draft or advance fairness cursor"
        );
    }
    journal.close().await.unwrap();
}

#[tokio::test]
async fn read_claim_accepts_valid_work_but_stale_initial_marker_cannot_post_again_and_submitted_read_can_reconcile()
 {
    let journal = fixture().await;
    let work = pending(&journal).await;
    assert!(
        journal
            .begin_question_action(work.entry, &work.operation, false)
            .await
            .unwrap()
    );
    assert!(
        !journal
            .begin_question_action(work.entry, &work.operation, false)
            .await
            .unwrap(),
        "an old unsubmitted Work cannot claim a submitted row"
    );
    journal.call(|db| db.execute_batch("UPDATE question_drafts SET allowed=0; UPDATE items SET obsolete=1,read_at_millis=3;").map_err(storage)).await.unwrap();
    assert!(
        journal
            .begin_question_action(work.entry, &work.operation, true)
            .await
            .unwrap(),
        "already submitted unknown work remains reconcilable after read"
    );
    assert!(
        !journal
            .begin_question_action(work.entry, "another-operation", true)
            .await
            .unwrap()
    );
    let saved:(i64,String,i64)=journal.call(|db|db.query_row("SELECT submitted,outcome,(SELECT last_question_entry FROM adapter) FROM question_drafts",[],|row|Ok((row.get(0)?,row.get(1)?,row.get(2)?))).map_err(storage)).await.unwrap();
    assert_eq!(saved, (1, "unknown".into(), work.entry));
    journal.close().await.unwrap();
}
