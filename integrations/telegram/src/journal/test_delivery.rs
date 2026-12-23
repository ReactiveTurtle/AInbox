//! Fixed diagnostic send with a durable request ID; unknown outcomes never replay.
use super::{Journal, storage};
use crate::{Adapter, Error, http::SendResult, now_millis};
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

pub(super) const SCHEMA: &str = "
CREATE TABLE test_sends(
 request_id TEXT PRIMARY KEY,
 outcome TEXT NOT NULL CHECK(outcome IN('sending','sent','unknown','rejected','rateLimited')),
 message_id INTEGER CHECK(message_id>0),
 retry_at_millis INTEGER CHECK(retry_at_millis>0),
 CHECK((outcome='sent')=(message_id IS NOT NULL)),
 CHECK((outcome='rateLimited')=(retry_at_millis IS NOT NULL))
);
PRAGMA user_version=3;";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TestOutcome {
    Sending,
    Sent,
    Unknown,
    Rejected,
    RateLimited,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TestReceipt {
    pub request_id: String,
    pub outcome: TestOutcome,
    pub message_id: Option<i64>,
    pub retry_at_millis: Option<i64>,
}

fn receipt(row: &rusqlite::Row<'_>) -> rusqlite::Result<TestReceipt> {
    let outcome: String = row.get(1)?;
    let outcome = match outcome.as_str() {
        "sending" => TestOutcome::Sending,
        "sent" => TestOutcome::Sent,
        "unknown" => TestOutcome::Unknown,
        "rejected" => TestOutcome::Rejected,
        "rateLimited" => TestOutcome::RateLimited,
        _ => return Err(rusqlite::Error::InvalidQuery),
    };
    Ok(TestReceipt {
        request_id: row.get(0)?,
        outcome,
        message_id: row.get(2)?,
        retry_at_millis: row.get(3)?,
    })
}

pub(super) fn latest(tx: &Transaction<'_>) -> Result<Option<TestReceipt>, Error> {
    tx.query_row("SELECT request_id,outcome,message_id,retry_at_millis FROM test_sends ORDER BY rowid DESC LIMIT 1", [], receipt).optional().map_err(storage)
}

fn waiting(until: i64, now: i64) -> Error {
    Error::RateLimited((until.saturating_sub(now).max(1) as u64).div_ceil(1000) as i64)
}

impl Journal {
    async fn test_receipt(&self, request_id: String) -> Result<Option<TestReceipt>, Error> {
        self.call(move |db| db.query_row("SELECT request_id,outcome,message_id,retry_at_millis FROM test_sends WHERE request_id=?1", [request_id], receipt).optional().map_err(storage)).await
    }

    async fn begin_test(&self, request_id: String, now: i64) -> Result<bool, Error> {
        self.call(move |db| {
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(storage)?;
            let until: i64 = tx.query_row("SELECT max(send_not_before_millis,bot_not_before_millis) FROM adapter", [], |r| r.get(0)).map_err(storage)?;
            if until > now { return Err(waiting(until, now)); }
            let changed = tx.execute("INSERT INTO test_sends(request_id,outcome) VALUES(?1,'sending') ON CONFLICT(request_id) DO NOTHING", [request_id]).map_err(storage)?;
            if changed == 1 {
                tx.execute("UPDATE adapter SET send_not_before_millis=?1", [now.checked_add(1100).ok_or(Error::Configuration)?]).map_err(storage)?;
            }
            tx.commit().map_err(storage)?;
            Ok(changed == 1)
        }).await
    }

    async fn finish_test(&self, receipt: TestReceipt) -> Result<TestReceipt, Error> {
        let saved = receipt.clone();
        self.call(move |db| {
            let state = match saved.outcome {
                TestOutcome::Sent => "sent", TestOutcome::Unknown => "unknown",
                TestOutcome::Rejected => "rejected", TestOutcome::RateLimited => "rateLimited",
                TestOutcome::Sending => return Err(Error::Configuration),
            };
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(storage)?;
            let count = tx.execute("UPDATE test_sends SET outcome=?2,message_id=?3,retry_at_millis=?4 WHERE request_id=?1 AND outcome='sending'", params![saved.request_id,state,saved.message_id,saved.retry_at_millis]).map_err(storage)?;
            if count != 1 { return Err(Error::Storage); }
            tx.execute("UPDATE adapter SET send_not_before_millis=max(send_not_before_millis,?1)", [now_millis()?.checked_add(1100).ok_or(Error::Configuration)?]).map_err(storage)?;
            tx.commit().map_err(storage)
        }).await?;
        Ok(receipt)
    }
}

impl Adapter {
    /// Only the confirmed private recipient; no caller-supplied text or destination.
    /// Receipt acceptance by Telegram is not proof of human reading.
    pub async fn send_test(&mut self, request_id: String) -> Result<TestReceipt, Error> {
        if request_id.is_empty()
            || request_id.len() > 128
            || !request_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        {
            return Err(Error::Configuration);
        }
        if let Some(receipt) = self.journal.test_receipt(request_id.clone()).await? {
            return Ok(receipt);
        }
        let (send_until, bot_until) = self.journal.deadlines().await?;
        let now = now_millis()?;
        if send_until.max(bot_until) > now {
            return Err(waiting(send_until.max(bot_until), now));
        }
        if let Err(error) = self.bot.verify_identity().await {
            if let Error::RateLimited(seconds) = error {
                self.journal.defer_bot(seconds, None).await?;
            }
            return Err(error);
        }
        if !self
            .journal
            .begin_test(request_id.clone(), now_millis()?)
            .await?
        {
            return self
                .journal
                .test_receipt(request_id)
                .await?
                .ok_or(Error::Storage);
        }
        let mut receipt = TestReceipt {
            request_id,
            outcome: TestOutcome::Unknown,
            message_id: None,
            retry_at_millis: None,
        };
        match self
            .bot
            .send(
                self.chat_id,
                "AInbox: Telegram подключён. Это тестовое сообщение.",
            )
            .await
        {
            SendResult::Sent(id) => {
                receipt.outcome = TestOutcome::Sent;
                receipt.message_id = Some(id);
            }
            SendResult::Unknown => {}
            SendResult::Rejected => receipt.outcome = TestOutcome::Rejected,
            SendResult::RateLimited(seconds) => {
                receipt.outcome = TestOutcome::RateLimited;
                receipt.retry_at_millis = Some(self.journal.defer_bot(seconds, None).await?);
            }
        }
        // Even when the caller disconnected, the manager must persist this result.
        self.journal.finish_test(receipt).await
    }
}
