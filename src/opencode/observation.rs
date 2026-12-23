use std::collections::HashSet;

use serde::Deserialize;
use serde_json::{Map, Value};

use crate::{
    latest_reply::TimelineEntry,
    session_completion::{Completion, SessionObservation},
};

use super::{Message, OpenCodeClient, ReadError, valid_identifier, validate_session_id};

#[derive(Deserialize)]
struct Envelope<T> {
    data: T,
}

#[derive(Deserialize, PartialEq)]
struct Session {
    id: String,
    #[serde(rename = "parentID")]
    parent_id: Option<String>,
    metadata: Option<Map<String, Value>>,
    time: Time,
}

#[derive(Deserialize, PartialEq)]
struct Time {
    updated: i64,
    busy: Option<i64>,
    idle: Option<i64>,
}

impl Session {
    fn managed(&self) -> bool {
        self.metadata
            .as_ref()
            .and_then(|m| m.get("ainbox"))
            .and_then(|m| m.get("createdBy"))
            .and_then(Value::as_str)
            == Some("todograph")
    }
}

#[derive(Deserialize)]
struct Page {
    data: Vec<Value>,
    cursor: Cursor,
}

#[derive(Deserialize)]
struct Cursor {
    next: Option<String>,
}

impl OpenCodeClient {
    async fn observation_session(&self, id: &str) -> Result<Session, ReadError> {
        validate_session_id(id)?;
        let response: Envelope<Session> = self
            .get_json(self.url(&format!("api/session/{id}"))?)
            .await?;
        if response.data.id != id || response.data.time.updated < 0 {
            return Err(ReadError::InconsistentReply);
        }
        Ok(response.data)
    }

    /// Reconciles the current turn, not a replay of every turn missed while offline.
    /// Two matching session reads reject a turn changing during message pagination.
    pub async fn observe_session(&self, session_id: &str) -> Result<SessionObservation, ReadError> {
        validate_session_id(session_id)?;
        self.check_version().await?;
        let before = self.observation_session(session_id).await?;
        let mut managed = before.managed();
        let mut parent = before.parent_id.clone();
        let mut ancestors = HashSet::from([session_id.to_owned()]);
        while !managed {
            let Some(id) = parent else { break };
            if ancestors.len() >= 32 || !ancestors.insert(id.clone()) {
                return Err(ReadError::InconsistentReply);
            }
            let ancestor = self.observation_session(&id).await?;
            managed = ancestor.managed();
            parent = ancestor.parent_id;
        }
        let busy = before
            .time
            .busy
            .is_some_and(|busy| before.time.idle.is_none_or(|idle| busy > idle));
        // Legacy completion collection is root-only. Pending forms/permissions
        // use their independent reader and must remain available for children.
        let completion = if managed || busy || before.parent_id.is_some() {
            None
        } else {
            self.current_completion(session_id).await?
        };
        let after = self.observation_session(session_id).await?;
        if before != after {
            return Err(ReadError::ChangedObservation);
        }
        Ok(SessionObservation {
            session_id: session_id.into(),
            revision: after.time.updated,
            created_by_todograph: managed,
            completion,
        })
    }

    async fn current_completion(&self, session_id: &str) -> Result<Option<Completion>, ReadError> {
        let mut cursor: Option<String> = None;
        let mut cursors = HashSet::new();
        let mut idle_id = None;
        let mut final_reply = None;
        loop {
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
                let kind = raw
                    .get("type")
                    .and_then(Value::as_str)
                    .ok_or(ReadError::InconsistentReply)?;
                match kind {
                    "idle" if idle_id.is_none() => {
                        if raw.get("outcome").and_then(Value::as_str) != Some("succeeded") {
                            return Ok(None);
                        }
                        let id = raw
                            .get("id")
                            .and_then(Value::as_str)
                            .filter(|id| valid_identifier(id, "msg_"))
                            .ok_or(ReadError::InconsistentReply)?;
                        idle_id = Some(id.to_owned());
                    }
                    "idle" | "user" => return Ok(None),
                    "assistant" if idle_id.is_none() => return Ok(None),
                    "assistant" if final_reply.is_none() => {
                        let message: Message = serde_json::from_value(raw)
                            .map_err(|_| ReadError::InconsistentReply)?;
                        // Only the last assistant in this turn can be the final answer.
                        let TimelineEntry::FinalReply(reply) = message.into_entry() else {
                            return Ok(None);
                        };
                        if !valid_identifier(&reply.message_id, "msg_")
                            || reply.text.trim().is_empty()
                        {
                            return Ok(None);
                        }
                        final_reply = Some(reply);
                    }
                    _ => {}
                }
                if let (Some(idle), Some(reply)) = (&idle_id, &final_reply) {
                    return Ok(Some(Completion {
                        idle_message_id: idle.clone(),
                        message_id: reply.message_id.clone(),
                        text: reply.text.clone(),
                    }));
                }
            }
            match page.cursor.next {
                Some(next) if cursors.insert(next.clone()) => cursor = Some(next),
                Some(_) => return Err(ReadError::RepeatedCursor),
                None => return Ok(None),
            }
        }
    }
}
