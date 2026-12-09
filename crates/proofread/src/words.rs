//! Small helpers for the words of a sentence, shared so each is written once.

/// "1 finding" or "3 findings".
pub(crate) fn plural(count: usize, one: &str, many: &str) -> String {
    match count {
        1 => format!("1 {one}"),
        count => format!("{count} {many}"),
    }
}

// Temporary re-export: shortening a revision id is the review model's
// (`proofread_review::short_revision`); callers still name `crate::words` until
// the re-exports are contracted.
pub(crate) use proofread_review::short_revision;
