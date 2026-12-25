//! Transitional root application-boundary tests: memory only, no HTTP client or OS store.
use ainbox::{
    secrets::{SecretStore, SecretStoreError},
    service::{
        action_dispatch::{
            ActionDispatchRepository, DispatchCoordinator, DispatchJob, ProducerActionTransport,
        },
        token_hash,
    },
};
use ainbox_application::dispatch::DispatchUnavailable;
use ainbox_domain::{
    consumers::actions::{ActionState, ConsumerActionDraft},
    source::SourceReference,
};
use std::sync::{Arc, Mutex};

const KEY: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
#[derive(Default)]
struct State {
    events: Vec<String>,
    pending: bool,
    started: Vec<i64>,
    claim: bool,
    invalid_binding: bool,
    unavailable_secret: bool,
    missing_secret: bool,
    wrong_secret: bool,
    malformed_secret: bool,
}
#[derive(Clone, Default)]
struct Memory(Arc<Mutex<State>>);
impl Memory {
    fn event(&self, value: impl Into<String>) {
        self.0.lock().unwrap().events.push(value.into());
    }
    fn events(&self) -> Vec<String> {
        self.0.lock().unwrap().events.clone()
    }
}
fn job(ordinal: i64) -> DispatchJob {
    DispatchJob {
        ordinal,
        dispatch_id: format!("dispatch_{ordinal:064x}"),
        base_url: "http://127.0.0.1:1234/".into(),
        route_key: "a".repeat(64),
        credential_ref: "memory-fixture".into(),
        key_hash: token_hash(KEY),
        external_id: "exact-external".into(),
        source_ref: SourceReference {
            session_id: Some("exact-session".into()),
            ..Default::default()
        },
        action: ConsumerActionDraft::NewTask {
            operation_id: "operation".into(),
            text: "exact-task".into(),
        },
    }
}
impl SecretStore for Memory {
    fn get(&self, name: &str) -> Result<Option<String>, SecretStoreError> {
        assert_eq!(name, "memory-fixture");
        self.event("secret");
        let state = self.0.lock().unwrap();
        if state.unavailable_secret {
            return Err(SecretStoreError::Unavailable);
        }
        Ok((!state.missing_secret).then(|| {
            if state.malformed_secret {
                "B".repeat(64)
            } else if state.wrong_secret {
                "c".repeat(64)
            } else {
                KEY.into()
            }
        }))
    }
    fn set(&self, _: &str, _: &str) -> Result<(), SecretStoreError> {
        panic!("no secret writes")
    }
    fn delete(&self, _: &str) -> Result<(), SecretStoreError> {
        panic!("no secret deletion")
    }
}
impl ActionDispatchRepository for Memory {
    async fn recover_action_dispatch(&self) -> Result<(), DispatchUnavailable> {
        self.event("recover");
        Ok(())
    }
    async fn pending_action_job(&self) -> Result<Option<DispatchJob>, DispatchUnavailable> {
        self.event("pending");
        Ok(self.0.lock().unwrap().pending.then(|| job(9)))
    }
    async fn started_action_job(
        &self,
        after: i64,
    ) -> Result<Option<DispatchJob>, DispatchUnavailable> {
        self.event(format!("started:{after}"));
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
        self.event("durable-begin");
        let mut state = self.0.lock().unwrap();
        state.pending = false;
        Ok(state.claim)
    }
    async fn reject_pending_action(&self, _: &str) -> Result<(), DispatchUnavailable> {
        self.event("reject");
        self.0.lock().unwrap().pending = false;
        Ok(())
    }
    async fn finish_action_dispatch(
        &self,
        _: &str,
        state: ActionState,
    ) -> Result<(), DispatchUnavailable> {
        self.event(format!("finish:{state:?}"));
        Ok(())
    }
}
impl ProducerActionTransport for Memory {
    fn validate_binding(&self, _: &DispatchJob) -> Result<(), DispatchUnavailable> {
        self.event("validate");
        if self.0.lock().unwrap().invalid_binding {
            Err(DispatchUnavailable)
        } else {
            Ok(())
        }
    }
    async fn submit(&self, job: &DispatchJob, key: &str) -> Option<ActionState> {
        assert_eq!(key, KEY);
        assert_eq!(job.source_ref.session_id.as_deref(), Some("exact-session"));
        self.event("submit");
        Some(ActionState::Accepted)
    }
    async fn reconcile(&self, job: &DispatchJob, key: &str) -> Option<ActionState> {
        assert_eq!(key, KEY);
        self.event(format!("reconcile:{}", job.ordinal));
        None
    }
}
fn worker(memory: &Memory) -> DispatchCoordinator<Memory, Memory, Memory> {
    DispatchCoordinator::with_transport(memory.clone(), memory.clone(), memory.clone())
}

#[tokio::test]
async fn validation_secret_and_durable_claim_precede_submission() {
    let m = Memory::default();
    {
        let mut s = m.0.lock().unwrap();
        s.pending = true;
        s.claim = true;
    }
    let mut w = worker(&m);
    w.recover().await.unwrap();
    let r = w.tick().await.unwrap();
    assert_eq!(
        (r.posted, r.reconciled, r.unknown, r.rejected_before_send),
        (1, 0, 0, 0)
    );
    assert_eq!(
        m.events(),
        [
            "recover",
            "started:0",
            "pending",
            "validate",
            "secret",
            "durable-begin",
            "submit",
            "finish:Accepted"
        ]
    );
}

