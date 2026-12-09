//! Carrying private findings across a review update.
//!
//! When a review moves to newer revisions every finding survives, and what it
//! was written about is never rewritten: [`Finding::target`] and
//! [`Finding::written_against`] stay exactly as they were. What an update adds
//! is [`Carried`], the finding's place in the comparison now.
//!
//! A line finding is *matched* only when its line can be found with certainty:
//! the same file (the same identity, or the file the new comparison itself
//! records as a rename of it), the same side, and the recorded line text with
//! its recorded context found at exactly one place in that side's new text.
//! Anything else is *unmatched*. An unmatched finding is still a line finding:
//! it is never converted to a file or comparison finding and never attached to
//! a near-miss line. The reviewer decides what becomes of it.

use crate::draft::{
    ComparisonContext, Destination, DraftError, FileContext, Finding, FindingTarget, LineContext,
    ReviewDraft, text_lines,
};
use crate::id::FindingId;
use crate::{ChangedFile, Comparison};
use proofread_comparison::Side;

/// Why a finding could not be placed in the updated comparison.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnmatchedReason {
    /// The file is no longer part of the review.
    FileGone,
    /// The file is still there but the side the line was on no longer has
    /// text (a deleted or binary side).
    SideGone,
    /// The line, or the lines around it, changed or are gone.
    LineChanged,
    /// The line and its context are found at more than one place.
    Ambiguous,
}

impl UnmatchedReason {
    /// A stable token naming the reason in saved data.
    pub fn token(self) -> &'static str {
        match self {
            Self::FileGone => "file-gone",
            Self::SideGone => "side-gone",
            Self::LineChanged => "line-changed",
            Self::Ambiguous => "ambiguous",
        }
    }

    /// The reason a token names.
    pub fn from_token(token: &str) -> Option<Self> {
        [
            Self::FileGone,
            Self::SideGone,
            Self::LineChanged,
            Self::Ambiguous,
        ]
        .into_iter()
        .find(|reason| reason.token() == token)
    }

    /// The plain sentence a reviewer reads about the finding.
    pub fn explanation(self) -> &'static str {
        match self {
            Self::FileGone => "The file this was written on is no longer in this review.",
            Self::SideGone => {
                "The side of the file this was written on is gone in the updated review."
            }
            Self::LineChanged => {
                "The line this was written on changed or is gone in the updated review."
            }
            Self::Ambiguous => {
                "The line this was written on appears in more than one place in the updated review."
            }
        }
    }
}

/// Where a finding stands in the comparison it was last carried to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CarriedPlace {
    /// A comparison-level finding: still comparison-level.
    Comparison,
    /// A file-level finding on a file the comparison still has.
    File(FileContext),
    /// A line finding located with certainty.
    Line {
        /// The file in the comparison now.
        file: FileContext,
        /// The line as it is in the comparison now.
        line: LineContext,
        /// The line number it had before, when it moved.
        moved_from: Option<usize>,
        /// Whether the reviewer chose this line, instead of it being found.
        placed: bool,
    },
    /// A finding that could not be placed.
    Unmatched {
        /// The file in the comparison now, when it still has one.
        file: Option<FileContext>,
        /// Why it was not placed.
        reason: UnmatchedReason,
        /// Whether the reviewer chose to keep it as it is.
        kept: bool,
    },
}

/// A finding's place in the comparison it was last carried to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Carried {
    against: ComparisonContext,
    place: CarriedPlace,
}

impl Carried {
    /// A finding's place in the comparison `against` names.
    pub fn new(against: ComparisonContext, place: CarriedPlace) -> Self {
        Self { against, place }
    }

    /// The comparison the finding was carried to.
    pub fn against(&self) -> &ComparisonContext {
        &self.against
    }

    /// Where the finding stands there.
    pub fn place(&self) -> &CarriedPlace {
        &self.place
    }
}

