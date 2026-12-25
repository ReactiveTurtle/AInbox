/// A borrowed, format-validated Consumer key. Never normalize or format secrets.
pub struct ConsumerCredential<'a>(&'a str);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InvalidConsumerCredential;

impl<'a> ConsumerCredential<'a> {
    pub fn parse(value: &'a str) -> Result<Self, InvalidConsumerCredential> {
        if !crate::identity_format::key_format(value) {
            return Err(InvalidConsumerCredential);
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
    fn accepts_ascii_hex_without_normalizing_exact_bytes() {
        for suffix in ["a1".repeat(32), "AB".repeat(32), "aB".repeat(32)] {
            let token = format!("ainbox_{suffix}");
            assert_eq!(ConsumerCredential::parse(&token).unwrap().as_str(), token);
        }
    }

    #[test]
    fn rejects_wrong_length_prefix_non_ascii_and_whitespace() {
        let valid = format!("ainbox_{}", "a".repeat(64));
        for token in [
            String::new(),
            format!("ainbox_{}", "a".repeat(63)),
            format!("ainbox_{}", "a".repeat(65)),
            format!("AINBOX_{}", "a".repeat(64)),
            format!("ainbox_{}", "é".repeat(32)),
            format!("ainbox_{}g", "a".repeat(63)),
            format!(" {valid}"),
            format!("{valid}\n"),
        ] {
            assert!(ConsumerCredential::parse(&token).is_err());
        }
    }
}
