/// A trimmed Producer display name; it is not an authenticated identity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProducerName<'a>(&'a str);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InvalidProducerName;

impl<'a> ProducerName<'a> {
    pub fn parse(value: &'a str) -> Result<Self, InvalidProducerName> {
        crate::identity_format::display_name(value)
            .map(Self)
            .ok_or(InvalidProducerName)
    }

    pub fn as_str(self) -> &'a str {
        self.0
    }
}

/// Exact borrowed source key bytes. No Debug/Display, serialization or normalization.
pub struct ProducerCredential<'a>(&'a str);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InvalidProducerCredential;

impl<'a> ProducerCredential<'a> {
    pub fn parse(value: &'a str) -> Result<Self, InvalidProducerCredential> {
        if !crate::identity_format::key_format(value) {
            return Err(InvalidProducerCredential);
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &'a str {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn producer_names_keep_unicode_trim_and_control_rules() {
        assert_eq!(
            ProducerName::parse("\t Агент 😀 \n").unwrap().as_str(),
            "Агент 😀"
        );
        assert!(ProducerName::parse(&"😀".repeat(120)).is_ok());
        for value in [
            "".to_owned(),
            " \t\n".into(),
            "a\0b".into(),
            "a\u{0085}b".into(),
            "😀".repeat(121),
        ] {
            assert!(ProducerName::parse(&value).is_err());
        }
    }

    #[test]
    fn producer_credential_is_exact_ascii_hex_not_normalized() {
        for suffix in ["ab".repeat(32), "AB".repeat(32), "aB".repeat(32)] {
            let token = format!("ainbox_{suffix}");
            assert_eq!(ProducerCredential::parse(&token).unwrap().as_str(), token);
        }
        for value in [
            String::new(),
            format!("ainbox_{}", "a".repeat(63)),
            format!("ainbox_{}", "a".repeat(65)),
            format!("AINBOX_{}", "a".repeat(64)),
            format!("ainbox_{}", "é".repeat(32)),
            format!("ainbox_{}g", "a".repeat(63)),
            format!(" ainbox_{}", "a".repeat(64)),
            format!("ainbox_{}\n", "a".repeat(64)),
        ] {
            assert!(ProducerCredential::parse(&value).is_err());
        }
    }
}
