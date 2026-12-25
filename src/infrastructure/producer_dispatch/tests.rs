use super::*;
use crate::{consumers::actions as wire, secrets::SecretStoreError, service::token_hash};
use ainbox_application::dispatch::DispatchCredentials;
use ainbox_domain::{
    consumers::actions::{AnswerValue, ConsumerActionDraft},
    source::SourceReference,
};
use std::{collections::BTreeMap, sync::Mutex};

const KEY: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
struct Memory {
    value: Result<Option<String>, SecretStoreError>,
    reads: Mutex<usize>,
}
impl SecretStore for Memory {
    fn get(&self, name: &str) -> Result<Option<String>, SecretStoreError> {
        assert_eq!(name, "memory-only");
        *self.reads.lock().unwrap() += 1;
        match &self.value {
            Ok(value) => Ok(value.clone()),
            Err(_) => Err(SecretStoreError::Unavailable),
        }
    }
    fn set(&self, _: &str, _: &str) -> Result<(), SecretStoreError> {
        panic!("no writes")
    }
    fn delete(&self, _: &str) -> Result<(), SecretStoreError> {
        panic!("no deletes")
    }
}
fn job() -> DispatchJob {
    DispatchJob {
        ordinal: 1,
        dispatch_id: format!("dispatch_{}", "d".repeat(64)),
        base_url: "http://127.0.0.1:1234/".into(),
        route_key: "a".repeat(64),
        credential_ref: "memory-only".into(),
        key_hash: token_hash(KEY),
        external_id: "  external 😀\n ".into(),
        source_ref: SourceReference {
            project_id: Some(" project 😀 ".into()),
            session_id: Some("session".into()),
            execution_id: Some("execution".into()),
            message_id: Some("message".into()),
            request_id: Some("request".into()),
        },
        action: ConsumerActionDraft::NewTask {
            operation_id: "never-forwarded".into(),
            text: "  exact\n😀 \"\\ ".into(),
        },
    }
}

#[test]
fn credentials_keep_missing_error_lower_hex_and_hash_binding_policy() {
    for (value, valid) in [
        (Err(SecretStoreError::Unavailable), false),
        (Ok(None), false),
        (Ok(Some("b".repeat(63))), false),
        (Ok(Some("b".repeat(65))), false),
        (Ok(Some("B".repeat(64))), false),
        (Ok(Some("g".repeat(64))), false),
        (Ok(Some("c".repeat(64))), false),
        (Ok(Some(KEY.into())), true),
    ] {
        let credentials = VerifiedDispatchCredentials(Memory {
            value,
            reads: Mutex::new(0),
        });
        let result = credentials.resolve(&job());
        assert_eq!(result.is_ok(), valid);
        if valid {
            assert!(result.unwrap() == KEY);
        } else {
            assert_eq!(result.err(), Some(DispatchUnavailable));
        }
        assert_eq!(*credentials.0.reads.lock().unwrap(), 1);
    }
    let credentials = VerifiedDispatchCredentials(Memory {
        value: Ok(Some(KEY.into())),
        reads: Mutex::new(0),
    });
    let mut invalid = job();
    invalid.key_hash = vec![];
    assert_eq!(
        credentials.resolve(&invalid).err(),
        Some(DispatchUnavailable)
    );
}

#[test]
fn borrowed_payload_is_byte_identical_to_previous_wire_serialization() {
    let mut job = job();
    let all_source = job.source_ref.clone();
    let drafts = [
        job.action.clone(),
        ConsumerActionDraft::AnswerQuestion {
            operation_id: "never-forwarded".into(),
            answer: BTreeMap::from([
                ("z".into(), AnswerValue::Text("  exact 😀\n ".into())),
                (
                    "operationId".into(),
                    AnswerValue::Text("answer-key-must-stay".into()),
                ),
                (
                    "a".into(),
                    AnswerValue::Multiple(vec!["2".into(), "1".into(), "2".into()]),
                ),
                ("empty".into(), AnswerValue::Multiple(vec![])),
            ]),
        },
        ConsumerActionDraft::NewTask {
            operation_id: "large".into(),
            text: "x".repeat(1024 * 1024),
        },
    ];
    for draft in drafts {
        job.action = draft;
        for reference in [all_source.clone(), SourceReference::default()] {
            job.source_ref = reference;
            let mut action =
                serde_json::to_value(wire::ConsumerActionDraft::from(job.action.clone())).unwrap();
            action.as_object_mut().unwrap().remove("operationId");
            let source = crate::integrations::events::SourceReference {
                project_id: job.source_ref.project_id.clone(),
                session_id: job.source_ref.session_id.clone(),
                execution_id: job.source_ref.execution_id.clone(),
                message_id: job.source_ref.message_id.clone(),
                request_id: job.source_ref.request_id.clone(),
            };
            let old = serde_json::json!({"dispatchId":job.dispatch_id,"externalId":job.external_id,"sourceRef":source,"action":action});
            let new = payload::body(&job).unwrap();
            assert_eq!(
                serde_json::to_vec(&new).unwrap(),
                serde_json::to_vec(&old).unwrap()
            );
            assert!(new["action"].get("operationId").is_none());
        }
    }
}

#[test]
fn all_six_strict_receipt_states_map_to_domain_without_change() {
    for (name, state) in [
        ("pending", ActionState::Pending),
        ("dispatching", ActionState::Dispatching),
        ("accepted", ActionState::Accepted),
        ("stale", ActionState::Stale),
        ("rejected", ActionState::Rejected),
        ("unknown", ActionState::Unknown),
    ] {
        let receipt: DispatchReceipt =
            serde_json::from_value(serde_json::json!({"dispatchId":"exact","state":name})).unwrap();
        assert_eq!(ActionState::from(receipt.state), state);
    }
    for value in [
        serde_json::json!({"dispatchId":"exact","state":"accepted","extra":1}),
        serde_json::json!({"dispatchId":"exact","state":"invented"}),
    ] {
        assert!(serde_json::from_value::<DispatchReceipt>(value).is_err());
    }
}
