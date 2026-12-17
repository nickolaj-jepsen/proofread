use proofread_comparison::Side;

/// The file's displayed path, the side and the one-based line number.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinePick {
    pub path: String,
    pub side: Side,
    pub line: usize,
}
