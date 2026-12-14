//! Source observations, not user-authored notification commands.

#[derive(Clone, Debug)]
pub struct SessionObservation {
    pub session_id: String,
    pub revision: i64,
    pub created_by_todograph: bool,
    pub completion: Option<Completion>,
}

#[derive(Clone, Debug)]
pub struct Completion {
    pub idle_message_id: String,
    pub message_id: String,
    pub text: String,
}
