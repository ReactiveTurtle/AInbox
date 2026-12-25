use crate::{
    presentation::{ProjectContext, QuestionContext},
    questions,
};
use serde::{Deserialize, Serialize};

#[derive(Deserialize, Serialize)]
pub(crate) struct Source {
    pub id: i64,
    pub name: String,
}
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Entry {
    pub id: i64,
    pub source: Source,
    pub title: String,
    pub message: String,
    pub source_ref: Option<serde_json::Value>,
    pub created_at_millis: i64,
    pub state: ItemState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_at_millis: Option<i64>,
    #[serde(default)]
    pub question: Option<questions::Question>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completion: Option<Completion>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_context: Option<ProjectContext>,
    #[serde(default)]
    pub available_actions: Vec<String>,
}
#[derive(Serialize)]
pub(crate) struct Completion {}
impl<'de> Deserialize<'de> for Completion {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let fields =
            std::collections::BTreeMap::<String, serde::de::IgnoredAny>::deserialize(deserializer)?;
        if fields.is_empty() {
            Ok(Self {})
        } else {
            Err(serde::de::Error::custom(
                "completion must be an empty object",
            ))
        }
    }
}
#[derive(Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) enum ItemState {
    Active,
    Inactive,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Page {
    pub items: Vec<Entry>,
    pub next_after: Option<i64>,
}

impl Entry {
    pub fn informational(&self) -> bool {
        self.question.is_none()
            && self
                .source_ref
                .as_ref()
                .and_then(|value| value.get("requestId"))
                .is_none_or(serde_json::Value::is_null)
    }
    pub fn content(&self) -> String {
        // Preserve both previous fingerprint layouts exactly for old entries.
        if self.project_context.is_some() {
            serde_json::json!([self.source.id,self.title,self.message,self.source_ref,
                {"completion":self.completion,"sessionTitle":self.session_title,"projectContext":self.project_context}]).to_string()
        } else if self.completion.is_none() && self.session_title.is_none() {
            serde_json::json!([self.source.id, self.title, self.message, self.source_ref])
                .to_string()
        } else {
            serde_json::json!([self.source.id,self.title,self.message,self.source_ref,
                {"completion":self.completion,"sessionTitle":self.session_title}])
            .to_string()
        }
    }
    pub fn parts(&self) -> Vec<String> {
        let session = self
            .source_ref
            .as_ref()
            .and_then(|value| value.get("sessionId"))
            .and_then(serde_json::Value::as_str);
        let heading = if self.completion.is_some() {
            "✅ Выполнение завершено"
        } else if self.question.is_some() {
            "❓ Вопрос от агента"
        } else {
            &self.title
        };
        let mut text = heading.to_owned();
        QuestionContext {
            session_title: self.session_title.as_deref(),
            project: self.project_context.as_ref(),
        }
        .append(&mut text);
        text.push_str(&format!(
            "\nИсточник: {} (#{}), AInbox #{}",
            self.source.name, self.source.id, self.id
        ));
        if let Some(session) = session {
            text.push_str(&format!("\nСессия: {session}"));
        }
        text.push_str("\n\n");
        text.push_str(&self.message);
        if let Some(question) = &self.question {
            text.push_str(&question.render());
        }
        split(&text)
    }
}
pub(crate) fn split(text: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut length = 0;
    for ch in text.chars() {
        if length + ch.len_utf16() > 4000 {
            parts.push(std::mem::take(&mut current));
            length = 0;
        }
        current.push(ch);
        length += ch.len_utf16();
    }
    if !current.is_empty() {
        parts.push(current);
    }
    parts
}