/// Where a finding is drawn in the comparison on screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shown<'a> {
    /// Under the comparison as a whole.
    Comparison,
    /// On a file.
    File(&'a FileContext),
    /// On a line of a file.
    Line(&'a FileContext, &'a LineContext),
    /// Not on a line: with the file's own findings when the file is still in
    /// the review, and in the draft otherwise.
    Unmatched(Option<&'a FileContext>),
}

impl Finding {
    /// Where the finding stands after the last update, when there was one.
    pub fn carried(&self) -> Option<&Carried> {
        self.carried.as_ref()
    }

    /// Where the finding is drawn in the comparison now.
    pub fn shown(&self) -> Shown<'_> {
        match self.carried.as_ref().map(Carried::place) {
            None => match self.target() {
                FindingTarget::File(file) => Shown::File(file),
                FindingTarget::Line(file, line) => Shown::Line(file, line),
                _ => Shown::Comparison,
            },
            Some(CarriedPlace::Comparison) => Shown::Comparison,
            Some(CarriedPlace::File(file)) => Shown::File(file),
            Some(CarriedPlace::Line { file, line, .. }) => Shown::Line(file, line),
            Some(CarriedPlace::Unmatched { file, .. }) => Shown::Unmatched(file.as_ref()),
        }
    }

    /// The file the finding is about in the comparison now, when it is about one
    /// that is still there.
    pub fn shown_file(&self) -> Option<&FileContext> {
        match self.shown() {
            Shown::Comparison => None,
            Shown::File(file) | Shown::Line(file, _) => Some(file),
            Shown::Unmatched(file) => file,
        }
    }

    /// Whether the finding could not be placed in the updated comparison and
    /// the reviewer has not placed it again: a line that was not found, or a
    /// file that is gone.
    ///
    /// A finding in this state must never be published as an inline comment.
    pub fn is_unmatched(&self) -> bool {
        matches!(
            self.carried.as_ref().map(Carried::place),
            Some(CarriedPlace::Unmatched { .. })
        )
    }

    /// Why the finding is unmatched, when it is.
    pub fn unmatched_reason(&self) -> Option<UnmatchedReason> {
        match self.carried.as_ref().map(Carried::place) {
            Some(CarriedPlace::Unmatched { reason, .. }) => Some(*reason),
            _ => None,
        }
    }

    /// Whether the reviewer chose to keep an unmatched finding as it is.
    pub fn is_kept_unmatched(&self) -> bool {
        matches!(
            self.carried.as_ref().map(Carried::place),
            Some(CarriedPlace::Unmatched { kept: true, .. })
        )
    }
}

/// The file in `comparison` that a finding's file is now.
///
/// The same identity first; otherwise the file the comparison itself records
/// as a rename of the one the finding stood on. A path that merely looks alike
/// is not followed.
fn resolve_file<'a>(comparison: &'a Comparison, was: &FileContext) -> Option<&'a ChangedFile> {
    if let Some(same) = comparison.file(was.file()) {
        return Some(same);
    }
    comparison.files().iter().find(|file| {
        let (Some(original), Some(modified)) =
            (file.original().version(), file.modified().version())
        else {
            return false;
        };
        original.path() == was.path() && modified.path() != original.path()
    })
}

/// Where the line `anchor` is in `file`'s text on its side: exactly one place,
/// none, or several.
enum Found {
    One(usize),
    None,
    Several,
    NoText,
}

fn find_line(file: &ChangedFile, anchor: &LineContext) -> Found {
    let side = match anchor.side() {
        Side::Original => file.original(),
        Side::Modified => file.modified(),
    };
    let Some(lines) = text_lines(side) else {
        return Found::NoText;
    };
    let clip = |text: &str| {
        text.chars()
            .take(crate::draft::MAX_LINE_CHARS)
            .collect::<String>()
    };
    let lines: Vec<String> = lines.into_iter().map(clip).collect();
    let before = anchor.before();
    let after = anchor.after();
    let mut hits = lines.iter().enumerate().filter(|(index, text)| {
        text.as_str() == anchor.text()
            && *index >= before.len()
            && lines[*index - before.len()..*index] == *before
            && lines.len() >= *index + 1 + after.len()
            && lines[*index + 1..*index + 1 + after.len()] == *after
    });
    match (hits.next(), hits.next()) {
        (None, _) => Found::None,
        (Some((index, _)), None) => Found::One(index),
        (Some(_), Some(_)) => Found::Several,
    }
}

/// The line of `file` at `line` as a fresh anchor, when it exists as text.
fn anchor_at(
    comparison: &Comparison,
    file: &ChangedFile,
    side: Side,
    line: usize,
) -> Option<LineContext> {
    match FindingTarget::line(comparison, file.id(), side, line)? {
        FindingTarget::Line(_, context) => Some(context),
        _ => None,
    }
}

