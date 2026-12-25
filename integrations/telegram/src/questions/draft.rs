use super::{FieldType, Question};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Draft {
    field: usize,
    page: usize,
    pub revision: u32,
    custom: bool,
    pub answers: Map<String, Value>,
}

impl Question {
    fn answer_valid(&self, answer: &Map<String, Value>, complete: bool) -> bool {
        if answer
            .keys()
            .any(|key| !self.fields.iter().any(|field| field.key == *key))
        {
            return false;
        }
        self.fields.iter().all(|field| {
            let Some(value) = answer.get(&field.key) else {
                return !complete || !field.required;
            };
            let text = |value: &Value| {
                value.as_str().is_some_and(|text| {
                    !text.contains('\0') && (!field.required || !text.trim().is_empty())
                })
            };
            let option = |value: &Value| {
                field.allow_custom == Some(true)
                    || field.options.as_ref().is_some_and(|options| {
                        options
                            .iter()
                            .any(|option| value.as_str() == Some(option.value.as_str()))
                    })
            };
            match field.kind {
                FieldType::Text => text(value),
                FieldType::SingleChoice => text(value) && option(value),
                FieldType::MultipleChoice => value.as_array().is_some_and(|values| {
                    (!field.required || !values.is_empty())
                        && values.iter().all(|value| text(value) && option(value))
                        && values
                            .iter()
                            .enumerate()
                            .all(|(i, value)| !values[..i].contains(value))
                }),
            }
        }) && answer
            .iter()
            .map(|(key, value)| {
                key.len()
                    + match value {
                        Value::String(text) => text.len(),
                        Value::Array(values) => {
                            values.iter().filter_map(Value::as_str).map(str::len).sum()
                        }
                        _ => 0,
                    }
            })
            .sum::<usize>()
            <= 1024 * 1024
    }
}

