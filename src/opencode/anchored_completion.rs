//! Addressed read-only correlation, not an upload admission or delivery permission.
use std::collections::HashSet;

use serde::Deserialize;
use serde_json::Value;

use super::{Message, OpenCodeClient, ReadError, valid_identifier, validate_session_id};
use crate::{
    latest_reply::{LatestReply, TimelineEntry},
    session_completion::Completion,
};

const MAX_HISTORY_PAGES: usize = 200;

#[derive(Debug, PartialEq, Eq)]
pub enum AnchorRejection {
    MissingAnchor,
    InvalidAnchor,
    ExecutionFailed,
    ExecutionInterrupted,
    NoFinalReply,
    AmbiguousHistory,
}

/// A pending anchor must not be rebound to another message on retry. Rejections
/// are not empty successful completions and never authorize standalone delivery.
#[derive(Debug)]
pub enum AnchoredCompletion {
    Pending,
    Ready(Completion),
    Rejected {
        reason: AnchorRejection,
        idle_message_id: Option<String>,
    },
}

#[derive(Deserialize, PartialEq)]
struct Snapshot {
    id: String,
    time: SessionTime,
    revert: Option<Value>,
}

#[derive(Deserialize, PartialEq)]
struct SessionTime {
    updated: i64,
    busy: Option<i64>,
    idle: Option<i64>,
}

#[derive(Deserialize)]
struct Envelope {
    data: Snapshot,
}

#[derive(Deserialize)]
struct Page {
    data: Vec<Value>,
    cursor: super::Cursor,
}

impl OpenCodeClient {
    /// Resolve an exact assistant tool message, even if a newer execution is now
    /// running or completed. Only the nearest subsequent idle can terminate it.
    ///
    /// A user/synthetic/compaction or unknown message after the anchor makes the
    /// interval ambiguous: projected history alone cannot prove steering versus
    /// a new drain after a removed boundary. Fail closed instead of guessing.
    /// Missing history, active revert and concurrent changes never select a reply.
    /// This does not discover the caller's tool message or grant delivery rights.
    pub async fn completion_for_anchor(
        &self,
        session_id: &str,
        anchor_message_id: &str,
    ) -> Result<AnchoredCompletion, ReadError> {
        validate_session_id(session_id)?;
        if !valid_identifier(anchor_message_id, "msg_") {
            return Err(ReadError::InvalidMessage);
        }
        self.check_version().await?;
        let before = self.anchor_snapshot(session_id).await?;
        if before.revert.is_some() {
            return Ok(rejected(AnchorRejection::AmbiguousHistory, None));
        }
        let result = self
            .read_anchor_history(session_id, anchor_message_id)
            .await?;
        let after = self.anchor_snapshot(session_id).await?;
        if before != after {
            return Err(ReadError::ChangedObservation);
        }
        let busy = after
            .time
            .busy
            .is_some_and(|busy| after.time.idle.is_none_or(|idle| busy > idle));
        if matches!(result, AnchoredCompletion::Pending) && !busy {
            // A stable idle session cannot still be waiting for its terminal.
            // A missing boundary must not become an infinite wait or a later run.
            return Ok(rejected(AnchorRejection::AmbiguousHistory, None));
        }
        Ok(result)
    }

    async fn anchor_snapshot(&self, session_id: &str) -> Result<Snapshot, ReadError> {
        let envelope: Envelope = self
            .get_json(self.url(&format!("api/session/{session_id}"))?)
            .await?;
        let snapshot = envelope.data;
        if snapshot.id != session_id
            || snapshot.time.updated < 0
            || snapshot.time.busy.is_some_and(|time| time < 0)
            || snapshot.time.idle.is_some_and(|time| time < 0)
        {
            return Err(ReadError::InconsistentReply);
        }
        Ok(snapshot)
    }

