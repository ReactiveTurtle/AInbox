//! Compatibility paths; canonical dispatch ports and orchestration are Application-owned.
use serde::Serialize;

mod coordinator;
pub use crate::infrastructure::producer_dispatch::ActionDispatcher;
pub use ainbox_application::dispatch::{
    ActionDispatchRepository, DispatchJob, DispatchUnavailable, ProducerActionTransport,
};
pub use coordinator::DispatchCoordinator;

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DispatchReport {
    pub posted: usize,
    pub reconciled: usize,
    pub unknown: usize,
    pub rejected_before_send: usize,
}

impl From<ainbox_application::dispatch::DispatchReport> for DispatchReport {
    fn from(report: ainbox_application::dispatch::DispatchReport) -> Self {
        Self {
            posted: report.posted,
            reconciled: report.reconciled,
            unknown: report.unknown,
            rejected_before_send: report.rejected_before_send,
        }
    }
}
