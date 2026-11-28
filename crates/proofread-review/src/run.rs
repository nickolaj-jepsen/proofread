//! What one background run of a plugin did to a review, kept with the draft.
//!
//! A run is a plugin's single execution over one comparison of one review. Its
//! findings carry the run's number in their origin and its coverage marks carry
//! it in their source, so everything a run did can be found again by the number
//! alone; this record says when it ran, against which comparison, how it ended
//! and how much it added. It is plain data: durability is the application
//! core's concern.

use crate::draft::Finding;
use crate::id::{ComparisonId, FileId, FindingId};

/// The most run records one draft keeps; the oldest are dropped first.
pub const MAX_RUNS: usize = 50;

/// The most characters of an outcome message or note a record keeps.
pub const MAX_RUN_TEXT: usize = 300;

/// The most effects one run's record itemizes. Effects past it are counted in
/// [`RunRecord::effects_omitted`]; a finding it added and a mark it made are
/// still found by their attribution when the run is inspected or undone.
pub const MAX_RUN_EFFECTS: usize = 200;

/// The most updates and withdrawals one run may make. Each keeps the finding as
/// it was, in full, so the run can be undone; an analyzer that offers more has
/// the rest refused as items rather than applied where they could not be undone.
pub const MAX_RUN_REVISIONS: usize = 25;

/// How many of the newest runs keep their itemized effects. An older run keeps
/// its counts and says its details are no longer kept.
pub const MAX_DETAILED_RUNS: usize = 20;

/// The most lines of an undo's outcome a record keeps, per list.
pub const MAX_UNDO_LINES: usize = 40;

/// One thing a run did, or declined to do, to one finding or file.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum RunEffect {
    /// A finding the run added. `text` and `place` are as the analyzer wrote
    /// them, the text bounded to [`MAX_RUN_TEXT`] characters.
    Added {
        /// The finding's identity in the draft.
        id: FindingId,
        /// The analyzer's key for it.
        key: String,
        /// The words the analyzer wrote (bounded).
        text: String,
        /// Where it said it was, in words.
        place: String,
    },
    /// A finding the run changed, because the reviewer had not touched it.
    /// `before` is the finding as it was, in full, for the undo.
    Updated {
        /// The finding as it was before the run.
        before: Box<Finding>,
        /// The words the analyzer wrote (bounded).
        text: String,
        /// Where it said it was, in words.
        place: String,
    },
    /// A finding the run withdrew, because the reviewer had not touched it.
    /// `before` is the finding as it was, in full, for the undo.
    Withdrew {
        /// The finding as it was before the run.
        before: Box<Finding>,
    },
    /// The analyzer said something else about a finding the reviewer had
    /// touched. Nothing was changed.
    Disagreed {
        /// The finding's identity in the draft.
        id: FindingId,
        /// The analyzer's key for it.
        key: String,
        /// The words the analyzer now says (bounded).
        text: String,
        /// Where it now says it is, in words.
        place: String,
    },
    /// The analyzer withdrew a finding the reviewer had touched. It was kept.
    WithdrawalKept {
        /// The finding's identity in the draft.
        id: FindingId,
        /// The analyzer's key for it.
        key: String,
    },
    /// A coverage mark the run recorded.
    Marked {
        /// The file marked.
        file: FileId,
        /// Its path when the run marked it.
        path: String,
    },
    /// A file the reviewer had unreviewed, which the run asked to mark and
    /// was refused.
    LeftUnreviewed {
        /// The file left unreviewed.
        file: FileId,
        /// Its path.
        path: String,
    },
}

/// What undoing a run did, kept with the run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunUndone {
    /// When, in seconds since the Unix epoch.
    pub at: u64,
    /// What was undone, one line each (bounded).
    pub done: Vec<String>,
    /// What was kept, with the reason, one line each (bounded).
    pub kept: Vec<String>,
    /// What could not be undone because it could not be written (bounded).
    pub not_done: Vec<String>,
}

/// How a run ended.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum RunOutcome {
    /// The result was applied to the review.
    Applied,
    /// The plugin failed, answered nothing in time, or its answer was refused as
    /// a whole. Nothing was written.
    Failed(String),
    /// The result arrived for a comparison the review no longer shows, or from
    /// a plugin that was no longer loaded. Nothing was written.
    Discarded(String),
}

impl RunOutcome {
    /// A stable token naming the outcome in saved data.
    pub fn token(&self) -> &'static str {
        match self {
            Self::Applied => "applied",
            Self::Failed(_) => "failed",
            Self::Discarded(_) => "discarded",
        }
    }

    /// The outcome a token and message name.
    pub fn from_token(token: &str, message: &str) -> Option<Self> {
        match token {
            "applied" => Some(Self::Applied),
            "failed" => Some(Self::Failed(message.to_owned())),
            "discarded" => Some(Self::Discarded(message.to_owned())),
            _ => None,
        }
    }

    /// The reason, for an outcome that has one.
    pub fn message(&self) -> &str {
        match self {
            Self::Applied => "",
            Self::Failed(message) | Self::Discarded(message) => message,
        }
    }
}

/// What one run of one plugin did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunRecord {
    /// The run's number within its review.
    pub number: u64,
    /// The plugin's stable identity.
    pub plugin: String,
    /// The plugin's name when it ran.
    pub title: String,
    /// The analyzer the plugin declared, which ran.
    pub analyzer: String,
    /// When it started, in seconds since the Unix epoch.
    pub started: u64,
    /// When it ended, in seconds since the Unix epoch.
    pub finished: u64,
    /// The comparison it was started on. Its effects, if any, belong to it.
    pub comparison: ComparisonId,
    /// The base revision the review was pinned to when it started.
    pub base_revision: String,
    /// The head revision the review was pinned to when it started.
    pub head_revision: String,
    /// How it ended.
    pub outcome: RunOutcome,
    /// Findings the run added to the draft.
    pub findings_added: usize,
    /// Findings it offered that the draft already held or had held.
    pub findings_kept: usize,
    /// Findings it offered that were refused, each said in `notes`.
    pub findings_refused: usize,
    /// Coverage marks it recorded.
    pub marks_recorded: usize,
    /// Marks it asked for that the review already had from any source.
    pub marks_present: usize,
    /// Marks it asked for that were not recorded because coverage was off.
    pub marks_refused_off: usize,
    /// Why items were refused, bounded.
    pub notes: Vec<String>,
    /// Findings it offered again that it had contributed before, and which
    /// replaced the earlier words and place because the reviewer had not
    /// touched them.
    pub findings_updated: usize,
    /// Findings it withdrew, which the reviewer had not touched.
    pub findings_withdrawn: usize,
    /// Findings whose update or withdrawal it asked for that were left as the
    /// reviewer has them (changed, removed, selected or sent).
    pub findings_left: usize,
    /// Files it asked to mark that the reviewer had unreviewed, left so.
    pub marks_held: usize,
    /// What it did one by one. `None` for a run recorded before effects were
    /// kept, or whose details were dropped for being old.
    pub effects: Option<Vec<RunEffect>>,
    /// How many effects past [`MAX_RUN_EFFECTS`] were not itemized.
    pub effects_omitted: usize,
    /// What undoing it did, once it was undone.
    pub undone: Option<RunUndone>,
}

impl RunRecord {
    /// The run's number within its review.
    pub fn number(&self) -> u64 {
        self.number
    }
}
