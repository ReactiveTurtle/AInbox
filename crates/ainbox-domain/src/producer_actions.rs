//! Reverse callback scope and key grammar, independent of hashing and transport.
pub fn hex_key(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exactly_256_bit_lowercase_ascii_hex() {
        assert!(hex_key(&"0123456789abcdef".repeat(4)));
        for value in [
            "a".repeat(63),
            "a".repeat(65),
            "A".repeat(64),
            "g".repeat(64),
            "é".repeat(32),
        ] {
            assert!(!hex_key(&value));
        }
    }
}
