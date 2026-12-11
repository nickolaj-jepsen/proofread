//! What a reviewer hands to an agent: the selected findings, the review they
//! belong to, the exact revisions, and the outcome the reviewer wants.
//!
//! A handoff request is built from the draft and nothing else of it. It holds
//! only the findings chosen for [`Destination::Handoff`], each with the words
//! the reviewer wrote, the place it is about and the lines around it; the
//! reviewer's requested outcome; and the identity of the review. It holds no
//! unselected finding, no forge selection or summary, no coverage and no
//! publication history, so a formatter that consumes it cannot leak them.
//!
//! Choosing a finding for a handoff publishes nothing, so a line finding that
//! has no place in the review any more can be chosen: a handoff quotes what the
//! finding was written on, and says plainly that the line was not found in the
//! current revisions.

use crate::carry::{CarriedPlace, Shown};
use crate::draft::{Delivered, Destination, Finding, FindingTarget, LineContext, ReviewDraft};
use proofread_comparison::PinnedRevision;
use proofread_comparison::Side;

/// The version of the handoff request and document contract.
pub const HANDOFF_CONTRACT_VERSION: u32 = 1;

/// The most findings one handoff may carry.
pub const MAX_HANDOFF_FINDINGS: usize = 100;

/// The most bytes of the reviewer's own words one handoff may carry: the
/// requested outcome and every selected finding together.
pub const MAX_HANDOFF_TEXT_BYTES: usize = 256 * 1024;

/// A remote of a local repository, as the repository itself names it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HandoffRemote {
    /// The remote's name, such as `origin`.
    pub name: String,
    /// Its address, with any credential already removed.
    pub url: String,
}

/// Which repository the handoff is about, in terms a recipient can use.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HandoffRepository {
    /// A pull request on a forge.
    PullRequest {
        /// The forge's name, such as `GitHub`.
        forge: String,
        /// The repository on the forge, such as `owner/repo`.
        repository: String,
        /// The pull request's number, when the forge's identity carries one.
        number: Option<u64>,
        /// The pull request's title.
        title: String,
        /// The address the pull request was opened from, when known.
        url: Option<String>,
    },
    /// A repository on the reviewer's device, which has no forge to name.
    Local {
        /// The repository's name (its directory name), never its full path.
        name: String,
        /// The remotes it has, which let a recipient find the same repository.
        remotes: Vec<HandoffRemote>,
    },
}

/// Which two revisions the comparison was read between.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HandoffComparison {
    /// From the merge base of the two to the head: what the head proposes
    /// since it left the base.
    MergeBaseToHead,
    /// From the base's tip to the head's tip, exactly as they stand.
    TipToTip,
}

impl HandoffComparison {
    /// A stable token naming the comparison on the contract.
    pub fn token(self) -> &'static str {
        match self {
            Self::MergeBaseToHead => "merge-base-to-head",
            Self::TipToTip => "tip-to-tip",
        }
    }
}

/// The exact revisions the review is pinned to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HandoffRevisions {
    /// Which comparison was read.
    pub comparison: HandoffComparison,
    /// The target (base) revision, by the name it was pinned under and its id.
    pub base: PinnedRevision,
    /// The feature (head) revision.
    pub head: PinnedRevision,
    /// The merge base's full id, when the two share one.
    pub merge_base: Option<String>,
    /// The full id of the head the reviewer last read, when the review being
    /// handed off was narrowed to what is new since; the revisions above stay
    /// the review's own.
    pub since: Option<String>,
}

/// The lines of a file around a finding, as they were recorded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HandoffSnippet {
    /// The one-based number of the first line shown.
    pub first_line: usize,
    /// The lines in file order.
    pub lines: Vec<String>,
    /// The index in [`Self::lines`] of the line the finding is about.
    pub focus: usize,
}

impl HandoffSnippet {
    fn of(line: &LineContext) -> Self {
        let before = line.before().len();
        let mut lines = line.before().to_vec();
        lines.push(line.text().to_owned());
        lines.extend(line.after().iter().cloned());
        Self {
            first_line: line.line().saturating_sub(before).max(1),
            lines,
            focus: before,
        }
    }
}

