//! Live-only completion subscription. No automatic reconnect or latest fallback.

use std::{mem, time::Duration};

use eventsource_stream::{Event, Eventsource};
use futures_util::{StreamExt, stream::BoxStream};
use reqwest::header::{ACCEPT, CONTENT_TYPE};
use serde::Deserialize;

use crate::latest_reply::{LatestReply, TimelineEntry};

use super::{Message, OpenCodeClient, ReadError, valid_identifier, validate_session_id};

const EVENT_TYPES: [&str; 6] = [
    "session.execution.started",
    "session.step.started",
    "session.step.ended",
    "session.execution.succeeded",
    "session.execution.failed",
    "session.execution.interrupted",
];

#[derive(Debug)]
pub struct CompletedExecution {
    pub event_id: String,
    pub reply: Option<LatestReply>,
}

pub struct CompletionSubscription<'client> {
    client: &'client OpenCodeClient,
    session_id: String,
    events: BoxStream<'static, Result<Event, ReadError>>,
    tracker: CompletionTracker,
    diagnostics: bool,
}

impl OpenCodeClient {
    /// Returns only after receiving the initial server.connected marker.
    pub async fn subscribe_completions(
        &self,
        session_id: &str,
    ) -> Result<CompletionSubscription<'_>, ReadError> {
        validate_session_id(session_id)?;
        self.check_version().await?;
        let session: SessionEnvelope = self
            .get_json(self.url(&format!("api/session/{session_id}"))?)
            .await?;
        if session.data.id != session_id {
            return Err(ReadError::InconsistentReply);
        }

        let mut url = self.url("api/event")?;
        url.query_pairs_mut()
            .extend_pairs(EVENT_TYPES.map(|kind| ("types", kind)));
        // Bound setup, not the lifetime of a healthy, potentially idle SSE body.
        let response = tokio::time::timeout(
            Duration::from_secs(15),
            self.request(url).header(ACCEPT, "text/event-stream").send(),
        )
        .await
        .map_err(|_| ReadError::EventSetupTimeout)?
        .map_err(ReadError::Transport)?;
        if !response.status().is_success() {
            return Err(ReadError::Http(response.status()));
        }
        let content_type = response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.split(';').next())
            .unwrap_or("");
        if !content_type
            .trim()
            .eq_ignore_ascii_case("text/event-stream")
        {
            return Err(ReadError::InvalidEventStream);
        }

        let mut events = response
            .bytes_stream()
            .eventsource()
            .map(|result| result.map_err(|_| ReadError::InvalidEventStream))
            .boxed();
        let initial = tokio::time::timeout(Duration::from_secs(15), events.next())
            .await
            .map_err(|_| ReadError::EventSetupTimeout)?
            .ok_or(ReadError::StreamClosed)??;
        if !matches!(parse_frame(initial)?.body, Body::Connected) {
            return Err(ReadError::InvalidEventStream);
        }
        Ok(CompletionSubscription {
            client: self,
            session_id: session_id.into(),
            events,
            tracker: CompletionTracker::default(),
            diagnostics: false,
        })
    }
}

impl CompletionSubscription<'_> {
    /// Log only static event kinds and sequence numbers, never raw frames or text.
    pub fn enable_diagnostics(&mut self) {
        self.diagnostics = true;
    }

    pub async fn next_reply(&mut self) -> Result<CompletedExecution, ReadError> {
        while let Some(event) = self.events.next().await {
            let frame = parse_frame(event?)?;
            if self.diagnostics
                && let Some(line) = frame.diagnostic_line(&self.session_id)
            {
                eprintln!("{line}");
            }
            if let Some(completion) = self.tracker.apply(&self.session_id, frame)? {
                let reply = if let Some(message_id) = completion.message_id {
                    let envelope: MessageEnvelope = self
                        .client
                        .get_json(self.client.url(&format!(
                            "api/session/{}/message/{message_id}",
                            self.session_id
                        ))?)
                        .await?;
                    match envelope.data.into_entry() {
                        TimelineEntry::FinalReply(reply) if reply.message_id == message_id => {
                            (!reply.text.trim().is_empty()).then_some(reply)
                        }
                        _ => return Err(ReadError::InconsistentReply),
                    }
                } else {
                    None
                };
                return Ok(CompletedExecution {
                    event_id: completion.event_id,
                    reply,
                });
            }
        }
        Err(ReadError::StreamClosed)
    }
}

