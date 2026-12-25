//! Shared display/key grammar only: no shared identities, stores, grants or authorization.
pub(crate) fn display_name(value: &str) -> Option<&str> {
    let value = value.trim();
    ((1..=120).contains(&value.chars().count()) && !value.chars().any(char::is_control))
        .then_some(value)
}

pub(crate) fn key_format(value: &str) -> bool {
    value.len() == 71
        && value.starts_with("ainbox_")
        && value.as_bytes()[7..].iter().all(u8::is_ascii_hexdigit)
}
