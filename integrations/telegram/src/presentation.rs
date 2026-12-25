//! Consumer display context only. No native lookup, icon downloads or action identities.
use crate::Error;
use serde::{Deserialize, Serialize};

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ProjectContext {
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_text: Option<String>,
}
impl ProjectContext {
    pub fn valid(&self) -> bool {
        let line = |value: &str, max: usize| {
            !value.trim().is_empty()
                && value.chars().count() <= max
                && !value.chars().any(char::is_control)
        };
        line(&self.title, 240) && self.icon_text.as_ref().is_none_or(|icon| line(icon, 16))
    }
    pub fn decode(raw: Option<&str>) -> Result<Option<Self>, Error> {
        let context = raw
            .map(serde_json::from_str::<Self>)
            .transpose()
            .map_err(|_| Error::ForeignState)?;
        if context.as_ref().is_some_and(|context| !context.valid()) {
            return Err(Error::ForeignState);
        }
        Ok(context)
    }
}
#[derive(Clone, Copy, Default)]
pub(crate) struct QuestionContext<'a> {
    pub session_title: Option<&'a str>,
    pub project: Option<&'a ProjectContext>,
}
impl QuestionContext<'_> {
    pub fn append(self, text: &mut String) {
        if let Some(project) = self.project {
            text.push_str(&format!(
                "\n{} {}",
                project.icon_text.as_deref().unwrap_or("📁"),
                project.title
            ));
        }
        if let Some(title) = self.session_title {
            text.push_str(&format!("\n💬 {title}"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        entry::Entry,
        questions::{Draft, Question},
    };
    use serde_json::json;
    fn raw() -> serde_json::Value {
        json!({"id":1,"source":{"id":2,"name":"Source"},"title":"Question","message":"Exact text",
        "sourceRef":{"projectId":"project","sessionId":"ses_original","requestId":"frm_original"},"createdAtMillis":3,"state":"active"})
    }
    #[test]
    fn old_content_fingerprints_and_text_layouts_are_unchanged() {
        let value = raw();
        let old: Entry = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(
            old.content(),
            json!([2, "Question", "Exact text", value["sourceRef"]]).to_string()
        );
        let mut titled = value.clone();
        titled["sessionTitle"] = "Old session".into();
        let entry: Entry = serde_json::from_value(titled).unwrap();
        assert_eq!(entry.content(),json!([2,"Question","Exact text",value["sourceRef"],{"completion":null,"sessionTitle":"Old session"}]).to_string());
        assert_eq!(
            entry.parts().concat(),
            "Question\n💬 Old session\nИсточник: Source (#2), AInbox #1\nСессия: ses_original\n\nExact text"
        );
    }
    #[test]
    fn project_display_is_literal_bounded_and_present_on_initial_and_draft_messages() {
        let mut value = raw();
        value["projectContext"] = json!({"title":"AInbox <b>literal</b>","iconText":"🧰"});
        value["sessionTitle"] = "Exact session".into();
        let entry: Entry = serde_json::from_value(value).unwrap();
        assert!(
            entry
                .parts()
                .concat()
                .contains("🧰 AInbox <b>literal</b>\n💬 Exact session")
        );
        let question: Question = serde_json::from_value(
            json!({"fields":[{"type":"text","key":"note","title":"Answer","required":false}]}),
        )
        .unwrap();
        let (text, _) = Draft::new().view(
            &question,
            &"a".repeat(32),
            1,
            "editing",
            true,
            QuestionContext {
                session_title: entry.session_title.as_deref(),
                project: entry.project_context.as_ref(),
            },
        );
        assert!(text.contains("🧰 AInbox <b>literal</b>\n💬 Exact session"));
        assert!(ProjectContext::decode(Some("{\"title\":\"A\",\"iconText\":\"\"}")).is_err());
        assert!(
            ProjectContext::decode(Some("{\"title\":\"A\",\"url\":\"https://invalid\"}")).is_err()
        );
        assert!(ProjectContext::decode(None).unwrap().is_none());
    }
}
