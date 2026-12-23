//! Bounded original PNG delivery, not a local-file/URL fetching interface.
use crate::{service::ServiceError, telegram::TelegramState};
use serde::Serialize;

pub const MAX_PNG_BYTES: usize = 8 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ScreenshotState {
    Staged,
    Pending,
    Sending,
    Sent,
    Failed,
    Unknown,
    Cancelled,
}
impl ScreenshotState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Staged => "staged",
            Self::Pending => "pending",
            Self::Sending => "sending",
            Self::Sent => "sent",
            Self::Failed => "failed",
            Self::Unknown => "unknown",
            Self::Cancelled => "cancelled",
        }
    }
    pub fn parse(value: &str) -> Result<Self, ServiceError> {
        match value {
            "staged" => Ok(Self::Staged),
            "pending" => Ok(Self::Pending),
            "sending" => Ok(Self::Sending),
            "sent" => Ok(Self::Sent),
            "failed" => Ok(Self::Failed),
            "unknown" => Ok(Self::Unknown),
            "cancelled" => Ok(Self::Cancelled),
            _ => Err(ServiceError::Unavailable),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ScreenshotTarget {
    pub revision: String,
    pub bot: i64,
    pub chat: i64,
    pub user: i64,
    pub token_ref: String,
}
impl ScreenshotTarget {
    pub fn from_settings(s: &TelegramState) -> Option<Self> {
        let c = s.connection.as_ref()?;
        let r = c.recipient.as_ref()?;
        Some(Self {
            revision: c.revision.clone(),
            bot: c.bot.id,
            chat: r.chat_id,
            user: r.user_id,
            token_ref: c.token_ref.clone(),
        })
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScreenshotView {
    pub request_id: String,
    pub state: ScreenshotState,
    pub message_id: Option<i64>,
    pub created_at_millis: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attachment: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub binding: Option<ScreenshotBinding>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failure_reason: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ScreenshotSource {
    pub origin: String,
    pub session: String,
}

/// Immutable attribution, not proof of native ownership or delivery permission.
/// Admission at the application boundary must verify the configured connection
/// and the exact native tool message before calling the storage adapter.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScreenshotBinding {
    pub origin: String,
    pub session_id: String,
    pub anchor_message_id: String,
}

#[cfg(any(feature = "legacy-postgres", test))]
impl ScreenshotBinding {
    pub(crate) fn validate(&self) -> Result<(), ServiceError> {
        if self.origin.is_empty()
            || self.origin.len() > 2048
            || self.origin.trim() != self.origin
            || self.origin.bytes().any(|byte| byte.is_ascii_control())
        {
            return Err(ServiceError::Invalid("Provide an explicit OpenCode origin"));
        }
        for (value, prefix) in [
            (self.session_id.as_str(), "ses_"),
            (self.anchor_message_id.as_str(), "msg_"),
        ] {
            if !value.starts_with(prefix)
                || value.len() <= prefix.len()
                || value.len() > 128
                || !value
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
            {
                return Err(ServiceError::Invalid(
                    "Provide explicit valid session and anchor message identifiers",
                ));
            }
        }
        Ok(())
    }
}

pub fn attachment_reference(id: &str) -> String {
    format!("[Скриншот](ainbox://screenshots/{id})")
}

/// Only the final block of explicit references to previously admitted bytes is special.
/// Ordinary Markdown, local paths and URLs are never fetched or interpreted.
pub fn completion_attachments(text: &str) -> Result<(String, Vec<String>), ServiceError> {
    let mut ids = Vec::new();
    let mut start = text.len();
    let mut cursor = text.len();
    for line in text.split_inclusive('\n').rev() {
        cursor -= line.len();
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(id) = trimmed
            .strip_prefix("[Скриншот](ainbox://screenshots/")
            .and_then(|s| s.strip_suffix(')'))
        {
            validate_id(id)?;
            ids.push(id.to_owned());
        } else {
            break;
        }
        start = cursor;
    }
    if ids.is_empty() {
        Ok((text.into(), ids))
    } else {
        ids.reverse();
        let mut seen = std::collections::HashSet::new();
        ids.retain(|id| seen.insert(id.clone()));
        if ids.len() > 10 {
            return Err(ServiceError::Invalid(
                "At most 10 screenshots per completion",
            ));
        }
        Ok((text[..start].into(), ids))
    }
}

/// Conservative UTF-16 bounds also keep emoji within Telegram's limits.
/// Reserve space for the completion status on every part.
pub fn completion_parts(text: &str, images: usize) -> Vec<String> {
    let first_limit = if images == 0 { 4000 } else { 950 };
    let end = text
        .char_indices()
        .scan(0, |units, (offset, c)| {
            *units += c.len_utf16();
            Some((offset, *units))
        })
        .find(|(_, units)| *units > first_limit)
        .map(|(offset, _)| offset)
        .unwrap_or(text.len());
    let mut parts = vec![text[..end].to_owned()];
    for index in 1..images {
        parts.push(format!("Скриншот {} из {images}", index + 1));
    }
    let mut tail = String::new();
    let mut units = 0;
    for c in text[end..].chars() {
        if units + c.len_utf16() > 4000 {
            parts.push(std::mem::take(&mut tail));
            units = 0;
        }
        tail.push(c);
        units += c.len_utf16();
    }
    if !tail.is_empty() {
        parts.push(tail);
    }
    parts
}

pub fn validate_id(id: &str) -> Result<(), ServiceError> {
    if id.is_empty()
        || id.len() > 120
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err(ServiceError::Invalid(
            "requestId must be 1-120 ASCII letters, digits, hyphens or underscores",
        ));
    }
    Ok(())
}

/// Sniff PNG/IHDR and dimensions without decompressing untrusted image data.
pub fn validate_png(bytes: &[u8]) -> Result<(), ServiceError> {
    if bytes.len() < 45
        || bytes.len() > MAX_PNG_BYTES
        || &bytes[..8] != b"\x89PNG\r\n\x1a\n"
        || &bytes[8..16] != b"\0\0\0\rIHDR"
    {
        return Err(ServiceError::Invalid(
            "Provide a PNG screenshot of at most 8 MiB",
        ));
    }
    let width = u32::from_be_bytes(bytes[16..20].try_into().unwrap());
    let height = u32::from_be_bytes(bytes[20..24].try_into().unwrap());
    if width == 0
        || height == 0
        || width > 16384
        || height > 16384
        || u64::from(width) * u64::from(height) > 40_000_000
    {
        return Err(ServiceError::Invalid(
            "Screenshot dimensions exceed 16384 pixels per side or 40 megapixels",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn binding_validation_preserves_exact_source_and_rejects_ambiguous_identifiers() {
        let binding = ScreenshotBinding {
            origin: "http://127.0.0.1:5218/".into(),
            session_id: "ses_exact".into(),
            anchor_message_id: "msg_exact".into(),
        };
        assert!(binding.validate().is_ok());
        for origin in [
            "",
            " http://127.0.0.1/",
            "http://127.0.0.1/\n",
            "native\0origin",
        ] {
            assert!(
                ScreenshotBinding {
                    origin: origin.into(),
                    ..binding.clone()
                }
                .validate()
                .is_err()
            );
        }
        for session in [
            "ses_",
            "ses_a/../b",
            "ses_a?other=b",
            "msg_wrong",
            "ses_чужая",
        ] {
            assert!(
                ScreenshotBinding {
                    session_id: session.into(),
                    ..binding.clone()
                }
                .validate()
                .is_err()
            );
        }
        for message in [
            "msg_",
            "ses_wrong",
            "msg_a\nb",
            "msg_a?other=b",
            "msg_чужое",
        ] {
            assert!(
                ScreenshotBinding {
                    anchor_message_id: message.into(),
                    ..binding.clone()
                }
                .validate()
                .is_err()
            );
        }
        assert!(
            ScreenshotBinding {
                origin: "a".repeat(2049),
                ..binding.clone()
            }
            .validate()
            .is_err()
        );
        assert!(
            ScreenshotBinding {
                session_id: format!("ses_{}", "a".repeat(125)),
                ..binding.clone()
            }
            .validate()
            .is_err()
        );
        assert!(
            ScreenshotBinding {
                anchor_message_id: format!("msg_{}", "a".repeat(124)),
                ..binding.clone()
            }
            .validate()
            .is_ok()
        );
        assert!(
            ScreenshotBinding {
                anchor_message_id: format!("msg_{}", "a".repeat(125)),
                ..binding
            }
            .validate()
            .is_err()
        );
    }

    #[test]
    fn anchored_status_returns_binding_not_a_reference_and_legacy_shape_is_unchanged() {
        let binding = ScreenshotBinding {
            origin: "http://127.0.0.1:5218/".into(),
            session_id: "ses_exact".into(),
            anchor_message_id: "msg_upload".into(),
        };
        let anchored = ScreenshotView {
            request_id: "chosen".into(),
            state: ScreenshotState::Staged,
            message_id: None,
            created_at_millis: 42,
            attachment: None,
            binding: Some(binding),
            failure_reason: None,
        };
        let value = serde_json::to_value(&anchored).unwrap();
        assert!(value.get("attachment").is_none());
        assert_eq!(
            value["binding"],
            serde_json::json!({"origin": "http://127.0.0.1:5218/", "sessionId": "ses_exact", "anchorMessageId": "msg_upload"})
        );
        let legacy = ScreenshotView {
            attachment: Some(attachment_reference("chosen")),
            binding: None,
            ..anchored
        };
        let value = serde_json::to_value(legacy).unwrap();
        assert!(value.get("binding").is_none());
        assert_eq!(value["attachment"], attachment_reference("chosen"));
    }

    #[test]
    fn explicit_references_only_are_removed_and_deduplicated() {
        let text = format!(
            "Итог\n![local](C:/a.png)\nhttps://example.org/a.png\n{}\n{}",
            attachment_reference("a"),
            attachment_reference("a")
        );
        let (body, ids) = completion_attachments(&text).unwrap();
        assert_eq!(ids, ["a"]);
        assert_eq!(
            body,
            "Итог\n![local](C:/a.png)\nhttps://example.org/a.png\n"
        );
        let ordered = ["a", "b", "a"].map(attachment_reference).join("\n");
        assert_eq!(completion_attachments(&ordered).unwrap().1, ["a", "b"]);
        let spaced = format!("Текст\n\n\n{}\n\n", attachment_reference("a"));
        assert_eq!(completion_attachments(&spaced).unwrap().0, "Текст\n\n\n");
        for example in [
            format!("```\n{}\n```", attachment_reference("example")),
            "Обычный итог\n\n".into(),
        ] {
            assert_eq!(completion_attachments(&example).unwrap(), (example, vec![]));
        }
        assert!(completion_attachments("[Скриншот](ainbox://screenshots/../bad)").is_err());
        let too_many = (0..11)
            .map(|i| attachment_reference(&format!("id{i}")))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(completion_attachments(&too_many).is_err());
    }

    #[test]
    fn caption_and_continuation_preserve_all_unicode_text() {
        for text in ["Короткий итог".to_owned(), "😀длинный\n".repeat(2000)] {
            for images in [0, 1, 3, 10] {
                let parts = completion_parts(&text, images);
                let original = std::iter::once(parts[0].as_str())
                    .chain(parts.iter().skip(images.max(1)).map(String::as_str))
                    .collect::<String>();
                assert_eq!(original, text);
                for (i, part) in parts.iter().enumerate() {
                    let rendered = crate::format::completion_status(part, false);
                    assert!(
                        rendered.encode_utf16().count() <= if i < images { 1024 } else { 4096 }
                    );
                }
            }
        }
    }
    #[test]
    fn rejects_wrong_type_size_dimensions_and_unsafe_ids() {
        let mut png = vec![0; 45];
        png[..16].copy_from_slice(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR");
        png[16..20].copy_from_slice(&1920_u32.to_be_bytes());
        png[20..24].copy_from_slice(&1080_u32.to_be_bytes());
        assert!(validate_png(&png).is_ok());
        assert!(validate_png(&png[..24]).is_err());
        for bad in [0, 16385, u32::MAX] {
            png[16..20].copy_from_slice(&bad.to_be_bytes());
            assert!(validate_png(&png).is_err());
        }
        assert!(validate_png(&vec![0; MAX_PNG_BYTES + 1]).is_err());
        for bad in ["", "../screenshot", "https://example.org/a.png", "a\r\nb"] {
            assert!(validate_id(bad).is_err());
        }
        assert!(validate_id("screenshot-123_abc").is_ok());
    }
}
