//! How a revision id is named in a sentence.

/// A revision id as a sentence names it: its first seven characters. The full
/// id is the name wherever the id is the point.
pub fn short_revision(id: &str) -> String {
    id.chars().take(7).collect()
}