fn parse_frame(event: Event) -> Result<Frame, ReadError> {
    if event.event == "effect/http-api/stream/failure" {
        return Err(ReadError::InvalidEventStream);
    }
    // Never include the raw event or JSON error (which may contain private data).
    serde_json::from_str(&event.data).map_err(|_| ReadError::InvalidEventStream)
}

#[derive(Deserialize)]
struct SessionEnvelope {
    data: SessionIdentity,
}

#[derive(Deserialize)]
struct SessionIdentity {
    id: String,
}

#[derive(Deserialize)]
struct MessageEnvelope {
    data: Message,
}

#[derive(Deserialize)]
struct Frame {
    id: Option<String>,
    durable: Option<Durable>,
    #[serde(flatten)]
    body: Body,
}

impl Frame {
    fn diagnostic_line(&self, session_id: &str) -> Option<String> {
        if self.body.session_id() != Some(session_id) {
            return None;
        }
        let kind = match &self.body {
            Body::Started { .. } => "session.execution.started",
            Body::StepStarted { .. } => "session.step.started",
            Body::StepEnded { .. } => "session.step.ended",
            Body::Succeeded { .. } => "session.execution.succeeded",
            Body::Failed { .. } => "session.execution.failed",
            Body::Interrupted { .. } => "session.execution.interrupted",
            Body::Connected | Body::Other => return None,
        };
        let seq = self
            .durable
            .as_ref()
            .map_or_else(|| "missing".into(), |durable| durable.seq.to_string());
        Some(format!("AInbox event: type={kind} seq={seq}"))
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Durable {
    #[serde(rename = "aggregateID")]
    aggregate_id: String,
    seq: u64,
}

#[derive(Deserialize)]
#[serde(tag = "type")]
enum Body {
    #[serde(rename = "server.connected")]
    Connected,
    #[serde(rename = "session.execution.started")]
    Started { data: SessionData },
    #[serde(rename = "session.step.started")]
    StepStarted { data: SessionData },
    #[serde(rename = "session.step.ended")]
    StepEnded { data: StepEndedData },
    #[serde(rename = "session.execution.succeeded")]
    Succeeded { data: SessionData },
    #[serde(rename = "session.execution.failed")]
    Failed { data: SessionData },
    #[serde(rename = "session.execution.interrupted")]
    Interrupted { data: SessionData },
    #[serde(other)]
    Other,
}

impl Body {
    fn session_id(&self) -> Option<&str> {
        match self {
            Self::Started { data }
            | Self::StepStarted { data }
            | Self::Succeeded { data }
            | Self::Failed { data }
            | Self::Interrupted { data } => Some(&data.session_id),
            Self::StepEnded { data } => Some(&data.session_id),
            Self::Connected | Self::Other => None,
        }
    }
}

#[derive(Deserialize)]
struct SessionData {
    #[serde(rename = "sessionID")]
    session_id: String,
}

#[derive(Deserialize)]
struct StepEndedData {
    #[serde(rename = "sessionID")]
    session_id: String,
    #[serde(rename = "assistantMessageID")]
    message_id: String,
    finish: String,
}

#[derive(Debug, PartialEq, Eq)]
struct CompletionSignal {
    event_id: String,
    message_id: Option<String>,
}

#[derive(Default)]
struct CompletionTracker {
    last_seq: Option<u64>,
    final_step: FinalStep,
}

#[derive(Default)]
enum FinalStep {
    #[default]
    Missing,
    Unsupported,
    Ready(String),
}

impl CompletionTracker {
    fn apply(
        &mut self,
        session_id: &str,
        frame: Frame,
    ) -> Result<Option<CompletionSignal>, ReadError> {
        if matches!(frame.body, Body::Connected) {
            return Err(ReadError::InvalidEventStream);
        }
        if frame.body.session_id() != Some(session_id) {
            return Ok(None);
        }
        let durable = frame.durable.ok_or(ReadError::InvalidEventStream)?;
        let id = frame.id.ok_or(ReadError::InvalidEventStream)?;
        if durable.aggregate_id != session_id || !valid_identifier(&id, "evt_") {
            return Err(ReadError::InvalidEventStream);
        }
        if self.last_seq.is_some_and(|seq| durable.seq <= seq) {
            return Ok(None);
        }
        self.last_seq = Some(durable.seq);
        match frame.body {
            Body::Started { .. }
            | Body::StepStarted { .. }
            | Body::Failed { .. }
            | Body::Interrupted { .. } => {
                self.final_step = FinalStep::Missing;
            }
            Body::StepEnded { data } => {
                if !valid_identifier(&data.message_id, "msg_") {
                    return Err(ReadError::InvalidEventStream);
                }
                self.final_step = if data.finish == "stop" {
                    FinalStep::Ready(data.message_id)
                } else {
                    FinalStep::Unsupported
                };
            }
            Body::Succeeded { .. } => {
                let message_id = match mem::take(&mut self.final_step) {
                    FinalStep::Missing => return Err(ReadError::MissingCompletionContext),
                    FinalStep::Unsupported => None,
                    FinalStep::Ready(id) => Some(id),
                };
                return Ok(Some(CompletionSignal {
                    event_id: id,
                    message_id,
                }));
            }
            Body::Connected | Body::Other => return Err(ReadError::InvalidEventStream),
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn frame(kind: &str, seq: u64, extra: serde_json::Value) -> Frame {
        let mut data = json!({"sessionID": "ses_selected"});
        data.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        serde_json::from_value(json!({
            "type": kind, "id": format!("evt_{seq}"),
            "durable": {"aggregateID": "ses_selected", "seq": seq}, "data": data
        }))
        .unwrap()
    }

    #[test]
    fn links_completion_to_the_observed_final_step_not_to_latest() {
        let mut tracker = CompletionTracker::default();
        tracker
            .apply(
                "ses_selected",
                frame("session.execution.started", 1, json!({})),
            )
            .unwrap();
        tracker
            .apply(
                "ses_selected",
                frame(
                    "session.step.ended",
                    2,
                    json!({"assistantMessageID": "msg_final", "finish": "stop"}),
                ),
            )
            .unwrap();
        assert_eq!(
            tracker
                .apply(
                    "ses_selected",
                    frame("session.execution.succeeded", 3, json!({}))
                )
                .unwrap(),
            Some(CompletionSignal {
                event_id: "evt_3".into(),
                message_id: Some("msg_final".into())
            })
        );
    }

    #[test]
    fn fails_closed_if_the_final_step_was_missed() {
        let mut tracker = CompletionTracker::default();
        assert!(matches!(
            tracker.apply(
                "ses_selected",
                frame("session.execution.succeeded", 3, json!({}))
            ),
            Err(ReadError::MissingCompletionContext)
        ));
    }

    #[test]
    fn diagnostics_omit_message_ids_payloads_and_foreign_sessions() {
        let frame = frame(
            "session.step.ended",
            12,
            json!({
                "assistantMessageID":"msg_private", "finish":"stop", "private":"DO_NOT_LOG"
            }),
        );
        assert_eq!(
            frame.diagnostic_line("ses_selected").as_deref(),
            Some("AInbox event: type=session.step.ended seq=12")
        );
        assert!(frame.diagnostic_line("ses_other").is_none());
    }
}
