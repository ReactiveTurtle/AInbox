use std::collections::HashSet;

/// Canonical lowercase UUIDv4 operation identifier, never an authentication secret.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CreationId<'a>(&'a str);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InvalidCreationId;

impl<'a> CreationId<'a> {
    pub fn parse(value: &'a str) -> Result<Self, InvalidCreationId> {
        let bytes = value.as_bytes();
        let valid = bytes.len() == 36
            && bytes.iter().enumerate().all(|(index, byte)| {
                if matches!(index, 8 | 13 | 18 | 23) {
                    *byte == b'-'
                } else {
                    byte.is_ascii_digit() || matches!(*byte, b'a'..=b'f')
                }
            })
            && bytes[14] == b'4'
            && matches!(bytes[19], b'8' | b'9' | b'a' | b'b');
        valid.then_some(Self(value)).ok_or(InvalidCreationId)
    }

    pub fn as_str(self) -> &'a str {
        self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InvalidGrantNames;

/// Exact inbox identities: no trimming/case folding; an empty set removes access.
pub fn validate_grant_names<'a>(
    names: impl IntoIterator<Item = &'a str>,
) -> Result<(), InvalidGrantNames> {
    let mut seen = HashSet::new();
    for name in names {
        if name.trim().is_empty()
            || !(1..=120).contains(&name.chars().count())
            || name.chars().any(char::is_control)
            || !seen.insert(name)
        {
            return Err(InvalidGrantNames);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_creation_id_has_exact_version_variant_and_lowercase_grammar() {
        let id = "01234567-89ab-4cde-8f01-23456789abcd";
        assert_eq!(CreationId::parse(id).unwrap().as_str(), id);
        for variant in ["8", "9", "a", "b"] {
            assert!(CreationId::parse(&id.replacen("8f01", &format!("{variant}f01"), 1)).is_ok());
        }
        for bad in [
            "",
            "01234567-89ab-1cde-8f01-23456789abcd",
            "01234567-89ab-4cde-cf01-23456789abcd",
        ] {
            assert!(CreationId::parse(bad).is_err());
        }
        for bad in [
            id.to_uppercase(),
            format!(" {id}"),
            format!("prefix{id}"),
            id.replace('-', "_"),
        ] {
            assert!(CreationId::parse(&bad).is_err());
        }
    }

    #[test]
    fn grants_preserve_exact_names_allow_empty_and_count_unicode_scalars() {
        assert!(validate_grant_names([]).is_ok());
        assert!(validate_grant_names(["Inbox", "inbox", " inbox "]).is_ok());
        assert!(validate_grant_names(["同".repeat(120).as_str()]).is_ok());
        assert!(validate_grant_names(["同".repeat(121).as_str()]).is_err());
        for names in [
            vec![""],
            vec![" \t"],
            vec!["a\nb"],
            vec!["a\u{0085}b"],
            vec!["a", "a"],
        ] {
            assert!(validate_grant_names(names).is_err());
        }
        let many: Vec<_> = (0..121).map(|id| id.to_string()).collect();
        assert!(validate_grant_names(many.iter().map(String::as_str)).is_ok());
    }
}