    async fn read_anchor_history(
        &self,
        session_id: &str,
        anchor_message_id: &str,
    ) -> Result<AnchoredCompletion, ReadError> {
        let mut cursor: Option<String> = None;
        let mut cursors = HashSet::new();
        let mut ids = HashSet::new();
        let mut terminal: Option<(String, String)> = None;
        let mut last_assistant_seen = false;
        let mut final_reply: Option<LatestReply> = None;
        let mut ambiguous = false;
        for _ in 0..MAX_HISTORY_PAGES {
            let mut url = self.url(&format!("api/session/{session_id}/message"))?;
            {
                let mut query = url.query_pairs_mut();
                query.append_pair("limit", "50");
                if let Some(cursor) = &cursor {
                    query.append_pair("cursor", cursor);
                } else {
                    query.append_pair("order", "desc");
                }
            }
            let page: Page = self.get_json(url).await?;
            for raw in page.data {
                let id = raw["id"]
                    .as_str()
                    .filter(|id| valid_identifier(id, "msg_"))
                    .ok_or(ReadError::InconsistentReply)?;
                if !ids.insert(id.to_owned()) {
                    return Err(ReadError::InconsistentReply);
                }
                let kind = raw["type"].as_str().ok_or(ReadError::InconsistentReply)?;
                if id == anchor_message_id {
                    if !is_tool_anchor(&raw, terminal.is_some()) {
                        return Ok(rejected(AnchorRejection::InvalidAnchor, terminal));
                    }
                    let Some((idle, outcome)) = terminal else {
                        return Ok(if ambiguous {
                            rejected(AnchorRejection::AmbiguousHistory, None)
                        } else {
                            AnchoredCompletion::Pending
                        });
                    };
                    let reason = match outcome.as_str() {
                        "failed" => Some(AnchorRejection::ExecutionFailed),
                        "interrupted" => Some(AnchorRejection::ExecutionInterrupted),
                        _ if ambiguous => Some(AnchorRejection::AmbiguousHistory),
                        _ => None,
                    };
                    if let Some(reason) = reason {
                        return Ok(rejected(reason, Some((idle, outcome))));
                    }
                    return Ok(match final_reply {
                        Some(reply) => AnchoredCompletion::Ready(Completion {
                            idle_message_id: idle,
                            message_id: reply.message_id,
                            text: reply.text,
                        }),
                        None => rejected(AnchorRejection::NoFinalReply, Some((idle, outcome))),
                    });
                }
                match kind {
                    "idle" => {
                        let outcome = raw["outcome"]
                            .as_str()
                            .filter(|outcome| {
                                matches!(*outcome, "succeeded" | "failed" | "interrupted")
                            })
                            .ok_or(ReadError::InconsistentReply)?;
                        terminal = Some((id.to_owned(), outcome.to_owned()));
                        last_assistant_seen = false;
                        final_reply = None;
                        ambiguous = false;
                    }
                    "assistant" if terminal.is_some() && !last_assistant_seen => {
                        last_assistant_seen = true;
                        let message =
                            Message::deserialize(&raw).map_err(|_| ReadError::InconsistentReply)?;
                        if let TimelineEntry::FinalReply(reply) = message.into_entry()
                            && !reply.text.trim().is_empty()
                            && valid_completion_time(&raw)
                        {
                            final_reply = Some(reply);
                        }
                    }
                    "assistant" => {}
                    // This includes unknown future kinds, not only user input.
                    _ => ambiguous = true,
                }
            }
            match page.cursor.next {
                Some(next) if cursors.insert(next.clone()) => cursor = Some(next),
                Some(_) => return Err(ReadError::RepeatedCursor),
                None => return Ok(rejected(AnchorRejection::MissingAnchor, None)),
            }
        }
        Err(ReadError::CompletionHistoryLimit)
    }
}

fn rejected(reason: AnchorRejection, terminal: Option<(String, String)>) -> AnchoredCompletion {
    AnchoredCompletion::Rejected {
        reason,
        idle_message_id: terminal.map(|(id, _)| id),
    }
}

fn valid_completion_time(raw: &Value) -> bool {
    match (
        raw["time"]["created"].as_i64(),
        raw["time"]["completed"].as_i64(),
    ) {
        (Some(created), Some(completed)) => created >= 0 && completed >= created,
        _ => false,
    }
}

fn is_tool_anchor(raw: &Value, finished: bool) -> bool {
    if raw["type"] != "assistant" || !raw["error"].is_null() {
        return false;
    }
    let completed = raw["finish"] == "tool-calls" && valid_completion_time(raw);
    let running = raw["finish"].is_null()
        && raw["time"]["completed"].is_null()
        && raw["time"]["created"].as_i64().is_some_and(|t| t >= 0);
    if !completed && (finished || !running) {
        return false;
    }
    let Some(content) = raw["content"].as_array() else {
        return false;
    };
    let mut has_tool = false;
    for tool in content.iter().filter(|part| part["type"] == "tool") {
        let status = tool["state"]["status"].as_str();
        let state_valid = matches!(status, Some("completed" | "error"))
            || (!completed && status == Some("running"));
        if tool["id"].as_str().is_none_or(str::is_empty)
            || tool["name"].as_str().is_none_or(str::is_empty)
            || !state_valid
        {
            return false;
        }
        has_tool = true;
    }
    has_tool
}
