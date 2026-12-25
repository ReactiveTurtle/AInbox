//! Consumer row decoding, including optional source-neutral presentation snapshots.
use crate::{
    consumers::{ConsumerInboxEntry, ConsumerItemState, InboxSource, actions::ActionKind},
    integrations::{
        events::{Completion, SourceReference},
        questions::Question,
    },
};
use rusqlite::Row;

fn json<T: serde::de::DeserializeOwned>(
    row: &Row<'_>,
    column: &str,
) -> rusqlite::Result<Option<T>> {
    row.get::<_, Option<String>>(column)?
        .map(|value| {
            serde_json::from_str(&value).map_err(|error| {
                rusqlite::Error::FromSqlConversionFailure(
                    row.as_ref().column_index(column).unwrap_or(0),
                    rusqlite::types::Type::Text,
                    Box::new(error),
                )
            })
        })
        .transpose()
}

pub(super) fn decode(row: &Row<'_>) -> rusqlite::Result<ConsumerInboxEntry> {
    let question: Option<Question> = json(row, "question")?;
    let source_ref = if let Some(reference) = json::<SourceReference>(row, "source_ref")? {
        Some(reference)
    } else {
        let session_id: Option<String> = row.get("session_id")?;
        let message_id: Option<String> = row.get("completion_message_id")?;
        (session_id.is_some() || message_id.is_some()).then_some(SourceReference {
            session_id,
            message_id,
            ..Default::default()
        })
    };
    let active: bool = row.get("active")?;
    let completion = row
        .get::<_, Option<bool>>("completion")?
        .filter(|value| *value)
        .map(|_| Completion {});
    let mut available_actions = Vec::new();
    if active && row.get::<_, bool>("action_ready")? {
        if completion.is_some() && row.get::<_, bool>("can_create_task")? {
            available_actions.push(ActionKind::NewTask);
        }
        if question.is_some() && row.get::<_, bool>("can_answer_questions")? {
            available_actions.push(ActionKind::AnswerQuestion);
        }
    }
    Ok(ConsumerInboxEntry {
        id: row.get("id")?,
        source: InboxSource {
            id: row.get("source_id")?,
            name: row.get("source_name")?,
        },
        title: row.get("title")?,
        message: row.get("message")?,
        source_ref,
        created_at_millis: row.get("created_at_millis")?,
        read_at_millis: row.get("read_at_millis")?,
        state: if active {
            ConsumerItemState::Active
        } else {
            ConsumerItemState::Inactive
        },
        can_mark_read: row.get("can_mark_read")?,
        question,
        completion,
        session_title: row.get("session_title")?,
        project_context: json(row, "project_context")?,
        available_actions,
    })
}
