//! Wire validation remains a borrowed delegate of the pure basic policy.
use ainbox::consumers::actions::{AnswerValue, ConsumerActionDraft};
use ainbox_domain::consumers::actions::{self as domain, AnswerValueRef, MAX_MESSAGE_BYTES};
use std::collections::BTreeMap;

const OP: &str = "01234567-89ab-4cde-8f01-23456789abcd";

#[test]
fn root_new_task_delegate_has_exact_policy_and_serialization() {
    for id in [OP, "bad"] {
        for text in [
            "  exact\n😀  ".to_owned(),
            String::new(),
            "\0".into(),
            "x".repeat(MAX_MESSAGE_BYTES),
            "x".repeat(MAX_MESSAGE_BYTES + 1),
        ] {
            let draft = ConsumerActionDraft::NewTask {
                operation_id: id.into(),
                text: text.clone(),
            };
            assert_eq!(draft.validate(), domain::validate_new_task(id, &text));
            let before = serde_json::to_string(&draft).unwrap();
            let _ = draft.validate();
            assert_eq!(serde_json::to_string(&draft).unwrap(), before);
        }
    }
    assert_eq!(
        serde_json::to_string(&ConsumerActionDraft::NewTask {
            operation_id: OP.into(),
            text: "  exact\n😀  ".into()
        })
        .unwrap(),
        format!("{{\"type\":\"newTask\",\"operationId\":\"{OP}\",\"text\":\"  exact\\n😀  \"}}")
    );
}

#[test]
fn root_answer_delegate_matches_borrowed_policy_without_modifying_wire_bytes() {
    for answer in [
        BTreeMap::new(),
        BTreeMap::from([("\0".into(), AnswerValue::Text("".into()))]),
        BTreeMap::from([
            ("z".into(), AnswerValue::Text("  😀\n ".into())),
            (
                "a".into(),
                AnswerValue::Multiple(vec!["2".into(), "1".into(), "2".into()]),
            ),
        ]),
        BTreeMap::from([
            (
                "a".into(),
                AnswerValue::Text("x".repeat(MAX_MESSAGE_BYTES + 1)),
            ),
            ("z".into(), AnswerValue::Multiple(vec!["late\0".into()])),
        ]),
    ] {
        for id in [OP, "bad"] {
            let root = ConsumerActionDraft::AnswerQuestion {
                operation_id: id.into(),
                answer: answer.clone(),
            };
            let before = serde_json::to_string(&root).unwrap();
            let expected = domain::validate_answer_payload(
                id,
                answer.iter().map(|(key, value)| {
                    (
                        key.as_str(),
                        match value {
                            AnswerValue::Text(text) => AnswerValueRef::Text(text),
                            AnswerValue::Multiple(values) => AnswerValueRef::Multiple(values),
                        },
                    )
                }),
            );
            assert_eq!(root.validate(), expected);
            assert_eq!(serde_json::to_string(&root).unwrap(), before);
        }
    }
}