/// What a handoff finding is about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HandoffPlace {
    /// The whole comparison.
    Comparison,
    /// One file, with no line.
    File {
        /// The file's path.
        path: String,
        /// The path a renamed file had before.
        old_path: Option<String>,
    },
    /// One line of one file.
    Line {
        /// The file's path.
        path: String,
        /// The path a renamed file had before.
        old_path: Option<String>,
        /// Which side's numbering the line counts in.
        side: Side,
        /// The one-based line number.
        line: usize,
        /// The line and the lines around it.
        snippet: HandoffSnippet,
    },
}

/// Where a finding stands in the revisions the handoff describes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HandoffStanding {
    /// Where it was written, or where the update found it again unchanged.
    AsWritten,
    /// A review update found the line again at another number.
    Moved {
        /// The line number it was written on.
        from: usize,
    },
    /// The review was updated and the finding was not found in the current
    /// revisions; its place is the one it was written on.
    Unmatched {
        /// Why, in words.
        reason: String,
    },
}

/// One selected finding as the recipient reads it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HandoffFinding {
    /// The reviewer's words, exactly.
    pub text: String,
    /// What it is about.
    pub place: HandoffPlace,
    /// Where it stands in the current revisions.
    pub standing: HandoffStanding,
    /// The base and head ids it was written against, when they are not the
    /// ones the handoff describes.
    pub written_against: Option<(String, String)>,
}

/// Why a handoff cannot be prepared as it stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HandoffProblem {
    /// No finding is selected for the handoff.
    NothingSelected,
    /// More findings are selected than one handoff carries.
    TooMany(usize),
    /// The words together are more than one handoff carries.
    TooLarge(usize),
}

impl HandoffProblem {
    /// The problem in words the reviewer acts on.
    pub fn message(&self) -> String {
        match self {
            Self::NothingSelected => {
                "No finding is in the handoff. Write one, or tick one in the list to put it back."
                    .to_owned()
            }
            Self::TooMany(count) => format!(
                "{count} findings are selected for the handoff; one handoff carries at most \
                 {MAX_HANDOFF_FINDINGS}. Select fewer."
            ),
            Self::TooLarge(bytes) => format!(
                "The outcome and the selected findings are {} KiB together; one handoff carries \
                 at most {} KiB. Select fewer.",
                bytes.div_ceil(1024),
                MAX_HANDOFF_TEXT_BYTES / 1024
            ),
        }
    }
}

/// What a formatter is asked to turn into a document.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HandoffRequest {
    repository: HandoffRepository,
    revisions: HandoffRevisions,
    outcome: String,
    findings: Vec<HandoffFinding>,
}

impl HandoffRequest {
    /// Build the request from the findings chosen for the handoff, or say what
    /// stops it.
    ///
    /// `current_base` and `current_head` are the full ids the review is pinned
    /// to now; a finding written against others says so. The outcome is the
    /// text the reviewer kept for [`Destination::Handoff`], trimmed.
    pub fn of_draft(
        draft: &ReviewDraft,
        repository: HandoffRepository,
        revisions: HandoffRevisions,
        current_base: &str,
        current_head: &str,
    ) -> Result<Self, HandoffProblem> {
        let outcome = draft.summary(Destination::Handoff).trim().to_owned();
        let findings: Vec<HandoffFinding> = draft
            .selected(Destination::Handoff, &Delivered::none())
            .into_iter()
            .map(|finding| handoff_finding(finding, current_base, current_head))
            .collect();
        if findings.is_empty() {
            return Err(HandoffProblem::NothingSelected);
        }
        if findings.len() > MAX_HANDOFF_FINDINGS {
            return Err(HandoffProblem::TooMany(findings.len()));
        }
        let bytes = outcome.len() + findings.iter().map(|found| found.text.len()).sum::<usize>();
        if bytes > MAX_HANDOFF_TEXT_BYTES {
            return Err(HandoffProblem::TooLarge(bytes));
        }
        Ok(Self {
            repository,
            revisions,
            outcome,
            findings,
        })
    }

    /// The review's identity.
    pub fn repository(&self) -> &HandoffRepository {
        &self.repository
    }

