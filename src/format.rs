//! Plain Telegram text: source data is never interpreted as HTML/Markdown.
use serde_json::Value;

const COMPLETED: &str = "✅ Выполнение завершено";
const CONTINUED: &str = "🚀 Продолжение отправлено";
pub fn text_request(body: &str, status: &str) -> String {
    let heading = match status {
        "pending" => "🟡 Ожидает ответа",
        "answered" => "📨 Ответ сохранён · ожидает применения",
        "applied" => "✅ Ответ применён владельцем",
        "rejected" => "⛔ Ответ отклонён владельцем",
        _ => "🗃️ Запрос закрыт",
    };
    let instruction = if status == "pending" {
        "\n\n↩️ Ответьте на это сообщение текстом."
    } else {
        ""
    };
    format!("{heading}\n{body}{instruction}")
}

pub fn context(agent: &str, title: &str, id: &str, dir: &str) -> String {
    format!("Источник: OpenCode · {agent}\nСессия: {title}\nID: {id}\n📁 Проект: {dir}")
}

pub fn completion(agent: &str, title: &str, id: &str, dir: &str, body: &str) -> String {
    format!(
        "{COMPLETED}\n{}\n\n{body}\n\n↩️ Ответьте на это сообщение, чтобы продолжить эту сессию.",
        context(agent, title, id, dir)
    )
}

/// Also upgrades legacy chunks without re-splitting or dropping their text.
pub fn completion_status(body: &str, answered: bool) -> String {
    let status = if answered { CONTINUED } else { COMPLETED };
    let rest = [
        COMPLETED,
        CONTINUED,
        "🏁 Выполнение завершено",
        "↩️ Продолжение отправлено",
    ]
    .iter()
    .find_map(|prefix| body.strip_prefix(prefix));
    match rest {
        Some(rest) => format!("{status}{rest}"),
        None => format!("{status}\n{body}"),
    }
}

pub fn question(q: &Value, context: &str, active: bool, answered: bool) -> String {
    question_text(q, context, active, answered, true)
}

/// Read-only UI must not invite pressing transport-specific controls it does not render.
pub fn question_readonly(q: &Value, active: bool, answered: bool) -> String {
    question_text(q, "Источник: OpenCode", active, answered, false)
}

fn question_text(
    q: &Value,
    context: &str,
    active: bool,
    answered: bool,
    interactive: bool,
) -> String {
    let permission = q["kind"] == "permission";
    let status = if answered {
        "📨 Ответ отправлен в OpenCode"
    } else if !active {
        "🗃️ Закрыт в OpenCode"
    } else if permission {
        "🛡️ Ожидает разрешения"
    } else {
        "🟡 Ожидает ответа"
    };
    let kind = if permission {
        "Запрос разрешения"
    } else {
        "Вопрос"
    };
    let mut text = format!(
        "{status}\n{context}\n\n{kind}: {}",
        q[if permission { "action" } else { "title" }]
            .as_str()
            .unwrap_or("")
    );
    if permission {
        if let Some(resources) = q["resources"].as_array() {
            for r in resources {
                if let Some(r) = r.as_str() {
                    text.push_str(&format!("\n• {r}"));
                }
            }
        }
        if let Some(message) = q["message"].as_str() {
            text.push_str(&format!("\n{message}"));
        }
    } else if let Some(fields) = q["fields"].as_array() {
        for f in fields.iter().filter(|f| f["hidden"] != true) {
            text.push_str(&format!(
                "\n\n• {}",
                f["title"].as_str().unwrap_or("Ваш ответ")
            ));
            if let Some(d) = f["description"].as_str() {
                text.push_str(&format!("\n{d}"));
            }
            if let Some(options) = f["options"].as_array() {
                for (index, o) in options.iter().enumerate() {
                    text.push_str(&format!(
                        "\n  – {}: {}",
                        index + 1,
                        o["label"].as_str().unwrap_or("")
                    ));
                    if let Some(d) = o["description"].as_str() {
                        text.push_str(&format!(" — {d}"));
                    }
                }
            }
        }
    }
    if interactive && active && !answered {
        text.push_str(if permission {
            "\n\nВыберите явное решение кнопкой под запросом."
        } else {
            "\n\nВыберите ответ кнопками под вопросом."
        });
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn readonly_questions_preserve_state_and_content_without_inventing_controls() {
        for payload in [
            json!({"kind":"permission","action":"run","message":"Точный запрос","resources":["project"]}),
            json!({"kind":"form","title":"Выбор","fields":[{"title":"Какой?","options":[{"label":"Первый"}]}]}),
        ] {
            let body = question_readonly(&payload, true, false);
            assert!(body.contains("Ожидает"));
            assert!(!body.contains("под запросом"));
            assert!(!body.contains("под вопросом"));
            assert!(body.contains(if payload["kind"] == "permission" {
                "Точный запрос"
            } else {
                "Первый"
            }));
            assert!(question_readonly(&payload, false, false).contains("Закрыт в OpenCode"));
        }
    }

    #[test]
    fn context_preserves_address_and_literal_text() {
        let s = completion("Agent", "<Test>", "ses_1", "C:/project", "A < B & C");
        for part in [COMPLETED, "<Test>", "ses_1", "C:/project", "A < B & C"] {
            assert!(s.contains(part));
        }
    }

    #[test]
    fn legacy_chunks_keep_their_entire_text_and_fit() {
        let old = "😀".repeat(2000);
        let new = completion_status(&old, false);
        assert!(new.ends_with(&old));
        assert!(new.encode_utf16().count() <= 4096);
        let answered = completion_status(&new, true);
        assert!(answered.starts_with(CONTINUED));
        assert_eq!(completion_status(&answered, true), answered);
        assert!(answered.ends_with(&old));
    }

    #[test]
    fn disappearance_is_not_claimed_as_an_answer() {
        let q = json!({"kind":"form","title":"Choose","fields":[{"key":"choice","title":"Вариант","description":"Какой?","options":[{"value":"a","label":"Первый"}]}]});
        let pending = question(&q, "context", true, false);
        assert!(pending.starts_with("🟡"));
        assert!(pending.contains("Какой?"));
        assert!(pending.contains("1: Первый"));
        assert!(!pending.contains("JSON"));
        assert!(!pending.contains("[choice]"));
        assert!(question(&q, "context", false, false).starts_with("🗃️"));
        assert!(question(&q, "context", true, true).starts_with("📨"));
        assert!(!question(&q, "context", false, true).contains("JSON"));
    }
    #[test]
    fn replaces_previous_status_emoji_without_duplicating_headers() {
        for old in ["🏁 Выполнение завершено", "↩️ Продолжение отправлено"]
        {
            let body = format!("{old}\nLegacy answer");
            assert_eq!(
                completion_status(&body, false),
                format!("{COMPLETED}\nLegacy answer")
            );
            assert_eq!(
                completion_status(&body, true),
                format!("{CONTINUED}\nLegacy answer")
            );
        }
    }
    #[test]
    fn workflow_reply_states_fit_even_for_a_full_unicode_chunk() {
        let body = "😀".repeat(2000);
        for status in ["pending", "answered", "applied", "rejected", "cancelled"] {
            let text = text_request(&body, status);
            assert!(text.contains(&body));
            assert!(text.encode_utf16().count() <= 4096);
            assert_eq!(
                text.contains("Ответьте на это сообщение"),
                status == "pending"
            );
        }
    }
}
