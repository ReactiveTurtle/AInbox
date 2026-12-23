//! External Consumer delivery engine. No dependency on AInbox internals or its database.
//! Setup must supply its own credentials and an explicitly confirmed private recipient.
pub mod control;
mod http;
mod journal;
pub mod manager;
mod replies;
pub mod runner;
pub mod secrets;
pub mod setup;

use std::path::Path;

pub use http::{Bot, Consumer};
use journal::Journal;
pub use journal::test_delivery::{TestOutcome, TestReceipt};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Error {
    Configuration,
    Unauthorized,
    Forbidden,
    Unavailable,
    InvalidResponse,
    Storage,
    ForeignState,
    AlreadyRunning,
    ContentConflict,
    SetupIncomplete,
    Conflict,
    RegistrationUnknown,
    CredentialMissing,
    PollingConflict,
    PairingExpired,
    RateLimited(i64),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Never format transport errors, URLs, credentials or message contents.
        write!(f, "Telegram Consumer: {self:?}")
    }
}
impl std::error::Error for Error {}

#[derive(Deserialize, Serialize)]
struct Source {
    id: i64,
    name: String,
}
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    id: i64,
    source: Source,
    title: String,
    message: String,
    source_ref: Option<serde_json::Value>,
    created_at_millis: i64,
    state: ItemState,
    #[serde(default)]
    question: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    completion: Option<Completion>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    session_title: Option<String>,
    #[serde(default)]
    available_actions: Vec<String>,
}

#[derive(Serialize)]
struct Completion {}

impl<'de> Deserialize<'de> for Completion {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let fields =
            std::collections::BTreeMap::<String, serde::de::IgnoredAny>::deserialize(deserializer)?;
        if fields.is_empty() {
            Ok(Self {})
        } else {
            Err(serde::de::Error::custom(
                "completion must be an empty object",
            ))
        }
    }
}
#[derive(Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
enum ItemState {
    Active,
    Inactive,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Page {
    items: Vec<Entry>,
    next_after: Option<i64>,
}

impl Entry {
    fn informational(&self) -> bool {
        self.question.is_none()
            && self
                .source_ref
                .as_ref()
                .and_then(|v| v.get("requestId"))
                .is_none_or(serde_json::Value::is_null)
    }
    fn content(&self) -> String {
        // Read state, grants and source display-name changes are not immutable content.
        if self.completion.is_none() && self.session_title.is_none() {
            // Preserve the exact pre-upgrade journal identity of existing entries.
            serde_json::json!([self.source.id, self.title, self.message, self.source_ref])
                .to_string()
        } else {
            serde_json::json!([self.source.id, self.title, self.message, self.source_ref,
                {"completion":self.completion,"sessionTitle":self.session_title}])
            .to_string()
        }
    }
    fn parts(&self) -> Vec<String> {
        let session = self
            .source_ref
            .as_ref()
            .and_then(|v| v.get("sessionId"))
            .and_then(serde_json::Value::as_str);
        let heading = if self.completion.is_some() {
            "✅ Выполнение завершено"
        } else {
            &self.title
        };
        let mut text = heading.to_owned();
        if let Some(title) = &self.session_title {
            text.push_str(&format!("\n💬 {title}"));
        }
        text.push_str(&format!(
            "\nИсточник: {} (#{}), AInbox #{}",
            self.source.name, self.source.id, self.id
        ));
        if let Some(session) = session {
            text.push_str(&format!("\nСессия: {session}"));
        }
        text.push_str("\n\n");
        text.push_str(&self.message);
        split(&text)
    }
}

fn split(text: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut length = 0;
    for ch in text.chars() {
        if length + ch.len_utf16() > 4000 {
            parts.push(std::mem::take(&mut current));
            length = 0;
        }
        current.push(ch);
        length += ch.len_utf16();
    }
    if !current.is_empty() {
        parts.push(current);
    }
    parts
}

#[derive(Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TickReport {
    pub sent_parts: usize,
    pub cleaned_parts: usize,
    pub unknown_parts: usize,
    pub rejected_parts: usize,
    pub unconfirmed_entries: usize,
    pub rate_limited_parts: usize,
    pub retry_at_millis: Option<i64>,
    pub stopped: bool,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub enabled: bool,
    pub cutoff_millis: i64,
    pub pending: i64,
    pub sent: i64,
    pub unknown: i64,
    pub rejected: i64,
    pub cleanup: i64,
    pub sending: i64,
    pub send_not_before_millis: i64,
    pub bot_not_before_millis: i64,
    pub last_test: Option<TestReceipt>,
    pub replies_enabled: bool,
}

