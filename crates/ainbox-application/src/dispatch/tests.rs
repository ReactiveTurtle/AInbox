use super::*;
use std::{
    pin::pin,
    sync::{Arc, Mutex},
    task::{Context, Poll, Waker},
};

#[derive(Default)]
struct State {
    events: Vec<String>,
    pending: bool,
    started: Vec<i64>,
    claim: bool,
    invalid_binding: bool,
    invalid_credentials: bool,
    submit_state: Option<ActionState>,
    reconcile_state: Option<ActionState>,
    fail: Option<&'static str>,
}
#[derive(Clone, Default)]
struct Memory(Arc<Mutex<State>>);
impl Memory {
    fn event(&self, event: impl Into<String>) -> Result<(), DispatchUnavailable> {
        let event = event.into();
        let mut state = self.0.lock().unwrap();
        state.events.push(event.clone());
        if state.fail == Some(event.as_str()) {
            Err(DispatchUnavailable)
        } else {
            Ok(())
        }
    }
    fn events(&self) -> Vec<String> {
        self.0.lock().unwrap().events.clone()
    }
    fn worker(&self) -> DispatchCoordinator<Self, Self, Self> {
        DispatchCoordinator::new(self.clone(), self.clone(), self.clone())
    }
}
fn ready<T>(future: impl Future<Output = T>) -> T {
    match pin!(future).poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(value) => value,
        Poll::Pending => panic!("pure fake unexpectedly waited for I/O"),
    }
}
fn job(ordinal: i64) -> DispatchJob {
    DispatchJob {
        ordinal,
        dispatch_id: format!("dispatch_{ordinal:064x}"),
        base_url: "configured".into(),
        route_key: "registered".into(),
        credential_ref: "fixture".into(),
        key_hash: vec![1],
        external_id: "exact-external".into(),
        source_ref: SourceReference {
            session_id: Some("exact-session".into()),
            ..Default::default()
        },
        action: ConsumerActionDraft::NewTask {
            operation_id: "operation".into(),
            text: "  exact 😀\n ".into(),
        },
    }
}
impl ActionDispatchRepository for Memory {
    async fn recover_action_dispatch(&self) -> Result<(), DispatchUnavailable> {
        self.event("recover")
    }
    async fn pending_action_job(&self) -> Result<Option<DispatchJob>, DispatchUnavailable> {
        self.event("pending")?;
        Ok(self.0.lock().unwrap().pending.then(|| job(9)))
    }
    async fn started_action_job(
        &self,
        after: i64,
    ) -> Result<Option<DispatchJob>, DispatchUnavailable> {
        self.event(format!("started:{after}"))?;
        Ok(self
            .0
            .lock()
            .unwrap()
            .started
            .iter()
            .find(|&&id| id > after)
            .copied()
            .map(job))
    }
    async fn begin_action_dispatch(&self, _: &DispatchJob) -> Result<bool, DispatchUnavailable> {
        self.event("claim")?;
        let mut state = self.0.lock().unwrap();
        state.pending = false;
        Ok(state.claim)
    }
    async fn reject_pending_action(&self, _: &str) -> Result<(), DispatchUnavailable> {
        self.event("reject")?;
        self.0.lock().unwrap().pending = false;
        Ok(())
    }
    async fn finish_action_dispatch(
        &self,
        _: &str,
        state: ActionState,
    ) -> Result<(), DispatchUnavailable> {
        self.event(format!("finish:{state:?}"))
    }
}
impl DispatchCredentials for Memory {
    fn resolve(&self, _: &DispatchJob) -> Result<String, DispatchUnavailable> {
        self.event("credentials")?;
        if self.0.lock().unwrap().invalid_credentials {
            Err(DispatchUnavailable)
        } else {
            Ok("verified-fixture".into())
        }
    }
}
impl ProducerActionTransport for Memory {
    fn validate_binding(&self, _: &DispatchJob) -> Result<(), DispatchUnavailable> {
        self.event("binding")?;
        if self.0.lock().unwrap().invalid_binding {
            Err(DispatchUnavailable)
        } else {
            Ok(())
        }
    }
    async fn submit(&self, job: &DispatchJob, key: &str) -> Option<ActionState> {
        assert_eq!(job.source_ref.session_id.as_deref(), Some("exact-session"));
        assert_eq!(key, "verified-fixture");
        self.event("submit").unwrap();
        self.0.lock().unwrap().submit_state
    }
    async fn reconcile(&self, job: &DispatchJob, key: &str) -> Option<ActionState> {
        assert_eq!(key, "verified-fixture");
        self.event(format!("reconcile:{}", job.ordinal)).unwrap();
        self.0.lock().unwrap().reconcile_state
    }
}

#[test]
fn recovery_binding_credentials_last_claim_submit_and_unknown_order() {
    let m = Memory::default();
    {
        let mut s = m.0.lock().unwrap();
        s.pending = true;
        s.claim = true;
    }
    let mut worker = m.worker();
    ready(worker.recover()).unwrap();
    assert_eq!(
        ready(worker.tick()).unwrap(),
        DispatchReport {
            posted: 1,
            unknown: 1,
            ..Default::default()
        }
    );
    assert_eq!(
        m.events(),
        [
            "recover",
            "started:0",
            "pending",
            "binding",
            "credentials",
            "claim",
            "submit",
            "finish:Unknown"
        ]
    );
}

#[test]
fn failed_claim_never_submits_or_finishes() {
    let m = Memory::default();
    m.0.lock().unwrap().pending = true;
    assert_eq!(ready(m.worker().tick()).unwrap(), DispatchReport::default());
    assert_eq!(
        m.events(),
        ["started:0", "pending", "binding", "credentials", "claim"]
    );
}

