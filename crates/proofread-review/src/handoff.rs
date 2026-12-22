use std::sync::Arc;

use crate::carry::{CarriedPlace, Shown};
use crate::draft::{Delivered, Destination, Finding, FindingTarget, LineContext, ReviewDraft};
use proofread_comparison::PinnedRevision;
use proofread_comparison::Side;

pub const HANDOFF_CONTRACT_VERSION: u32 = 1;

pub const MAX_HANDOFF_FINDINGS: usize = 100;

pub const MAX_HANDOFF_TEXT_BYTES: usize = 256 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HandoffRemote {
    pub name: String,
    /// Its address, with any credential already removed.
    pub url: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HandoffRepository {
    PullRequest {
        forge: String,
        repository: String,
        number: Option<u64>,
        title: String,
        url: Option<String>,
    },
    Local {
        /// The repository's name (its directory name), never its full path.
        name: String,
        remotes: Vec<HandoffRemote>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HandoffComparison {
    MergeBaseToHead,
    TipToTip,
}

impl HandoffComparison {
    pub fn token(self) -> &'static str {
        match self {
            Self::MergeBaseToHead => "merge-base-to-head",
            Self::TipToTip => "tip-to-tip",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HandoffRevisions {
    pub comparison: HandoffComparison,
    pub base: PinnedRevision,
    pub head: PinnedRevision,
    pub merge_base: Option<String>,
    pub since: Option<String>,
}

/// The commits of the change, newest first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HandoffCommits {
    pub listed: Vec<HandoffCommit>,
    /// Which were left out of a list that was cut short.
    pub missing: Option<MissingCommits>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MissingCommits {
    Older,
    Newer,
}

impl MissingCommits {
    pub fn token(self) -> &'static str {
        match self {
            Self::Older => "older",
            Self::Newer => "newer",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HandoffCommit {
    pub id: String,
    pub subject: String,
    pub author: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HandoffSnippet {
    /// The one-based number of the first line shown.
    pub first_line: usize,
    pub lines: Vec<String>,
    /// The index of the first line written on.
    pub focus_start: usize,
    /// The index of the last line written on.
    pub focus: usize,
}

impl HandoffSnippet {
    fn of(line: &LineContext) -> Self {
        let before = line.before().len();
        let mut lines = line.before().to_vec();
        lines.extend(line.run().map(str::to_owned));
        lines.extend(line.after().iter().cloned());
        Self {
            first_line: line.first().saturating_sub(before).max(1),
            lines,
            focus_start: before,
            focus: before + line.above().len(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HandoffPlace {
    Comparison,
    File {
        path: String,
        old_path: Option<String>,
    },
    Line {
        path: String,
        old_path: Option<String>,
        side: Side,
        /// The first of a run of lines, or `line` itself.
        first: usize,
        /// The one-based line number.
        line: usize,
        snippet: HandoffSnippet,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HandoffStanding {
    AsWritten,
    Moved { from: usize },
    Unmatched { reason: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HandoffFinding {
    pub text: String,
    pub place: HandoffPlace,
    pub standing: HandoffStanding,
    pub written_against: Option<(String, String)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HandoffProblem {
    NothingSelected,
    TooMany(usize),
    TooLarge(usize),
}

impl HandoffProblem {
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HandoffRequest {
    repository: HandoffRepository,
    revisions: HandoffRevisions,
    outcome: String,
    findings: Vec<HandoffFinding>,
    commits: Option<Arc<HandoffCommits>>,
}

impl HandoffRequest {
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
            commits: None,
        })
    }

    pub fn with_commits(mut self, commits: Option<Arc<HandoffCommits>>) -> Self {
        self.commits = commits;
        self
    }

    /// `None` when they were not asked for or not read.
    pub fn commits(&self) -> Option<&HandoffCommits> {
        self.commits.as_deref()
    }

    pub fn repository(&self) -> &HandoffRepository {
        &self.repository
    }

    pub fn revisions(&self) -> &HandoffRevisions {
        &self.revisions
    }

    pub fn outcome(&self) -> &str {
        &self.outcome
    }

    pub fn findings(&self) -> &[HandoffFinding] {
        &self.findings
    }
}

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
                    first: line.first(),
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
                    first: line.first(),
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
        assert_eq!((snippet.focus_start, snippet.focus), (1, 1));
        assert_eq!(snippet.lines, ["fn a() {", "let x = 1;", "}", ""]);
    }

    #[test]
    fn a_run_is_handed_off_with_every_line_of_it_in_focus() {
        let line = LineContext::new(
            Side::Modified,
            12,
            "}",
            vec!["// a".to_owned()],
            vec!["// b".to_owned()],
        )
        .with_above(vec!["fn a() {".to_owned(), "    b()".to_owned()])
        .unwrap();
        let snippet = HandoffSnippet::of(&line);
        assert_eq!(snippet.first_line, 9);
        assert_eq!((snippet.focus_start, snippet.focus), (1, 3));
        assert_eq!(snippet.lines, ["// a", "fn a() {", "    b()", "}", "// b"]);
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
