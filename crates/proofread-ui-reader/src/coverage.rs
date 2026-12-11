//! What the workspace knows of coverage, as the reader draws it: each file's
//! mark, the total and the view that carries them.

use std::collections::{HashMap, HashSet};

use proofread_comparison::FileId;
use proofread_coverage::{CoverageMode, CoverageSource, Difference, SourceCount};
use proofread_review_id::ReviewKey;

/// What the workspace knows of one file's coverage, for the row and the header.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileMark {
    /// No mark covers this change.
    Unreviewed,
    /// A mark covers this change: who made it, and when, and whether
    /// Proofread's automatic rule made it rather than the reviewer.
    Reviewed {
        who: String,
        when: String,
        automatic: bool,
        /// The plugin's name when a named plugin's run made the mark.
        plugin: Option<String>,
    },
    /// A mark exists for an earlier change of this file; it covers nothing here,
    /// and the file needs another look. `why` is what differs.
    Earlier {
        who: String,
        when: String,
        why: Difference,
    },
}

impl FileMark {
    /// What the mark says of who made it and when, in words that do not rest on
    /// a symbol or a colour.
    pub fn describe(&self) -> String {
        match self {
            Self::Unreviewed => "Not reviewed".to_owned(),
            Self::Reviewed {
                automatic: true,
                when,
                ..
            } => format!("Reviewed automatically, after its end was shown · {when}"),
            Self::Reviewed {
                plugin: Some(_),
                who,
                when,
                ..
            } => format!("Reviewed by plugin {who} · {when}"),
            Self::Reviewed { who, when, .. } => format!("Reviewed by {who} · {when}"),
            Self::Earlier { who, when, why } => format!(
                "Needs another look: {}. Earlier mark by {who} · {when}",
                why.phrase()
            ),
        }
    }

    /// Whether the mark covers the change.
    pub(crate) fn is_reviewed(&self) -> bool {
        matches!(self, Self::Reviewed { .. })
    }
}

/// The progress the reviewer is shown for the files of the comparison.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Progress {
    pub reviewed: usize,
    pub files: usize,
    pub by: Vec<SourceCount>,
    /// How many files were covered once and now show a different change.
    pub needs_look: usize,
}

impl Progress {
    /// The total as the list column's footer says it: `5 of 9 reviewed · 4 by
    /// you · 1 by Test gaps`, then how many need another look.
    pub fn footer(&self) -> String {
        let mut text = format!("{} of {} reviewed", self.reviewed, self.files);
        for count in &self.by {
            text.push_str(" · ");
            text.push_str(&brief(count));
        }
        match self.needs_look {
            0 => {}
            1 => text.push_str(" · 1 needs another look"),
            count => text.push_str(&format!(" · {count} need another look")),
        }
        text
    }

    /// The total, said with who made the marks.
    pub fn phrase(&self) -> String {
        let noun = if self.files == 1 { "file" } else { "files" };
        let mut text = format!("{} of {} {noun} reviewed", self.reviewed, self.files);
        if !self.by.is_empty() {
            let parts: Vec<String> = self.by.iter().map(tally).collect();
            text.push_str(&format!(" ({})", parts.join(" · ")));
        }
        match self.needs_look {
            0 => {}
            1 => text.push_str(" · 1 needs another look"),
            count => text.push_str(&format!(" · {count} need another look")),
        }
        text
    }
}

/// One source's count as the footer says it, naming who marked the files but
/// not how: `4 by you`, `1 by Test gaps`.
fn brief(count: &SourceCount) -> String {
    match &count.source {
        CoverageSource::Reviewer => format!("{} by you", count.files),
        CoverageSource::Automatic => format!("{} automatically", count.files),
        CoverageSource::Plugin { title, .. } => format!("{} by {title}", count.files),
        _ => format!("{} files", count.files),
    }
}

/// The same count said to the reader at length: `4 by you, manually`.
///
/// The last arm is the required wildcard of a non-exhaustive source: a source
/// a later build adds is shown as its bare count rather than guessed at.
fn tally(count: &SourceCount) -> String {
    match &count.source {
        CoverageSource::Reviewer => format!("{} by you, manually", count.files),
        CoverageSource::Automatic => format!("{} automatically", count.files),
        CoverageSource::Plugin { title, .. } => format!("{} by {title}", count.files),
        _ => format!("{} files", count.files),
    }
}

/// Feedback for a coverage operation. File-specific feedback travels with its
/// destination, even when the reader changes selection without a new snapshot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CoverageNotice {
    Review(String),
    File {
        file: FileId,
        message: String,
        first_unreviewed: Option<FileId>,
    },
}

impl CoverageNotice {
    pub(crate) fn for_file(&self, selected: &FileId) -> Option<(&str, Option<&FileId>)> {
        match self {
            Self::Review(message) => Some((message, None)),
            Self::File {
                file,
                message,
                first_unreviewed,
            } if file == selected => Some((message, first_unreviewed.as_ref())),
            Self::File { .. } => None,
        }
    }
}

/// Everything the detail region draws about coverage.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CoverageView {
    pub mode: CoverageMode,
    /// Each file's state, by identity. Empty while coverage is off.
    pub marks: HashMap<FileId, FileMark>,
    /// The files that show as not reviewed because the reviewer unreviewed this
    /// very change, so analyzers will not mark them until allowed.
    pub held: HashSet<FileId>,
    pub progress: Option<Progress>,
    pub notice: Option<CoverageNotice>,
    /// The review whose marks these are.
    pub review: Option<ReviewKey>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_total_says_how_many_files_need_another_look() {
        let progress = |needs_look| Progress {
            reviewed: 1,
            files: 3,
            by: Vec::new(),
            needs_look,
        };
        assert_eq!(progress(0).phrase(), "1 of 3 files reviewed");
        assert_eq!(
            progress(1).phrase(),
            "1 of 3 files reviewed · 1 needs another look"
        );
        assert_eq!(
            progress(2).phrase(),
            "1 of 3 files reviewed · 2 need another look"
        );
    }

    #[test]
    fn the_footer_names_who_marked_the_files_and_how_many_need_another_look() {
        let progress = Progress {
            reviewed: 6,
            files: 9,
            by: vec![
                SourceCount {
                    source: CoverageSource::Reviewer,
                    files: 4,
                },
                SourceCount {
                    source: CoverageSource::Automatic,
                    files: 1,
                },
                SourceCount {
                    source: CoverageSource::plugin("dev.example.tests", "Test gaps", 2),
                    files: 1,
                },
            ],
            needs_look: 2,
        };
        assert_eq!(
            progress.footer(),
            "6 of 9 reviewed · 4 by you · 1 automatically · 1 by Test gaps · 2 need another look"
        );
        assert_eq!(
            progress.phrase(),
            "6 of 9 files reviewed (4 by you, manually · 1 automatically · 1 by Test gaps) · 2 need another look"
        );
    }
}