#[test]
fn invalid_pending_binding_skips_credentials_and_invalid_credentials_skip_claim() {
    for binding in [true, false] {
        let m = Memory::default();
        {
            let mut s = m.0.lock().unwrap();
            s.pending = true;
            s.invalid_binding = binding;
            s.invalid_credentials = !binding;
        }
        assert_eq!(
            ready(m.worker().tick()).unwrap(),
            DispatchReport {
                rejected_before_send: 1,
                ..Default::default()
            }
        );
        let expected = if binding {
            vec!["started:0", "pending", "binding", "reject"]
        } else {
            vec!["started:0", "pending", "binding", "credentials", "reject"]
        };
        assert_eq!(m.events(), expected);
    }
}

#[test]
fn invalid_started_finishes_unknown_without_reject_or_transport_and_advances_cursor() {
    for binding in [true, false] {
        let m = Memory::default();
        {
            let mut s = m.0.lock().unwrap();
            s.started = vec![1, 2];
            s.invalid_binding = binding;
            s.invalid_credentials = !binding;
        }
        let mut worker = m.worker();
        assert_eq!(
            ready(worker.tick()).unwrap(),
            DispatchReport {
                unknown: 1,
                ..Default::default()
            }
        );
        let expected = if binding {
            vec!["started:0", "binding", "finish:Unknown", "pending"]
        } else {
            vec![
                "started:0",
                "binding",
                "credentials",
                "finish:Unknown",
                "pending",
            ]
        };
        assert_eq!(m.events(), expected);
        ready(worker.tick()).unwrap();
        assert!(m.events().iter().any(|e| e == "started:1"));
    }
}

#[test]
fn one_get_then_one_post_cursor_resets_only_when_no_started_job() {
    let m = Memory::default();
    {
        let mut s = m.0.lock().unwrap();
        s.started = vec![1, 2];
        s.pending = true;
        s.claim = true;
        s.submit_state = Some(ActionState::Accepted);
    }
    let mut worker = m.worker();
    assert_eq!(
        ready(worker.tick()).unwrap(),
        DispatchReport {
            posted: 1,
            reconciled: 1,
            unknown: 1,
            ..Default::default()
        }
    );
    assert_eq!(
        m.events(),
        [
            "started:0",
            "binding",
            "credentials",
            "reconcile:1",
            "finish:Unknown",
            "pending",
            "binding",
            "credentials",
            "claim",
            "submit",
            "finish:Accepted"
        ]
    );
    for _ in 0..3 {
        ready(worker.tick()).unwrap();
    }
    let events = m.events();
    assert_eq!(
        events
            .iter()
            .filter(|e| e.starts_with("started:"))
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ["started:0", "started:1", "started:2", "started:0"]
    );
    assert_eq!(
        events
            .iter()
            .filter(|e| e.starts_with("reconcile:"))
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ["reconcile:1", "reconcile:2", "reconcile:1"]
    );
    assert_eq!(events.iter().filter(|e| e.as_str() == "submit").count(), 1);
}

#[test]
fn all_six_transport_outcomes_finish_unchanged_and_count_only_unknown() {
    for state in [
        ActionState::Pending,
        ActionState::Dispatching,
        ActionState::Accepted,
        ActionState::Stale,
        ActionState::Rejected,
        ActionState::Unknown,
    ] {
        let m = Memory::default();
        {
            let mut s = m.0.lock().unwrap();
            s.started = vec![1];
            s.pending = true;
            s.claim = true;
            s.submit_state = Some(state);
            s.reconcile_state = Some(state);
        }
        assert_eq!(
            ready(m.worker().tick()).unwrap(),
            DispatchReport {
                posted: 1,
                reconciled: 1,
                unknown: if state == ActionState::Unknown { 2 } else { 0 },
                ..Default::default()
            }
        );
        assert_eq!(
            m.events()
                .iter()
                .filter(|e| **e == format!("finish:{state:?}"))
                .count(),
            2
        );
    }
}

#[test]
fn repository_failures_propagate_without_later_operations() {
    for failure in ["started:0", "pending", "claim", "reject", "finish:Unknown"] {
        let m = Memory::default();
        {
            let mut s = m.0.lock().unwrap();
            s.pending = true;
            s.claim = true;
            s.fail = Some(failure);
            s.invalid_binding = failure == "reject";
        }
        assert_eq!(ready(m.worker().tick()), Err(DispatchUnavailable));
        assert_eq!(m.events().last().unwrap(), failure);
    }
    let m = Memory::default();
    m.0.lock().unwrap().fail = Some("recover");
    assert_eq!(ready(m.worker().recover()), Err(DispatchUnavailable));
    assert_eq!(m.events(), ["recover"]);
}

#[test]
fn failed_reconciliation_commit_propagates_before_pending_query_and_keeps_cursor() {
    let m = Memory::default();
    {
        let mut s = m.0.lock().unwrap();
        s.started = vec![1, 2];
        s.pending = true;
        s.fail = Some("finish:Unknown");
    }
    let mut worker = m.worker();
    assert_eq!(ready(worker.tick()), Err(DispatchUnavailable));
    assert_eq!(
        m.events(),
        [
            "started:0",
            "binding",
            "credentials",
            "reconcile:1",
            "finish:Unknown"
        ]
    );
    m.0.lock().unwrap().fail = None;
    ready(worker.tick()).unwrap();
    assert!(m.events().iter().any(|e| e == "started:1"));
}
