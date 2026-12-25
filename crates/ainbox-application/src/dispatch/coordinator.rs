use super::{
    ActionDispatchRepository, DispatchCredentials, DispatchJob, DispatchReport,
    DispatchUnavailable, ProducerActionTransport,
};
use ainbox_domain::consumers::actions::ActionState;

pub struct DispatchCoordinator<
    R: ActionDispatchRepository,
    C: DispatchCredentials,
    T: ProducerActionTransport,
> {
    repository: R,
    credentials: C,
    transport: T,
    reconcile_after: i64,
}

impl<R: ActionDispatchRepository, C: DispatchCredentials, T: ProducerActionTransport>
    DispatchCoordinator<R, C, T>
{
    pub fn new(repository: R, credentials: C, transport: T) -> Self {
        Self {
            repository,
            credentials,
            transport,
            reconcile_after: 0,
        }
    }
    pub async fn recover(&self) -> Result<(), DispatchUnavailable> {
        self.repository.recover_action_dispatch().await
    }
    fn credential(&self, job: &DispatchJob) -> Result<String, DispatchUnavailable> {
        self.transport.validate_binding(job)?;
        self.credentials.resolve(job)
    }
    pub async fn tick(&mut self) -> Result<DispatchReport, DispatchUnavailable> {
        let mut report = DispatchReport::default();
        // At most one GET and one fresh POST per pass, without mutation replay.
        if let Some(job) = self
            .repository
            .started_action_job(self.reconcile_after)
            .await?
        {
            self.reconcile_after = job.ordinal;
            if let Ok(key) = self.credential(&job) {
                let state = self
                    .transport
                    .reconcile(&job, &key)
                    .await
                    .unwrap_or(ActionState::Unknown);
                self.repository
                    .finish_action_dispatch(&job.dispatch_id, state)
                    .await?;
                report.reconciled += 1;
                if state == ActionState::Unknown {
                    report.unknown += 1;
                }
            } else {
                self.repository
                    .finish_action_dispatch(&job.dispatch_id, ActionState::Unknown)
                    .await?;
                report.unknown += 1;
            }
        } else {
            self.reconcile_after = 0;
        }
        if let Some(job) = self.repository.pending_action_job().await? {
            let key = match self.credential(&job) {
                Ok(key) => key,
                Err(_) => {
                    self.repository
                        .reject_pending_action(&job.dispatch_id)
                        .await?;
                    report.rejected_before_send += 1;
                    return Ok(report);
                }
            };
            // The final authorization/obsolescence recheck and write claim are atomic.
            if self.repository.begin_action_dispatch(&job).await? {
                report.posted += 1;
                let state = self
                    .transport
                    .submit(&job, &key)
                    .await
                    .unwrap_or(ActionState::Unknown);
                self.repository
                    .finish_action_dispatch(&job.dispatch_id, state)
                    .await?;
                if state == ActionState::Unknown {
                    report.unknown += 1;
                }
            }
        }
        Ok(report)
    }
}
