//! The existing wire types own all serde/schema/omission behavior.
use crate::{
    consumers as wire,
    integrations::{events, project_context, questions},
};
use ainbox_application::consumers::inbox::projection as query;

pub(super) fn entry(value: query::ConsumerInboxEntry) -> wire::ConsumerInboxEntry {
    wire::ConsumerInboxEntry {
        id: value.id,
        source: wire::InboxSource {
            id: value.source.id,
            name: value.source.name,
        },
        title: value.title,
        message: value.message,
        source_ref: value.source_ref.map(|r| events::SourceReference {
            project_id: r.project_id,
            session_id: r.session_id,
            execution_id: r.execution_id,
            message_id: r.message_id,
            request_id: r.request_id,
        }),
        created_at_millis: value.created_at_millis,
        read_at_millis: value.read_at_millis,
        state: match value.state {
            query::ConsumerItemState::Active => wire::ConsumerItemState::Active,
            query::ConsumerItemState::Inactive => wire::ConsumerItemState::Inactive,
        },
        can_mark_read: value.can_mark_read,
        question: value.question.map(|q| questions::Question {
            fields: q.fields.into_iter().map(field).collect(),
        }),
        completion: value
            .completion
            .map(|query::Completion {}| events::Completion {}),
        session_title: value.session_title,
        project_context: value
            .project_context
            .map(
                |query::ProjectContext { title, icon_text }| project_context::ProjectContext {
                    title,
                    icon_text,
                },
            ),
        available_actions: value
            .available_actions
            .into_iter()
            .map(|action| match action {
                query::ActionKind::NewTask => wire::actions::ActionKind::NewTask,
                query::ActionKind::AnswerQuestion => wire::actions::ActionKind::AnswerQuestion,
            })
            .collect(),
    }
}

fn option(value: query::QuestionOption) -> questions::QuestionOption {
    questions::QuestionOption {
        value: value.value,
        label: value.label,
        description: value.description,
    }
}

fn field(value: query::QuestionField) -> questions::QuestionField {
    match value {
        query::QuestionField::Text {
            key,
            title,
            description,
            required,
        } => questions::QuestionField::Text {
            key,
            title,
            description,
            required,
        },
        query::QuestionField::SingleChoice {
            key,
            title,
            description,
            required,
            options,
            allow_custom,
        } => questions::QuestionField::SingleChoice {
            key,
            title,
            description,
            required,
            options: options.into_iter().map(option).collect(),
            allow_custom,
        },
        query::QuestionField::MultipleChoice {
            key,
            title,
            description,
            required,
            options,
            allow_custom,
        } => questions::QuestionField::MultipleChoice {
            key,
            title,
            description,
            required,
            options: options.into_iter().map(option).collect(),
            allow_custom,
        },
    }
}

#[cfg(test)]
mod tests;