#[tokio::test]
async fn failed_claim_never_submits_or_finishes() {
    let m = Memory::default();
    m.0.lock().unwrap().pending = true;
    let r = worker(&m).tick().await.unwrap();
    assert_eq!(r.posted, 0);
    assert_eq!(
        m.events(),
        [
            "started:0",
            "pending",
            "validate",
            "secret",
            "durable-begin"
        ]
    );
}

#[tokio::test]
async fn invalid_pending_binding_rejects_before_secret_access() {
    let m = Memory::default();
    {
        let mut s = m.0.lock().unwrap();
        s.pending = true;
        s.invalid_binding = true;
    }
    let r = worker(&m).tick().await.unwrap();
    assert_eq!(r.rejected_before_send, 1);
    assert_eq!(m.events(), ["started:0", "pending", "validate", "reject"]);
}

#[tokio::test]
async fn unavailable_missing_or_mismatched_pending_secret_rejects_without_transport() {
    for mode in 0..4 {
        let m = Memory::default();
        {
            let mut s = m.0.lock().unwrap();
            s.pending = true;
            s.unavailable_secret = mode == 0;
            s.missing_secret = mode == 1;
            s.wrong_secret = mode == 2;
            s.malformed_secret = mode == 3;
        }
        let r = worker(&m).tick().await.unwrap();
        assert_eq!((r.posted, r.rejected_before_send), (0, 1));
        assert_eq!(
            m.events(),
            ["started:0", "pending", "validate", "secret", "reject"]
        );
    }
}

#[tokio::test]
async fn started_uncertainty_reconciles_only_and_never_resubmits() {
    let m = Memory::default();
    m.0.lock().unwrap().started = vec![1];
    let r = worker(&m).tick().await.unwrap();
    assert_eq!((r.posted, r.reconciled, r.unknown), (0, 1, 1));
    assert_eq!(
        m.events(),
        [
            "started:0",
            "validate",
            "secret",
            "reconcile:1",
            "finish:Unknown",
            "pending"
        ]
    );
}

#[tokio::test]
async fn invalid_started_binding_or_secret_finishes_unknown_without_reject_or_transport() {
    for invalid_binding in [true, false] {
        let m = Memory::default();
        {
            let mut s = m.0.lock().unwrap();
            s.started = vec![1];
            s.invalid_binding = invalid_binding;
            s.unavailable_secret = !invalid_binding;
        }
        let r = worker(&m).tick().await.unwrap();
        assert_eq!(
            (r.posted, r.reconciled, r.unknown, r.rejected_before_send),
            (0, 0, 1, 0)
        );
        let expected = if invalid_binding {
            vec!["started:0", "validate", "finish:Unknown", "pending"]
        } else {
            vec![
                "started:0",
                "validate",
                "secret",
                "finish:Unknown",
                "pending",
            ]
        };
        assert_eq!(m.events(), expected);
    }
}

#[tokio::test]
async fn one_reconciliation_then_one_fresh_submission_and_cursor_wrap_remain_fair() {
    let m = Memory::default();
    {
        let mut s = m.0.lock().unwrap();
        s.started = vec![1, 2];
        s.pending = true;
        s.claim = true;
    }
    let mut w = worker(&m);
    let first = w.tick().await.unwrap();
    assert_eq!((first.posted, first.reconciled, first.unknown), (1, 1, 1));
    assert_eq!(
        m.events(),
        [
            "started:0",
            "validate",
            "secret",
            "reconcile:1",
            "finish:Unknown",
            "pending",
            "validate",
            "secret",
            "durable-begin",
            "submit",
            "finish:Accepted"
        ]
    );
    w.tick().await.unwrap();
    w.tick().await.unwrap();
    w.tick().await.unwrap();
    let events = m.events();
    assert_eq!(
        events
            .iter()
            .filter(|e| e.starts_with("started:"))
            .cloned()
            .collect::<Vec<_>>(),
        ["started:0", "started:1", "started:2", "started:0"]
    );
    assert_eq!(
        events
            .iter()
            .filter(|e| e.starts_with("reconcile:"))
            .cloned()
            .collect::<Vec<_>>(),
        ["reconcile:1", "reconcile:2", "reconcile:1"]
    );
    assert_eq!(events.iter().filter(|e| *e == "submit").count(), 1);
}

#[tokio::test]
async fn already_stopped_worker_recovers_but_does_not_tick() {
    let m = Memory::default();
    m.0.lock().unwrap().pending = true;
    let (_stop, rx) = tokio::sync::watch::channel(true);
    worker(&m).run(rx).await.unwrap();
    assert_eq!(m.events(), ["recover"]);
}

#[tokio::test]
async fn closed_stop_channel_recovers_but_does_not_tick() {
    let m = Memory::default();
    m.0.lock().unwrap().pending = true;
    let (stop, rx) = tokio::sync::watch::channel(false);
    drop(stop);
    worker(&m).run(rx).await.unwrap();
    assert_eq!(m.events(), ["recover"]);
}
