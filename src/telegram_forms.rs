//! Telegram presentation of native forms. Source keys/values stay inside the adapter.
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Draft {
    pub answers: Map<String, Value>,
    pub skipped: Vec<String>,
    pub selected: Vec<String>,
    pub page: usize,
    pub typing: bool,
    pub submitted: bool,
    pub last_update: Option<i64>,
    pub notice: Option<String>,
}
pub enum Action {
    Changed,
    Submit(Value),
}

fn visible(field: &Value, draft: &Draft) -> bool {
    field["hidden"] != true
        && field["when"].as_array().is_none_or(|conditions| {
            conditions.iter().all(|c| {
                let equal = draft.answers.get(c["key"].as_str().unwrap_or("")) == Some(&c["value"]);
                match c["op"].as_str() {
                    Some("eq") => equal,
                    Some("neq") => !equal,
                    _ => false,
                }
            })
        })
}
fn fields(q: &Value) -> &[Value] {
    q["fields"].as_array().map(Vec::as_slice).unwrap_or(&[])
}
fn current<'a>(q: &'a Value, draft: &Draft) -> Option<(usize, &'a Value)> {
    fields(q).iter().enumerate().find(|(_, f)| {
        visible(f, draft)
            && f["key"].as_str().is_some_and(|k| {
                !draft.answers.contains_key(k) && !draft.skipped.iter().any(|s| s == k)
            })
    })
}
fn commit(draft: &mut Draft, field: &Value, value: Value) -> Result<Action, &'static str> {
    let key = field["key"]
        .as_str()
        .ok_or("Не удалось прочитать вопрос. Откройте исходную сессию.")?;
    draft.answers.insert(key.into(), value);
    draft.selected.clear();
    draft.page = 0;
    draft.typing = false;
    draft.notice = None;
    Ok(Action::Changed)
}
pub fn callback(q: &Value, draft: &mut Draft, data: &str) -> Result<Action, &'static str> {
    if draft.submitted {
        return Err("Ответ уже отправлен; повторная отправка не выполняется.");
    }
    if data == "form:reset" {
        draft.answers.clear();
        draft.skipped.clear();
        draft.selected.clear();
        draft.page = 0;
        draft.typing = false;
        draft.notice = None;
        return Ok(Action::Changed);
    }
    if data == "form:submit" {
        if current(q, draft).is_some() {
            return Err("Сначала заполните вопрос ниже.");
        }
        let answers: Map<String, Value> = fields(q)
            .iter()
            .filter(|f| visible(f, draft))
            .filter_map(|f| {
                let key = f["key"].as_str()?;
                Some((key.to_owned(), draft.answers.get(key)?.clone()))
            })
            .collect();
        draft.submitted = true;
        return Ok(Action::Submit(json!({"answer":answers})));
    }
    let parts: Vec<_> = data.split(':').collect();
    if parts.len() < 3 || parts[0] != "form" {
        return Err("Эта кнопка не относится к вопросу.");
    }
    let (index, field) =
        current(q, draft).ok_or("Все ответы уже выбраны. Нажмите «Отправить ответ».")?;
    if parts[2].parse::<usize>().ok() != Some(index) {
        return Err("Вопрос уже изменился. Используйте текущие кнопки.");
    }
    match parts[1] {
        "select" if parts.len() == 4 => {
            let options = field["options"]
                .as_array()
                .ok_or("Вопрос не содержит этих вариантов.")?;
            let choice = parts[3]
                .parse::<usize>()
                .ok()
                .and_then(|n| options.get(n))
                .and_then(|o| o["value"].as_str())
                .ok_or("Вариант больше недоступен.")?;
            if field["type"] == "multiselect" {
                if let Some(n) = draft.selected.iter().position(|v| v == choice) {
                    draft.selected.remove(n);
                } else {
                    if field["maxItems"]
                        .as_u64()
                        .is_some_and(|max| draft.selected.len() as u64 >= max)
                    {
                        return Err("Достигнуто максимальное число вариантов.");
                    }
                    draft.selected.push(choice.into());
                }
                Ok(Action::Changed)
            } else if field["type"] == "string" {
                commit(draft, field, json!(choice))
            } else {
                Err("Для этого поля нужен другой способ ответа.")
            }
        }
        "boolean" if parts.len() == 4 && field["type"] == "boolean" => match parts[3] {
            "true" => commit(draft, field, json!(true)),
            "false" => commit(draft, field, json!(false)),
            _ => Err("Выберите «Да» или «Нет»."),
        },
        "done" if parts.len() == 3 && field["type"] == "multiselect" => {
            if field["minItems"]
                .as_u64()
                .is_some_and(|min| (draft.selected.len() as u64) < min)
            {
                return Err("Выберите ещё варианты.");
            }
            commit(draft, field, json!(draft.selected.clone()))
        }
        "skip" if parts.len() == 3 && field["required"] != true => {
            draft.skipped.push(
                field["key"]
                    .as_str()
                    .ok_or("Не удалось прочитать поле.")?
                    .into(),
            );
            draft.selected.clear();
            draft.page = 0;
            draft.typing = false;
            Ok(Action::Changed)
        }
        "text" if parts.len() == 3 && free_text(field) => {
            draft.typing = true;
            Ok(Action::Changed)
        }
        "page" if parts.len() == 4 => {
            let page = parts[3]
                .parse::<usize>()
                .map_err(|_| "Страница недоступна.")?;
            let count = field["options"].as_array().map_or(0, Vec::len);
            if page.saturating_mul(12) >= count {
                return Err("Страница недоступна.");
            }
            draft.page = page;
            Ok(Action::Changed)
        }
        _ => Err("Используйте доступные кнопки вопроса."),
    }
}
fn free_text(field: &Value) -> bool {
    match field["type"].as_str() {
        Some("string") => {
            field["options"].as_array().is_none_or(Vec::is_empty) || field["custom"] == true
        }
        Some("number" | "integer") => true,
        Some("multiselect") => field["custom"] == true,
        _ => false,
    }
}
pub fn text(q: &Value, draft: &mut Draft, text: &str) -> Result<Action, &'static str> {
    if draft.submitted {
        return Err("Доставка ответа проверяется; повторно он не отправляется.");
    }
    let (_, field) = current(q, draft).ok_or("Ответы выбраны. Нажмите «Отправить ответ».")?;
    if !free_text(field) {
        return Err("Выберите вариант кнопкой под вопросом.");
    }
    match field["type"].as_str() {
        Some("string") => {
            let length = text.chars().count() as u64;
            if field["minLength"].as_u64().is_some_and(|n| length < n)
                || field["maxLength"].as_u64().is_some_and(|n| length > n)
            {
                return Err("Длина ответа не соответствует ограничениям вопроса.");
            }
            commit(draft, field, json!(text))
        }
        Some("integer") => commit(
            draft,
            field,
            json!(
                text.trim()
                    .parse::<i64>()
                    .map_err(|_| "Введите целое число обычным текстом.")?
            ),
        ),
        Some("number") => {
            let value = text
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite())
                .ok_or("Введите число обычным текстом.")?;
            commit(draft, field, json!(value))
        }
        Some("multiselect") => {
            if !draft.selected.iter().any(|s| s == text) {
                if field["maxItems"]
                    .as_u64()
                    .is_some_and(|max| draft.selected.len() as u64 >= max)
                {
                    return Err("Достигнуто максимальное число вариантов.");
                }
                draft.selected.push(text.into());
            }
            Ok(Action::Changed)
        }
        _ => Err("Это поле нужно заполнить в исходной сессии OpenCode."),
    }
}
pub fn presentation(q: &Value, draft: &Draft) -> (String, Value) {
    let mut rows: Vec<Vec<Value>> = Vec::new();
    let mut hint = String::new();
    let button = |label: &str, data: String| json!({"text":label,"callback_data":data});
    if draft.submitted {
        hint.push_str("\n\nДоставка ответа проверяется. Повторная отправка не выполняется.");
    } else if let Some((index, field)) = current(q, draft) {
        hint.push_str(&format!(
            "\n\nСейчас: {}",
            field["title"].as_str().unwrap_or("Ваш ответ")
        ));
        if let Some(options) = field["options"].as_array() {
            let start = draft.page.saturating_mul(12);
            for (n, o) in options.iter().enumerate().skip(start).take(12) {
                let label = o["label"].as_str().unwrap_or("Вариант");
                let label = if draft
                    .selected
                    .iter()
                    .any(|v| Some(v.as_str()) == o["value"].as_str())
                {
                    format!("✓ {label}")
                } else {
                    label.into()
                };
                rows.push(vec![button(&label, format!("form:select:{index}:{n}"))]);
            }
            let mut pages = Vec::new();
            if draft.page > 0 {
                pages.push(button("←", format!("form:page:{index}:{}", draft.page - 1)))
            }
            if start + 12 < options.len() {
                pages.push(button("→", format!("form:page:{index}:{}", draft.page + 1)))
            }
            if !pages.is_empty() {
                rows.push(pages)
            }
        }
        if field["type"] == "boolean" {
            rows.push(vec![
                button("Да", format!("form:boolean:{index}:true")),
                button("Нет", format!("form:boolean:{index}:false")),
            ]);
        }
        if free_text(field) {
            hint.push_str("\n↩️ Для своего ответа ответьте на это сообщение обычным текстом.");
            if field["options"].as_array().is_some_and(|a| !a.is_empty()) {
                rows.push(vec![button("Свой ответ", format!("form:text:{index}"))]);
            }
        }
        if field["type"] == "multiselect" {
            rows.push(vec![button("Готово", format!("form:done:{index}"))]);
        }
        if field["type"] == "external" {
            hint.push_str("\nЭто поле заполняется в исходной сессии OpenCode.");
        }
        if field["required"] != true {
            rows.push(vec![button("Пропустить", format!("form:skip:{index}"))]);
        }
    } else {
        hint.push_str("\n\nОтветы выбраны. Подтвердите отправку в исходный вопрос.");
        rows.push(vec![button("Отправить ответ", "form:submit".into())]);
    }
    if !draft.submitted && (!draft.answers.is_empty() || !draft.skipped.is_empty()) {
        rows.push(vec![button("Изменить ответы", "form:reset".into())]);
    }
    if let Some(notice) = &draft.notice {
        hint.push_str(&format!("\n\n{notice}"));
    }
    (hint, json!({"inline_keyboard":rows}))
}
pub fn permission_markup(q: &Value) -> Value {
    let mut rows = vec![vec![
        json!({"text":"Разрешить один раз","callback_data":"permission:once"}),
    ]];
    if q["save"].as_array().is_some_and(|a| !a.is_empty()) {
        rows.push(vec![
            json!({"text":"Всегда разрешать","callback_data":"permission:always"}),
        ]);
    }
    rows.push(vec![
        json!({"text":"Запретить","callback_data":"permission:reject"}),
    ]);
    json!({"inline_keyboard":rows})
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn boolean_conditions_custom_text_and_option_pages_follow_source_fields() {
        let options: Vec<Value> = (0..15)
            .map(|n| json!({"value":format!("v{n}"),"label":format!("Вариант {n}")}))
            .collect();
        let q = json!({"fields":[{"key":"enabled","type":"boolean","required":true},{"key":"choice","type":"string","required":true,"custom":true,"when":[{"key":"enabled","op":"eq","value":true}],"options":options}]});
        let mut d = Draft::default();
        callback(&q, &mut d, "form:boolean:0:true").unwrap_or_else(|_| panic!());
        callback(&q, &mut d, "form:page:1:1").unwrap_or_else(|_| panic!());
        let (_, markup) = presentation(&q, &d);
        assert_eq!(markup["inline_keyboard"][0][0]["text"], "Вариант 12");
        text(&q, &mut d, "Свой вариант").unwrap_or_else(|_| panic!());
        let Action::Submit(v) = callback(&q, &mut d, "form:submit").unwrap_or_else(|_| panic!())
        else {
            panic!()
        };
        assert_eq!(
            v,
            json!({"answer":{"enabled":true,"choice":"Свой вариант"}})
        );
    }
    #[test]
    fn choices_are_labels_but_submit_uses_source_values_after_explicit_confirmation() {
        let q = json!({"fields":[{"key":"internal","type":"string","required":true,"title":"Как поступить?","options":[{"value":"technical_value","label":"Продолжить"}]}]});
        let mut d = Draft::default();
        let (_, markup) = presentation(&q, &d);
        assert_eq!(markup["inline_keyboard"][0][0]["text"], "Продолжить");
        assert!(callback(&q, &mut d, "form:select:0:0").is_ok());
        let Action::Submit(v) = callback(&q, &mut d, "form:submit").unwrap_or_else(|_| panic!())
        else {
            panic!()
        };
        assert_eq!(v, json!({"answer":{"internal":"technical_value"}}));
        assert!(callback(&q, &mut d, "form:submit").is_err());
    }
    #[test]
    fn multi_field_drafts_survive_serialization_and_old_buttons_do_not_select_next_field() {
        let q = json!({"fields":[{"key":"first","type":"string","options":[{"value":"a","label":"Первый"}]},{"key":"text","type":"string","required":true}]});
        let mut d = Draft::default();
        callback(&q, &mut d, "form:select:0:0").unwrap_or_else(|_| panic!());
        let mut d: Draft = serde_json::from_str(&serde_json::to_string(&d).unwrap()).unwrap();
        assert!(callback(&q, &mut d, "form:select:0:0").is_err());
        text(&q, &mut d, "Обычный ответ, не JSON").unwrap_or_else(|_| panic!());
        let Action::Submit(v) = callback(&q, &mut d, "form:submit").unwrap_or_else(|_| panic!())
        else {
            panic!()
        };
        assert_eq!(v["answer"]["text"], "Обычный ответ, не JSON");
    }
    #[test]
    fn multiselect_has_an_explicit_done_and_preserves_conditioned_fields() {
        let q = json!({"fields":[{"key":"many","type":"multiselect","minItems":1,"options":[{"value":"a","label":"A"},{"value":"b","label":"B"}]},{"key":"hidden","type":"string","hidden":true}]});
        let mut d = Draft::default();
        assert!(callback(&q, &mut d, "form:done:0").is_err());
        callback(&q, &mut d, "form:select:0:0").unwrap_or_else(|_| panic!());
        callback(&q, &mut d, "form:select:0:1").unwrap_or_else(|_| panic!());
        assert!(callback(&q, &mut d, "form:submit").is_err());
        callback(&q, &mut d, "form:done:0").unwrap_or_else(|_| panic!());
        let Action::Submit(v) = callback(&q, &mut d, "form:submit").unwrap_or_else(|_| panic!())
        else {
            panic!()
        };
        assert_eq!(v, json!({"answer":{"many":["a","b"]}}));
    }
}
