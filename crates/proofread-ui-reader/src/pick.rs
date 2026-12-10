//! A line the reviewer picked in the diff.

use proofread_comparison::Side;

/// One line the reviewer picked in the diff, by where it is rather than by a
/// row: the file's displayed path, the side and the one-based line number.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinePick {
    pub path: String,
    pub side: Side,
    pub line: usize,
}
