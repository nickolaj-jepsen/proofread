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
