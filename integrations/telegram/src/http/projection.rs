use crate::Entry;
use serde_json::Value;

pub(super) fn valid_entry(entry: &Entry, after: i64) -> bool {
    let reference_text = |key: &str| {
        entry
            .source_ref
            .as_ref()
            .and_then(|reference| reference.get(key))
            .and_then(Value::as_str)
            .is_some_and(|text| !text.is_empty())
    };
    entry.read_at_millis.is_none_or(|timestamp| timestamp > 0)
        && entry.id > after
        && entry.source.id > 0
        && entry.created_at_millis > 0
        && !entry.title.trim().is_empty()
        && entry.title.chars().count() <= 240
        && !entry.title.chars().any(char::is_control)
        && !entry.message.trim().is_empty()
        && !entry.message.contains('\0')
        && entry.message.len() <= 1024 * 1024
        && entry.source.name.len() <= 1024
        && entry.source_ref.as_ref().is_none_or(Value::is_object)
        && entry.question.as_ref().is_none_or(|question| {
            question.valid()
                && entry.completion.is_none()
                && reference_text("sessionId")
                && reference_text("requestId")
        })
        && entry.session_title.as_ref().is_none_or(|title| {
            !title.trim().is_empty()
                && title.chars().count() <= 240
                && !title.chars().any(char::is_control)
        })
        && entry
            .project_context
            .as_ref()
            .is_none_or(|context| context.valid() && reference_text("projectId"))
        && (entry.completion.is_none()
            || (entry.question.is_none()
                && reference_text("sessionId")
                && reference_text("messageId")
                && entry.source_ref.as_ref().is_some_and(|reference| {
                    reference.get("requestId").is_none_or(Value::is_null)
                })))
}