/// Where `finding` stands in `comparison`, by the rules in the module docs.
///
/// The anchor it is looked for by is the one it stands on now: a matched or
/// placed line is looked for by what it said when it was last found, anything
/// else by what it was written on.
pub fn carry(finding: &Finding, comparison: &Comparison, against: ComparisonContext) -> Carried {
    let place = match finding.shown_anchor() {
        Anchor::Comparison => CarriedPlace::Comparison,
        Anchor::File(was) => match resolve_file(comparison, was) {
            Some(file) => CarriedPlace::File(FileContext::of(file)),
            None => CarriedPlace::Unmatched {
                file: None,
                reason: UnmatchedReason::FileGone,
                kept: finding.is_kept_unmatched(),
            },
        },
        Anchor::Line(was, line) => {
            let kept = finding.is_kept_unmatched();
            match resolve_file(comparison, was) {
                None => CarriedPlace::Unmatched {
                    file: None,
                    reason: UnmatchedReason::FileGone,
                    kept,
                },
                Some(file) => {
                    let context = FileContext::of(file);
                    let unmatched = |reason| CarriedPlace::Unmatched {
                        file: Some(context.clone()),
                        reason,
                        kept,
                    };
                    match find_line(file, line) {
                        Found::NoText => unmatched(UnmatchedReason::SideGone),
                        Found::None => unmatched(UnmatchedReason::LineChanged),
                        Found::Several => unmatched(UnmatchedReason::Ambiguous),
                        Found::One(index) => {
                            let number = index + 1;
                            match anchor_at(comparison, file, line.side(), number) {
                                Some(found) => CarriedPlace::Line {
                                    file: context.clone(),
                                    line: found,
                                    moved_from: (number != line.line()).then_some(line.line()),
                                    placed: false,
                                },
                                None => unmatched(UnmatchedReason::LineChanged),
                            }
                        }
                    }
                }
            }
        }
    };
    Carried::new(against, place)
}

enum Anchor<'a> {
    Comparison,
    File(&'a FileContext),
    Line(&'a FileContext, &'a LineContext),
}

impl Finding {
    /// What an update looks for: the line it stands on, or else what it was
    /// written on.
    fn shown_anchor(&self) -> Anchor<'_> {
        if let Some(carried) = &self.carried {
            match carried.place() {
                CarriedPlace::Comparison => return Anchor::Comparison,
                CarriedPlace::File(file) => return Anchor::File(file),
                CarriedPlace::Line { file, line, .. } => return Anchor::Line(file, line),
                CarriedPlace::Unmatched { .. } => {}
            }
        }
        match self.target() {
            FindingTarget::File(file) => Anchor::File(file),
            FindingTarget::Line(file, line) => Anchor::Line(file, line),
            _ => Anchor::Comparison,
        }
    }
}

/// What an update did to a draft's findings, counted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CarryReport {
    /// Findings that stand where they stood.
    pub in_place: usize,
    /// Line findings found again at another line.
    pub moved: usize,
    /// Findings that could not be placed.
    pub unmatched: usize,
    /// Findings that had been chosen for the forge and are no longer, because
    /// they could not be placed: an unplaced line is never sent as a comment.
    pub released: usize,
}

impl ReviewDraft {
    /// Carry every finding to `comparison`. No finding is removed and no
    /// finding's words, identity or original context change.
    pub fn carry_forward(
        &mut self,
        comparison: &Comparison,
        against: &ComparisonContext,
    ) -> CarryReport {
        let mut report = CarryReport::default();
        let left_out = self.left_out.get(&Destination::Forge);
        for finding in &mut self.findings {
            let was_placed = !finding.is_unmatched();
            let carried = carry(finding, comparison, against.clone());
            match carried.place() {
                CarriedPlace::Unmatched { .. } => {
                    report.unmatched += 1;
                    if was_placed && !left_out.is_some_and(|left| left.contains(finding.id())) {
                        report.released += 1;
                    }
                }
                CarriedPlace::Line {
                    moved_from: Some(_),
                    ..
                } => report.moved += 1,
                _ => report.in_place += 1,
            }
            finding.carried = Some(carried);
        }
        report
    }

