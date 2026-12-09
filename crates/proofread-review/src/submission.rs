//! What a reviewer sends to a forge: the selected findings, a verdict, and a
//! summary, as one submission.
//!
//! A submission is built from the draft and nothing else. It holds only the
//! findings chosen for the forge (the rest of the draft is not part of it by
//! construction), each with the place it is sent to, and the revisions the
//! review is pinned to. Building one decides, before anything is asked of a
//! forge, what cannot be sent: a line finding that has no place in the review
//! now is a problem to say, never a comment moved to another line, the file or
//! the summary.
//!
//! A finding, a summary and a verdict are not coverage operations: nothing
//! here reads or changes a coverage mark.

use crate::carry::{Carried, CarriedPlace, Shown};
use crate::draft::{Delivered, Destination, Finding, ReviewDraft};
use crate::id::FindingId;
use proofread_comparison::Side;

/// The most findings one submission may carry.
pub const MAX_SUBMISSION_FINDINGS: usize = 100;

/// The most bytes of the reviewer's own words one submission may carry: the
/// summary and every selected finding together.
pub const MAX_SUBMISSION_TEXT_BYTES: usize = 256 * 1024;

/// The reviewer's decision on a pull request, chosen explicitly.
///
/// It is independent of coverage and of the number of findings.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Verdict {
    /// Feedback with no decision.
    Comment,
    /// The change is good to merge.
    Approve,
    /// The change should not merge as it is.
    RequestChanges,
}

impl Verdict {
    /// Every verdict, in the order they are offered.
    pub const ALL: [Verdict; 3] = [Self::Comment, Self::Approve, Self::RequestChanges];

    /// A stable token naming the verdict in saved data and on the contract.
    pub fn token(self) -> &'static str {
        match self {
            Self::Comment => "comment",
            Self::Approve => "approve",
            Self::RequestChanges => "request-changes",
        }
    }

    /// The verdict a token names.
    pub fn from_token(token: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|verdict| verdict.token() == token)
    }

    /// The verdict as a reviewer reads it.
    pub fn words(self) -> &'static str {
        match self {
            Self::Comment => "Comment",
            Self::Approve => "Approve",
            Self::RequestChanges => "Request changes",
        }
    }

    /// Whether the forge accepts this verdict with no comment and no summary.
    pub fn stands_alone(self) -> bool {
        matches!(self, Self::Approve)
    }
}

/// Where one finding is sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SubmittedPlace {
    /// The whole comparison: general feedback.
    Comparison,
    /// One file, with no line.
    File { path: String },
    /// One line of one file, as the review shows it now.
    Line {
        path: String,
        side: Side,
        line: usize,
        /// The line number it was written on, when an update moved it.
        moved_from: Option<usize>,
    },
}

/// One selected finding as it is sent: its exact words and its place.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SubmittedFinding {
    id: FindingId,
    text: String,
    place: SubmittedPlace,
}

impl SubmittedFinding {
    /// The finding this is the copy of.
    pub fn id(&self) -> &FindingId {
        &self.id
    }

    /// The reviewer's words, exactly.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Where it is sent.
    pub fn place(&self) -> &SubmittedPlace {
        &self.place
    }
}

/// Why a submission cannot be made as it stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SubmissionProblem {
    /// This verdict, with no comment, needs a summary of its own.
    NeedsSummary(Verdict),
    /// A selected finding has no place in the review now.
    Unplaced { id: FindingId, words: String },
    /// More findings are selected than one submission carries.
    TooMany(usize),
    /// The words together are more than one submission carries.
    TooLarge(usize),
}

impl SubmissionProblem {
    /// The problem in words the reviewer acts on.
    pub fn message(&self) -> String {
        match self {
            Self::NeedsSummary(verdict) => format!(
                "{} with no comment needs a summary. Write one, or select a finding to send.",
                verdict.words()
            ),
            Self::Unplaced { words, .. } => format!(
                "A selected private finding cannot be sent: {words} Place it on a line, keep \
                 it as it is, or remove it, and select it again once it has a place."
            ),
            Self::TooMany(count) => format!(
                "{count} findings are selected; one review carries at most \
                 {MAX_SUBMISSION_FINDINGS}. Select fewer."
            ),
            Self::TooLarge(bytes) => format!(
                "The summary and the selected findings are {} KiB together; one review carries \
                 at most {} KiB. Select fewer.",
                bytes.div_ceil(1024),
                MAX_SUBMISSION_TEXT_BYTES / 1024
            ),
        }
    }
}

