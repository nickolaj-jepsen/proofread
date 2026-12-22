//! The names in code: which one is meant, and what is asked about it.

use std::ops::Range;

use proofread_comparison::Side;

/// A name in a file on show: the file's displayed path, the one-based line and
/// the bytes of the line that are the name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NamePick {
    pub path: String,
    pub side: Side,
    pub line: usize,
    pub bytes: Range<usize>,
    pub name: String,
}

/// What the reviewer asks of a name, or of the card about it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NameAsk {
    Definition(NamePick),
    Uses(NamePick),
    /// Lets servers read this repository's code from now on.
    Allow,
    Retry,
    OpenSettings,
    /// One of several definitions, by its place in the card.
    Choose(usize),
    /// Goes to the definition the card shows.
    GoTo,
    CloseCard,
}

/// The name around this byte of a line, if one is there.
pub fn name_at(_text: &str, _offset: usize) -> Option<Range<usize>> {
    None
}

/// Every name of a line, in order.
pub fn names_in(_text: &str) -> Vec<Range<usize>> {
    Vec::new()
}