impl Draft {
    pub fn new() -> Self {
        Self {
            field: 0,
            page: 0,
            revision: 0,
            custom: false,
            answers: Map::new(),
        }
    }
    pub fn valid(&self, question: &Question) -> bool {
        question.valid()
            && self.field <= question.fields.len()
            && self.page < 10
            && question.answer_valid(&self.answers, false)
    }
    fn advance(&mut self) {
        self.field += 1;
        self.page = 0;
        self.custom = false;
    }
    /// Returns true only for the explicit final confirmation, never for a selection.
    pub fn callback(&mut self, question: &Question, operation: &str) -> Option<bool> {
        self.revision.checked_add(1)?;
        if operation == "b" && self.field > 0 {
            self.field -= 1;
            self.page = 0;
            self.custom = false;
        } else if self.field == question.fields.len() {
            if operation != "s" || !question.answer_valid(&self.answers, true) {
                return None;
            }
            self.revision += 1;
            return Some(true);
        } else {
            let field = &question.fields[self.field];
            if let Some(raw) = operation.strip_prefix('v') {
                let index: usize = raw.parse().ok()?;
                if index / 10 != self.page {
                    return None;
                }
                let choice = field.options.as_ref()?.get(index)?;
                if field.kind == FieldType::MultipleChoice {
                    let mut values = self
                        .answers
                        .get(&field.key)
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default();
                    let value = json!(choice.value);
                    if let Some(index) = values.iter().position(|item| item == &value) {
                        values.remove(index);
                    } else {
                        values.push(value);
                    }
                    if values.is_empty() {
                        self.answers.remove(&field.key);
                    } else {
                        self.answers.insert(field.key.clone(), json!(values));
                    }
                    self.custom = false;
                } else if field.kind == FieldType::SingleChoice {
                    self.answers.insert(field.key.clone(), json!(choice.value));
                    self.advance();
                } else {
                    return None;
                }
            } else if let Some(raw) = operation.strip_prefix('p') {
                let page: usize = raw.parse().ok()?;
                if page >= 10 || page * 10 >= field.options.as_ref()?.len() {
                    return None;
                }
                self.page = page;
            } else if operation == "c" && field.allow_custom == Some(true) {
                self.custom = true;
            } else if operation == "x" && !field.required {
                self.answers.remove(&field.key);
                self.advance();
            } else if operation == "n" && field.kind == FieldType::MultipleChoice {
                if field.required && !self.answers.contains_key(&field.key) {
                    return None;
                }
                self.advance();
            } else {
                return None;
            }
        }
        self.revision += 1;
        Some(false)
    }
    pub fn text(&mut self, question: &Question, text: &str) -> bool {
        if self.revision == u32::MAX
            || text.trim().is_empty()
            || text.contains('\0')
            || text.len() > 1024 * 1024
        {
            return false;
        }
        let Some(field) = question.fields.get(self.field) else {
            return false;
        };
        if field.kind != FieldType::Text && !(self.custom && field.allow_custom == Some(true)) {
            return false;
        }
        if field.kind == FieldType::MultipleChoice {
            let mut values = self
                .answers
                .get(&field.key)
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            if !values.contains(&json!(text)) {
                values.push(json!(text));
            }
            self.answers.insert(field.key.clone(), json!(values));
        } else {
            self.answers.insert(field.key.clone(), json!(text));
            self.advance();
        }
        if !question.answer_valid(&self.answers, false) {
            return false;
        }
        self.revision += 1;
        true
    }
    pub(crate) fn selection_summary(&self, question: &Question) -> String {
        let mut summary = String::new();
        for field in &question.fields {
            let Some(answer) = self.answers.get(&field.key) else {
                continue;
            };
            let label = |value: &str| {
                field
                    .options
                    .as_ref()
                    .and_then(|options| options.iter().find(|option| option.value == value))
                    .map_or(value.to_owned(), |option| option.label.clone())
            };
            let values = if let Some(value) = answer.as_str() {
                vec![label(value)]
            } else if let Some(values) = answer.as_array() {
                values.iter().filter_map(Value::as_str).map(label).collect()
            } else {
                continue;
            };
            summary.push_str(&format!("\n• {}: {}", field.title, values.join("; ")));
        }
        if summary.is_empty() {
            return summary;
        }
        // A visible preview only; the exact full answer remains unchanged in the draft.
        let mut preview = String::from("\n\nВыбрано:");
        let mut units = 0;
        for ch in summary.chars() {
            units += ch.len_utf16();
            if units > 1200 {
                preview.push_str("…\n(Предпросмотр; ответ сохранён полностью.)");
                return preview;
            }
            preview.push(ch);
        }
        preview
    }
    pub fn view(
        &self,
        question: &Question,
        token: &str,
        entry: i64,
        outcome: &str,
        allowed: bool,
        context: crate::presentation::QuestionContext<'_>,
    ) -> (String, Value) {
        let mut rows = Vec::new();
        let button = |label: String, operation: String| json!({"text":label,"callback_data":format!("q:{token}:{}:{operation}",self.revision)});
        let mut text = format!("❓ Вопрос от агента · AInbox #{entry}");
        context.append(&mut text);
        text.push('\n');
        if outcome != "editing" || !allowed {
            text.push_str(match outcome {
                "accepted" => "✅ Ответ передан исходному вопросу.",
                "stale" => "Вопрос уже неактуален. Ответ не отправлен.",
                "rejected" => "Ответ не передан: проверьте доступ в AInbox.",
                "unknown" => "Результат передачи неизвестен. Повторно не отправляю.",
                _ => "Ответ сохранён для передачи. Ожидаю результат.",
            });
        } else if let Some(field) = question.fields.get(self.field) {
            text.push_str(&format!(
                "Поле {}/{} · шаг {}\n{}",
                self.field + 1,
                question.fields.len(),
                self.revision,
                field.title
            ));
            if field.kind == FieldType::Text || self.custom {
                text.push_str("\n↪️ Ответьте обычным текстом на ЭТО сообщение.");
            }
            if let Some(options) = &field.options {
                for (index, option) in options.iter().enumerate().skip(self.page * 10).take(10) {
                    let selected = self.answers.get(&field.key).is_some_and(|value| {
                        value.as_str() == Some(option.value.as_str())
                            || value
                                .as_array()
                                .is_some_and(|values| values.contains(&json!(option.value)))
                    });
                    rows.push(vec![button(
                        format!("{}{}", if selected { "☑️ " } else { "" }, option.label),
                        format!("v{index}"),
                    )]);
                }
                let mut pages = Vec::new();
                if self.page > 0 {
                    pages.push(button("◀ Варианты".into(), format!("p{}", self.page - 1)));
                }
                if (self.page + 1) * 10 < options.len() {
                    pages.push(button("Варианты ▶".into(), format!("p{}", self.page + 1)));
                }
                if !pages.is_empty() {
                    rows.push(pages);
                }
                if field.allow_custom == Some(true) {
                    rows.push(vec![button("✍ Свой вариант".into(), "c".into())]);
                }
                if field.kind == FieldType::MultipleChoice {
                    let count = self
                        .answers
                        .get(&field.key)
                        .and_then(Value::as_array)
                        .map_or(0, Vec::len);
                    text.push_str(&format!(
                        "\nВыбрано: {count}. Можно отметить несколько вариантов."
                    ));
                    rows.push(vec![button("Далее".into(), "n".into())]);
                }
            }
            let mut navigation = Vec::new();
            if self.field > 0 {
                navigation.push(button("Назад".into(), "b".into()));
            }
            if !field.required {
                navigation.push(button("Пропустить".into(), "x".into()));
            }
            if !navigation.is_empty() {
                rows.push(navigation);
            }
        } else {
            text.push_str(&format!("Черновик заполнен · шаг {}.\nНажмите «Отправить» для передачи исходному вопросу или «Назад» для изменения.",self.revision));
            rows.push(vec![
                button("Назад".into(), "b".into()),
                button("Отправить".into(), "s".into()),
            ]);
        }
        text.push_str(&self.selection_summary(question));
        (text, json!({"inline_keyboard":rows}))
    }
}

#[cfg(test)]
#[path = "draft_tests.rs"]
mod tests;
