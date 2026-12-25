//! Move owned SQL projections into the inward-owned query model without serializing.
use crate::{
    consumers as wire,
    integrations::{events, project_context, questions},
};
use ainbox_application::consumers::inbox::projection as query;

pub(crate) fn entry(value: wire::ConsumerInboxEntry) -> query::ConsumerInboxEntry {
    query::ConsumerInboxEntry {
        id: value.id,
        source: query::InboxSource {
            id: value.source.id,
            name: value.source.name,
        },
        title: value.title,
        message: value.message,
        source_ref: value.source_ref.map(|r| query::SourceReference {
            project_id: r.project_id,
            session_id: r.session_id,
            execution_id: r.execution_id,
            message_id: r.message_id,
            request_id: r.request_id,
        }),
        created_at_millis: value.created_at_millis,
        read_at_millis: value.read_at_millis,
        state: match value.state {
            wire::ConsumerItemState::Active => query::ConsumerItemState::Active,
            wire::ConsumerItemState::Inactive => query::ConsumerItemState::Inactive,
        },
        can_mark_read: value.can_mark_read,
        question: value.question.map(|q| query::Question {
            fields: q.fields.into_iter().map(field).collect(),
        }),
        completion: value
            .completion
            .map(|events::Completion {}| query::Completion {}),
        session_title: value.session_title,
        project_context: value.project_context.map(
            |project_context::ProjectContext { title, icon_text }| query::ProjectContext {
                title,
                icon_text,
            },
        ),
        available_actions: value
            .available_actions
            .into_iter()
            .map(|action| match action {
                wire::actions::ActionKind::NewTask => query::ActionKind::NewTask,
                wire::actions::ActionKind::AnswerQuestion => query::ActionKind::AnswerQuestion,
            })
            .collect(),
    }
}

fn option(value: questions::QuestionOption) -> query::QuestionOption {
    query::QuestionOption {
        value: value.value,
        label: value.label,
        description: value.description,
    }
}

fn field(value: questions::QuestionField) -> query::QuestionField {
    match value {
        questions::QuestionField::Text {
            key,
            title,
            description,
            required,
        } => query::QuestionField::Text {
            key,
            title,
            description,
            required,
        },
        questions::QuestionField::SingleChoice {
            key,
            title,
            description,
            required,
            options,
            allow_custom,
        } => query::QuestionField::SingleChoice {
            key,
            title,
            description,
            required,
            options: options.into_iter().map(option).collect(),
            allow_custom,
        },
        questions::QuestionField::MultipleChoice {
            key,
            title,
            description,
            required,
            options,
            allow_custom,
        } => query::QuestionField::MultipleChoice {
            key,
            title,
            description,
            required,
            options: options.into_iter().map(option).collect(),
            allow_custom,
        },
    }
}
