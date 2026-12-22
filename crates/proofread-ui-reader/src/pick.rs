use proofread_comparison::Side;
use proofread_review::ComposerPlace;

/// A line, or a run of them on one side: the file's displayed path, the side
/// and the one-based numbers of the first and the last line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinePick {
    pub path: String,
    pub side: Side,
    /// The first of the run, or `line` itself.
    pub first: usize,
    /// The last of the run, which it is placed by.
    pub line: usize,
}

impl LinePick {
    pub fn one(path: impl Into<String>, side: Side, line: usize) -> Self {
        Self {
            path: path.into(),
            side,
            first: line,
            line,
        }
    }

    pub fn is_run(&self) -> bool {
        self.first < self.line
    }

    pub fn words(&self) -> String {
        proofread_review::lines_words(self.first, self.line)
    }

    /// Where the words of a finding on these lines wait.
    pub fn place(&self) -> ComposerPlace {
        ComposerPlace::Line {
            path: self.path.clone(),
            side: self.side,
            first: self.first,
            line: self.line,
        }
    }

    pub fn of_place(place: &ComposerPlace) -> Option<Self> {
        match place {
            ComposerPlace::Line {
                path,
                side,
                first,
                line,
            } => Some(Self {
                path: path.clone(),
                side: *side,
                first: *first,
                line: *line,
            }),
            _ => None,
        }
    }
}
