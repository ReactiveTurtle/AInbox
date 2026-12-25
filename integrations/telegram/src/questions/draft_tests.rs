use super::*;
fn question() -> Question {
    serde_json::from_value(json!({"fields":[
        {"key":"target","type":"singleChoice","title":"Target","required":true,"allowCustom":true,"options":[{"value":"stable","label":"Тест"}]},
        {"key":"note","type":"text","title":"Note","required":false},
        {"key":"checks","type":"multipleChoice","title":"Checks","required":true,"allowCustom":false,"options":[{"value":"smoke","label":"Короткая"}]}
    ]})).unwrap()
}
#[test]
fn draft_wizard_preserves_values_and_requires_explicit_final_confirmation() {
    let question = question();
    let mut draft = Draft::new();
    assert_eq!(draft.callback(&question, "s"), None);
    assert_eq!(draft.callback(&question, "v0"), Some(false));
    assert!(draft.text(&question, "  Text\n😀  "));
    assert_eq!(draft.callback(&question, "n"), None);
    assert_eq!(draft.callback(&question, "v0"), Some(false));
    assert_eq!(draft.callback(&question, "n"), Some(false));
    let mut restored: Draft =
        serde_json::from_str(&serde_json::to_string(&draft).unwrap()).unwrap();
    assert!(restored.valid(&question));
    assert_eq!(restored.callback(&question, "s"), Some(true));
    assert_eq!(
        restored.answers,
        json!({"target":"stable","note":"  Text\n😀  ","checks":["smoke"]})
            .as_object()
            .unwrap()
            .clone()
    );
}
#[test]
fn buttons_remain_short_opaque_and_long_option_lists_are_paged() {
    let mut question = question();
    question.fields[0].options = Some(
        (0..100)
            .map(|i| super::super::Choice {
                value: format!("value_{i}"),
                label: format!("Вариант {i}"),
                description: None,
            })
            .collect(),
    );
    let mut draft = Draft::new();
    draft.revision = u32::MAX - 2;
    assert_eq!(draft.callback(&question, "p9"), Some(false));
    let (_, markup) = draft.view(
        &question,
        &"a".repeat(32),
        1,
        "editing",
        true,
        Default::default(),
    );
    let choices = markup["inline_keyboard"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|row| row.as_array().unwrap())
        .collect::<Vec<_>>();
    assert!(
        choices
            .iter()
            .all(|button| button["callback_data"].as_str().unwrap().len() <= 64)
    );
    assert!(choices.iter().any(|button| button["text"] == "Вариант 99"));
    assert_eq!(draft.callback(&question, "p99999999999999999999"), None);
}
#[test]
fn arbitrary_text_is_not_a_choice_without_custom_mode_and_skip_is_optional_only() {
    let question = question();
    let mut draft = Draft::new();
    assert!(!draft.text(&question, "unrequested custom"));
    assert_eq!(draft.callback(&question, "x"), None);
    assert_eq!(draft.callback(&question, "c"), Some(false));
    assert!(draft.text(&question, "  custom  "));
    assert_eq!(draft.callback(&question, "x"), Some(false));
    assert!(!draft.answers.contains_key("note"));
    assert_eq!(draft.callback(&question, "c"), None);
}

#[test]
fn selection_preview_uses_human_labels_and_exact_session_title_before_submit() {
    let question = question();
    let mut draft = Draft::new();
    assert_eq!(draft.callback(&question, "v0"), Some(false));
    let (text, _) = draft.view(
        &question,
        &"a".repeat(32),
        9,
        "editing",
        true,
        crate::presentation::QuestionContext {
            session_title: Some("Моя сессия"),
            ..Default::default()
        },
    );
    assert!(text.starts_with("❓ Вопрос от агента"));
    assert!(text.contains("💬 Моя сессия"));
    assert!(text.contains("Выбрано:") && text.contains("Target: Тест"));
    assert!(!text.contains("stable"));
    assert!(draft.text(&question, "Свободный ответ"));
    assert_eq!(draft.callback(&question, "v0"), Some(false));
    assert_eq!(draft.callback(&question, "n"), Some(false));
    let (text, _) = draft.view(
        &question,
        &"a".repeat(32),
        9,
        "editing",
        true,
        Default::default(),
    );
    assert!(
        text.contains("Черновик заполнен")
            && text.contains("Свободный ответ")
            && text.contains("Короткая")
    );
    assert!(!text.contains("smoke"));
    assert_eq!(draft.callback(&question, "s"), Some(true));
}

#[test]
fn long_selection_has_explicit_bounded_preview_without_mutating_the_answer() {
    let question = question();
    let mut draft = Draft::new();
    assert_eq!(draft.callback(&question, "v0"), Some(false));
    let long = "😀".repeat(3000);
    assert!(draft.text(&question, &long));
    let before = draft.answers.clone();
    let preview = draft.selection_summary(&question);
    assert!(preview.encode_utf16().count() < 1400);
    assert!(preview.contains("Предпросмотр"));
    assert_eq!(draft.answers, before);
    assert_eq!(draft.answers["note"], json!(long));
}
