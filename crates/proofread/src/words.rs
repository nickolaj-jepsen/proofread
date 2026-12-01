//! Small helpers for the words of a sentence, shared so each is written once.

/// "1 finding" or "3 findings".
pub(crate) fn plural(count: usize, one: &str, many: &str) -> String {
    match count {
        1 => format!("1 {one}"),
        count => format!("{count} {many}"),
    }
}

/// A revision id as a sentence names it: its first seven characters. The full
/// id is the name wherever the id is the point.
pub(crate) fn short_revision(id: &str) -> String {
    id.chars().take(7).collect()
}
