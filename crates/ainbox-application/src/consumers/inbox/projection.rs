//! Pure Consumer query snapshots, not publication validation or executable source actions.
//! Fields reflect the current Consumer read scenario; serialization remains in the API.
pub struct ConsumerInboxPage {
    pub items: Vec<ConsumerInboxEntry>,
    pub next_after: Option<i64>,
}

pub struct ConsumerInboxEntry {
    pub id: i64,
    pub source: InboxSource,
    pub title: String,
    pub message: String,
    pub source_ref: Option<SourceReference>,
    pub created_at_millis: i64,
    pub read_at_millis: Option<i64>,
    pub state: ConsumerItemState,
    pub can_mark_read: bool,
    pub question: Option<Question>,
    pub completion: Option<Completion>,
    pub session_title: Option<String>,
    pub project_context: Option<ProjectContext>,
    pub available_actions: Vec<ActionKind>,
}

pub struct InboxSource {
    pub id: i64,
    pub name: String,
}

pub use ainbox_domain::source::SourceReference;

pub enum ConsumerItemState {
    Active,
    Inactive,
}

pub struct Question {
    pub fields: Vec<QuestionField>,
}

pub enum QuestionField {
    Text {
        key: String,
        title: String,
        description: Option<String>,
        required: bool,
    },
    SingleChoice {
        key: String,
        title: String,
        description: Option<String>,
        required: bool,
        options: Vec<QuestionOption>,
        allow_custom: bool,
    },
    MultipleChoice {
        key: String,
        title: String,
        description: Option<String>,
        required: bool,
        options: Vec<QuestionOption>,
        allow_custom: bool,
    },
}

pub struct QuestionOption {
    pub value: String,
    pub label: String,
    pub description: Option<String>,
}

pub struct Completion {}

pub struct ProjectContext {
    pub title: String,
    pub icon_text: Option<String>,
}

pub use ainbox_domain::consumers::actions::ActionKind;
