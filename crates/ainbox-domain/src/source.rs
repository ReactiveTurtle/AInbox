//! Addressed source identity shared by read snapshots and addressed dispatch.
//! Publication validation remains at the existing source boundary.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SourceReference {
    pub project_id: Option<String>,
    pub session_id: Option<String>,
    pub execution_id: Option<String>,
    pub message_id: Option<String>,
    pub request_id: Option<String>,
}
