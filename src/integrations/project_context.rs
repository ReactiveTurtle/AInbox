//! Immutable source-supplied display data, never an identity, URL or action target.
use crate::inbox::single_line;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectContext {
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_text: Option<String>,
}

impl ProjectContext {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.title.trim().is_empty()
            || !single_line(&self.title, 240)
            || self
                .icon_text
                .as_ref()
                .is_some_and(|icon| icon.trim().is_empty() || !single_line(icon, 16))
        {
            return Err(
                "projectContext requires a 1-240 character title and optional 1-16 character text icon without controls",
            );
        }
        Ok(())
    }
}