    /// The exact revisions.
    pub fn revisions(&self) -> &HandoffRevisions {
        &self.revisions
    }

    /// What the reviewer asked for; empty when they asked for nothing.
    pub fn outcome(&self) -> &str {
        &self.outcome
    }

    /// The selected findings, in the order they were written.
    pub fn findings(&self) -> &[HandoffFinding] {
        &self.findings
    }
}

/// One finding as a recipient (a handoff formatter, or a plugin's finding action)
/// reads it, against the revisions the review is at now.
pub fn handoff_finding(
    finding: &Finding,
    current_base: &str,
    current_head: &str,
) -> HandoffFinding {
    let written = finding.written_against();
    let written_against = (written.base_revision() != current_base
        || written.head_revision() != current_head)
        .then(|| {
            (
                written.base_revision().to_owned(),
                written.head_revision().to_owned(),
            )
        });
    let (place, standing) = match finding.shown() {
        Shown::Comparison => (HandoffPlace::Comparison, HandoffStanding::AsWritten),
        Shown::File(file) => (
            HandoffPlace::File {
                path: file.path().to_owned(),
                old_path: file.old_path().map(str::to_owned),
            },
            HandoffStanding::AsWritten,
        ),
        Shown::Line(file, line) => {
            let standing = match finding.carried().map(|carried| carried.place()) {
                Some(CarriedPlace::Line {
                    moved_from: Some(from),
                    ..
                }) => HandoffStanding::Moved { from: *from },
                _ => HandoffStanding::AsWritten,
            };
            (
                HandoffPlace::Line {
                    path: file.path().to_owned(),
                    old_path: file.old_path().map(str::to_owned),
                    side: line.side(),
                    line: line.line(),
                    snippet: HandoffSnippet::of(line),
                },
                standing,
            )
        }
        Shown::Unmatched(_) => {
            let reason = finding.unmatched_reason().map_or_else(
                || "It has no place in the current revisions.".to_owned(),
                |reason| reason.explanation().to_owned(),
            );
            let place = match finding.target() {
                FindingTarget::Line(file, line) => HandoffPlace::Line {
                    path: file.path().to_owned(),
                    old_path: file.old_path().map(str::to_owned),
                    side: line.side(),
                    line: line.line(),
                    snippet: HandoffSnippet::of(line),
                },
                FindingTarget::File(file) => HandoffPlace::File {
                    path: file.path().to_owned(),
                    old_path: file.old_path().map(str::to_owned),
                },
                _ => HandoffPlace::Comparison,
            };
            (place, HandoffStanding::Unmatched { reason })
        }
    };
    HandoffFinding {
        text: finding.text().to_owned(),
        place,
        standing,
        written_against,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::draft::{ComparisonContext, FileContext};
    use crate::id::{ComparisonId, FileId, ReviewId, ReviewSourceId, SnapshotId};

    const BASE: &str = "b0a1c2d3e4f5061728394a5b6c7d8e9f00112233";
    const HEAD: &str = "9f8e7d6c5b4a39281706f5e4d3c2b1a099887766";
    const NEWER: &str = "1234567890abcdef1234567890abcdef12345678";

    fn draft() -> ReviewDraft {
        ReviewDraft::new(ReviewSourceId::new("s"), ReviewId::new("r"))
    }

    fn against(head: &str) -> ComparisonContext {
        ComparisonContext::restore(
            ComparisonId::new("c"),
            SnapshotId::new("o"),
            SnapshotId::new("m"),
            BASE,
            head,
        )
    }

    fn repository() -> HandoffRepository {
        HandoffRepository::Local {
            name: "project".to_owned(),
            remotes: Vec::new(),
        }
    }

    fn revisions() -> HandoffRevisions {
        HandoffRevisions {
            comparison: HandoffComparison::TipToTip,
            base: PinnedRevision::new("main", BASE),
            head: PinnedRevision::new("feature", HEAD),
            merge_base: None,
            since: None,
        }
    }

    fn request(draft: &ReviewDraft) -> Result<HandoffRequest, HandoffProblem> {
        HandoffRequest::of_draft(draft, repository(), revisions(), BASE, HEAD)
    }

    fn line_target() -> FindingTarget {
        FindingTarget::Line(
            FileContext::new(FileId::new("f"), "src/a.rs", Some("src/old.rs".to_owned())),
            LineContext::new(
                Side::Modified,
                10,
                "let x = 1;",
                vec!["fn a() {".to_owned()],
                vec!["}".to_owned(), "".to_owned()],
            ),
        )
    }

    #[test]
    fn the_handoff_carries_its_own_selection_and_not_githubs() {
        let mut draft = draft();
        let both = draft
            .add("for both", against(HEAD), FindingTarget::Comparison)
            .unwrap();
        let forge_only = draft
            .add("for github only", against(HEAD), FindingTarget::Comparison)
            .unwrap();
        let handoff = draft
            .add("for the agent", against(HEAD), line_target())
            .unwrap();
        draft.leave_out(Destination::Handoff, &forge_only).unwrap();
        draft.leave_out(Destination::Forge, &handoff).unwrap();
        let _ = both;
        draft
            .set_summary(Destination::Forge, "the github summary")
            .unwrap();
        draft
            .set_summary(Destination::Handoff, "  Please fix it.\n")
            .unwrap();

        let request = request(&draft).unwrap();
        let texts: Vec<&str> = request.findings().iter().map(|f| f.text.as_str()).collect();
        assert_eq!(texts, ["for both", "for the agent"]);
        assert_eq!(
            request.outcome(),
            "Please fix it.",
            "trimmed, and not GitHub's"
        );
        let HandoffPlace::Line {
            path,
            old_path,
            line,
            snippet,
            ..
        } = &request.findings()[1].place
        else {
            panic!("a line finding");
        };
        assert_eq!(
            (path.as_str(), old_path.as_deref(), *line),
            ("src/a.rs", Some("src/old.rs"), 10)
        );
        assert_eq!(snippet.first_line, 9);
        assert_eq!(snippet.focus, 1);
        assert_eq!(snippet.lines, ["fn a() {", "let x = 1;", "}", ""]);
    }

    #[test]
    fn nothing_selected_is_no_handoff_and_the_selections_are_independent() {
        let mut draft = draft();
        let id = draft
            .add("words", against(HEAD), FindingTarget::Comparison)
            .unwrap();
        assert!(request(&draft).is_ok(), "a new finding is in the handoff");
        draft.leave_out(Destination::Handoff, &id).unwrap();
        assert_eq!(request(&draft), Err(HandoffProblem::NothingSelected));
        assert!(
            draft.is_selected(Destination::Forge, &id, &Delivered::none()),
            "leaving it out of the handoff leaves it in GitHub's selection"
        );
        draft
            .put_in(Destination::Handoff, &id, &Delivered::none())
            .unwrap();
        draft.leave_out(Destination::Forge, &id).unwrap();
        assert!(draft.is_selected(Destination::Handoff, &id, &Delivered::none()));
        assert!(request(&draft).is_ok());
    }

    #[test]
    fn a_finding_written_against_other_revisions_says_which() {
        let mut draft = draft();
        draft
            .add("older", against(NEWER), FindingTarget::Comparison)
            .unwrap();
        let request = request(&draft).unwrap();
        assert_eq!(
            request.findings()[0].written_against,
            Some((BASE.to_owned(), NEWER.to_owned()))
        );
    }

    #[test]
    fn a_handoff_is_bounded() {
        let mut draft = draft();
        let big = "x".repeat(crate::MAX_FINDING_CHARS);
        for _ in 0..40 {
            draft
                .add(&big, against(HEAD), FindingTarget::Comparison)
                .unwrap();
        }
        assert!(matches!(request(&draft), Err(HandoffProblem::TooLarge(_))));
    }

    #[test]
    fn the_tokens_name_the_destination_stably() {
        assert_eq!(
            Destination::from_token("handoff"),
            Some(Destination::Handoff)
        );
        assert_eq!(Destination::Handoff.token(), "handoff");
        assert_eq!(HandoffComparison::TipToTip.token(), "tip-to-tip");
    }
}
