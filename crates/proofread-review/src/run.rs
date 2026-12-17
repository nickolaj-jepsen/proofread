use crate::draft::Finding;
use crate::id::{ComparisonId, FileId, FindingId};

pub const MAX_RUNS: usize = 50;

pub const MAX_RUN_TEXT: usize = 300;

pub const MAX_RUN_EFFECTS: usize = 200;

pub const MAX_RUN_REVISIONS: usize = 25;

pub const MAX_DETAILED_RUNS: usize = 20;

pub const MAX_UNDO_LINES: usize = 40;

#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum RunEffect {
    Added {
        id: FindingId,
        key: String,
        text: String,
        place: String,
    },
    Updated {
        before: Box<Finding>,
        text: String,
        place: String,
    },
    Withdrew {
        before: Box<Finding>,
    },
    Disagreed {
        id: FindingId,
        key: String,
        text: String,
        place: String,
    },
    WithdrawalKept {
        id: FindingId,
        key: String,
    },
    Marked {
        file: FileId,
        path: String,
    },
    LeftUnreviewed {
        file: FileId,
        path: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunUndone {
    /// When, in seconds since the Unix epoch.
    pub at: u64,
    pub done: Vec<String>,
    pub kept: Vec<String>,
    pub not_done: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum RunOutcome {
    Applied,
    Failed(String),
    Discarded(String),
}

impl RunOutcome {
    pub fn token(&self) -> &'static str {
        match self {
            Self::Applied => "applied",
            Self::Failed(_) => "failed",
            Self::Discarded(_) => "discarded",
        }
    }

    pub fn from_token(token: &str, message: &str) -> Option<Self> {
        match token {
            "applied" => Some(Self::Applied),
            "failed" => Some(Self::Failed(message.to_owned())),
            "discarded" => Some(Self::Discarded(message.to_owned())),
            _ => None,
        }
    }

    pub fn message(&self) -> &str {
        match self {
            Self::Applied => "",
            Self::Failed(message) | Self::Discarded(message) => message,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunRecord {
    pub number: u64,
    pub plugin: String,
    pub title: String,
    pub analyzer: String,
    /// When it started, in seconds since the Unix epoch.
    pub started: u64,
    /// When it ended, in seconds since the Unix epoch.
    pub finished: u64,
    pub comparison: ComparisonId,
    pub base_revision: String,
    pub head_revision: String,
    pub outcome: RunOutcome,
    pub findings_added: usize,
    pub findings_kept: usize,
    pub findings_refused: usize,
    pub marks_recorded: usize,
    pub marks_present: usize,
    pub marks_refused_off: usize,
    pub notes: Vec<String>,
    pub findings_updated: usize,
    pub findings_withdrawn: usize,
    pub findings_left: usize,
    pub marks_held: usize,
    /// What it did one by one. `None` for a run recorded before effects were
    /// kept, or whose details were dropped for being old.
    pub effects: Option<Vec<RunEffect>>,
    pub effects_omitted: usize,
    pub undone: Option<RunUndone>,
}

impl RunRecord {
    pub fn number(&self) -> u64 {
        self.number
    }
}