/// What the reviewer would send: the pinned revisions, the verdict, the
/// summary, and the selected findings in the order they were written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Submission {
    base: String,
    head: String,
    verdict: Verdict,
    summary: String,
    findings: Vec<SubmittedFinding>,
}

impl Submission {
    /// Build the submission of the findings chosen for `destination`, or say
    /// what stops it.
    ///
    /// `base` and `head` are the full ids of the revisions the review is
    /// pinned to. The summary is trimmed; nothing else of the reviewer's words
    /// is changed.
    pub fn of_draft(
        draft: &ReviewDraft,
        destination: Destination,
        held: &Delivered,
        verdict: Verdict,
        base: &str,
        head: &str,
    ) -> Result<Self, Vec<SubmissionProblem>> {
        let summary = draft.summary(destination).trim().to_owned();
        let mut problems = Vec::new();
        let mut findings = Vec::new();
        for finding in draft.selected(destination, held) {
            match submitted(finding) {
                Ok(found) => findings.push(found),
                Err(words) => problems.push(SubmissionProblem::Unplaced {
                    id: finding.id().clone(),
                    words,
                }),
            }
        }
        if findings.len() > MAX_SUBMISSION_FINDINGS {
            problems.push(SubmissionProblem::TooMany(findings.len()));
        }
        let bytes = summary.len() + findings.iter().map(|found| found.text.len()).sum::<usize>();
        if bytes > MAX_SUBMISSION_TEXT_BYTES {
            problems.push(SubmissionProblem::TooLarge(bytes));
        }
        if findings.is_empty() && summary.is_empty() && !verdict.stands_alone() {
            problems.push(SubmissionProblem::NeedsSummary(verdict));
        }
        if !problems.is_empty() {
            return Err(problems);
        }
        Ok(Self {
            base: base.to_owned(),
            head: head.to_owned(),
            verdict,
            summary,
            findings,
        })
    }

    /// The base revision the review is pinned to.
    pub fn base(&self) -> &str {
        &self.base
    }

    /// The head revision the comments are attached to.
    pub fn head(&self) -> &str {
        &self.head
    }

    /// The verdict.
    pub fn verdict(&self) -> Verdict {
        self.verdict
    }

    /// The summary, trimmed; empty when there is none.
    pub fn summary(&self) -> &str {
        &self.summary
    }

    /// The findings sent, in the order they were written.
    pub fn findings(&self) -> &[SubmittedFinding] {
        &self.findings
    }
}

