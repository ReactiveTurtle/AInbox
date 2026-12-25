//! Borrowed outward serialization: no owned copy of the bounded action payload.
use ainbox_application::dispatch::DispatchJob;
use ainbox_domain::{
    consumers::actions::{AnswerValue, ConsumerActionDraft},
    source::SourceReference,
};
use serde::{Serialize, Serializer, ser::SerializeMap};
use std::collections::BTreeMap;

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
enum Action<'a> {
    NewTask { text: &'a str },
    AnswerQuestion { answer: Answers<'a> },
}

struct Answers<'a>(&'a BTreeMap<String, AnswerValue>);
impl Serialize for Answers<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        for (key, value) in self.0 {
            match value {
                AnswerValue::Text(text) => map.serialize_entry(key, text)?,
                AnswerValue::Multiple(values) => map.serialize_entry(key, values)?,
            }
        }
        map.end()
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Source<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    project_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    session_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    execution_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    message_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    request_id: Option<&'a str>,
}
impl<'a> From<&'a SourceReference> for Source<'a> {
    fn from(reference: &'a SourceReference) -> Self {
        Self {
            project_id: reference.project_id.as_deref(),
            session_id: reference.session_id.as_deref(),
            execution_id: reference.execution_id.as_deref(),
            message_id: reference.message_id.as_deref(),
            request_id: reference.request_id.as_deref(),
        }
    }
}

pub(super) fn body(job: &DispatchJob) -> Result<serde_json::Value, serde_json::Error> {
    let action = match &job.action {
        ConsumerActionDraft::NewTask { text, .. } => Action::NewTask { text },
        ConsumerActionDraft::AnswerQuestion { answer, .. } => Action::AnswerQuestion {
            answer: Answers(answer),
        },
    };
    let action = serde_json::to_value(action)?;
    Ok(
        serde_json::json!({"dispatchId":job.dispatch_id,"externalId":job.external_id,"sourceRef":Source::from(&job.source_ref),"action":action}),
    )
}
