//! How a revision id is named in a sentence.

/// A revision id as a sentence names it: its first seven characters. The full
/// id is the name wherever the id is the point.
pub fn short_revision(id: &str) -> String {
    id.chars().take(7).collect()
}

#[cfg(test)]
mod tests {
    use super::short_revision;

    #[test]
    fn a_revision_is_named_by_its_first_seven_characters() {
        assert_eq!(short_revision("0123456789abcdef"), "0123456");
        assert_eq!(short_revision("abc"), "abc");
        assert_eq!(short_revision(""), "");
    }
}