pub(crate) fn now_millis() -> Result<i64, Error> {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| Error::Unavailable)?
        .as_millis()
        .try_into()
        .map_err(|_| Error::Unavailable)
}
pub(crate) fn stopping(stop: Option<&tokio::sync::watch::Receiver<bool>>) -> bool {
    stop.is_some_and(|s| *s.borrow() || s.has_changed().is_err())
}

/// Single owner of a separate adapter journal. No timers, registration or setup side effects.
pub struct Adapter {
    consumer: Consumer,
    bot: Bot,
    journal: Journal,
    chat_id: i64,
}

impl Adapter {
    /// `chat_id` must come from trusted setup's confirmed private-user pairing, not an incoming event.
    /// Tokens are held only in transport memory; journal binding contains non-secret identity IDs.
    pub async fn open(
        path: &Path,
        consumer: Consumer,
        bot: Bot,
        confirmed_user_id: i64,
        chat_id: i64,
    ) -> Result<Self, Error> {
        if confirmed_user_id <= 0 || chat_id != confirmed_user_id {
            return Err(Error::Configuration);
        }
        let binding = serde_json::json!([
            consumer.origin(),
            consumer.id(),
            bot.id(),
            confirmed_user_id,
            chat_id
        ])
        .to_string();
        let journal = Journal::open(path, binding).await?;
        Ok(Self {
            consumer,
            bot,
            journal,
            chat_id,
        })
    }

    /// Only a future explicit setup/owner command should call this, never discovery or GET status.
    pub async fn set_enabled(&mut self, enabled: bool, now_millis: i64) -> Result<(), Error> {
        if now_millis <= 0 {
            return Err(Error::Configuration);
        }
        if enabled {
            self.consumer.verify_identity().await?;
            // A self-management token alone is live, but grants may still be empty (403).
            self.consumer.page(0).await?;
            self.bot.verify_identity().await?;
        }
        self.journal.set_enabled(enabled, now_millis).await
    }

    pub async fn status(&self) -> Result<Status, Error> {
        self.journal.status().await
    }

    /// Explicit owner consent only; enabling delivery or reading status never enables polling.
    pub async fn set_replies_enabled(&mut self, enabled: bool, offset: i64) -> Result<(), Error> {
        if enabled {
            self.consumer.verify_identity().await?;
            self.bot.verify_identity().await?;
            self.bot.no_webhook().await?;
        }
        self.journal.set_replies_enabled(enabled, offset).await
    }

    async fn cleanup(
        &self,
        report: &mut TickReport,
        stop: Option<&tokio::sync::watch::Receiver<bool>>,
    ) -> Result<bool, Error> {
        for part in self.journal.cleanup().await? {
            if stopping(stop) {
                report.stopped = true;
                return Ok(false);
            }
            let result = self
                .bot
                .retire(self.chat_id, part.message_id.ok_or(Error::Storage)?, stop)
                .await;
            if let Err(Error::RateLimited(seconds)) = result {
                report.retry_at_millis = Some(self.journal.defer_bot(seconds, None).await?);
                return Ok(false);
            }
            if !result? {
                report.stopped = true;
                return Ok(false);
            }
            self.journal.cleaned(part.entry_id, part.ordinal).await?;
            report.cleaned_parts += 1;
        }
        Ok(true)
    }

