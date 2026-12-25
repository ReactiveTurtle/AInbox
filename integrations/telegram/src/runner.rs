//! One sequential worker, explicit local lifetime, no reenrollment or hidden fallback.
use crate::{Adapter, Error, Status, TickReport, stopping};
use serde::Serialize;
use std::time::Duration;
use tokio::sync::watch;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunEvent {
    pub report: Option<TickReport>,
    pub status: Option<Status>,
    pub error: Option<Error>,
}

fn retryable(error: Error) -> bool {
    matches!(
        error,
        Error::Unavailable | Error::InvalidResponse | Error::RateLimited(_)
    )
}

/// Stop is observed between I/O calls; a started HTTP call is never cancelled as if unsent.
pub async fn run_until(
    adapter: &mut Adapter,
    mut stop: watch::Receiver<bool>,
    mut emit: impl FnMut(&RunEvent) -> Result<(), Error>,
) -> Result<(), Error> {
    let mut backoff = Duration::from_secs(2);
    while !stopping(Some(&stop)) {
        let result = adapter.cycle(Some(&stop)).await;
        let status = adapter.status().await;
        let error = result
            .as_ref()
            .err()
            .copied()
            .or(status.as_ref().err().copied());
        let event = RunEvent {
            report: result.ok(),
            status: status.ok(),
            error,
        };
        emit(&event)?;
        if let Some(error) = error
            && !retryable(error)
        {
            return Err(error);
        }
        if stopping(Some(&stop)) {
            break;
        }
        let mut wait = if error.is_some() {
            let wait = backoff;
            backoff = (backoff * 2).min(Duration::from_secs(60));
            wait
        } else {
            backoff = Duration::from_secs(2);
            Duration::from_secs(2)
        };
        if error.is_none()
            && let Some(deadline) = adapter.journal.next_question_message_deadline().await?
        {
            let remaining = deadline.saturating_sub(crate::now_millis()?).max(0) as u64;
            wait = wait.min(Duration::from_millis(remaining));
        }
        tokio::select! {
            _=tokio::time::sleep(wait)=>{},
            _=stop.changed()=>{},
        }
    }
    Ok(())
}
