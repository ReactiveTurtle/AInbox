use super::*;

const OP: &str = "01234567-89ab-4cde-8f01-23456789abcd";
const ID_ERROR: &str = "operationId must be a canonical lowercase UUIDv4";
const TEXT_ERROR: &str = "newTask requires nonblank text without NUL, at most 1 MiB";
const BUDGET_ERROR: &str = "Answer string values must not exceed 1 MiB";

#[test]
fn operation_grammar_wins_before_text_or_answer_validation() {
    for bad in [
        "".to_owned(),
        OP.to_uppercase(),
        format!(" {OP}"),
        OP.replace("4cde", "1cde"),
    ] {
        assert_eq!(validate_new_task(&bad, "\0"), Err(ID_ERROR));
        assert_eq!(
            validate_answer_payload(&bad, [("k", AnswerValueRef::Text("\0"))]),
            Err(ID_ERROR)
        );
    }
}

#[test]
fn new_task_is_exact_borrowed_utf8_and_trim_is_only_a_blank_check() {
    let text = "  exact\n😀  ";
    assert_eq!(validate_new_task(OP, text), Ok(()));
    let draft = ConsumerActionDraft::NewTask {
        operation_id: OP.into(),
        text: text.into(),
    };
    assert_eq!(draft.validate(), Ok(()));
    assert_eq!(draft.operation_id(), OP);
    assert_eq!(draft.kind(), ActionKind::NewTask);
    assert!(matches!(draft, ConsumerActionDraft::NewTask {text: saved, ..} if saved == text));
    for bad in [
        " \t\n".to_owned(),
        "a\0b".into(),
        "😀".repeat(MAX_MESSAGE_BYTES / 4 + 1),
    ] {
        assert_eq!(validate_new_task(OP, &bad), Err(TEXT_ERROR));
    }
    assert_eq!(
        validate_new_task(OP, &"😀".repeat(MAX_MESSAGE_BYTES / 4)),
        Ok(())
    );
}

#[test]
fn answer_counts_keys_and_every_multiple_value_without_semantic_rules() {
    assert_eq!(validate_answer_payload(OP, []), Ok(()));
    let values = vec!["same".into(), "same".into(), "".into()];
    assert_eq!(
        validate_answer_payload(OP, [("\0", AnswerValueRef::Multiple(&values))]),
        Ok(())
    );
    let exact = "x".repeat(MAX_MESSAGE_BYTES - 1);
    assert_eq!(
        validate_answer_payload(OP, [("k", AnswerValueRef::Text(&exact))]),
        Ok(())
    );
    assert_eq!(
        validate_answer_payload(OP, [("kk", AnswerValueRef::Text(&exact))]),
        Err(BUDGET_ERROR)
    );
    let multiple = vec!["😀".repeat(MAX_MESSAGE_BYTES / 4), "".into()];
    assert_eq!(
        validate_answer_payload(OP, [("k", AnswerValueRef::Multiple(&multiple))]),
        Err(BUDGET_ERROR)
    );
}

#[test]
fn later_nul_wins_over_earlier_budget_excess_in_both_value_variants() {
    let large = "x".repeat(MAX_MESSAGE_BYTES + 1);
    let values = vec!["ok".into(), "late\0".into()];
    for late in [
        AnswerValueRef::Text("\0"),
        AnswerValueRef::Multiple(&values),
    ] {
        assert_eq!(
            validate_answer_payload(OP, [("a", AnswerValueRef::Text(&large)), ("z", late)]),
            Err("Answer must not contain NUL")
        );
    }
}

#[test]
fn saturating_accounting_never_wraps_and_checks_nul_before_counting() {
    let mut bytes = usize::MAX - 1;
    assert_eq!(add_text_bytes(&mut bytes, "abcd"), Ok(()));
    assert_eq!(bytes, usize::MAX);
    assert_eq!(
        add_text_bytes(&mut bytes, "\0"),
        Err("Answer must not contain NUL")
    );
    assert_eq!(bytes, usize::MAX);
}

#[test]
fn owned_answer_uses_same_borrowed_policy_without_normalization() {
    let answer = BTreeMap::from([
        (" z ".into(), AnswerValue::Text("  😀\n ".into())),
        (
            "a".into(),
            AnswerValue::Multiple(vec!["2".into(), "1".into(), "2".into()]),
        ),
    ]);
    let draft = ConsumerActionDraft::AnswerQuestion {
        operation_id: OP.into(),
        answer: answer.clone(),
    };
    assert_eq!(draft.validate(), Ok(()));
    assert_eq!(draft.kind(), ActionKind::AnswerQuestion);
    assert_eq!(draft.operation_id(), OP);
    assert!(
        matches!(draft, ConsumerActionDraft::AnswerQuestion {answer: saved, ..} if saved == answer)
    );
}