    /// Keep an unmatched finding as it is. It stays unmatched and labelled.
    pub fn keep_unmatched(&mut self, id: &FindingId) -> Result<(), DraftError> {
        let finding = self.finding_mut(id)?;
        match finding.carried.as_mut().map(|carried| &mut carried.place) {
            Some(CarriedPlace::Unmatched { kept, .. }) => {
                *kept = true;
                Ok(())
            }
            _ => Err(DraftError::Missing),
        }
    }

    /// Place an unmatched finding on the line the reviewer chose in
    /// `comparison`. The finding's original context is kept as history.
    pub fn place_on_line(
        &mut self,
        id: &FindingId,
        comparison: &Comparison,
        against: &ComparisonContext,
        file: &crate::id::FileId,
        side: Side,
        line: usize,
    ) -> Result<(), DraftError> {
        let Some(FindingTarget::Line(file_context, anchor)) =
            FindingTarget::line(comparison, file, side, line)
        else {
            return Err(DraftError::Missing);
        };
        let finding = self.finding_mut(id)?;
        if !finding.is_unmatched() {
            return Err(DraftError::Missing);
        }
        finding.carried = Some(Carried::new(
            against.clone(),
            CarriedPlace::Line {
                file: file_context,
                line: anchor,
                moved_from: None,
                placed: true,
            },
        ));
        Ok(())
    }

    /// Restore a saved placement exactly, without judging it.
    pub fn restore_carried(&mut self, id: &FindingId, carried: Carried) -> Result<(), DraftError> {
        self.finding_mut(id)?.carried = Some(carried);
        Ok(())
    }