    /// A complete snapshot pass, not an append-only cursor. Absence/errors never mean obsolete.
    pub async fn tick(&mut self) -> Result<TickReport, Error> {
        self.cycle(None).await
    }
    pub(crate) async fn cycle(
        &mut self,
        stop: Option<&tokio::sync::watch::Receiver<bool>>,
    ) -> Result<TickReport, Error> {
        let mut report = TickReport::default();
        if stopping(stop) {
            report.stopped = true;
            return Ok(report);
        }
        let (_, bot_until) = self.journal.deadlines().await?;
        let mut bot_ready = bot_until <= now_millis()?;
        if bot_ready {
            match self.bot.verify_identity().await {
                Err(Error::RateLimited(seconds)) => {
                    report.retry_at_millis = Some(self.journal.defer_bot(seconds, None).await?);
                    bot_ready = false;
                }
                result => result?,
            }
        } else {
            report.retry_at_millis = Some(bot_until);
        }
        if stopping(stop) {
            report.stopped = true;
            return Ok(report);
        }
        // Confirmed cleanup survives a later core outage/revoke; it uses only the owned Bot mapping.
        if bot_ready {
            bot_ready = self.cleanup(&mut report, stop).await?;
        }
        if stopping(stop) {
            report.stopped = true;
            return Ok(report);
        }
        self.consumer.verify_identity().await?;
        let mut after = 0;
        loop {
            if stopping(stop) {
                report.stopped = true;
                return Ok(report);
            }
            let page = self.consumer.page(after).await?;
            for entry in &page.items {
                self.journal.observe(entry).await?;
                if bot_ready && entry.state == ItemState::Inactive {
                    bot_ready = self.cleanup(&mut report, stop).await?;
                }
            }
            match page.next_after {
                Some(next) => after = next,
                None => break,
            }
        }
        if stopping(stop) {
            report.stopped = true;
            return Ok(report);
        }
        if bot_ready {
            self.process_replies(stop).await?;
        }
        let (send_until, bot_until) = self.journal.deadlines().await?;
        if !bot_ready || send_until.max(bot_until) > now_millis()? {
            report.retry_at_millis = Some(send_until.max(bot_until));
            return Ok(report);
        }
        for part in self.journal.pending().await? {
            if stopping(stop) {
                report.stopped = true;
                return Ok(report);
            }
            let page = self.consumer.page(part.entry_id - 1).await?;
            let Some(entry) = page.items.first().filter(|e| e.id == part.entry_id) else {
                report.unconfirmed_entries += 1;
                continue;
            };
            self.journal.observe(entry).await?;
            bot_ready = self.cleanup(&mut report, stop).await?;
            if stopping(stop) {
                report.stopped = true;
                return Ok(report);
            }
            if !bot_ready {
                return Ok(report);
            }
            if !self
                .journal
                .begin(part.entry_id, part.ordinal, now_millis()?)
                .await?
            {
                continue;
            }
            if stopping(stop) {
                // Reservation was saved, but no HTTP call has started: this reset is provably safe.
                self.journal
                    .failed(part.entry_id, part.ordinal, "pending")
                    .await?;
                report.stopped = true;
                return Ok(report);
            }
            // Persist sending before starting HTTP. No hidden reqwest retries.
            match self.bot.send(self.chat_id, &part.text).await {
                http::SendResult::Sent(message_id) => {
                    self.journal
                        .sent(part.entry_id, part.ordinal, message_id)
                        .await?;
                    report.sent_parts += 1;
                }
                http::SendResult::Unknown => {
                    self.journal
                        .failed(part.entry_id, part.ordinal, "unknown")
                        .await?;
                    report.unknown_parts += 1;
                }
                http::SendResult::Rejected => {
                    self.journal
                        .failed(part.entry_id, part.ordinal, "rejected")
                        .await?;
                    report.rejected_parts += 1;
                }
                http::SendResult::RateLimited(seconds) => {
                    report.retry_at_millis = Some(
                        self.journal
                            .defer_bot(seconds, Some((part.entry_id, part.ordinal)))
                            .await?,
                    );
                    report.rate_limited_parts += 1;
                    bot_ready = false;
                }
            }
            // Finish persisting an already-started send even when shutdown arrived in flight.
            if stopping(stop) {
                report.stopped = true;
                return Ok(report);
            }
            let page = self.consumer.page(part.entry_id - 1).await?;
            if let Some(entry) = page.items.first().filter(|e| e.id == part.entry_id) {
                self.journal.observe(entry).await?;
            }
            if bot_ready {
                self.cleanup(&mut report, stop).await?;
            }
            if stopping(stop) {
                report.stopped = true;
            }
            break; // One attempt per pass: keep inactive discovery and other sessions responsive.
        }
        Ok(report)
    }

    pub async fn close(self) -> Result<(), Error> {
        self.journal.close().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn completion_marker_requires_exactly_an_empty_json_object() {
        assert!(serde_json::from_str::<Completion>("{}").is_ok());
        for value in [
            "[]",
            "[{}]",
            "null",
            "true",
            "0",
            "\"\"",
            "{\"status\":\"success\"}",
        ] {
            assert!(
                serde_json::from_str::<Completion>(value).is_err(),
                "{value}"
            );
        }
    }
    #[test]
    fn chunking_preserves_all_text_and_unicode_without_reply_claims() {
        let text = format!("before\n{}\n after  ", "😀<>&я".repeat(5000));
        let parts = split(&text);
        assert!(parts.len() > 1);
        assert_eq!(parts.concat(), text);
        assert!(
            parts
                .iter()
                .all(|p| !p.is_empty() && p.encode_utf16().count() <= 4000)
        );
    }
}
