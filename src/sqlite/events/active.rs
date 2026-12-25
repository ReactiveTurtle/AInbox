//! Active immutable snapshot admission inside the lifecycle owner's existing transaction.
use super::{Previous, insert_notification};
use crate::{
    inbox::NotificationDraft,
    integrations::{
        events::{IntegrationEvent, SourceReference},
        project_context::ProjectContext,
        questions::Question,
    },
    service::ServiceError,
};
use rusqlite::{Connection, params};

fn decode<T: serde::de::DeserializeOwned>(value: Option<&str>) -> Result<Option<T>, ServiceError> {
    value
        .map(serde_json::from_str)
        .transpose()
        .map_err(|_| ServiceError::Unavailable)
}
fn encode<T: serde::Serialize>(value: Option<&T>) -> Result<Option<String>, ServiceError> {
    value
        .map(serde_json::to_string)
        .transpose()
        .map_err(|_| ServiceError::Unavailable)
}
pub(super) fn admit(
    tx: &Connection,
    publisher: i64,
    event: IntegrationEvent,
    previous: Option<&Previous>,
    timestamp: i64,
) -> Result<bool, ServiceError> {
    let IntegrationEvent::Active {
        external_id,
        title,
        message,
        source_ref,
        question,
        completion,
        session_title,
        project_context,
    } = event
    else {
        return Err(ServiceError::Unavailable);
    };
    if let Some(saved) = previous.filter(|saved| saved.notification.is_some()) {
        let saved_source: Option<SourceReference> = decode(saved.source.as_deref())?;
        let saved_question: Option<Question> = decode(saved.question.as_deref())?;
        let saved_project: Option<ProjectContext> = decode(saved.project_context.as_deref())?;
        if saved.title.as_ref().ok_or(ServiceError::Unavailable)? != &title
            || saved.message.as_ref().ok_or(ServiceError::Unavailable)? != &message
            || saved_source.as_ref() != source_ref.as_deref()
            || saved_question != question
            || saved.completion != completion.is_some()
            || saved.session_title != session_title
            || saved_project != project_context
        {
            return Err(ServiceError::Conflict);
        }
        return Ok(false);
    }
    let source_json = encode(source_ref.as_ref())?;
    let question_json = encode(question.as_ref())?;
    let project_json = encode(project_context.as_ref())?;
    let draft = NotificationDraft {
        external_id: external_id.clone(),
        title,
        message,
        session_id: source_ref
            .as_ref()
            .and_then(|reference| reference.session_id.clone()),
    };
    let id = insert_notification(
        tx,
        publisher,
        &draft,
        timestamp,
        previous.and_then(|saved| saved.obsolete_at),
    )?;
    if previous.is_none() {
        tx.execute("INSERT INTO integration_items(publisher_id,external_id,notification_id,source_ref,created_at_millis,question,completion,session_title,project_context) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",params![publisher,external_id,id,source_json,timestamp,question_json,completion.is_some(),session_title,project_json]).map_err(super::unavailable)?;
    } else {
        // Late active fills a tombstone without making it active or creating delivery/actions.
        tx.execute("UPDATE integration_items SET notification_id=?3,source_ref=?4,question=?5,completion=?6,session_title=?7,project_context=?8 WHERE publisher_id=?1 AND external_id=?2",params![publisher,external_id,id,source_json,question_json,completion.is_some(),session_title,project_json]).map_err(super::unavailable)?;
    }
    Ok(true)
}
