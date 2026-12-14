//! Pure selection of the last successful execution's user-facing reply.

#[derive(Debug, PartialEq, Eq)]
pub struct LatestReply {
    pub message_id: String,
    pub text: String,
}

pub(crate) enum ExecutionOutcome {
    Succeeded,
    Failed,
    Interrupted,
    Unknown,
}

pub(crate) enum TimelineEntry {
    ExecutionFinished(ExecutionOutcome),
    FinalReply(LatestReply),
    UserInput,
    Other,
}

#[derive(Default)]
pub(crate) struct ReplySelector {
    state: SelectorState,
}

#[derive(Default)]
enum SelectorState {
    #[default]
    LookingForSuccess,
    InSuccessfulExecution,
    Finished(Option<LatestReply>),
}

impl ReplySelector {
    /// Entries must arrive in newest-first order, including across pages.
    pub(crate) fn push(&mut self, entry: TimelineEntry) {
        match (&self.state, entry) {
            (
                SelectorState::LookingForSuccess,
                TimelineEntry::ExecutionFinished(ExecutionOutcome::Succeeded),
            ) => self.state = SelectorState::InSuccessfulExecution,
            (SelectorState::InSuccessfulExecution, TimelineEntry::FinalReply(reply)) => {
                let has_text = !reply.text.trim().is_empty();
                self.state = SelectorState::Finished(has_text.then_some(reply));
            }
            (
                SelectorState::InSuccessfulExecution,
                TimelineEntry::ExecutionFinished(_) | TimelineEntry::UserInput,
            ) => self.state = SelectorState::Finished(None),
            _ => {}
        }
    }

    pub(crate) fn is_finished(&self) -> bool {
        matches!(self.state, SelectorState::Finished(_))
    }

    pub(crate) fn into_reply(self) -> Option<LatestReply> {
        match self.state {
            SelectorState::Finished(reply) => reply,
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply(id: &str, text: &str) -> TimelineEntry {
        TimelineEntry::FinalReply(LatestReply {
            message_id: id.into(),
            text: text.into(),
        })
    }

    fn select(entries: impl IntoIterator<Item = TimelineEntry>) -> Option<LatestReply> {
        let mut selector = ReplySelector::default();
        for entry in entries {
            selector.push(entry);
            if selector.is_finished() {
                break;
            }
        }
        selector.into_reply()
    }

    #[test]
    fn returns_text_from_latest_successful_execution() {
        assert_eq!(
            select([
                TimelineEntry::ExecutionFinished(ExecutionOutcome::Succeeded),
                reply("msg_final", "Implemented and checked.\nAll done."),
                TimelineEntry::UserInput,
            ]),
            Some(LatestReply {
                message_id: "msg_final".into(),
                text: "Implemented and checked.\nAll done.".into(),
            })
        );
    }

    #[test]
    fn ignores_new_running_or_failed_work() {
        assert_eq!(
            select([
                reply("msg_running", "Not a finished execution"),
                TimelineEntry::ExecutionFinished(ExecutionOutcome::Failed),
                reply("msg_failed", "Failed execution output"),
                TimelineEntry::ExecutionFinished(ExecutionOutcome::Interrupted),
                TimelineEntry::Other,
                TimelineEntry::ExecutionFinished(ExecutionOutcome::Succeeded),
                reply("msg_previous", "Last successful result"),
            ]),
            Some(LatestReply {
                message_id: "msg_previous".into(),
                text: "Last successful result".into(),
            })
        );
    }

    #[test]
    fn does_not_treat_a_final_message_without_execution_success_as_a_result() {
        assert!(select([reply("msg_waiting", "No success marker yet")]).is_none());
    }

    #[test]
    fn does_not_borrow_text_from_an_older_execution() {
        assert!(
            select([
                TimelineEntry::ExecutionFinished(ExecutionOutcome::Succeeded),
                TimelineEntry::Other,
                TimelineEntry::ExecutionFinished(ExecutionOutcome::Succeeded),
                reply("msg_old", "Belongs to another execution"),
            ])
            .is_none()
        );
    }

    #[test]
    fn does_not_cross_the_user_input_boundary() {
        assert!(
            select([
                TimelineEntry::ExecutionFinished(ExecutionOutcome::Succeeded),
                TimelineEntry::UserInput,
                reply("msg_old", "Before this execution"),
            ])
            .is_none()
        );
    }

    #[test]
    fn does_not_replace_an_empty_final_answer_with_older_text() {
        assert!(
            select([
                TimelineEntry::ExecutionFinished(ExecutionOutcome::Succeeded),
                reply("msg_empty", " \n "),
                reply("msg_old", "Older text"),
            ])
            .is_none()
        );
    }
}