fn submitted(finding: &Finding) -> Result<SubmittedFinding, String> {
    let place = match finding.shown() {
        Shown::Comparison => SubmittedPlace::Comparison,
        Shown::File(file) => SubmittedPlace::File {
            path: file.path().to_owned(),
        },
        Shown::Line(file, line) => SubmittedPlace::Line {
            path: file.path().to_owned(),
            side: line.side(),
            line: line.line(),
            moved_from: match finding.carried().map(Carried::place) {
                Some(CarriedPlace::Line { moved_from, .. }) => *moved_from,
                _ => None,
            },
        },
        Shown::Unmatched(_) => {
            return Err(match finding.unmatched_reason() {
                Some(reason) => reason.explanation().to_owned(),
                None => "It has no place in the review now.".to_owned(),
            });
        }
    };
    Ok(SubmittedFinding {
        id: finding.id().clone(),
        text: finding.text().to_owned(),
        place,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::draft::{ComparisonContext, Delivery, FindingTarget};
    use crate::id::{ComparisonId, ReviewId, ReviewSourceId, SnapshotId};

    const BASE: &str = "b0a1c2d3e4f5061728394a5b6c7d8e9f00112233";
    const HEAD: &str = "9f8e7d6c5b4a39281706f5e4d3c2b1a099887766";

    fn draft() -> ReviewDraft {
        ReviewDraft::new(ReviewSourceId::new("s"), ReviewId::new("r"))
    }

    fn written(draft: &mut ReviewDraft, text: &str) -> FindingId {
        let against = ComparisonContext::restore(
            ComparisonId::new("c"),
            SnapshotId::new("o"),
            SnapshotId::new("m"),
            BASE,
            HEAD,
        );
        draft.add(text, against, FindingTarget::Comparison).unwrap()
    }

    fn submit(draft: &ReviewDraft, verdict: Verdict) -> Result<Submission, Vec<SubmissionProblem>> {
        Submission::of_draft(
            draft,
            Destination::Forge,
            &Delivered::none(),
            verdict,
            BASE,
            HEAD,
        )
    }

    #[test]
    fn a_new_finding_is_in_the_submission_until_it_is_left_out() {
        let mut draft = draft();
        let first = written(&mut draft, "first");
        let second = written(&mut draft, "second");
        assert!(draft.is_selected(Destination::Forge, &first, &Delivered::none()));
        let both = submit(&draft, Verdict::Comment).unwrap();
        assert_eq!(
            both.findings()
                .iter()
                .map(|found| found.text())
                .collect::<Vec<_>>(),
            ["first", "second"]
        );
        draft.leave_out(Destination::Forge, &second).unwrap();
        let one = submit(&draft, Verdict::Comment).unwrap();
        assert_eq!(
            one.findings()
                .iter()
                .map(|found| found.text())
                .collect::<Vec<_>>(),
            ["first"],
            "only the selection, never the rest of the draft"
        );
        assert_eq!((one.base(), one.head()), (BASE, HEAD));
    }

    #[test]
    fn a_held_finding_is_not_submitted_unless_put_in() {
        let mut draft = draft();
        let sent = written(&mut draft, "sent");
        let _fresh = written(&mut draft, "fresh");
        let mut held = Delivered::none();
        held.hold(sent.clone(), Delivery::Sent);
        let submit = |draft: &ReviewDraft| {
            Submission::of_draft(
                draft,
                Destination::Forge,
                &held,
                Verdict::Comment,
                BASE,
                HEAD,
            )
            .unwrap()
        };
        assert_eq!(submit(&draft).findings().len(), 1);
        draft.put_in(Destination::Forge, &sent, &held).unwrap();
        assert_eq!(submit(&draft).findings().len(), 2);
    }

    #[test]
    fn a_verdict_needs_no_finding_but_comment_and_request_changes_need_words() {
        let mut draft = draft();
        assert!(
            submit(&draft, Verdict::Approve).is_ok(),
            "approve stands alone"
        );
        for verdict in [Verdict::Comment, Verdict::RequestChanges] {
            assert_eq!(
                submit(&draft, verdict).unwrap_err(),
                vec![SubmissionProblem::NeedsSummary(verdict)]
            );
        }
        draft
            .set_summary(Destination::Forge, "  Looks risky.\n")
            .unwrap();
        for verdict in Verdict::ALL {
            let submission = submit(&draft, verdict).unwrap();
            assert_eq!(
                submission.summary(),
                "Looks risky.",
                "trimmed, nothing else"
            );
            assert_eq!(submission.verdict(), verdict);
        }
        draft.set_summary(Destination::Forge, "   \n").unwrap();
        assert_eq!(draft.summary(Destination::Forge), "", "space is no summary");
    }

    #[test]
    fn a_submission_is_bounded() {
        let mut draft = draft();
        let big = "x".repeat(crate::MAX_FINDING_CHARS);
        for _ in 0..40 {
            written(&mut draft, &big);
        }
        let problems = submit(&draft, Verdict::Comment).unwrap_err();
        assert!(
            problems
                .iter()
                .any(|problem| matches!(problem, SubmissionProblem::TooLarge(_))),
            "{problems:?}"
        );
        let mut many = self::draft();
        for _ in 0..MAX_SUBMISSION_FINDINGS + 1 {
            written(&mut many, "a");
        }
        assert!(
            submit(&many, Verdict::Comment)
                .unwrap_err()
                .contains(&SubmissionProblem::TooMany(MAX_SUBMISSION_FINDINGS + 1))
        );
    }

    #[test]
    fn tokens_name_the_verdicts_stably() {
        for verdict in Verdict::ALL {
            assert_eq!(Verdict::from_token(verdict.token()), Some(verdict));
        }
        assert_eq!(Verdict::from_token("lgtm"), None);
        assert_eq!(Verdict::RequestChanges.words(), "Request changes");
    }
}
