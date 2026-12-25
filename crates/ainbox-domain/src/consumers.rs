pub mod actions;
pub mod credential;
pub mod inbox;
pub mod owner;

/// A trimmed Consumer name, measured in Unicode scalar values, not bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConsumerName<'a>(&'a str);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InvalidConsumerName;

impl<'a> ConsumerName<'a> {
    pub fn parse(value: &'a str) -> Result<Self, InvalidConsumerName> {
        crate::identity_format::display_name(value)
            .map(Self)
            .ok_or(InvalidConsumerName)
    }

    pub fn as_str(self) -> &'a str {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trims_before_validation_and_counts_unicode_characters() {
        assert_eq!(
            ConsumerName::parse("\t Клиент 😀 \n").unwrap().as_str(),
            "Клиент 😀"
        );
        let longest = "😀".repeat(120);
        assert_eq!(ConsumerName::parse(&longest).unwrap().as_str(), longest);
        assert!(ConsumerName::parse(&"😀".repeat(121)).is_err());
    }

    #[test]
    fn rejects_empty_and_internal_controls() {
        for value in ["", " \t\n", "bad\nname", "bad\u{0085}name", "bad\0name"] {
            assert_eq!(ConsumerName::parse(value), Err(InvalidConsumerName));
        }
    }
}
