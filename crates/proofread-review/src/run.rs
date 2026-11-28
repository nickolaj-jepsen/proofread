//! What one background run of a plugin did to a review, kept with the draft.
//!
//! A run is a plugin's single execution over one comparison of one review. Its
//! findings carry the run's number in their origin and its coverage marks carry
//! it in their source, so everything a run did can be found again by the number
//! alone; this record says when it ran, against which comparison, how it ended
//! and how much it added. It is plain data: durability is the application
//! core's concern.

use crate::id::ComparisonId;

/// The most run records one draft keeps; the oldest are dropped first.
pub const MAX_RUNS: usize = 50;

/// The most characters of an outcome message or note a record keeps.
pub const MAX_RUN_TEXT: usize = 300;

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
}

impl RunRecord {
    /// The run's number within its review.
    pub fn number(&self) -> u64 {
        self.number
    }
}