    fn finding_mut(&mut self, id: &FindingId) -> Result<&mut Finding, DraftError> {
        self.findings
            .iter_mut()
            .find(|finding| finding.id() == id)
            .ok_or(DraftError::Missing)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::draft::{Delivered, Inclusion};
    use crate::id::{ComparisonId, FileId, ReviewId, ReviewSourceId, SnapshotId};
    use crate::{Content, FileSide, Snapshot};

    fn file(
        id: &str,
        original: Option<(&str, &str)>,
        modified: Option<(&str, &str)>,
    ) -> ChangedFile {
        let side = |side: Option<(&str, &str)>| match side {
            Some((path, text)) => FileSide::present(path, Content::text(text)),
            None => FileSide::Missing,
        };
        ChangedFile::new(FileId::new(id), side(original), side(modified))
    }

    fn comparison(tag: &str, files: Vec<ChangedFile>) -> Comparison {
        Comparison::new(
            ComparisonId::new(format!("c/{tag}")),
            Snapshot::new(SnapshotId::new(format!("o{tag}")), "base"),
            Snapshot::new(SnapshotId::new(format!("m{tag}")), "head"),
            files,
        )
    }

    fn context(comparison: &Comparison, revision: &str) -> ComparisonContext {
        ComparisonContext::new(
            comparison,
            format!("base-{revision}"),
            format!("head-{revision}"),
        )
    }

    const BEFORE: &str = "a\nb\nc\nd\ne\nf\ng\n";

    fn first() -> Comparison {
        comparison(
            "1",
            vec![file(
                "src/x.txt",
                Some(("src/x.txt", "old\n")),
                Some(("src/x.txt", BEFORE)),
            )],
        )
    }

    /// A draft with a comparison, a file, and a line finding on `d` (line 4).
    fn written() -> (ReviewDraft, FindingId, FindingId, FindingId) {
        let first = first();
        let mut draft = ReviewDraft::new(ReviewSourceId::new("s"), ReviewId::new("r"));
        let against = context(&first, "1");
        let line =
            FindingTarget::line(&first, &FileId::new("src/x.txt"), Side::Modified, 4).unwrap();
        let line = draft.add("on a line", against.clone(), line).unwrap();
        let file = FindingTarget::file(&first, &FileId::new("src/x.txt")).unwrap();
        let file = draft.add("on a file", against.clone(), file).unwrap();
        let all = draft
            .add("on all", against, FindingTarget::Comparison)
            .unwrap();
        (draft, line, file, all)
    }

    fn carried_to(draft: &mut ReviewDraft, text: &str) -> (Comparison, CarryReport) {
        let next = comparison(
            "2",
            vec![file(
                "src/x.txt",
                Some(("src/x.txt", "old\n")),
                Some(("src/x.txt", text)),
            )],
        );
        let report = draft.carry_forward(&next, &context(&next, "2"));
        (next, report)
    }

    #[test]
    fn an_unchanged_line_stays_where_it_was_and_the_original_context_is_untouched() {
        let (mut draft, line, file, all) = written();
        let original = draft.finding(&line).unwrap().clone();
        let (_, report) = carried_to(&mut draft, BEFORE);
        assert_eq!(
            report,
            CarryReport {
                in_place: 3,
                moved: 0,
                unmatched: 0,
                released: 0
            }
        );
        let finding = draft.finding(&line).unwrap();
        let Shown::Line(_, found) = finding.shown() else {
            panic!("a line")
        };
        assert_eq!(found.line(), 4);
        assert_eq!(
            finding.target(),
            original.target(),
            "the original anchor is unchanged"
        );
        assert_eq!(finding.written_against(), original.written_against());
        assert_eq!(finding.id(), original.id());
        assert_eq!(finding.text(), original.text());
        assert!(matches!(
            draft.finding(&file).unwrap().shown(),
            Shown::File(_)
        ));
        assert_eq!(draft.finding(&all).unwrap().shown(), Shown::Comparison);
    }

    #[test]
    fn a_line_found_at_another_number_is_moved_and_says_from_where() {
        let (mut draft, line, _, _) = written();
        carried_to(&mut draft, "new1\nnew2\na\nb\nc\nd\ne\nf\ng\n");
        let finding = draft.finding(&line).unwrap();
        let Some(CarriedPlace::Line {
            line: found,
            moved_from,
            ..
        }) = finding.carried().map(Carried::place)
        else {
            panic!("matched");
        };
        assert_eq!(found.line(), 6);
        assert_eq!(*moved_from, Some(4));
        assert!(!finding.is_unmatched());
    }

    #[test]
    fn an_edited_line_is_unmatched_and_never_attached_to_a_near_miss() {
        let (mut draft, line, _, _) = written();
        let (_, report) = carried_to(&mut draft, "a\nb\nc\nD changed\ne\nf\ng\n");
        assert_eq!(report.unmatched, 1);
        let finding = draft.finding(&line).unwrap();
        assert!(finding.is_unmatched());
        assert_eq!(
            finding.unmatched_reason(),
            Some(UnmatchedReason::LineChanged)
        );
        assert!(
            matches!(finding.target(), FindingTarget::Line(_, anchor) if anchor.text() == "d" && anchor.line() == 4)
        );
        // Still shown with the file, not on any line.
        assert!(matches!(finding.shown(), Shown::Unmatched(Some(_))));
    }

    #[test]
    fn a_line_whose_context_changed_is_not_matched_even_if_its_text_remains() {
        let (mut draft, line, _, _) = written();
        carried_to(&mut draft, "a\nb\nX\nd\ne\nf\ng\n");
        assert!(draft.finding(&line).unwrap().is_unmatched());
    }

    #[test]
    fn a_line_and_context_found_in_several_places_is_ambiguous() {
        let (mut draft, line, _, _) = written();
        carried_to(&mut draft, "a\nb\nc\nd\ne\nf\ng\na\nb\nc\nd\ne\nf\ng\n");
        assert_eq!(
            draft.finding(&line).unwrap().unmatched_reason(),
            Some(UnmatchedReason::Ambiguous)
        );
    }

    #[test]
    fn a_deleted_file_flags_its_findings_and_removes_none() {
        let (mut draft, line, file, all) = written();
        let next = comparison("2", vec![file_other()]);
        let report = draft.carry_forward(&next, &context(&next, "2"));
        assert_eq!(report.unmatched, 2);
        assert_eq!(draft.findings().len(), 3);
        assert_eq!(
            draft.finding(&line).unwrap().unmatched_reason(),
            Some(UnmatchedReason::FileGone)
        );
        assert_eq!(
            draft.finding(&file).unwrap().unmatched_reason(),
            Some(UnmatchedReason::FileGone)
        );
        assert_eq!(draft.finding(&file).unwrap().shown_file(), None);
        assert_eq!(draft.finding(&all).unwrap().shown(), Shown::Comparison);
    }

    fn file_other() -> ChangedFile {
        file("other.txt", None, Some(("other.txt", "x\n")))
    }

    #[test]
    fn a_rename_is_followed_only_when_the_comparison_records_it() {
        let (mut draft, line, file_finding, _) = written();
        let renamed = comparison(
            "2",
            vec![file(
                "src/y.txt",
                Some(("src/x.txt", BEFORE)),
                Some(("src/y.txt", BEFORE)),
            )],
        );
        draft.carry_forward(&renamed, &context(&renamed, "2"));
        let finding = draft.finding(&line).unwrap();
        let Shown::Line(followed, found) = finding.shown() else {
            panic!("followed the rename")
        };
        assert_eq!(followed.path(), "src/y.txt");
        assert_eq!(found.line(), 4);
        assert!(
            matches!(draft.finding(&file_finding).unwrap().shown(), Shown::File(f) if f.path() == "src/y.txt")
        );

        // The same text under another path that the comparison does not call a
        // rename of this file is a different file.
        let (mut draft, line, _, _) = written();
        let unrelated = comparison(
            "3",
            vec![file("src/y.txt", None, Some(("src/y.txt", BEFORE)))],
        );
        draft.carry_forward(&unrelated, &context(&unrelated, "3"));
        assert_eq!(
            draft.finding(&line).unwrap().unmatched_reason(),
            Some(UnmatchedReason::FileGone)
        );
    }

    #[test]
    fn a_side_that_no_longer_has_text_is_said_so() {
        let (mut draft, line, _, _) = written();
        let next = comparison(
            "2",
            vec![file("src/x.txt", Some(("src/x.txt", "old\n")), None)],
        );
        draft.carry_forward(&next, &context(&next, "2"));
        assert_eq!(
            draft.finding(&line).unwrap().unmatched_reason(),
            Some(UnmatchedReason::SideGone)
        );
    }

    #[test]
    fn the_reviewer_may_keep_place_or_remove_an_unmatched_finding() {
        let (mut draft, line, file, _) = written();
        let (next, _) = carried_to(&mut draft, "a\nb\nc\nD\ne\nf\ng\n");
        // Only an unmatched finding can be kept or placed again.
        assert!(draft.keep_unmatched(&file).is_err());

        draft.keep_unmatched(&line).unwrap();
        assert!(draft.finding(&line).unwrap().is_kept_unmatched());
        assert!(draft.finding(&line).unwrap().is_unmatched());

        let against = context(&next, "2");
        draft
            .place_on_line(
                &line,
                &next,
                &against,
                &FileId::new("src/x.txt"),
                Side::Modified,
                4,
            )
            .unwrap();
        let finding = draft.finding(&line).unwrap();
        let Some(CarriedPlace::Line {
            line: now, placed, ..
        }) = finding.carried().map(Carried::place)
        else {
            panic!("placed");
        };
        assert_eq!((now.text(), now.line(), *placed), ("D", 4, true));
        assert!(!finding.is_unmatched());
        // The original context is kept as history.
        assert!(matches!(finding.target(), FindingTarget::Line(_, anchor) if anchor.text() == "d"));

        draft.remove(&line).expect("removed on request");
        assert!(draft.finding(&line).is_none());
    }

    #[test]
    fn a_later_update_looks_for_the_line_where_it_was_last_found() {
        let (mut draft, line, _, _) = written();
        carried_to(&mut draft, "new\na\nb\nc\nd\ne\nf\ng\n");
        // The text before the line changes in the next update: the line is
        // still found by what it said when it was last found.
        carried_to(&mut draft, "newer\nb\nc\nd\ne\nf\ng\n");
        let Some(CarriedPlace::Line {
            line: found,
            moved_from,
            ..
        }) = draft.finding(&line).unwrap().carried().map(Carried::place)
        else {
            panic!("still matched");
        };
        assert_eq!((found.line(), *moved_from), (4, Some(5)));
    }

    #[test]
    fn a_finding_unmatched_once_can_be_found_again_by_what_it_was_written_on() {
        let (mut draft, line, _, _) = written();
        carried_to(&mut draft, "a\nb\nc\nD\ne\nf\ng\n");
        assert!(draft.finding(&line).unwrap().is_unmatched());
        carried_to(&mut draft, BEFORE);
        assert!(!draft.finding(&line).unwrap().is_unmatched());
    }

    #[test]
    fn a_finding_that_lost_its_place_leaves_the_forge_selection_but_not_the_handoff() {
        use crate::submission::{Submission, SubmittedPlace, Verdict};
        let none = Delivered::none();
        let (mut draft, line, file, all) = written();
        assert_eq!(draft.selected(Destination::Forge, &none).len(), 3);
        let (_, report) = carried_to(&mut draft, "a\nb\nc\nD changed\ne\nf\ng\n");
        assert_eq!(report.unmatched, 1);
        assert_eq!(
            report.released, 1,
            "the unplaced line is no longer in the forge selection"
        );
        assert_eq!(
            draft.inclusion(Destination::Forge, &line, &none),
            Some(Inclusion::Unplaced)
        );
        assert!(draft.is_selected(Destination::Forge, &file, &none));
        assert!(draft.is_selected(Destination::Forge, &all, &none));
        assert!(
            draft.is_selected(Destination::Handoff, &line, &none),
            "a handoff quotes what it was written on"
        );
        assert_eq!(
            draft.put_in(Destination::Forge, &line, &none),
            Err(DraftError::Unplaced),
            "an unplaced line is not put in for inline publication"
        );
        // Keeping it does not give it a place.
        draft.keep_unmatched(&line).unwrap();
        assert_eq!(
            draft.put_in(Destination::Forge, &line, &none),
            Err(DraftError::Unplaced)
        );
        let submission = Submission::of_draft(
            &draft,
            Destination::Forge,
            &Delivered::none(),
            Verdict::Comment,
            "b",
            "h",
        )
        .unwrap();
        assert_eq!(
            submission.findings().len(),
            2,
            "the file and the comparison"
        );
        assert!(matches!(
            submission.findings()[0].place(),
            SubmittedPlace::File { path } if path == "src/x.txt"
        ));
        // Placing it again on a line the reviewer chose makes it sendable.
        let next = comparison(
            "2",
            vec![file_of("src/x.txt", "a\nb\nc\nD changed\ne\nf\ng\n")],
        );
        draft
            .place_on_line(
                &line,
                &next,
                &context(&next, "2"),
                &FileId::new("src/x.txt"),
                Side::Modified,
                4,
            )
            .unwrap();
        let placed = Submission::of_draft(
            &draft,
            Destination::Forge,
            &Delivered::none(),
            Verdict::Comment,
            "b",
            "h",
        )
        .unwrap();
        assert!(matches!(
            placed.findings()[0].place(),
            SubmittedPlace::Line {
                line: 4,
                side: Side::Modified,
                moved_from: None,
                ..
            }
        ));
    }

    #[test]
    fn what_was_left_out_of_each_destination_survives_an_update() {
        let none = Delivered::none();
        let (mut draft, line, file, all) = written();
        draft.leave_out(Destination::Forge, &file).unwrap();
        draft.leave_out(Destination::Handoff, &all).unwrap();
        // A line finding that was left out stays left out when it loses its
        // place, and is not counted as dropped from the selection.
        draft.leave_out(Destination::Forge, &line).unwrap();
        let (_, report) = carried_to(&mut draft, "a\nb\nc\nD changed\ne\nf\ng\n");
        assert_eq!(report.unmatched, 1);
        assert_eq!(report.released, 0, "it was not in the forge selection");
        assert_eq!(
            draft.inclusion(Destination::Forge, &file, &none),
            Some(Inclusion::LeftOut)
        );
        assert_eq!(
            draft.inclusion(Destination::Handoff, &all, &none),
            Some(Inclusion::LeftOut)
        );
        assert!(draft.is_selected(Destination::Forge, &all, &none));
        assert!(draft.is_selected(Destination::Handoff, &file, &none));
        assert_eq!(draft.saved_left_out().count(), 2);
    }

    #[test]
    fn a_moved_line_is_sent_at_its_new_line_and_says_where_it_was() {
        use crate::submission::{Submission, SubmittedPlace, Verdict};
        let (mut draft, _, _, _) = written();
        let (_, report) = carried_to(&mut draft, "new\na\nb\nc\nd\ne\nf\ng\n");
        assert_eq!(report.moved, 1);
        let submission = Submission::of_draft(
            &draft,
            Destination::Forge,
            &Delivered::none(),
            Verdict::Comment,
            "b",
            "h",
        )
        .unwrap();
        assert_eq!(
            submission.findings()[0].place(),
            &SubmittedPlace::Line {
                path: "src/x.txt".to_owned(),
                side: Side::Modified,
                line: 5,
                moved_from: Some(4),
            }
        );
    }

    fn file_of(path: &str, text: &str) -> ChangedFile {
        file(path, Some((path, "old\n")), Some((path, text)))
    }
}
