//! Source-neutral question snapshots, not executable actions or native forms.
use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::inbox::{MAX_MESSAGE_BYTES, single_line};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Question {
    #[schema(min_items = 1, max_items = 32)]
    pub fields: Vec<QuestionField>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum QuestionField {
    Text {
        key: String,
        title: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        description: Option<String>,
        required: bool,
    },
    SingleChoice {
        key: String,
        title: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        description: Option<String>,
        required: bool,
        #[schema(min_items = 1, max_items = 100)]
        options: Vec<QuestionOption>,
        #[serde(rename = "allowCustom")]
        allow_custom: bool,
    },
    MultipleChoice {
        key: String,
        title: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        description: Option<String>,
        required: bool,
        #[schema(min_items = 1, max_items = 100)]
        options: Vec<QuestionOption>,
        #[serde(rename = "allowCustom")]
        allow_custom: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct QuestionOption {
    pub value: String,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

fn line(value: &str, max: usize) -> bool {
    !value.trim().is_empty() && single_line(value, max)
}

fn description_bytes(value: &Option<String>) -> Result<usize, &'static str> {
    match value {
        Some(text) if text.trim().is_empty() || text.contains('\0') => {
            Err("Question descriptions must be nonblank text without NUL")
        }
        Some(text) => Ok(text.len()),
        None => Ok(0),
    }
}

impl Question {
    pub fn validate(&self) -> Result<(), &'static str> {
        if !(1..=32).contains(&self.fields.len()) {
            return Err("Question must have 1-32 fields");
        }
        let mut keys = HashSet::new();
        let mut bytes = 0;
        for field in &self.fields {
            let (key, title, description, options, tag) = match field {
                QuestionField::Text {
                    key,
                    title,
                    description,
                    ..
                } => (key, title, description, None, "text"),
                QuestionField::SingleChoice {
                    key,
                    title,
                    description,
                    options,
                    ..
                } => (key, title, description, Some(options), "singleChoice"),
                QuestionField::MultipleChoice {
                    key,
                    title,
                    description,
                    options,
                    ..
                } => (key, title, description, Some(options), "multipleChoice"),
            };
            if !line(key, 200) || !keys.insert(key) || !line(title, 240) {
                return Err(
                    "Question field keys must be unique nonblank 1-200 character identifiers and titles 1-240, without controls",
                );
            }
            bytes += key.len() + title.len() + tag.len() + description_bytes(description)?;
            if let Some(options) = options {
                if !(1..=100).contains(&options.len()) {
                    return Err("Question choice fields must have 1-100 options");
                }
                let mut values = HashSet::new();
                for option in options {
                    if !line(&option.value, 200)
                        || !values.insert(&option.value)
                        || !line(&option.label, 240)
                    {
                        return Err(
                            "Question option values must be unique nonblank 1-200 character identifiers and labels 1-240, without controls",
                        );
                    }
                    bytes += option.value.len()
                        + option.label.len()
                        + description_bytes(&option.description)?;
                }
            }
        }
        if bytes > MAX_MESSAGE_BYTES {
            return Err("Question string values must not exceed 1 MiB of UTF-8 text");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn text() -> Value {
        json!({"fields":[{"type":"text","key":" key ","title":" Вопрос ","description":"  Текст\n😀  ","required":false}]})
    }
    fn validate(value: Value) -> Result<(), &'static str> {
        serde_json::from_value::<Question>(value)
            .unwrap()
            .validate()
    }

    #[test]
    fn exact_text_keys_and_values_are_not_normalized() {
        let value = text();
        let question: Question = serde_json::from_value(value.clone()).unwrap();
        question.validate().unwrap();
        assert_eq!(serde_json::to_value(question).unwrap(), value);
    }

    #[test]
    fn field_and_choice_counts_keys_and_text_limits_are_enforced() {
        let mut value = text();
        value["fields"] = json!([]);
        assert!(validate(value).is_err());
        let mut value = text();
        value["fields"] = (0..32)
            .map(
                |i| json!({"type":"text","key":format!("k{i}"),"title":"Question","required":true}),
            )
            .collect();
        validate(value.clone()).unwrap();
        value["fields"]
            .as_array_mut()
            .unwrap()
            .push(json!({"type":"text","key":"extra","title":"Extra","required":false}));
        assert!(validate(value).is_err());
        for (field, invalid) in [
            ("key", " "),
            ("key", "a\n"),
            ("title", " "),
            ("description", "\0"),
            ("description", " \n "),
        ] {
            let mut value = text();
            value["fields"][0][field] = invalid.into();
            assert!(validate(value).is_err());
        }
        for (field, max) in [("key", 200), ("title", 240)] {
            let mut value = text();
            value["fields"][0][field] = "я".repeat(max).into();
            validate(value.clone()).unwrap();
            value["fields"][0][field] = "я".repeat(max + 1).into();
            assert!(validate(value).is_err());
        }
        let mut value = text();
        let duplicate = value["fields"][0].clone();
        value["fields"].as_array_mut().unwrap().push(duplicate);
        assert!(validate(value).is_err());
        for kind in ["singleChoice", "multipleChoice"] {
            let mut value = json!({"fields":[{"type":kind,"key":"q","title":"Question","required":true,"allowCustom":true,"options":[]}]});
            assert!(validate(value.clone()).is_err());
            value["fields"][0]["options"] = (0..100)
                .map(|i| json!({"value":format!("v{i}"),"label":"Label"}))
                .collect();
            validate(value.clone()).unwrap();
            let mut too_many = value.clone();
            too_many["fields"][0]["options"]
                .as_array_mut()
                .unwrap()
                .push(json!({"value":"extra","label":"Extra"}));
            assert!(validate(too_many).is_err());
            for (field, invalid) in [
                ("value", " "),
                ("value", "a\n"),
                ("label", " "),
                ("label", "a\n"),
                ("description", "\0"),
            ] {
                let mut invalid_option = value.clone();
                invalid_option["fields"][0]["options"][0][field] = invalid.into();
                assert!(validate(invalid_option).is_err());
            }
            let option = value["fields"][0]["options"][0].clone();
            value["fields"][0]["options"][1] = option;
            assert!(validate(value).is_err());
        }
    }

    #[test]
    fn total_budget_counts_utf8_bytes_not_chars_and_never_truncates() {
        let mut value = json!({"fields":[{"type":"text","key":"k","title":"t","description":"","required":true}]});
        // type=text (4), key=k (1), title=t (1).
        value["fields"][0]["description"] = "я".repeat((MAX_MESSAGE_BYTES - 6) / 2).into();
        validate(value.clone()).unwrap();
        let extra = format!("{}x", value["fields"][0]["description"].as_str().unwrap());
        value["fields"][0]["description"] = extra.into();
        assert!(validate(value).is_err());
    }

    #[test]
    fn unsupported_shapes_and_missing_booleans_are_schema_errors() {
        for field in [
            json!({"type":"text","key":"q","title":"Q"}),
            json!({"type":"text","key":"q","title":"Q","required":true,"options":[]}),
            json!({"type":"text","key":"q","title":"Q","required":true,"when":[]}),
            json!({"type":"singleChoice","key":"q","title":"Q","required":true,"options":[{"value":"v","label":"V"}]}),
            json!({"type":"external","key":"q","title":"Q","required":true,"url":"http://other/"}),
        ] {
            assert!(serde_json::from_value::<Question>(json!({"fields":[field]})).is_err());
        }
    }
}
