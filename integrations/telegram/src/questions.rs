use serde::{Deserialize, Serialize};
use std::collections::HashSet;
mod draft;
pub(crate) use draft::Draft;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Question {
    fields: Vec<Field>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Field {
    key: String,
    title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<String>,
    required: bool,
    #[serde(rename = "type")]
    kind: FieldType,
    #[serde(skip_serializing_if = "Option::is_none")]
    options: Option<Vec<Choice>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    allow_custom: Option<bool>,
}

#[derive(Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
enum FieldType {
    Text,
    SingleChoice,
    MultipleChoice,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Choice {
    value: String,
    label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<String>,
}

fn line(value: &str, max: usize) -> bool {
    !value.trim().is_empty() && value.chars().count() <= max && !value.chars().any(char::is_control)
}
fn description(value: &Option<String>) -> bool {
    value
        .as_ref()
        .is_none_or(|value| !value.trim().is_empty() && !value.contains('\0'))
}

impl Question {
    pub(crate) fn valid(&self) -> bool {
        let mut keys = HashSet::new();
        let mut bytes = 0;
        (1..=32).contains(&self.fields.len())
            && self.fields.iter().all(|field| {
                if !line(&field.key, 200)
                    || !keys.insert(field.key.as_str())
                    || !line(&field.title, 240)
                    || !description(&field.description)
                {
                    return false;
                }
                if field.kind == FieldType::Text {
                    bytes += field.key.len()
                        + field.title.len()
                        + 4
                        + field.description.as_ref().map_or(0, String::len);
                    return field.options.is_none() && field.allow_custom.is_none();
                }
                let Some(options) = &field.options else {
                    return false;
                };
                let mut values = HashSet::new();
                bytes += field.key.len()
                    + field.title.len()
                    + field.description.as_ref().map_or(0, String::len)
                    + if field.kind == FieldType::SingleChoice {
                        "singleChoice".len()
                    } else {
                        "multipleChoice".len()
                    };
                field.allow_custom.is_some()
                    && (1..=100).contains(&options.len())
                    && options.iter().all(|option| {
                        bytes += option.value.len()
                            + option.label.len()
                            + option.description.as_ref().map_or(0, String::len);
                        line(&option.value, 200)
                            && values.insert(option.value.as_str())
                            && line(&option.label, 240)
                            && description(&option.description)
                    })
            })
            && bytes <= 1024 * 1024
    }

    pub(crate) fn render(&self) -> String {
        let mut text = String::new();
        for (index, field) in self.fields.iter().enumerate() {
            text.push_str(&format!("\n\n{}. {}", index + 1, field.title));
            if !field.required {
                text.push_str(" (необязательно)");
            }
            if let Some(description) = &field.description {
                text.push_str(&format!("\n{description}"));
            }
            if let Some(options) = &field.options {
                for (index, option) in options.iter().enumerate() {
                    text.push_str(&format!("\n  {}. {}", index + 1, option.label));
                    if let Some(description) = &option.description {
                        text.push_str(&format!(" — {description}"));
                    }
                }
                if field.kind == FieldType::MultipleChoice {
                    text.push_str("\nМожно выбрать несколько вариантов.");
                }
                if field.allow_custom == Some(true) {
                    text.push_str("\nМожно написать свой вариант.");
                }
            }
        }
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn question() -> Value {
        json!({"fields":[
            {"key":"internal_target","title":"Куда?","required":true,"type":"singleChoice",
             "options":[{"value":"internal_stable_value","label":"Тест","description":"Без публикации"}],"allowCustom":false},
            {"key":"internal_note","title":"Комментарий","description":"Обычный текст\nБез JSON","required":false,"type":"text"},
            {"key":"internal_checks","title":"Проверки","required":true,"type":"multipleChoice",
             "options":[{"value":"internal_check","label":"Короткая"}],"allowCustom":true}
        ]})
    }
    #[test]
    fn supported_question_roundtrips_exact_keys_values_and_renders_only_human_labels() {
        let raw = question();
        let decoded: Question = serde_json::from_value(raw.clone()).unwrap();
        assert!(decoded.valid());
        assert_eq!(serde_json::to_value(&decoded).unwrap(), raw);
        let text = decoded.render();
        assert!(text.contains("Куда?") && text.contains("Тест — Без публикации"));
        assert!(
            text.contains("Комментарий (необязательно)")
                && text.contains("Обычный текст\nБез JSON")
        );
        assert!(
            text.contains("Можно выбрать несколько вариантов")
                && text.contains("Можно написать свой вариант")
        );
        assert!(!text.contains("internal_") && !text.contains("allowCustom"));
    }
    #[test]
    fn malformed_fields_are_rejected_instead_of_guessing_their_meaning() {
        let original = question();
        let mut variants = Vec::new();
        let mut value = original.clone();
        value["fields"] = json!([]);
        variants.push(value);
        let mut value = original.clone();
        value["fields"][0]["key"] = json!("");
        variants.push(value);
        let mut value = original.clone();
        value["fields"][1]["key"] = value["fields"][0]["key"].clone();
        variants.push(value);
        let mut value = original.clone();
        value["fields"][0]["options"] = json!([]);
        variants.push(value);
        let mut value = original.clone();
        let repeated = value["fields"][0]["options"][0].clone();
        value["fields"][0]["options"]
            .as_array_mut()
            .unwrap()
            .push(repeated);
        variants.push(value);
        let mut value = original.clone();
        value["fields"][0]
            .as_object_mut()
            .unwrap()
            .remove("allowCustom");
        variants.push(value);
        let mut value = original.clone();
        value["fields"][1]["options"] = json!([]);
        variants.push(value);
        let mut value = original.clone();
        value["fields"][0]["unknown"] = json!(true);
        variants.push(value);
        let mut value = original.clone();
        value["fields"][0]["type"] = json!("permission");
        variants.push(value);
        for value in variants {
            assert!(
                !serde_json::from_value::<Question>(value).is_ok_and(|question| question.valid())
            );
        }
    }
    #[test]
    fn lengthy_unicode_descriptions_are_not_silently_truncated() {
        let mut raw = question();
        let long = "Полный текст 😀\n".repeat(1000);
        raw["fields"][1]["description"] = json!(long);
        let decoded: Question = serde_json::from_value(raw).unwrap();
        assert!(decoded.valid());
        let rendered = decoded.render();
        let parts = crate::split(&rendered);
        assert!(parts.len() > 1);
        assert_eq!(parts.concat(), rendered);
        assert!(rendered.contains(&long));
        assert!(parts.iter().all(|part| part.encode_utf16().count() <= 4000));
    }
    #[test]
    fn question_limit_counts_utf8_values_not_json_escape_overhead() {
        let mut raw = question();
        raw["fields"][1]["description"] = json!("\u{0001}".repeat(350_000));
        let decoded: Question = serde_json::from_value(raw).unwrap();
        assert!(serde_json::to_string(&decoded).unwrap().len() > 2 * 1024 * 1024);
        assert!(decoded.valid());
    }
}
